pub mod analysis;
pub mod chat;
pub mod code_index;
pub mod commands;
pub mod config;
pub mod description;
pub mod jira;
pub mod launch;
pub mod sessions;
pub mod worktree;

const QUIT_ID: &str = "quit";

/// The default menu with a Quit item of our own: the predefined one ends the
/// app at once, and running chats could not be asked about.
fn menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem};
    let menu = Menu::default(app)?;
    if let Some(items) = menu.items()?.first().and_then(|m| m.as_submenu()) {
        let last = items.items()?.len().saturating_sub(1);
        items.remove_at(last)?;
        let quit = MenuItem::with_id(app, QUIT_ID, "Quit jirmux", true, Some("CmdOrCtrl+Q"))?;
        items.append(&quit)?;
    }
    Ok(menu)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = std::sync::Arc::new(commands::AppState::load());
    let runner = state.analysis.clone();
    let chats = std::sync::Arc::new(chat::commands::Chats::new(state.clone()));
    let (chats_setup, chats_window, chats_menu) = (chats.clone(), chats.clone(), chats.clone());
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(state.clone())
        .manage(chats.clone())
        .menu(menu)
        .on_menu_event(move |app, event| {
            if event.id() == QUIT_ID && chats_menu.may_quit() {
                app.exit(0);
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            chats_setup.set_app(handle.clone());
            let st = state.clone();
            std::thread::spawn(move || {
                st.analysis
                    .startup(commands::analysis_deps(handle.clone(), st.clone()));
                commands::refresh_index(&handle, &st);
                commands::start_watcher(handle, st);
            });
            Ok(())
        })
        .on_window_event(move |window, event| {
            // The only window: closing it quits.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && !chats_window.may_quit()
            {
                api.prevent_close();
            }
            if let tauri::WindowEvent::Focused(true) = event {
                use tauri::Manager;
                let app = window.app_handle().clone();
                let st = app
                    .state::<std::sync::Arc<commands::AppState>>()
                    .inner()
                    .clone();
                commands::on_focus(app, st);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::connect_jira,
            commands::check_jira,
            commands::set_repo_root,
            commands::set_agent_env,
            commands::set_status_order,
            commands::get_board,
            commands::get_planning,
            commands::add_day_off,
            commands::remove_day_off,
            commands::get_issue_details,
            commands::get_task_sessions,
            commands::get_session_summaries,
            commands::refresh_sessions,
            commands::list_repos,
            commands::code_index_status,
            commands::code_index_repos,
            commands::plan_worktree,
            commands::create_worktree_and_start,
            commands::start_session,
            commands::resume_session,
            commands::open_in_jira,
            commands::open_url,
            commands::get_analysis_states,
            commands::get_analysis_state,
            commands::get_analysis,
            commands::run_analysis,
            commands::cancel_analysis,
            chat::commands::list_chats,
            chat::commands::list_task_repos,
            chat::commands::chats_elsewhere,
            chat::commands::get_chat,
            chat::commands::new_chat,
            chat::commands::send_chat_message,
            chat::commands::answer_chat_request,
            chat::commands::set_chat_mode,
            chat::commands::stop_chat,
            chat::commands::retry_chat,
            chat::commands::chat_action_output,
            chat::commands::open_chat_in_rex,
            chat::commands::create_worktree,
            chat::commands::live_chat_tasks,
            chat::commands::busy_chats,
            chat::commands::quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_, event| {
            if let tauri::RunEvent::Exit = event {
                runner.shutdown();
                chats.shutdown();
            }
        });
}
