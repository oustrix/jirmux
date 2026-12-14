pub mod commands;
pub mod config;
pub mod jira;
pub mod launch;
pub mod sessions;
pub mod worktree;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = std::sync::Arc::new(commands::AppState::load());
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(state.clone())
        .setup(move |app| {
            let handle = app.handle().clone();
            let st = state.clone();
            std::thread::spawn(move || {
                st.index.lock().unwrap_or_else(|e| e.into_inner()).refresh(&sessions::projects_dir());
                commands::start_watcher(handle, st);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::get_board,
            commands::get_task_sessions,
            commands::list_repos,
            commands::plan_worktree,
            commands::create_worktree_and_start,
            commands::start_session,
            commands::resume_session,
            commands::open_in_jira,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
