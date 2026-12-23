//! The app menu: Tauri's default one with "Settings…" added; and what happens
//! before the app quits.

use crate::chat::commands::Chats;
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, available, sel};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::ns_string;
use std::sync::{Arc, OnceLock};
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, Wry};

const SETTINGS_ID: &str = "settings";
const SETTINGS_TITLE: &str = "Settings…";

/// The default menu with "Settings…" (Cmd+,) below "About" in the app submenu.
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(app_menu) = menu.items()?.first().and_then(|i| i.as_submenu()) {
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

/// The app, for `should_terminate`.
static APP: OnceLock<AppHandle> = OnceLock::new();

/// `NSTerminateCancel` or `NSTerminateNow`.
extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    APP.get()
        .is_none_or(|app| app.state::<Arc<Chats>>().may_quit())
        .into()
}

/// Quitting, from the app's menu, the Dock's or by logging out, would end the
/// app at once: macOS asks the app delegate first, but Tauri's does not answer.
/// Gives it the missing method, which refuses while chats work.
/// Call on the main thread, once the app runs (`setup`).
pub fn ask_before_terminate(app: &AppHandle) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else {
        return;
    };
    let _ = APP.set(app.clone());
    let delegate: &AnyObject = (*delegate).as_ref();
    let class: *const AnyClass = delegate.class();
    // SAFETY: the function has the signature of `applicationShouldTerminate:`
    // that the encoding tells: an `NSUInteger` from an object. A class that
    // has the method already keeps its own.
    unsafe {
        let imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        let added = class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        );
        debug_assert!(added.as_bool());
    }
}

pub fn raise_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Asks the frontend to open settings, bringing a minimized window back first.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    if event.id() != SETTINGS_ID {
        return;
    }
    raise_window(app);
    let _ = app.emit("open-settings", ());
}
