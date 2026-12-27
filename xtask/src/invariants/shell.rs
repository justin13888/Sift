//! D-151: a decision the macOS shell keeps in a file of its own has a reason recorded.
//!
//! A Swift file that imports neither a toolkit nor the core's boundary has no view and no
//! data in it, so what is left is either words or logic. Words are the shell's (D-56) and are
//! named `*Words.swift`. The rest needs a line in the shell's list of decisions, saying
//! whether it moves to the core, stays or waits.
//!
//! **It does not see a decision written inside a view.** Finding one would mean guessing from
//! the code, and a guess that is wrong on ordinary work gets the gate switched off.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const SOURCES: &str = "shells/macos/Sources/SiftShell";
const LIST: &str = "shells/macos/README.md";
const HEADING: &str = "## Decisions the shell still makes";

/// Modules that bring no view, no platform service and nothing of the core. A file importing
/// any other is not asked about, so a new framework never fails the gate by being unknown.
const PURE: &[&str] = &["Foundation", "CryptoKit"];

/// How many toolkit-free decisions the shell holds, each with its line. A file without one,
/// or a line without a file, is added to `findings`.
pub(super) fn check(findings: &mut Vec<String>) -> Result<usize, String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let list = std::fs::read_to_string(root.join(LIST)).map_err(|e| format!("{LIST}: {e}"))?;
    let files = swift_files(&root.join(SOURCES))?;
    let listed = listed(&list)?;
    findings.extend(compare(&files, &listed));
    Ok(files.iter().filter(|f| f.decides).count())
}

struct Source {
    name: String,
    decides: bool,
}

fn swift_files(dir: &Path) -> Result<Vec<Source>, String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                stack.push(path);
            } else if name.ends_with(".swift") && !name.starts_with('.') {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                out.push(Source {
                    name: name.to_owned(),
                    decides: decides(name, &text),
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn decides(name: &str, text: &str) -> bool {
    !name.ends_with("Words.swift") && text.lines().filter_map(module).all(|m| PURE.contains(&m))
}

/// The module an import line names: `import AppKit`, `@testable import X`, `import struct X.Y`.
fn module(line: &str) -> Option<&str> {
    let mut words = line
        .split_whitespace()
        .skip_while(|w| w.starts_with('@') || matches!(*w, "public" | "internal" | "private"));
    if words.next() != Some("import") {
        return None;
    }
    let kinds = [
        "class",
        "enum",
        "func",
        "let",
        "protocol",
        "struct",
        "typealias",
        "var",
    ];
    let path = words.find(|w| !kinds.contains(w))?;
    path.split(['.', ';']).next()
}

/// The files named in the first column of the list.
fn listed(text: &str) -> Result<BTreeSet<String>, String> {
    let files: BTreeSet<String> = text
        .lines()
        .skip_while(|l| l.trim_end() != HEADING)
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .filter_map(|l| l.strip_prefix("| `")?.split('`').next())
        .map(str::to_owned)
        .collect();
    if files.is_empty() {
        return Err(format!(
            "{LIST} has no table of files under `{HEADING}`, which D-151's check reads"
        ));
    }
    Ok(files)
}

fn compare(files: &[Source], listed: &BTreeSet<String>) -> Vec<String> {
    let missing = files
        .iter()
        .filter(|f| f.decides && !listed.contains(&f.name))
        .map(|f| {
            format!(
                "{SOURCES}/{}: imports neither a toolkit nor the core, so it holds a decision \
                 with no reason to be in the shell (D-151)\n  Move it to the core, or give it a \
                 line under `{HEADING}` in {LIST}. A file that only words a state is named \
                 `*Words.swift`.",
                f.name
            )
        });
    let stale = listed
        .iter()
        .filter(|name| files.iter().all(|f| f.name != **name))
        .map(|name| {
            format!(
                "{LIST}: `{name}` is listed under `{HEADING}` and is not in {SOURCES}\n  \
                 Remove the line, or name the file the decision is in now."
            )
        });
    missing.chain(stale).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, text: &str) -> Source {
        Source {
            name: name.to_owned(),
            decides: decides(name, text),
        }
    }

    #[test]
    fn only_a_file_with_no_toolkit_no_core_and_no_words_is_asked_about() {
        assert!(decides("StaleAnswer.swift", "import Foundation\n"));
        assert!(decides("Rule.swift", "enum Rule {}\n"));
        assert!(!decides("QueueWords.swift", "import Foundation\n"));
        for import in [
            "import AppKit",
            "import CSift",
            "@preconcurrency import WebKit",
            "import class AppKit.NSView",
            "import ANewFramework",
        ] {
            let text = format!("import Foundation\n{import}\n");
            assert!(!decides("View.swift", &text), "{import}");
        }
    }

    #[test]
    fn prose_about_an_import_is_not_one() {
        assert_eq!(module("// import AppKit"), None);
        assert_eq!(module("/// that file imports AppKit"), None);
        assert_eq!(
            module("import Foundation // no toolkit"),
            Some("Foundation")
        );
        assert_eq!(module("import struct Foundation.Date"), Some("Foundation"));
    }

    #[test]
    fn a_file_without_a_line_and_a_line_without_a_file_both_fail() {
        let files = [
            source("A.swift", "import Foundation"),
            source("View.swift", "import AppKit"),
        ];
        let list = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();

        assert!(compare(&files, &list(&["A.swift"])).is_empty());
        // A decision inside a view may be listed by hand.
        assert!(compare(&files, &list(&["A.swift", "View.swift"])).is_empty());

        let missing = compare(&files, &list(&["View.swift"]));
        assert!(missing.len() == 1 && missing[0].contains("A.swift"));
        let stale = compare(&files, &list(&["A.swift", "Gone.swift"]));
        assert!(stale.len() == 1 && stale[0].contains("Gone.swift"));
    }

    #[test]
    fn only_the_list_under_its_own_heading_is_read() {
        let text = format!(
            "| `Before.swift` | no |\n{HEADING}\n\n| File | What |\n|---|---|\n\
             | `A.swift` | x `Not.swift` |\n\n## Next\n| `After.swift` | no |\n"
        );
        assert_eq!(
            listed(&text).expect("a table"),
            BTreeSet::from(["A.swift".to_owned()])
        );
        assert!(listed("## Another heading\n| `A.swift` | x |\n").is_err());
    }
}
