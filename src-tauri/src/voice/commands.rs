//! Tauri commands of voice typing.

use super::mic::MicError;
use super::model::VoiceModel;
use super::{StartError, Voice, hints};
use crate::commands::{CmdError, blocking, safe_component};
use crate::{config, worktree};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

type SharedVoice<'a> = State<'a, Arc<Voice>>;

const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

impl From<StartError> for CmdError {
    fn from(e: StartError) -> Self {
        match e {
            StartError::NoModel => {
                CmdError::new("no_model", "Voice typing needs its speech model first")
            }
            StartError::Mic(MicError::Access) => {
                CmdError::new("no_mic_access", "jirmux has no access to the microphone")
            }
            StartError::Mic(MicError::NoDevice) => CmdError::new("no_mic", "No microphone found"),
            StartError::Mic(MicError::Failed(message)) | StartError::Other(message) => {
                message.into()
            }
        }
    }
}

/// Starts recording and tells the recording's number. Waits while macOS asks
/// for access to the microphone.
#[tauri::command]
pub async fn start_voice(voice: SharedVoice<'_>) -> Result<u32, CmdError> {
    let voice = voice.inner().clone();
    blocking(move || Ok(voice.start()?)).await
}

/// The hints with what the task's worktrees are called.
fn task_hints(key: &str) -> String {
    let found = worktree::task_repos(&config::worktrees_root().join(key));
    let repos: Vec<String> = found
        .iter()
        .filter_map(|r| Some(r.repo.file_name()?.to_string_lossy().into_owned()))
        .collect();
    let branches: Vec<String> = found
        .iter()
        .map(|r| worktree::head_info(&r.path).0)
        .filter(|b| b != "detached")
        .collect();
    hints(key, &repos, &branches)
}

/// Ends the recording and tells what was said, empty without speech. `key`: the
/// task whose names are to be expected.
#[tauri::command]
pub async fn stop_voice(
    voice: SharedVoice<'_>,
    number: u32,
    key: String,
) -> Result<String, CmdError> {
    let voice = voice.inner().clone();
    blocking(move || {
        safe_component(&key)?;
        Ok(voice.stop(number, || task_hints(&key))?)
    })
    .await
}

#[tauri::command]
pub async fn cancel_voice(voice: SharedVoice<'_>, number: u32) -> Result<(), CmdError> {
    let voice = voice.inner().clone();
    blocking(move || {
        drop(voice.take(number));
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn get_voice_model(voice: SharedVoice<'_>) -> VoiceModel {
    voice.model.status()
}

/// Resolves when the model is here or its download was cancelled. Emits
/// `voice-model` on the way.
#[tauri::command]
pub async fn download_voice_model(app: AppHandle, voice: SharedVoice<'_>) -> Result<(), CmdError> {
    let voice = voice.inner().clone();
    let tell = || {
        let _ = app.emit("voice-model", voice.model.status());
    };
    Ok(voice.model.download(tell).await?)
}

#[tauri::command]
pub fn cancel_voice_download(app: AppHandle, voice: SharedVoice<'_>) {
    voice.model.cancel();
    let _ = app.emit("voice-model", voice.model.status());
}

#[tauri::command]
pub fn open_microphone_settings(app: AppHandle) -> Result<(), CmdError> {
    app.opener()
        .open_url(MICROPHONE_SETTINGS, None::<&str>)
        .map_err(|e| e.to_string().into())
}
