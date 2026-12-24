//! Setting aside a registry the container refused to open — #231's way forward.
//!
//! D-73 makes a store that does not authenticate a refusal, not a repair, and that holds here:
//! nothing in this module opens, repairs, or deletes the registry. What it does is the one
//! recovery that cannot lose anything, and only where it cannot: **rename** the registry, with
//! every file the engine keeps beside it, to `installation.registry.unreadable-<seconds>`, so
//! the next open starts an empty one. The renamed files stay in the container, byte for byte.
//!
//! It loses nothing **only while no account's files are beside it**. The registry is the only
//! record of which accounts exist and whether writes are authorised for each; an account's
//! files under a fresh registry would be orphans nobody can open, so with any of them present
//! the set-aside is refused and the launch stays refused.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The registry's file name in the container.
pub(super) const REGISTRY: &str = "installation.registry";

/// What the engine may keep beside a database. A registry renamed without its write-ahead log
/// would leave the log for the next, empty registry to replay.
const SIBLINGS: [&str; 3] = ["-wal", "-journal", "-shm"];

/// Why [`set_aside_registry`] moved nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetAsideRefused {
    /// An account's files are in the container, and the registry is all that names them.
    AccountFiles,
    /// There is no registry to set aside.
    NoRegistry,
    /// The container could not be listed, or a rename failed — every rename already made was
    /// undone, or the text says which could not be. The text names paths, so it is never
    /// logged.
    Io(String),
}

/// Whether the container at `root` holds a registry that [`set_aside_registry`] would move:
/// one is there, and no account's files are beside it. Reads the directory, so off the shell's
/// loop.
#[must_use]
pub fn registry_can_be_set_aside(root: &Path) -> bool {
    root.join(REGISTRY).is_file() && matches!(holds_account_files(root), Ok(false))
}

/// Rename the registry at `root`, and the engine's files beside it, to
/// `installation.registry.unreadable-<seconds since the epoch at now>` — #231.
///
/// **Never deletes, and never overwrites.** A name already taken refuses rather than replace
/// what holds it, and a rename that fails puts back the ones made before it, so the registry
/// is either wholly set aside or where it was — unless putting one back fails as well, and
/// then the error names each file still under its set-aside name.
///
/// # Errors
/// An account's files are in the container, there is no registry, or the filesystem refused.
pub fn set_aside_registry(root: &Path, now: SystemTime) -> Result<PathBuf, SetAsideRefused> {
    let registry = root.join(REGISTRY);
    if !registry.is_file() {
        return Err(SetAsideRefused::NoRegistry);
    }
    match holds_account_files(root) {
        Ok(false) => {}
        Ok(true) => return Err(SetAsideRefused::AccountFiles),
        Err(e) => return Err(SetAsideRefused::Io(e)),
    }
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let aside = root.join(format!("{REGISTRY}.unreadable-{seconds}"));

    // The siblings first and the registry last: a registry moved without its log would leave
    // the log for the next open to replay into an empty one.
    let mut moves: Vec<(PathBuf, PathBuf)> = SIBLINGS
        .iter()
        .map(|suffix| (with_suffix(&registry, suffix), with_suffix(&aside, suffix)))
        .filter(|(from, _)| from.symlink_metadata().is_ok())
        .collect();
    moves.push((registry, aside.clone()));
    if let Some((_, taken)) = moves.iter().find(|(_, to)| to.symlink_metadata().is_ok()) {
        return Err(SetAsideRefused::Io(format!(
            "{} is already there",
            taken.display()
        )));
    }

    move_all(&moves, |from, to| std::fs::rename(from, to))?;
    Ok(aside)
}

/// Make every move in order with `rename`. A move that fails puts back the ones before it, in
/// reverse; an undo that fails too is named in the error, which then says the folder is left
/// partly set aside rather than claim it is where it was.
fn move_all(
    moves: &[(PathBuf, PathBuf)],
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), SetAsideRefused> {
    for (done, (from, to)) in moves.iter().enumerate() {
        let Err(e) = rename(from, to) else { continue };
        let stranded: Vec<String> = moves[..done]
            .iter()
            .rev()
            .filter_map(|(back_to, back_from)| {
                rename(back_from, back_to)
                    .err()
                    .map(|undo| format!("{} ({undo})", back_from.display()))
            })
            .collect();
        let mut text = format!("{}: {e}", from.display());
        if !stranded.is_empty() {
            text.push_str("; left partly set aside, still moved: ");
            text.push_str(&stranded.join(", "));
        }
        return Err(SetAsideRefused::Io(text));
    }
    Ok(())
}

/// Whether anything in `root` belongs to an account: a file named for an identity, or one an
/// account's store or journal is kept in.
fn holds_account_files(root: &Path) -> Result<bool, String> {
    for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let Some(name) = name.to_str() else {
            // A name that is not text is nothing Sift wrote, and not knowing is a refusal.
            return Ok(true);
        };
        if name.starts_with(REGISTRY) {
            continue;
        }
        let mut parts = name.split('.');
        let stem = parts.next().unwrap_or_default();
        let kind = parts.next().unwrap_or_default();
        let identity = stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit());
        if identity || kind.starts_with("store") || kind.starts_with("journal") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "sift-set-aside-{name}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            std::fs::create_dir_all(&path).expect("root");
            Self(path)
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            std::fs::write(self.0.join(name), bytes).expect("written");
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .expect("listed")
                .map(|e| e.expect("entry").file_name().into_string().expect("text"))
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const AT: Duration = Duration::from_secs(1_766_300_000);

    #[test]
    fn a_registry_alone_is_renamed_with_its_log_and_nothing_is_lost() {
        let root = Root::new("alone");
        root.write(REGISTRY, b"not a registry");
        root.write("installation.registry-wal", b"its log");
        std::fs::create_dir(root.0.join("Diagnostics")).expect("diagnostics");
        assert!(registry_can_be_set_aside(&root.0));

        let aside = set_aside_registry(&root.0, SystemTime::UNIX_EPOCH + AT).expect("set aside");
        assert_eq!(
            aside,
            root.0.join("installation.registry.unreadable-1766300000")
        );
        assert_eq!(
            root.names(),
            [
                "Diagnostics",
                "installation.registry.unreadable-1766300000",
                "installation.registry.unreadable-1766300000-wal",
            ]
        );
        assert_eq!(std::fs::read(&aside).expect("kept"), b"not a registry");
        assert!(!registry_can_be_set_aside(&root.0));
    }

    #[test]
    fn an_account_file_beside_it_refuses_and_moves_nothing() {
        for name in [
            "0123456789abcdef0123456789abcdef.store",
            "0123456789abcdef0123456789abcdef.journal-wal",
            "0123456789abcdef0123456789abcdef",
            "renamed.store",
        ] {
            let root = Root::new("accounts");
            root.write(REGISTRY, b"not a registry");
            root.write(name, b"mail");
            let before = root.names();
            assert!(!registry_can_be_set_aside(&root.0), "{name}");
            assert_eq!(
                set_aside_registry(&root.0, SystemTime::UNIX_EPOCH + AT),
                Err(SetAsideRefused::AccountFiles),
                "{name}"
            );
            assert_eq!(root.names(), before, "{name}");
        }
    }

    #[test]
    fn a_name_already_taken_refuses_rather_than_overwrite() {
        let root = Root::new("taken");
        root.write(REGISTRY, b"not a registry");
        root.write("installation.registry-shm", b"shared");
        root.write(
            "installation.registry.unreadable-1766300000-shm",
            b"earlier",
        );
        let before = root.names();
        let refused = set_aside_registry(&root.0, SystemTime::UNIX_EPOCH + AT);
        assert!(
            matches!(refused, Err(SetAsideRefused::Io(_))),
            "{refused:?}"
        );
        assert_eq!(root.names(), before);
        assert_eq!(
            std::fs::read(
                root.0
                    .join("installation.registry.unreadable-1766300000-shm")
            )
            .expect("kept"),
            b"earlier"
        );
    }

    /// The moves [`set_aside_registry`] makes for a registry with a log and a shared-memory file,
    /// siblings first.
    fn three_moves(root: &Root) -> Vec<(PathBuf, PathBuf)> {
        root.write(REGISTRY, b"not a registry");
        root.write("installation.registry-wal", b"its log");
        root.write("installation.registry-shm", b"shared");
        let aside = root.0.join("installation.registry.unreadable-1766300000");
        let registry = root.0.join(REGISTRY);
        ["-wal", "-shm", ""]
            .iter()
            .map(|s| (with_suffix(&registry, s), with_suffix(&aside, s)))
            .collect()
    }

    #[test]
    fn a_rename_that_fails_after_its_siblings_moved_puts_every_name_back() {
        let root = Root::new("rollback");
        let moves = three_moves(&root);
        let before = root.names();
        let refused = move_all(&moves, |from, to| {
            if from == root.0.join(REGISTRY) {
                return Err(std::io::Error::other("refused"));
            }
            std::fs::rename(from, to)
        });
        let Err(SetAsideRefused::Io(text)) = refused else {
            panic!("{refused:?}");
        };
        assert!(!text.contains("partly"), "{text}");
        assert_eq!(root.names(), before);
        assert_eq!(
            std::fs::read(root.0.join("installation.registry-wal")).expect("back"),
            b"its log"
        );
    }

    #[test]
    fn an_undo_that_fails_is_named_rather_than_claimed_undone() {
        let root = Root::new("stranded");
        let moves = three_moves(&root);
        let wal_aside = root
            .0
            .join("installation.registry.unreadable-1766300000-wal");
        let refused = move_all(&moves, |from, to| {
            if from == root.0.join(REGISTRY) || from == wal_aside {
                return Err(std::io::Error::other("refused"));
            }
            std::fs::rename(from, to)
        });
        let Err(SetAsideRefused::Io(text)) = refused else {
            panic!("{refused:?}");
        };
        assert!(text.contains("left partly set aside"), "{text}");
        assert!(text.contains(&wal_aside.display().to_string()), "{text}");
        assert!(!text.contains("-shm"), "{text}");
        assert_eq!(
            root.names(),
            [
                "installation.registry",
                "installation.registry-shm",
                "installation.registry.unreadable-1766300000-wal",
            ]
        );
    }

    #[test]
    fn no_registry_is_nothing_to_set_aside() {
        let root = Root::new("none");
        assert!(!registry_can_be_set_aside(&root.0));
        assert_eq!(
            set_aside_registry(&root.0, SystemTime::UNIX_EPOCH + AT),
            Err(SetAsideRefused::NoRegistry)
        );
    }
}
