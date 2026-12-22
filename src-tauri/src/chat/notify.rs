//! macOS notifications about chats that need the user.

use super::manager::{ActiveChat, Ask, ChatState};
use crate::jira::Issue;
use crate::menu;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use ts_rs::TS;

/// The `OpenChat` in the notification's data.
const CHAT: &str = "chat";

/// Sent as `open-chat` when a notification is clicked.
#[derive(Serialize, Deserialize, Clone, Debug, TS)]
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
    let open = OpenChat {
        id: chat.id.clone(),
        issue: chat.issue.clone(),
    };
    // Best effort: the board shows the same.
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .extra(CHAT, open)
        .show();
}

/// A click brings the window up and opens the chat.
pub fn on_click(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.notification().on_action(move |action| {
        menu::raise_window(&handle);
        let open = action
            .notification()
            .and_then(|n| OpenChat::deserialize(n.extra().get(CHAT)?).ok());
        if let Some(open) = open {
            let _ = handle.emit("open-chat", open);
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
