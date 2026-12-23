//! What the tests of several modules share.

use std::path::{Path, PathBuf};

/// An executable at `path` that runs `body` with `sh`. macOS checks every new
/// executable when it first runs, one at a time and for about 0.3 s: with many
/// tests at once some would miss their timeouts. So `path` is a link to one
/// script that never changes, which reads the body from a file.
pub fn script(path: &Path, body: &str) -> PathBuf {
    let runner = concat!(env!("CARGO_MANIFEST_DIR"), "/test-data/run-body.sh");
    let mut beside = path.as_os_str().to_owned();
    beside.push(".body");
    std::fs::write(beside, body).unwrap();
    if !path.is_symlink() {
        std::os::unix::fs::symlink(runner, path).unwrap();
    }
    path.to_path_buf()
}

/// Whether the process ends within three seconds.
pub fn gone(pid: i32) -> bool {
    (0..150).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        // SAFETY: signal 0 only asks whether the process exists.
        unsafe { libc::kill(pid, 0) != 0 }
    })
}

/// Runs git in `dir`, independent of the user's identity and signing.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
