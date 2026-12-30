//! Child processes: output with a timeout, whole groups killed.

use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use crate::analysis::agent::Cancel;

/// How long a child has to end by itself what it has started.
const GRACE: Duration = Duration::from_secs(2);

/// The last non-empty line of a process's output, trimmed.
pub fn last_line(output: &[u8]) -> Option<String> {
    String::from_utf8_lossy(output)
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(String::from)
}

/// Runs `cmd` (`name` in messages) without input and returns its output; kills
/// it after `timeout`. Output is read on threads so a full pipe never stalls it.
pub fn output(cmd: Command, name: &str, timeout: Option<Duration>) -> Result<Output, String> {
    output_of(cmd, name, timeout, Vec::new())
}

/// The same for a command that reads `input`.
pub fn output_of(
    mut cmd: Command,
    name: &str,
    timeout: Option<Duration>,
    input: Vec<u8>,
) -> Result<Output, String> {
    let mut child = cmd
        .stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run {name}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Apart: a command that does not read would block this one.
        std::thread::spawn(move || stdin.write_all(&input));
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = match timeout {
        None => child.wait().map_err(|e| e.to_string())?,
        Some(t) => {
            let deadline = Instant::now() + t;
            // Git answers in a few milliseconds: look often at first.
            let mut pause = Duration::from_millis(1);
            loop {
                match child.try_wait().map_err(|e| e.to_string())? {
                    Some(s) => break s,
                    None if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("{name} did not answer in time"));
                    }
                    None => {
                        std::thread::sleep(pause);
                        pause = (pause * 2).min(Duration::from_millis(20));
                    }
                }
            }
        }
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn drain<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    })
}

/// Kills the process group led by `pgid`.
pub fn kill_group(pgid: i32) {
    // SAFETY: plain signal syscall; a negative pid addresses the process group.
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
}

/// Process groups of `pid`'s descendants in the output of
/// `ps -axo pid=,ppid=,pgid=`, its own group left out.
fn groups_below(ps: &str, pid: i32) -> Vec<i32> {
    let rows: Vec<(i32, i32, i32)> = ps
        .lines()
        .filter_map(|l| {
            let mut n = l.split_whitespace().map(|n| n.parse().ok());
            Some((n.next()??, n.next()??, n.next()??))
        })
        .collect();
    let mut family = vec![pid];
    let mut groups = Vec::new();
    let mut at = 0;
    while at < family.len() {
        let parent = family[at];
        for (child, _, group) in rows.iter().filter(|r| r.1 == parent) {
            if family.contains(child) {
                continue;
            }
            family.push(*child);
            if *group > 1 && *group != pid && !groups.contains(group) {
                groups.push(*group);
            }
        }
        at += 1;
    }
    groups
}

/// Groups led by commands `pid` started, directly or not. A command that has
/// its own group does not end with the group of its parent. `None`: could not
/// find out.
pub fn descendant_groups(pid: i32) -> Option<Vec<i32>> {
    let mut cmd = Command::new("/bin/ps");
    cmd.args(["-axo", "pid=,ppid=,pgid="]);
    output(cmd, "ps", Some(Duration::from_secs(2)))
        .ok()
        .filter(|o| o.status.success())
        .map(|o| groups_below(&String::from_utf8_lossy(&o.stdout), pid))
}

/// Why a child was ended by jirmux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfinished {
    Cancelled,
    Late,
}

/// Waits for a child that leads a group. One that is cancelled or takes too long is
/// ended with all it has started. `look`: called now and then, and once after its end.
pub fn wait_group(
    child: &mut Child,
    timeout: Duration,
    cancel: &Cancel,
    mut look: impl FnMut(),
) -> Result<ExitStatus, Unfinished> {
    let deadline = Instant::now() + timeout;
    let unfinished = loop {
        let ended = child.try_wait().ok().flatten();
        look();
        if let Some(status) = ended {
            return Ok(status);
        }
        if cancel.is_cancelled() {
            break Unfinished::Cancelled;
        }
        if Instant::now() >= deadline {
            break Unfinished::Late;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    stop_group(child);
    Err(unfinished)
}

/// Ends a child that leads a group, with all it has started. revmux ends its reviewers
/// when it is told to, but not when it is killed: each leads a group of its own, so
/// those are looked for while it still lives.
fn stop_group(child: &mut Child) {
    let pid = child.id() as i32;
    let mut groups = descendant_groups(pid).unwrap_or_default();
    // SAFETY: plain signal syscall, to a child that was not waited for yet.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if matches!(child.try_wait(), Ok(None)) {
        // It may have started others since.
        groups.extend(descendant_groups(pid).unwrap_or_default());
    }
    for group in groups {
        kill_group(group);
    }
    kill_group(pid);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_groups_of_descendants_only() {
        let ps =
            " 10 1 10\n 11 10 10\n 12 11 12\n 13 12 12\n 14 13 14\n 20 1 20\n 21 20 21\nodd line\n";
        assert_eq!(groups_below(ps, 10), [12, 14]);
        assert!(groups_below(ps, 14).is_empty());
        assert!(groups_below("", 10).is_empty());
    }
}
