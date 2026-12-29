pub mod analysis;
pub mod bitbucket;
pub mod chat;
pub mod code_index;
pub mod commands;
pub mod config;
pub mod description;
mod git;
pub mod http;
pub mod jira;
pub mod launch;
mod menu;
pub mod pipeline;
pub mod proc;
pub mod pulls;
pub mod review;
pub mod sessions;
#[cfg(test)]
mod testing;
pub mod voice;
pub mod worktree;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = std::sync::Arc::new(commands::AppState::load());
    let (runner, pipelines) = (state.analysis.clone(), state.pipelines.clone());
    let chats = std::sync::Arc::new(chat::commands::Chats::new(state.clone()));
    let voice = std::sync::Arc::new(voice::Voice::new());
    let voice_page = voice.clone();
    let (chats_setup, chats_window) = (chats.clone(), chats.clone());
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .menu(menu::build)
        .on_menu_event(menu::on_event)
        .manage(state.clone())
        .manage(chats.clone())
        .manage(voice.clone())
        .setup(move |app| {
            menu::add_settings_icon();
            let handle = app.handle().clone();
            menu::ask_before_terminate(&handle);
            chats_setup.set_app(handle.clone());
            let (st, chats) = (state.clone(), chats_setup.clone());
            std::thread::spawn(move || {
                st.analysis
                    .startup(commands::analysis_deps(handle.clone(), st.clone()));
                // Before the pipelines: they go on in chats of the last start,
                // which are found only by the index. Without it such a chat
                // would pass for deleted, and its step would be saved so.
                commands::refresh_index(&handle, &st);
                pipeline::commands::startup(&handle, &st, &chats);
                commands::start_watcher(handle, st);
            });
            Ok(())
        })
        .on_page_load(move |_, page| {
            // Nobody on a new page knows of a recording of the old one.
            if let tauri::webview::PageLoadEvent::Started = page.event() {
                voice_page.end();
            }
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
            commands::get_session_summaries,
            commands::refresh_sessions,
            commands::list_repos,
            commands::code_index_status,
            commands::code_index_repos,
            commands::plan_worktree,
            commands::list_task_repos,
            commands::get_changes,
            commands::get_file_diff,
            commands::get_file_id,
            commands::get_pulls,
            commands::push_branch,
            commands::fetch_task_repos,
            commands::load_pull_requests,
            commands::draft_pull_request,
            commands::create_pull_request,
            commands::connect_bitbucket,
            commands::disconnect_bitbucket,
            commands::open_in_jira,
            commands::open_url,
            commands::get_analysis_states,
            commands::get_analysis_state,
            commands::get_analysis,
            commands::run_analysis,
            commands::cancel_analysis,
            chat::commands::list_chats,
            chat::commands::delete_chat,
            chat::commands::chats_elsewhere,
            chat::commands::get_chat,
            chat::commands::new_chat,
            chat::commands::send_chat_message,
            chat::commands::send_held_messages,
            chat::commands::unqueue_chat_message,
            chat::commands::answer_chat_request,
            chat::commands::set_chat_mode,
            chat::commands::set_chat_model,
            chat::commands::get_claude_info,
            chat::commands::refresh_claude_info,
            chat::commands::stop_chat,
            chat::commands::dismiss_chat_error,
            chat::commands::chat_action_output,
            chat::commands::create_worktree,
            chat::commands::active_chats,
            chat::commands::take_open_chat,
            chat::commands::watch_chat,
            chat::commands::busy_chats,
            chat::commands::quit,
            pipeline::commands::get_pipeline,
            pipeline::commands::pipelines,
            pipeline::commands::inbox,
            pipeline::commands::hand_over,
            pipeline::commands::change_decision,
            pipeline::commands::file_ready,
            pipeline::commands::start_over,
            pipeline::commands::approve_solution,
            pipeline::commands::send_back_solution,
            pipeline::commands::drop_offer,
            pipeline::commands::add_pipeline_repos,
            pipeline::commands::refuse_pipeline_repos,
            pipeline::commands::pause_pipeline,
            pipeline::commands::continue_pipeline,
            pipeline::commands::stop_pipeline,
            pipeline::commands::close_pipeline,
            pipeline::commands::retry_step,
            pipeline::commands::send_findings,
            pipeline::commands::accept_findings,
            pipeline::commands::accept_research,
            pipeline::commands::skip_review,
            pipeline::commands::check_again,
            pipeline::commands::revmux_found,
            pipeline::commands::loop_on,
            pipeline::commands::settle_disputes,
            pipeline::commands::go_on_with_data,
            pipeline::commands::list_agents,
            pipeline::commands::save_agent,
            pipeline::commands::create_agent,
            pipeline::commands::reset_agent,
            pipeline::commands::delete_agent,
            pipeline::commands::list_skills,
            pipeline::commands::agent_fixed_text,
            pipeline::commands::set_pipeline_settings,
            pipeline::commands::pipeline_scheme,
            voice::commands::start_voice,
            voice::commands::stop_voice,
            voice::commands::cancel_voice,
            voice::commands::get_voice_model,
            voice::commands::download_voice_model,
            voice::commands::cancel_voice_download,
            voice::commands::open_microphone_settings,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_, event| {
            if let tauri::RunEvent::Exit = event {
                // First: the others may take seconds.
                voice.shutdown();
                std::thread::scope(|s| {
                    s.spawn(|| runner.shutdown());
                    s.spawn(|| {
                        // First: chats that a quit stops would pass for stopped
                        // by the user, and nothing may be sent to closed ones.
                        pipelines.shutdown();
                        chats.shutdown();
                    });
                });
            }
        });
}
