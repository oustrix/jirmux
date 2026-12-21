pub mod analysis;
pub mod code_index;
pub mod commands;
pub mod config;
pub mod description;
pub mod jira;
pub mod launch;
mod menu;
pub mod sessions;
pub mod worktree;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = std::sync::Arc::new(commands::AppState::load());
    let runner = state.analysis.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .menu(menu::build)
        .on_menu_event(menu::on_event)
        .manage(state.clone())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            menu::add_settings_icon();
            let handle = app.handle().clone();
            let st = state.clone();
            std::thread::spawn(move || {
                st.analysis
                    .startup(commands::analysis_deps(handle.clone(), st.clone()));
                commands::refresh_index(&handle, &st);
                commands::start_watcher(handle, st);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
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
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_, event| {
            if let tauri::RunEvent::Exit = event {
                runner.shutdown();
            }
        });
}
