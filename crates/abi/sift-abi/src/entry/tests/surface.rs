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

/// Code with no more white space than keeps two words apart, so that a call reads the same
/// however `rustfmt` broke it over lines.
fn squeezed(code: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(code.len());
    for piece in code.split_whitespace() {
        if out.ends_with(word) && piece.starts_with(word) {
            out.push(' ');
        }
        out.push_str(piece);
    }
    out
}

/// What an entry point writes before the name of a function it calls on `owner`: `None` for one
/// of `sift-layer`'s own, and otherwise the type it is a method of. As [`squeezed`] leaves it.
///
/// **Only these count.** A bare `.name(` would let `remove` or `lock`, called on some map or
/// mutex here, stand for a method the layer has under the same name.
fn receivers(owner: Option<&str>) -> &'static [&'static str] {
    match owner {
        None => &["sift_layer::"],
        Some("Layer") => &["layer(app)?.", "layer(app)}?.", ".layer.", "Layer::"],
        Some("ResourceLoad") => &["load(stream)?.", "load.", "ResourceLoad::"],
        Some("OpenDocument") => &["open."],
        Some(other) => panic!(
            "sift-layer has a public function on `{other}`: say here how an entry point spells \
             a call to it"
        ),
    }
}

/// Whether `abi`, which is [`squeezed`], calls `name` on `owner`, or hands it on as a
/// function: `Layer::account_count`.
fn calls(abi: &str, owner: Option<&str>, name: &str) -> bool {
    receivers(owner).iter().any(|receiver| {
        abi.match_indices(&format!("{receiver}{name}"))
            .any(|(at, found)| {
                let whole = receiver.starts_with('.')
                    || !abi[..at].ends_with(|c: char| c.is_alphanumeric() || "_.:".contains(c));
                whole && abi[at + found.len()..].starts_with(['(', ')', ','])
            })
    })
}

/// Every public function in one of `sift-layer`'s files, with the type it is a method of.
fn functions(code: &str) -> Vec<(Option<String>, String)> {
    let word = |text: &str| -> String {
        text.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    };
    let mut owner = None;
    let mut found = Vec::new();
    for line in code.lines() {
        // `rustfmt` puts an `impl` and the brace that ends it at the margin, and only those.
        if line.starts_with("impl") {
            let subject = line.split(" for ").last().unwrap_or(line);
            let subject = subject.strip_prefix("impl ").unwrap_or(subject);
            owner = Some(word(subject));
        } else if line == "}" {
            owner = None;
        }
        let line = line.trim_start();
        for opening in ["pub fn ", "pub const fn "] {
            if let Some(rest) = line.strip_prefix(opening) {
                found.push((owner.clone(), word(rest)));
            }
        }
    }
    found
}

#[test]
fn the_shell_reaches_nothing_the_abi_does_not_expose() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let layer = here.join("../../presentation/sift-layer/src");
    let abi: String = sources(&here.join("src"), &["tests"])
        .iter()
        .map(|p| squeezed(&code(p)) + "\n")
        .collect();

    // Every function a shell can call on the layer, or on what the layer hands it.
    let offered: BTreeSet<_> = sources(&layer, &["testing.rs"])
        .iter()
        .flat_map(|p| functions(&code(p)))
        .collect();
    for (owner, name) in [
        (Some("Layer"), "request_flush"),
        (Some("ResourceLoad"), "begin"),
        (None, "run_scheduled"),
    ] {
        assert!(
            offered.contains(&(owner.map(str::to_owned), name.to_owned())),
            "this no longer reads the layer's functions: {offered:?}"
        );
    }
    let unreachable: Vec<_> = offered
        .iter()
        .filter(|(owner, name)| !calls(&abi, owner.as_deref(), name))
        .collect();
    assert!(
        unreachable.is_empty(),
        "sift-layer offers these and no entry point calls them, so the GTK shell could do what \
         the macOS one cannot: {unreachable:?}"
    );
}

#[test]
fn a_call_on_something_else_is_not_a_call_into_the_layer() {
    let decoys = "self.documents.remove(token);rows.lock()?;player(app)?.remove(id);\
                  MyLayer::remove(id);count.load.lock();layer(app)?.remove_saved_search(id)";
    for name in ["remove", "lock"] {
        for owner in [None, Some("Layer"), Some("ResourceLoad")] {
            assert!(!calls(decoys, owner, name), "{owner:?} {name}");
        }
    }
    // A method of one type is not reached by a call to the other's.
    assert!(!calls("load.read(buf)", Some("Layer"), "read"));

    for call in [
        "layer(app)?.remove(id)",
        "match layer(app)?.remove(id)? {",
        "unsafe { layer(app) }?.remove(id)",
        "handle(app)?\n    .layer\n    .remove(id)",
        ".map_or(0,Layer::remove)",
    ] {
        assert!(calls(&squeezed(call), Some("Layer"), "remove"), "{call}");
    }
    assert!(calls(
        "load(stream)?.begin()?",
        Some("ResourceLoad"),
        "begin"
    ));
    assert!(calls("(sift_layer::memory(),", None, "memory"));

    let read =
        functions("impl Layer {\n    pub fn remove(&self) {\n    }\n}\npub fn memory() {\n}");
    assert_eq!(
        read,
        [
            (Some("Layer".to_owned()), "remove".to_owned()),
            (None, "memory".to_owned())
        ]
    );
}
