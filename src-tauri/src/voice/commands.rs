//! Tauri commands of voice typing.

use super::model::VoiceModel;
use super::{Voice, VoiceError, VoiceTake};
use crate::commands::{CmdError, blocking, safe_component};
use crate::config;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

type SharedVoice<'a> = State<'a, Arc<Voice>>;

const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

impl From<VoiceError> for CmdError {
    fn from(e: VoiceError) -> Self {
        let (code, message) = match e {
            VoiceError::NoModel => ("no_model", "Voice typing needs its speech model first"),
            VoiceError::NoAccess => ("no_mic_access", "jirmux has no access to the microphone"),
            VoiceError::NoDevice => ("no_mic", "No microphone found"),
            VoiceError::NoSpeech => ("no_speech", "No speech heard"),
            VoiceError::Failed(message) => return message.into(),
        };
        CmdError::new(code, message)
    }
}

/// Starts recording. Waits while macOS asks for access to the microphone.
#[tauri::command]
pub async fn start_voice(voice: SharedVoice<'_>) -> Result<VoiceTake, CmdError> {
    let voice = voice.inner().clone();
    blocking(move || Ok(voice.start()?)).await
}

/// Ends the recording and tells what was said. `key`: the task whose names are to
/// be expected.
#[tauri::command]
pub async fn stop_voice(
    voice: SharedVoice<'_>,
    number: u32,
    key: String,
) -> Result<String, CmdError> {
    let voice = voice.inner().clone();
    blocking(move || {
        safe_component(&key)?;
        Ok(voice.stop(number, &config::worktrees_root(), &key)?)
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
