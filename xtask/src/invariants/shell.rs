//! D-151: a decision the macOS shell keeps in a file of its own has a reason recorded.
//!
//! A Swift file that imports neither a toolkit nor the core's boundary has no view and no
//! data in it, so what is left is either words or logic. Words are the shell's (D-56) and are
//! named `*Words.swift`. The rest needs a line in the shell's list of decisions, saying
//! whether it moves to the core, stays or waits, and why.
//!
//! A file in [`GENERATED`] needs no line, because what a tool writes there from the core
//! decides nothing in the shell. It must carry [`MARKER`], the line the core's own generated
//! header has, and one without it fails: a person wrote it, and it belongs beside the rest.
//!
//! The same walk holds D-66: a value of a closed set is named through the enum generated for it,
//! never through the header's own constant. A `switch` over the constants is one over integers,
//! which needs a `default:`, and that is where a new value would go unnoticed.
//!
//! **It does not see a decision written inside a view.** Finding one would mean guessing from
//! the code, and a guess that is wrong on ordinary work gets the gate switched off.

use super::strip_comment;
use crate::header::sets::{MARKER, names_a_value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const SOURCES: &str = "shells/macos/Sources/SiftShell";
const LIST: &str = "shells/macos/README.md";
const HEADING: &str = "## Decisions the shell still makes";
/// The one directory under [`SOURCES`] that holds generated files.
const GENERATED: &str = "Generated";
/// What may become of a decision. Each is followed by its reason, or by its issue.
const OUTCOMES: &[&str] = &["Moves", "Stays", "Waits"];

/// Modules that bring no view, no platform service and nothing of the core. A file importing
/// any other is not asked about, so a new framework never fails the gate by being unknown.
const PURE: &[&str] = &["Foundation", "CryptoKit"];

/// How many toolkit-free decisions the shell holds, each with its line. A file without one,
/// a line without a file, or a line without a reason is added to `findings`.
pub(super) fn check(findings: &mut Vec<String>) -> Result<usize, String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let list = std::fs::read_to_string(root.join(LIST)).map_err(|e| format!("{LIST}: {e}"))?;
    let files = swift_files(&root.join(SOURCES))?;
    let lines = listed(&list)?;
    findings.extend(unmarked(&files));
    findings.extend(files.iter().flat_map(|f| f.raw.iter().cloned()));
    findings.extend(unreasoned(&lines));
    let listed = lines.into_iter().map(|l| l.name).collect();
    findings.extend(compare(&files, &listed));
    Ok(files.iter().filter(|f| f.decides).count())
}

struct Source {
    /// The path under [`SOURCES`], with `/` between its parts.
    name: String,
    decides: bool,
    /// It is in [`GENERATED`] and does not say a tool wrote it.
    unmarked: bool,
    /// Where it names a value of a closed set by the header's constant.
    raw: Vec<String>,
}

/// Every Swift file under `root` but the generated ones that say so.
fn swift_files(root: &Path) -> Result<Vec<Source>, String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            let base = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let name = format!("{prefix}{base}");
            if path.is_dir() {
                stack.push((path, format!("{name}/")));
            } else if base.ends_with(".swift") && !base.starts_with('.') {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let unmarked = name.split('/').next() == Some(GENERATED);
                if unmarked && marked(&text) {
                    continue;
                }
                out.push(Source {
                    // One in the wrong place is told to move, and is asked about there.
                    decides: !unmarked && decides(&name, &text),
                    unmarked,
                    raw: raw_constants(&name, &text),
                    name,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Each use in `text` of a header constant that has a generated enum (D-66).
fn raw_constants(name: &str, text: &str) -> Vec<String> {
    text.lines()
        .enumerate()
        .flat_map(|(n, line)| {
            strip_comment(line)
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .filter(|word| names_a_value(word))
                .map(move |word| {
                    format!(
                        "{SOURCES}/{name}:{}: `{word}` is an integer to Swift, so a `switch` \
                         over it cannot be checked (D-66)\n  Use the enum for its set in \
                         {SOURCES}/{GENERATED}/BoundarySets.swift, with a `case` for each value \
                         and no `default:`.",
                        n + 1
                    )
                })
        })
        .collect()
}

/// Whether a comment in `text` is [`MARKER`] and nothing else.
fn marked(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with(['/', '*']) && l.trim_start_matches(['/', '*', ' ']).trim_end() == MARKER
    })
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

/// One line of the list.
struct Line {
    name: String,
    /// It says what is decided, what becomes of it, and why.
    reasoned: bool,
}

/// The lines of the list. A file may have several, one for each decision in it.
fn listed(text: &str) -> Result<Vec<Line>, String> {
    let lines: Vec<Line> = text
        .lines()
        .skip_while(|l| l.trim_end() != HEADING)
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .filter_map(|l| {
            let (name, rest) = l.strip_prefix("| `")?.split_once('`')?;
            Some(Line {
                name: name.to_owned(),
                reasoned: reasoned(rest),
            })
        })
        .collect();
    if lines.is_empty() {
        return Err(format!(
            "{LIST} has no table of files under `{HEADING}`, which D-151's check reads"
        ));
    }
    Ok(lines)
}

/// Whether the cells after a file's name hold a decision, then one of [`OUTCOMES`] with
/// something after it.
fn reasoned(cells: &str) -> bool {
    let mut cells = cells.split('|').skip(1).map(str::trim);
    let decision = cells.next().unwrap_or_default();
    let outcome = cells.next().unwrap_or_default();
    let reason = OUTCOMES.iter().find_map(|o| outcome.strip_prefix(o));
    !decision.is_empty() && reason.is_some_and(|r| r.contains(char::is_alphanumeric))
}

fn unmarked(files: &[Source]) -> Vec<String> {
    files
        .iter()
        .filter(|f| f.unmarked)
        .map(|f| {
            format!(
                "{SOURCES}/{}: is in `{GENERATED}/` and does not say that a tool wrote it \
                 (D-151)\n  Move it out if a person wrote it. A generator writes this line at \
                 the top: `// {MARKER}`",
                f.name
            )
        })
        .collect()
}

fn unreasoned(lines: &[Line]) -> Vec<String> {
    lines
        .iter()
        .filter(|l| !l.reasoned)
        .map(|l| {
            format!(
                "{LIST}: the line for `{}` under `{HEADING}` gives no reason (D-151)\n  Say what \
                 it decides, then one of {} with why, or with its issue.",
                l.name,
                OUTCOMES.join(", ")
            )
        })
        .collect()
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
            unmarked: false,
            raw: Vec::new(),
        }
    }

    #[test]
    fn a_value_of_a_closed_set_is_named_through_its_enum() {
        for bad in [
            "case UInt32(SIFT_REFUSED_OTHER): return 1",
            "let c = SiftCondition(SiftCondition_HEALTHY)",
            "if bits & UInt32(SIFT_WARN_DECLARED) != 0 {",
        ] {
            let found = raw_constants("View.swift", &format!("import CSift\n{bad}\n"));
            assert!(
                found.len() == 1 && found[0].contains("View.swift:2"),
                "{bad}"
            );
        }
        for good in [
            "case .other: return 1",
            "// one of `SIFT_REFUSED_OTHER`",
            "var handle = SiftObservation(SiftObservation_NONE)",
            "guard environment[\"SIFT_FIXTURES\"] != nil else { return }",
            "let condition: SiftCondition",
        ] {
            assert!(raw_constants("View.swift", good).is_empty(), "{good}");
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
        let lines = listed(&text).expect("a table");
        assert!(lines.len() == 1 && lines[0].name == "A.swift");
        assert!(listed("## Another heading\n| `A.swift` | x |\n").is_err());
    }

    #[test]
    fn a_line_without_a_decision_or_a_reason_fails() {
        let findings = |cells: &str| {
            let text = format!("{HEADING}\n| `A.swift` {cells}\n");
            unreasoned(&listed(&text).expect("a table"))
        };
        for good in [
            "| Which tab | Stays. It is the window's |",
            "| Which tab | Moves: #451 |",
        ] {
            assert!(findings(good).is_empty(), "{good}");
        }
        for bad in [
            "|",
            "| |",
            "| Which tab |",
            "| Which tab | |",
            "| | Stays. It is the window's |",
            "| Which tab | Stays |",
            "| Which tab | Waits. |",
            "| Which tab | It is the window's |",
        ] {
            let found = findings(bad);
            assert!(found.len() == 1 && found[0].contains("A.swift"), "{bad}");
        }
    }

    #[test]
    fn the_marker_is_the_one_the_generated_header_carries() {
        assert!(marked(include_str!("../../../crates/abi/include/sift.h")));
        assert!(marked(&format!("// {MARKER}\nenum Sets {{}}\n")));
        assert!(!marked("import Foundation\n"));
        assert!(!marked(&format!("let marker = \"{MARKER}\"\n")));
        assert!(!marked(&format!("// Unlike a file with {MARKER}\n")));
    }

    #[test]
    fn a_file_is_named_by_its_path_and_a_generated_one_needs_its_marker() {
        let root = std::env::temp_dir().join(format!("sift-shell-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let generated = format!("// {MARKER}\nimport Foundation\n");
        for (file, text) in [
            ("A.swift", "import Foundation\n"),
            ("Sub/A.swift", "import Foundation\n"),
            ("Generated/Sets.swift", generated.as_str()),
            ("Generated/ByHand.swift", "import Foundation\n"),
            ("Generated/Sub/View.swift", "import AppKit\n"),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(path, text).expect("a file");
        }
        let files = swift_files(&root);
        std::fs::remove_dir_all(&root).expect("removed");
        let files = files.expect("read");
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "A.swift",
                "Generated/ByHand.swift",
                "Generated/Sub/View.swift",
                "Sub/A.swift"
            ]
        );
        let found = unmarked(&files);
        assert!(found.len() == 2 && found[0].contains("SiftShell/Generated/ByHand.swift"));

        // A listed file does not answer for another of the same name.
        let found = compare(&files, &BTreeSet::from(["A.swift".to_owned()]));
        assert!(found.len() == 1 && found[0].contains("SiftShell/Sub/A.swift"));
    }
}
