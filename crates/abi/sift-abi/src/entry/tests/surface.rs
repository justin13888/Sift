//! D-17, item for item: what a Rust shell can call, a C one can.
//!
//! `cargo xtask arch` holds the GTK shell to `sift-layer`. That is worth nothing unless
//! everything `sift-layer` offers is here as well, which is what this reads the two crates'
//! sources to say. The compiler says it of the other direction: the C shell's host implements
//! the whole `Host` trait or this crate does not build.
//!
//! Functions and not types: a type `sift-layer` re-exports is what one of these takes or
//! answers with, and a shell gets one only by calling it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Every source file under `dir`, but the ones a shell never sees.
fn sources(dir: &Path, unseen: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).expect("a name");
        if unseen.contains(&name) {
            continue;
        }
        if path.is_dir() {
            found.extend(sources(&path, unseen));
        } else if name.ends_with(".rs") {
            found.push(path);
        }
    }
    found
}

/// The code of a file: its comments gone, and its unit tests, which are last in every file.
fn code(path: &Path) -> String {
    let text = std::fs::read_to_string(path).expect("a source file");
    text.split("#[cfg(test)]\nmod tests")
        .next()
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_shell_reaches_nothing_the_abi_does_not_expose() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let layer = here.join("../../presentation/sift-layer/src");
    let abi: String = sources(&here.join("src"), &["tests"])
        .iter()
        .map(|p| code(p) + "\n")
        .collect();

    // Every function a shell can call on the layer, or on what the layer hands it.
    let mut offered = BTreeSet::new();
    for path in sources(&layer, &["testing.rs"]) {
        for line in code(&path).lines() {
            let line = line.trim_start();
            for opening in ["pub fn ", "pub const fn "] {
                if let Some(rest) = line.strip_prefix(opening) {
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    offered.insert(name);
                }
            }
        }
    }
    assert!(
        offered.contains("request_flush") && offered.contains("run_scheduled"),
        "this no longer reads the layer's functions: {offered:?}"
    );
    let unreachable: Vec<_> = offered
        .iter()
        .filter(|name| {
            // Called, or handed on as a function: `Layer::account_count`.
            ![".", "::"].iter().any(|by| {
                abi.split(&format!("{by}{name}"))
                    .skip(1)
                    .any(|after| after.starts_with(['(', ')', ',']))
            })
        })
        .collect();
    assert!(
        unreachable.is_empty(),
        "sift-layer offers these and no entry point calls them, so the GTK shell could do what \
         the macOS one cannot: {unreachable:?}"
    );
}
