//! macOS notifications about chats that need the user.

use super::manager::{ActiveChat, Ask, ChatState};
use crate::jira::Issue;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use ts_rs::TS;

/// The id of the chat in the notification's data.
const CHAT: &str = "chat";

/// Sent as `open-chat` when a notification is clicked.
#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct OpenChat {
    pub id: String,
    pub issue: Issue,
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
    let title = chat.title.clone().unwrap_or_else(|| "New chat".into());
    (format!("{} · {what}", chat.issue.key), title)
}

pub fn show(app: &AppHandle, chat: &ActiveChat) {
    let (title, body) = text(chat);
    // Best effort: the board shows the same.
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .extra(CHAT, &chat.id)
        .show();
}

/// A click brings the window up and opens the chat.
pub fn on_click(app: &AppHandle, issue_of: impl Fn(&str) -> Option<Issue> + Send + Sync + 'static) {
    let handle = app.clone();
    let _ = app.notification().on_action(move |action| {
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        let id = action
            .notification()
            .and_then(|n| n.extra().get(CHAT)?.as_str().map(String::from));
        if let Some(id) = id
            && let Some(issue) = issue_of(&id)
        {
            let _ = handle.emit("open-chat", OpenChat { id, issue });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
