//! macOS notifications about chats that need the user.

use super::commands::Chats;
use super::manager::{ActiveChat, Ask, ChatState};
use crate::jira::Issue;
use crate::menu;
use crate::pipeline::engine::News;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSBundle, NSDictionary, NSError, NSString, ns_string};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use ts_rs::TS;

/// What a clicked notification opens.
#[derive(Serialize, Deserialize, Clone, Debug, TS)]
#[ts(export)]
pub struct OpenChat {
    /// `None`: the task's Factory tab.
    pub id: Option<String>,
    pub issue: Issue,
}

/// macOS strips printf-style escapes from the body; `%%` is a percent sign.
fn body(text: &str) -> String {
    text.replace('%', "%%")
}

fn text(chat: &ActiveChat) -> (String, String) {
    let what = match (chat.state, chat.asks) {
        (ChatState::NeedsYou, Some(Ask::Permission)) => "Needs you: permission",
        (ChatState::NeedsYou, Some(Ask::Question)) => "Needs you: question",
        (ChatState::NeedsYou, Some(Ask::Plan)) => "Needs you: plan",
        (ChatState::NeedsYou, None) => "Needs you",
        (ChatState::Failed, _) => "Failed",
        _ => "Finished",
    };
    let title = chat.title.as_deref().unwrap_or("New chat");
    (format!("{} · {what}", chat.issue.key), body(title))
}

/// `label`: what the pipeline waits for, with `NeedsYou`.
fn pipeline_text(issue: &Issue, news: News, label: &str) -> (String, String) {
    let what = match news {
        News::Approval => {
            let (first, rest) = label.split_at_checked(1).unwrap_or_default();
            first.to_uppercase() + rest
        }
        News::NeedsYou => format!("Needs you: {label}"),
        News::Ready => "Ready".into(),
        News::Silent => "Silent for 10 minutes or more".to_string(),
    };
    (format!("{} · {what}", issue.key), body(&issue.summary))
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Delegate` does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "JirmuxNotificationDelegate"]
    #[ivars = AppHandle]
    struct Delegate;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Asked only while jirmux is the front app: without an answer macOS
        /// shows nothing. The chat on screen is never told about.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            use UNNotificationPresentationOptions as Show;
            done.call((Show::Banner | Show::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            let info = response.notification().request().content().userInfo();
            let open = info
                .objectForKey(ns_string!("chat"))
                .and_then(|chat| chat.downcast::<NSString>().ok())
                .and_then(|chat| serde_json::from_str::<OpenChat>(&chat.to_string()).ok());
            menu::raise_window(self.ivars());
            if let Some(open) = open {
                self.ivars().state::<Arc<Chats>>().clicked(open);
            }
            done.call(());
        }
    }
);

/// `None` outside an app bundle (`tauri dev`), where asking for it throws.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    let path = NSBundle::mainBundle().bundlePath().to_string();
    path.ends_with(".app")
        .then(UNUserNotificationCenter::currentNotificationCenter)
}

/// Asks for the permission to notify (macOS shows it once). A click on a
/// notification brings the window up and opens the chat.
pub fn init(app: &AppHandle) {
    let Some(center) = center() else { return };
    let delegate = Delegate::alloc().set_ivars(app.clone());
    // SAFETY: `init` of NSObject takes no arguments and returns the object.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center does not keep it alive.
    std::mem::forget(delegate);
    let answered = RcBlock::new(|_: Bool, _: *mut NSError| {});
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert,
        &answered,
    );
}

/// Best effort: the board shows the same. Replaces what was shown about the
/// chat before.
pub fn show(chat: &ActiveChat) {
    post(&chat.id, text(chat), Some(chat.id.clone()), &chat.issue);
}

/// The same about a task's pipeline.
pub fn show_pipeline(issue: &Issue, news: News, label: &str) {
    let id = format!("pipeline:{}", issue.key);
    post(&id, pipeline_text(issue, news, label), None, issue);
}

/// `id`: whose notification it takes the place of.
fn post(id: &str, (title, body): (String, String), chat: Option<String>, issue: &Issue) {
    let Some(center) = center() else { return };
    let open = OpenChat {
        id: chat,
        issue: issue.clone(),
    };
    let open = serde_json::to_string(&open).unwrap_or_default();
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&title));
    content.setBody(&NSString::from_str(&body));
    let info = NSDictionary::from_slices(&[ns_string!("chat")], &[&*NSString::from_str(&open)]);
    // SAFETY: strings are property list objects, as `userInfo` requires.
    unsafe { content.setUserInfo(info.cast_unchecked()) };
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(id),
        &content,
        None,
    );
    center.addNotificationRequest_withCompletionHandler(&request, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_of_pipeline_news() {
        let issue = Issue {
            key: "K-1".into(),
            summary: "Add a field".into(),
            ..Default::default()
        };
        for (news, title) in [
            (News::Approval, "K-1 · Question"),
            (News::NeedsYou, "K-1 · Needs you: question"),
            (News::Ready, "K-1 · Ready"),
            (News::Silent, "K-1 · Silent for 10 minutes or more"),
        ] {
            let text = pipeline_text(&issue, news, "question");
            assert_eq!(text, (title.into(), "Add a field".into()));
        }
    }

    #[test]
    fn a_percent_sign_of_the_summary_is_shown() {
        let issue = Issue {
            summary: "Cover 100% of %d".into(),
            ..serde_json::from_str(r#"{"key":"K-1","summary":"","status":"Open"}"#).unwrap()
        };
        let (_, body) = pipeline_text(&issue, News::Ready, "");
        assert_eq!(body, "Cover 100%% of %%d");
    }

    #[test]
    fn an_old_notification_still_opens_its_chat() {
        let old = r#"{"id":"c1","issue":{"key":"K-1"}}"#;
        let open: OpenChat = serde_json::from_str(old).unwrap();
        assert_eq!(open.id.as_deref(), Some("c1"));
        let new = r#"{"id":null,"issue":{"key":"K-1"}}"#;
        let open: OpenChat = serde_json::from_str(new).unwrap();
        assert_eq!((open.id, open.issue.key.as_str()), (None, "K-1"));
    }

    #[test]
    fn says_which_task_and_what_happened() {
        let chat = |state, asks, title: Option<&str>| ActiveChat {
            id: "c".into(),
            title: title.map(String::from),
            issue: Issue {
                key: "K-1".into(),
                ..Default::default()
            },
            state,
            asks,
            agent: false,
        };
        let of = |c| {
            let (title, body) = text(&c);
            format!("{title} | {body}")
        };
        assert_eq!(
            of(chat(ChatState::NeedsYou, Some(Ask::Plan), Some("Fix"))),
            "K-1 · Needs you: plan | Fix"
        );
        assert_eq!(
            of(chat(ChatState::Finished, None, None)),
            "K-1 · Finished | New chat"
        );
        assert_eq!(
            of(chat(ChatState::Failed, None, Some("Fix"))),
            "K-1 · Failed | Fix"
        );
        assert_eq!(
            of(chat(ChatState::Finished, None, Some("Cover 100% of %d"))),
            "K-1 · Finished | Cover 100%% of %%d"
        );
    }
}
