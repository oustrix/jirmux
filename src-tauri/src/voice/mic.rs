//! Recording from the microphone with AVFoundation.

use super::VoiceError;
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{
    AVAudioRecorder, AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsFloatKey,
    AVNumberOfChannelsKey, AVSampleRateKey,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// `kAudioFormatLinearPCM`: "lpcm".
const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");

/// A recording under way. Dropping it stops it and deletes its file.
pub struct Recording {
    recorder: Retained<AVAudioRecorder>,
    path: PathBuf,
}

/// Asks the user the first time, and waits for the answer.
fn access() -> bool {
    // SAFETY: a constant of the framework, set when it is loaded.
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return false;
    };
    let (tell, told) = mpsc::channel();
    let answered = RcBlock::new(move |yes: Bool| {
        let _ = tell.send(yes.as_bool());
    });
    // SAFETY: the media type is one of the two that are allowed.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &answered) };
    told.recv().unwrap_or(false)
}

fn settings() -> Option<Retained<NSDictionary<NSString, AnyObject>>> {
    // SAFETY: constants of the framework, set when it is loaded.
    let keys = unsafe {
        [
            AVFormatIDKey?,
            AVSampleRateKey?,
            AVNumberOfChannelsKey?,
            AVLinearPCMBitDepthKey?,
            AVLinearPCMIsFloatKey?,
        ]
    };
    let values: [Retained<AnyObject>; 5] = [
        NSNumber::new_u32(LINEAR_PCM).into(),
        // What Whisper hears in.
        NSNumber::new_f64(16_000.0).into(),
        NSNumber::new_i32(1).into(),
        NSNumber::new_i32(16).into(),
        NSNumber::new_bool(false).into(),
    ];
    Some(NSDictionary::from_retained_objects(&keys, &values))
}

/// A recorder into `path` that does not record yet.
fn recorder(path: &Path) -> Result<Retained<AVAudioRecorder>, VoiceError> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let settings = settings().ok_or_else(not_started)?;
    // SAFETY: the settings hold numbers under the keys that expect them.
    unsafe {
        AVAudioRecorder::initWithURL_settings_error(AVAudioRecorder::alloc(), &url, &settings)
    }
    .map_err(|e| VoiceError::Failed(e.localizedDescription().to_string()))
}

fn not_started() -> VoiceError {
    VoiceError::Failed("The microphone could not be started".into())
}

impl Recording {
    /// Records into `path` (a WAV) for at most `limit`. Blocks while macOS asks
    /// the user for access.
    pub fn start(path: &Path, limit: Duration) -> Result<Self, VoiceError> {
        if !access() {
            return Err(VoiceError::NoAccess);
        }
        // SAFETY: the media type is a constant of the framework.
        let device = unsafe {
            AVMediaTypeAudio.and_then(|a| AVCaptureDevice::defaultDeviceWithMediaType(a))
        };
        if device.is_none() {
            return Err(VoiceError::NoDevice);
        }
        let recorder = recorder(path)?;
        // From here on the file is deleted whatever happens.
        let recording = Recording {
            recorder,
            path: path.into(),
        };
        // SAFETY: a plain call on a recorder that was made.
        if !unsafe { recording.recorder.recordForDuration(limit.as_secs_f64()) } {
            return Err(not_started());
        }
        let _ = std::fs::set_permissions(path, PermissionsExt::from_mode(0o600));
        Ok(recording)
    }

    /// Ends it; the file is whole after that, and lives as long as `self`.
    pub fn stop(&self) -> &Path {
        // SAFETY: as above; stopping twice is harmless.
        unsafe { self.recorder.stop() };
        &self.path
    }
}

#[cfg(test)]
impl Recording {
    /// One with a file, and with the microphone off.
    pub fn silent(path: &Path) -> Self {
        let recorder = recorder(path).unwrap();
        std::fs::write(path, "said").unwrap();
        Recording {
            recorder,
            path: path.into(),
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The microphone stays off.
    #[test]
    fn records_what_whisper_hears_in() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recorder(&dir.path().join("a.wav")).is_ok());
        let settings = settings().unwrap();
        let number = |key: Option<&'static NSString>| {
            let value = settings.objectForKey(key.unwrap()).unwrap();
            value.downcast::<NSNumber>().unwrap().as_f64()
        };
        // SAFETY: constants of the framework.
        unsafe {
            assert_eq!(number(AVSampleRateKey), 16_000.0);
            assert_eq!(number(AVNumberOfChannelsKey), 1.0);
            assert_eq!(number(AVLinearPCMBitDepthKey), 16.0);
        }
    }

    /// Every way a recording ends goes through this.
    #[test]
    fn a_dropped_recording_deletes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        drop(Recording::silent(&path));
        assert!(!path.exists());
    }
}
