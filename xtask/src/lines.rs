//! `cargo xtask lines` — no tracked source file over the line limit (#297).
//!
//! A file of several thousand lines cannot be reviewed as a unit: unrelated changes collide
//! in it, and a change to one concern drags the rest of the file into the diff. The limit is
//! [`LIMIT`] lines for every tracked `*.rs` and `*.swift` file and every executable script
//! under `mise-tasks/`, tests included.
//!
//! # The ratchet
//!
//! The gate landed before the files already over the limit were split, so it reads a
//! checked-in list of them, each with the count it had when it was listed
//! (`xtask/lines-ratchet.txt`). The list can only shrink. The gate fails when a listed file
//! grew past its recorded count, when an unlisted file is over the limit, and when an entry is
//! stale — its file is at or under the limit, or is no longer a tracked source file — so that
//! a split has to remove its entry in the same change.
//!
//! There is deliberately no `--bless`. Rewriting the list from the tree would let growth
//! through as a regeneration; the list is edited by hand, and a diff that raises a recorded
//! count is visible as exactly that.
//!
//! The same file carries the exclusion list. Only a generated or vendored file may be
//! excluded, and each entry states why.
//!
//! The rule's decision record is not written yet: #325 adds its D entry to
//! `docs/build/verification.md` and `docs/decisions.md`, and names that identifier here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(test)]
mod tests;

/// The most lines a tracked source file may have.
pub(crate) const LIMIT: usize = 800;

const RATCHET: &str = "xtask/lines-ratchet.txt";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A tracked file as `git ls-files -s` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tracked {
    pub(crate) path: String,
    pub(crate) executable: bool,
}

/// Whether the rule counts this file at all.
pub(crate) fn in_scope(file: &Tracked) -> bool {
    file.path.ends_with(".rs")
        || file.path.ends_with(".swift")
        || (file.executable && file.path.starts_with("mise-tasks/"))
}

/// Parse `git ls-files -s -z`: `MODE OBJECT STAGE\tPATH`, NUL-separated.
pub(crate) fn parse_ls_files(raw: &[u8]) -> Result<Vec<Tracked>, String> {
    let mut out = Vec::new();
    for record in raw.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let record = String::from_utf8_lossy(record);
        let (meta, path) = record
            .split_once('\t')
            .ok_or_else(|| format!("unexpected `git ls-files -s` record: {record}"))?;
        let mode = meta.split_whitespace().next().unwrap_or("");
        out.push(Tracked {
            path: path.to_owned(),
            executable: mode == "100755",
        });
    }
    Ok(out)
}

fn tracked_files(root: &Path) -> Result<Vec<Tracked>, String> {
    let output = Command::new("git")
        .args(["ls-files", "-s", "-z"])
        .current_dir(root)
        .output()
        .map_err(|e| format!("git ls-files did not run: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    parse_ls_files(&output.stdout)
}

/// Lines as `wc -l` counts them, plus one when the last line has no trailing newline.
pub(crate) fn count_lines(bytes: &[u8]) -> usize {
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    newlines + usize::from(bytes.last().is_some_and(|b| *b != b'\n'))
}

/// The checked-in list: files over the limit with their recorded counts, and exclusions.
#[derive(Debug, Default)]
pub(crate) struct Config {
    pub(crate) listed: BTreeMap<String, usize>,
    pub(crate) excluded: BTreeMap<String, String>,
}

/// Parse the ratchet file. Each non-comment line is either `COUNT PATH`, or
/// `exclude PATH REASON` where the reason is required.
pub(crate) fn parse_config(text: &str) -> Result<Config, String> {
    let mut config = Config::default();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = || format!("{RATCHET} line {}", n + 1);
        let (head, rest) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| format!("{}: expected `COUNT PATH` or `exclude PATH REASON`", at()))?;
        let rest = rest.trim();
        let duplicate = |path: &str, config: &Config| {
            (config.listed.contains_key(path) || config.excluded.contains_key(path))
                .then(|| format!("{}: {path} has more than one entry", at()))
        };
        if head == "exclude" {
            let (path, reason) = rest.split_once(char::is_whitespace).ok_or_else(|| {
                format!(
                    "{}: an exclusion needs a reason (`exclude PATH REASON`)",
                    at()
                )
            })?;
            if let Some(e) = duplicate(path, &config) {
                return Err(e);
            }
            config
                .excluded
                .insert(path.to_owned(), reason.trim().to_owned());
        } else {
            let count: usize = head
                .parse()
                .map_err(|_| format!("{}: `{head}` is not a line count", at()))?;
            if count <= LIMIT {
                return Err(format!(
                    "{}: {rest} is recorded at {count} lines, which is within the limit of \
                     {LIMIT}; a file within the limit has no entry",
                    at()
                ));
            }
            if let Some(e) = duplicate(rest, &config) {
                return Err(e);
            }
            config.listed.insert(rest.to_owned(), count);
        }
    }
    Ok(config)
}

/// Check every in-scope file against the limit and the list. `count` reads one file's line
/// count; the gate passes a reader over the checkout, and the tests one over a fixture tree.
pub(crate) fn check(
    files: &[Tracked],
    config: &Config,
    count: impl Fn(&str) -> Result<usize, String>,
) -> Result<Summary, Vec<String>> {
    let mut failures = Vec::new();
    let mut notes = Vec::new();
    let mut sources = BTreeSet::new();
    let mut checked = 0;

    for file in files.iter().filter(|f| in_scope(f)) {
        sources.insert(file.path.as_str());
        if config.excluded.contains_key(&file.path) {
            continue;
        }
        let lines = match count(&file.path) {
            Ok(lines) => lines,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        checked += 1;
        match config.listed.get(&file.path) {
            None if lines > LIMIT => failures.push(format!(
                "  {}: {lines} lines, over the limit of {LIMIT}.\n    \
                 Split it so that every file is at most {LIMIT} lines. The ratchet list is \
                 for files that were over the limit when the gate landed; it takes no new entries.",
                file.path
            )),
            None => {}
            Some(&recorded) if lines > recorded => failures.push(format!(
                "  {}: {lines} lines, up from the {recorded} it is recorded at.\n    \
                 A listed file may not grow. Move what was added, or more, into a file of its own.",
                file.path
            )),
            Some(&recorded) if lines <= LIMIT => failures.push(format!(
                "  {}: {lines} lines, now within the limit of {LIMIT} (recorded at {recorded}).\n    \
                 Remove its entry from {RATCHET}: the list only shrinks.",
                file.path
            )),
            Some(&recorded) if lines < recorded => notes.push(format!(
                "  {}: {lines} lines, under the {recorded} it is recorded at; \
                 lowering the entry keeps it from growing back",
                file.path
            )),
            Some(_) => {}
        }
    }

    for path in config.listed.keys() {
        if !sources.contains(path.as_str()) {
            failures.push(format!(
                "  {path}: listed, but no longer a tracked source file.\n    \
                 Remove its entry from {RATCHET}: the list only shrinks."
            ));
        }
    }
    for path in config.excluded.keys() {
        if !sources.contains(path.as_str()) {
            failures.push(format!(
                "  {path}: excluded, but no longer a tracked source file.\n    \
                 Remove its exclusion from {RATCHET}."
            ));
        }
    }

    if failures.is_empty() {
        Ok(Summary {
            checked,
            listed: config.listed.len(),
            notes,
        })
    } else {
        Err(failures)
    }
}

/// What a passing run reports.
#[derive(Debug)]
pub(crate) struct Summary {
    pub(crate) checked: usize,
    pub(crate) listed: usize,
    pub(crate) notes: Vec<String>,
}

pub(crate) fn run() -> Result<(), String> {
    let root = repo_root();
    let path = root.join(RATCHET);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let config = parse_config(&text)?;
    let files = tracked_files(&root)?;
    let read = |rel: &str| {
        std::fs::read(root.join(rel))
            .map(|bytes| count_lines(&bytes))
            .map_err(|e| format!("  {rel}: tracked, but cannot be read: {e}"))
    };

    match check(&files, &config, read) {
        Ok(summary) => {
            for note in &summary.notes {
                println!("{note}");
            }
            println!(
                "lines: {} source files, none over {LIMIT} lines but the {} on the ratchet \
                 list, which must be empty before 0.1.4 ships",
                summary.checked, summary.listed
            );
            Ok(())
        }
        Err(failures) => Err(format!(
            "{} file(s) break the {LIMIT}-line limit or its ratchet list (#297):\n\n{}",
            failures.len(),
            failures.join("\n")
        )),
    }
}
