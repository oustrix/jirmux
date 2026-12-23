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
