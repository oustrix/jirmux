//! The app menu: Tauri's default one with "Settings…" added and a Quit of
//! our own.

use crate::chat::commands::Chats;
use objc2::{MainThreadMarker, available};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::ns_string;
use std::sync::Arc;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, Wry};

const SETTINGS_ID: &str = "settings";
const QUIT_ID: &str = "quit";
const SETTINGS_TITLE: &str = "Settings…";

/// The default menu with "Settings…" (Cmd+,) below "About" in the app submenu,
/// and its Quit replaced: the predefined one ends the app at once, and chats at
/// work could not be asked about.
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(app_menu) = menu.items()?.first().and_then(|i| i.as_submenu()) {
        let last = app_menu.items()?.len().saturating_sub(1);
        app_menu.remove_at(last)?;
        let quit = MenuItem::with_id(app, QUIT_ID, "Quit jirmux", true, Some("CmdOrCtrl+Q"))?;
        app_menu.append(&quit)?;
        let settings =
            MenuItem::with_id(app, SETTINGS_ID, SETTINGS_TITLE, true, Some("CmdOrCtrl+,"))?;
        // After "About" and its separator.
        app_menu.insert_items(&[&settings, &PredefinedMenuItem::separator(app)?], 2)?;
    }
    Ok(menu)
}

/// Gives "Settings…" the system gear. macOS 26 draws icons next to the standard
/// items by itself but not next to an app's own; older versions draw none, so
/// there the item stays plain too. Call on the main thread, once the menu is
/// installed (`setup`).
pub fn add_settings_icon() {
    if !available!(macos = 26.0) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // Tauri's icon items take bitmaps or a few named images, not SF Symbols:
    // the gear is set on the native item.
    let item = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .and_then(|menu| menu.itemAtIndex(0))
        .and_then(|app_item| app_item.submenu())
        .and_then(|app_menu| app_menu.itemWithTitle(ns_string!(SETTINGS_TITLE)));
    if let Some(item) = item {
        let gear =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("gear"), None);
        item.setImage(gear.as_deref());
    }
}

pub fn raise_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Quits unless chats at work or unsent messages make it ask first. Asks the frontend to open
/// settings, bringing a minimized window back first.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    if event.id() == QUIT_ID {
        if app.state::<Arc<Chats>>().may_quit() {
            app.exit(0);
        }
        return;
    }
    if event.id() != SETTINGS_ID {
        return;
    }
    raise_window(app);
    let _ = app.emit("open-settings", ());
}
