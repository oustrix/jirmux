//! The app menu: Tauri's default one with "Settings…" added.

use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, Runtime};

const SETTINGS_ID: &str = "settings";
const SETTINGS_TITLE: &str = "Settings…";

/// The default menu with "Settings…" (Cmd+,) below "About" in the app submenu.
pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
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
#[cfg(target_os = "macos")]
pub fn add_settings_icon() {
    use objc2::{MainThreadMarker, available};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::ns_string;

    if !available!(macos = 26.0) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // Tauri's icon items take only bitmaps, which do not follow the menu's
    // colors: the symbol is set on the native item.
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

/// Asks the frontend to open settings, bringing a minimized window back first.
pub fn on_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    if event.id() != SETTINGS_ID {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    let _ = app.emit("open-settings", ());
}
