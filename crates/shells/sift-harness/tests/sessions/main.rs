//! Whole sessions, driven the way a person drives the harness.
//!
//! These are the QA sessions this binary exists for, run in CI rather than by hand. Each
//! one asserts a property the specification states, through the same commands and the same
//! action identifiers a shell would use — no test-only entry points, and nothing reaching
//! past the register into the crates beneath it.

use std::path::{Path, PathBuf};
use std::process::Command;

mod authorization;
mod bulk;
mod chrome;
mod flag;
mod jmap;
mod live;
mod observation;
mod refusal;
mod resources;
mod row;
mod search;
mod tags;
mod triage;
mod undo;

/// A temporary directory, removed when dropped — on success and on panic alike (#137).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

/// A fresh directory named for `prefix`, this process, and the moment it was made.
fn scratch(prefix: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&d).expect("scratch");
    Scratch(d)
}

/// Run a session and return its transcript.
fn session(commands: &[&str]) -> String {
    let exe = env!("CARGO_BIN_EXE_sift-harness");
    let out = Command::new(exe)
        .args(commands)
        .output()
        .expect("harness runs");
    assert!(out.status.success(), "harness exited with {}", out.status);
    String::from_utf8(out.stdout).expect("utf-8")
}

fn base() -> Vec<&'static str> {
    vec![
        "account add work rich",
        "account add legacy minimal",
        "window open",
    ]
}

fn live() -> Vec<&'static str> {
    vec!["account add-replayed mail", "window open"]
}

/// The receipt is the hostile one, and it sorts last under D-55 — newest first, and it is the
/// oldest of the three.
fn hostile() -> Vec<&'static str> {
    vec!["account add-replayed mail", "sync mail"]
}
