//! Voice typing: what is said becomes text, on this machine. Whisper runs as a
//! program of its own, so a crash in it cannot take the chats down.

pub mod commands;
mod mic;
pub mod model;

use crate::config::{self, lock};
use crate::worktree::TaskRepo;
use crate::{proc, worktree};
use mic::Recording;
use model::Model;
use serde::Serialize;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use ts_rs::TS;

/// The longest recording.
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
fn hints(key: &str, names: impl Iterator<Item = String>) -> String {
    let mut out = format!("{TERMS} Задача {key}");
    let mut seen = vec![key.to_string()];
    let mut room = NAMES_MAX_CHARS;
    for name in names {
        let length = name.chars().count() + 2;
        if length <= room && !seen.contains(&name) {
            room -= length;
            out.push_str(", ");
            out.push_str(&name);
            seen.push(name);
        }
    }
    out.push('.');
    out
}

/// The hints for a chat about the task whose worktrees are in `root/<key>`.
fn task_hints(root: &Path, key: &str) -> String {
    let found = worktree::task_repos(&root.join(key));
    let repo = |r: &TaskRepo| Some(r.repo.file_name()?.to_string_lossy().into_owned());
    let repos = found.iter().filter_map(repo);
    let branches = found.iter().filter_map(|r| worktree::branch(&r.path));
    hints(key, repos.chain(branches))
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

    fn run(cmd: Command, name: &str) -> Result<Vec<u8>, String> {
        let out = proc::output(cmd, name, Some(RECOGNISE_TIMEOUT))?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let why = proc::last_line(&out.stderr).unwrap_or_else(|| out.status.to_string());
        Err(format!("The speech could not be recognised: {why}"))
    }

    /// The text said in `wav`. Whisper makes words up out of silence, so the
    /// detector is asked first; but Whisper then hears the whole recording, as
    /// cut by the detector it is understood worse.
    fn recognise(&self, model: &Path, wav: &Path, hints: &str) -> Result<String, VoiceError> {
        let mut detect = Command::new(&self.detector);
        detect.arg("-np").arg("-vm").arg(&self.detector_model);
        detect.arg("-f").arg(wav);
        let found = Self::run(detect, "the speech detector")?;
        if !String::from_utf8_lossy(&found).contains("Speech segment 0") {
            return Err(VoiceError::NoSpeech);
        }
        let mut whisper = Command::new(&self.whisper);
        whisper.args(["-np", "-nt", "-l", "ru", "--carry-initial-prompt"]);
        whisper.arg("--prompt").arg(hints);
        whisper.arg("-m").arg(model).arg("-f").arg(wav);
        let text = spoken(&Self::run(whisper, "Whisper")?);
        if text.is_empty() {
            return Err(VoiceError::NoSpeech);
        }
        Ok(text)
    }
}

/// Why nothing was typed.
#[derive(Debug, PartialEq)]
enum VoiceError {
    NoModel,
    /// The user does not let jirmux hear.
    NoAccess,
    NoDevice,
    NoSpeech,
    Failed(String),
}

impl From<String> for VoiceError {
    fn from(message: String) -> Self {
        VoiceError::Failed(message)
    }
}

/// A recording that has begun.
#[derive(Serialize, TS)]
#[ts(export)]
pub struct VoiceTake {
    pub number: u32,
    /// It gets no longer than that.
    pub limit_s: u32,
}

/// The folder of one running jirmux in `voice`; there may be another one, such
/// as `tauri dev`. Locked for as long as the process lives.
struct Folder {
    path: PathBuf,
    _lock: Option<File>,
}

impl Folder {
    /// Makes one, and deletes those whose jirmux did not get to do it.
    fn new(voice: &Path) -> Self {
        let path = voice.join(uuid::Uuid::new_v4().to_string());
        let make = || {
            private_dir(voice)?;
            // One jirmux at a time: a new folder is not locked at first.
            let all = File::open(voice)?;
            all.lock()?;
            for entry in std::fs::read_dir(voice)?.flatten() {
                let old = entry.path();
                if !old.is_dir() {
                    let _ = std::fs::remove_file(&old);
                } else if File::open(&old).is_ok_and(|f| f.try_lock().is_ok()) {
                    let _ = std::fs::remove_dir_all(&old);
                }
            }
            private_dir(&path)?;
            let own = File::open(&path)?;
            own.lock()?;
            Ok::<_, std::io::Error>(own)
        };
        // Without one, starting a recording tells what is wrong.
        let _lock = make().ok();
        Folder { path, _lock }
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Voice typing of the whole app, managed by Tauri.
pub struct Voice {
    pub model: Model,
    /// Recordings are kept here until they are recognised.
    dir: Folder,
    /// The number of the last recording asked for, and it while it runs.
    current: Mutex<(u32, Option<Recording>)>,
}

impl Voice {
    pub(crate) fn new() -> Self {
        Self::in_home(&config::home_dir().join(".jirmux"))
    }

    fn in_home(home: &Path) -> Self {
        Voice {
            model: Model::new(&home.join("models"), model::URL, model::SIZE, model::SHA256),
            dir: Folder::new(&home.join("voice")),
            current: Mutex::default(),
        }
    }

    /// Starts a recording, in place of one under way or still being started.
    fn start(&self) -> Result<VoiceTake, VoiceError> {
        if self.model.file().is_none() {
            return Err(VoiceError::NoModel);
        }
        if Programs::find().is_none() {
            return Err(VoiceError::Failed(
                "This build has no speech recognition: run scripts/whisper.sh".into(),
            ));
        }
        private_dir(&self.dir.path)
            .map_err(|e| VoiceError::Failed(format!("Could not record: {e}")))?;
        let path = self.dir.path.join(format!("{}.wav", uuid::Uuid::new_v4()));
        let number = self.end();
        // Long, while macOS asks the user: another may be asked for meanwhile.
        self.keep(number, Recording::start(&path, LIMIT)?)?;
        Ok(VoiceTake {
            number,
            limit_s: LIMIT.as_secs() as u32,
        })
    }

    /// Makes it the recording under way, unless it was ended meanwhile.
    fn keep(&self, number: u32, recording: Recording) -> Result<(), VoiceError> {
        let mut current = lock(&self.current);
        if current.0 != number {
            return Err(VoiceError::Failed("The recording was cancelled".into()));
        }
        current.1 = Some(recording);
        Ok(())
    }

    /// Ends a recording under way, or one that is being started, unheard; tells
    /// the number of the next one.
    pub fn end(&self) -> u32 {
        let mut current = lock(&self.current);
        current.0 += 1;
        current.1 = None;
        current.0
    }

    /// Nothing that was said outlives jirmux: a process that exits drops nothing.
    pub fn shutdown(&self) {
        self.end();
        let _ = std::fs::remove_dir_all(&self.dir.path);
    }

    /// The recording, if it is still the one under way.
    fn take(&self, number: u32) -> Option<Recording> {
        let mut current = lock(&self.current);
        (current.0 == number).then(|| current.1.take()).flatten()
    }

    /// Ends the recording and tells what was said in it.
    fn stop(&self, number: u32, root: &Path, key: &str) -> Result<String, VoiceError> {
        let gone = |what: &str| VoiceError::Failed(format!("{what} is gone. Try again."));
        let recording = self.take(number).ok_or_else(|| gone("The recording"))?;
        // First of all: the microphone is off.
        let wav = recording.stop();
        let model = self.model.file().ok_or(VoiceError::NoModel)?;
        let programs = Programs::find().ok_or_else(|| gone("Speech recognition"))?;
        programs.recognise(model, wav, &task_hints(root, key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{git, script};

    #[test]
    fn hints_end_with_the_tasks_names() {
        let names = ["network-api", "network-api", "ABC-1", "feature/ABC-1"];
        let out = hints("ABC-1", names.into_iter().map(String::from));
        assert!(out.starts_with(TERMS));
        assert!(out.ends_with(" Задача ABC-1, network-api, feature/ABC-1."));
        let long = hints("ABC-1", (0..100).map(|n| format!("repository-{n}")));
        assert!(long.chars().count() < TERMS.chars().count() + NAMES_MAX_CHARS + 20);
    }

    #[test]
    fn a_task_is_told_by_its_repositories_and_branches() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("network-api");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "x"]);
        for (at, how) in [("a", "-bfeature/ABC-1"), ("b", "--detach")] {
            let at = dir.path().join("ABC-1").join(at);
            git(&repo, &["worktree", "add", "-q", how, at.to_str().unwrap()]);
        }
        let out = task_hints(dir.path(), "ABC-1");
        assert!(
            out.ends_with(" Задача ABC-1, network-api, feature/ABC-1."),
            "{out}"
        );
        assert!(task_hints(dir.path(), "ABC-2").ends_with(" Задача ABC-2."));
    }

    #[test]
    fn only_the_last_recording_asked_for_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let voice = Voice::in_home(home.path());
        let [late, live] = ["late.wav", "live.wav"].map(|n| voice.dir.path.join(n));
        let (first, second) = (voice.end(), voice.end());
        voice.keep(second, Recording::silent(&live)).unwrap();
        // The first one was cancelled while macOS still asked the user.
        assert!(voice.keep(first, Recording::silent(&late)).is_err());
        assert!(voice.take(first).is_none());
        assert_eq!((late.exists(), live.exists()), (false, true));

        voice.end();
        assert!(!live.exists());
        assert!(voice.take(second).is_none());
    }

    #[test]
    fn nothing_said_outlives_jirmux() {
        let home = tempfile::tempdir().unwrap();
        let voice = Voice::in_home(home.path());
        // One is recognised, one is under way.
        let recognised = Recording::silent(&voice.dir.path.join("a.wav"));
        let number = voice.end();
        let running = Recording::silent(&voice.dir.path.join("b.wav"));
        voice.keep(number, running).unwrap();
        voice.shutdown();
        assert!(!voice.dir.path.exists());
        drop(recognised);
    }

    #[test]
    fn another_jirmux_keeps_its_recordings() {
        let home = tempfile::tempdir().unwrap();
        let first = Voice::in_home(home.path());
        let said = first.dir.path.join("a.wav");
        std::fs::write(&said, "").unwrap();
        // Of a version that kept them right there.
        let old = home.path().join("voice/old.wav");
        std::fs::write(&old, "").unwrap();
        let second = Voice::in_home(home.path());
        assert_eq!((said.exists(), old.exists()), (true, false));
        second.shutdown();
        assert!(said.exists());
        // It died: nobody holds its folder.
        drop(first);
        Voice::in_home(home.path());
        assert!(!said.exists());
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
        assert_eq!(text, Err(VoiceError::NoSpeech));
    }

    #[test]
    fn a_failure_tells_why() {
        let dir = tempfile::tempdir().unwrap();
        let p = programs(dir.path(), SPEECH, "echo 'no memory' >&2; exit 3");
        let text = p.recognise(Path::new("m"), Path::new("a"), "");
        let Err(VoiceError::Failed(why)) = text else {
            panic!("{text:?}")
        };
        assert!(why.ends_with(": no memory"));
    }
}
