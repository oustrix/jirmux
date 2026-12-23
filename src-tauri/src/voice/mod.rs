//! Voice typing: what is said becomes text, on this machine. Whisper runs as a
//! program of its own, so a crash in it cannot take the chats down.

pub mod commands;
mod mic;
pub mod model;

use crate::config::{self, lock};
use crate::proc;
use mic::{MicError, Recording};
use model::Model;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

/// The longest recording. The UI stops there too.
const LIMIT: Duration = Duration::from_secs(300);

/// 100 s of speech take about 6 s on an M5 Pro.
const RECOGNISE_TIMEOUT: Duration = Duration::from_secs(180);

/// Whisper writes words the way they stand here.
const TERMS: &str = "Поправь handler на backend, добавь unit test, запусти make generate, \
    сделай rebase на master. Проверь worktree, commit, branch и endpoint, сделай squash, \
    cherry-pick в release, без force push. Открой pull request в Bitbucket, Jira, frontend, \
    simplify, revmux.";

/// Of the task's own names: Whisper reads about 224 tokens and leaves out what
/// stands first.
const NAMES_MAX_CHARS: usize = 200;

/// What Whisper is given to read before it listens: common words first, the
/// task's own last, where they are never cut.
fn hints(key: &str, repos: &[String], branches: &[String]) -> String {
    let mut names: Vec<&str> = Vec::new();
    let mut room = NAMES_MAX_CHARS;
    for name in repos.iter().chain(branches).map(String::as_str) {
        let length = name.chars().count() + 2;
        if name != key && !names.contains(&name) && length <= room {
            room -= length;
            names.push(name);
        }
    }
    let mut out = format!("{TERMS} Задача {key}");
    for name in names {
        out.push_str(", ");
        out.push_str(name);
    }
    out.push('.');
    out
}

/// The text in the output of `whisper-cli`: a segment per line.
fn spoken(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What recognises speech, as `scripts/whisper.sh` builds it.
struct Programs {
    whisper: PathBuf,
    detector: PathBuf,
    detector_model: PathBuf,
}

impl Programs {
    fn in_dirs(programs: &Path, resources: &Path) -> Option<Self> {
        let found = Programs {
            whisper: programs.join("whisper-cli"),
            detector: programs.join("whisper-vad-speech-segments"),
            detector_model: resources.join("silero.bin"),
        };
        [&found.whisper, &found.detector, &found.detector_model]
            .iter()
            .all(|f| f.is_file())
            .then_some(found)
    }

    /// Those of the app bundle; in development those of the checkout.
    fn find() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        let macos = exe.parent()?;
        Self::in_dirs(macos, &macos.join("../Resources")).or_else(|| {
            let built = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/whisper"));
            cfg!(debug_assertions)
                .then(|| Self::in_dirs(built, built))
                .flatten()
        })
    }

    fn run(cmd: &mut Command, name: &str) -> Result<Vec<u8>, String> {
        let cmd = std::mem::replace(cmd, Command::new(""));
        let out = proc::output(cmd, name, Some(RECOGNISE_TIMEOUT))?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let why = proc::last_line(&out.stderr).unwrap_or_else(|| out.status.to_string());
        Err(format!("The speech could not be recognised: {why}"))
    }

    /// The text said in `wav`, empty without speech. Whisper makes words up out
    /// of silence, so the detector is asked first; but Whisper then hears the
    /// whole recording, as cut by the detector it is understood worse.
    fn recognise(&self, model: &Path, wav: &Path, hints: &str) -> Result<String, String> {
        let mut detect = Command::new(&self.detector);
        detect.arg("-np").arg("-vm").arg(&self.detector_model);
        let found = Self::run(detect.arg("-f").arg(wav), "the speech detector")?;
        if !String::from_utf8_lossy(&found).contains("Speech segment 0") {
            return Ok(String::new());
        }
        let mut whisper = Command::new(&self.whisper);
        whisper.args(["-np", "-nt", "-l", "ru", "--carry-initial-prompt"]);
        whisper.arg("--prompt").arg(hints).arg("-m").arg(model);
        Self::run(whisper.arg("-f").arg(wav), "Whisper").map(|out| spoken(&out))
    }
}

/// Voice typing of the whole app, managed by Tauri.
pub struct Voice {
    pub model: Model,
    /// Recordings are kept here until they are recognised.
    dir: PathBuf,
    /// The number of the last recording, and that recording while it runs.
    current: Mutex<(u32, Option<Recording>)>,
}

#[derive(Debug)]
enum StartError {
    NoModel,
    Mic(MicError),
    Other(String),
}

impl Voice {
    pub fn new() -> Self {
        let home = config::home_dir().join(".jirmux");
        let dir = home.join("voice");
        // Left by a jirmux that did not get to delete them.
        let _ = std::fs::remove_dir_all(&dir);
        Voice {
            model: Model::new(&home.join("models"), model::URL, model::SHA256),
            dir,
            current: Mutex::default(),
        }
    }

    /// Starts a recording, in place of one under way, and tells its number.
    fn start(&self) -> Result<u32, StartError> {
        use std::os::unix::fs::DirBuilderExt;
        if self.model.file().is_none() {
            return Err(StartError::NoModel);
        }
        if Programs::find().is_none() {
            return Err(StartError::Other(
                "This build has no speech recognition: run scripts/whisper.sh".into(),
            ));
        }
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|e| StartError::Other(format!("Could not record: {e}")))?;
        let path = self.dir.join(format!("{}.wav", uuid::Uuid::new_v4()));
        let recording = Recording::start(&path, LIMIT).map_err(StartError::Mic)?;
        let mut current = lock(&self.current);
        current.0 += 1;
        current.1 = Some(recording);
        Ok(current.0)
    }

    /// The recording, if it is still the one under way.
    fn take(&self, number: u32) -> Option<Recording> {
        let mut current = lock(&self.current);
        (current.0 == number).then(|| current.1.take()).flatten()
    }

    /// `hints` is called once the microphone is off.
    fn stop(&self, number: u32, hints: impl FnOnce() -> String) -> Result<String, String> {
        let gone = "The recording is gone. Try again.";
        let recording = self.take(number).ok_or(gone)?;
        let wav = recording.stop();
        let model = self.model.file().ok_or("The speech model is gone")?;
        let programs = Programs::find().ok_or("Speech recognition is gone")?;
        programs.recognise(model, wav, &hints())
    }
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::script;

    #[test]
    fn hints_end_with_the_tasks_names() {
        let names = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let out = hints(
            "ABC-1",
            &names(&["network-api", "network-api"]),
            &names(&["ABC-1", "feature/ABC-1"]),
        );
        assert!(out.starts_with(TERMS));
        assert!(out.ends_with(" Задача ABC-1, network-api, feature/ABC-1."));
        let many: Vec<String> = (0..100).map(|n| format!("repository-{n}")).collect();
        let long = hints("ABC-1", &many, &[]);
        assert!(long.chars().count() < TERMS.chars().count() + NAMES_MAX_CHARS + 20);
    }

    #[test]
    fn segments_are_joined() {
        assert_eq!(
            spoken("\n Привет,\n как дела?\n".as_bytes()),
            "Привет, как дела?"
        );
        assert_eq!(spoken(b"\n"), "");
    }

    fn programs(dir: &Path, detector: &str, whisper: &str) -> Programs {
        script(&dir.join("whisper-vad-speech-segments"), detector);
        script(&dir.join("whisper-cli"), whisper);
        std::fs::write(dir.join("silero.bin"), "").unwrap();
        Programs::in_dirs(dir, dir).unwrap()
    }

    const SPEECH: &str = "echo 'Detected 1 speech segments:'; echo 'Speech segment 0: start = 0'";

    #[test]
    fn recognises_speech_with_the_hints() {
        let dir = tempfile::tempdir().unwrap();
        let said = format!(
            "printf '%s\\n' \"$@\" > {}/args; echo ' Готово.'",
            dir.path().display()
        );
        let p = programs(dir.path(), SPEECH, &said);
        let text = p.recognise(Path::new("m.bin"), Path::new("a.wav"), "see -x");
        assert_eq!(text.unwrap(), "Готово.");
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(
            args.contains("--prompt\nsee -x\n-m\nm.bin\n-f\na.wav\n"),
            "{args}"
        );
    }

    #[test]
    fn whisper_never_hears_silence() {
        let dir = tempfile::tempdir().unwrap();
        let p = programs(dir.path(), "echo 'Detected 0 speech segments:'", "exit 9");
        let text = p.recognise(Path::new("m"), Path::new("a"), "");
        assert_eq!(text.unwrap(), "");
    }

    #[test]
    fn a_failure_tells_why() {
        let dir = tempfile::tempdir().unwrap();
        let p = programs(dir.path(), SPEECH, "echo 'no memory' >&2; exit 3");
        let text = p.recognise(Path::new("m"), Path::new("a"), "");
        assert!(text.unwrap_err().ends_with(": no memory"));
    }
}
