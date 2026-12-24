//! D-43's discard-and-refill of the installation secret, and what a crash part-way leaves
//! (#154).
//!
//! The registry is the only record of which accounts exist and whether writes are authorised
//! for each, and the provider cannot refill it. So every test here asks one question of every
//! state the procedure can be stopped in: does the next open still list them?

use sift_app::container::{Container, INSTALLATION};
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A temporary container, removed when dropped — on success and on panic alike (#137).
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("sift-discard-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("scratch");
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a write or delete the test refuses does before it reports the refusal.
#[derive(Clone, Copy, PartialEq)]
enum Refusal {
    /// Nothing: the item is as it was.
    Clean,
    /// The change lands and the answer is still a failure.
    Landed,
}

/// A credential store in memory that refuses the change it is told to, counted from the next.
#[derive(Default)]
struct Store {
    items: RefCell<BTreeMap<(u128, &'static str), String>>,
    refuse: Cell<Option<(u32, Refusal)>>,
}

impl Store {
    fn change(&self, apply: impl FnOnce()) -> Result<(), StoreError> {
        let refusal = match self.refuse.get() {
            Some((0, how)) => Some(how),
            Some((n, how)) => {
                self.refuse.set(Some((n - 1, how)));
                None
            }
            None => None,
        };
        if refusal != Some(Refusal::Clean) {
            apply();
        }
        match refusal {
            None => Ok(()),
            Some(_) => Err(StoreError::Unavailable("refused by the test".into())),
        }
    }

    fn secret(&self) -> String {
        self.read(INSTALLATION, Item::DatabaseKey).expect("held")
    }

    fn holds_replaced(&self) -> bool {
        self.read(INSTALLATION, Item::RetiringDatabaseKey).is_ok()
    }
}

impl CredentialStore for Store {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.change(|| {
            self.items
                .borrow_mut()
                .insert((account.as_u128(), item.name()), secret.to_owned());
        })
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.items
            .borrow()
            .get(&(account.as_u128(), item.name()))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.change(|| {
            self.items
                .borrow_mut()
                .remove(&(account.as_u128(), item.name()));
        })
    }
}

/// Enough accounts for the registry to be more than its first few pages, every third one
/// authorised for writes, with a setting and a saved search beside them.
const ACCOUNTS: usize = 60;

fn fill(root: &Path, store: &Store) -> Container {
    let mut container = Container::open(root, store).expect("open");
    for n in 0..ACCOUNTS {
        let row = container
            .register("provider", &format!("account {n} {}", "x".repeat(200)))
            .expect("registered");
        container
            .set_writes_enabled(row.id, n % 3 == 0)
            .expect("authorised");
    }
    container
        .set_setting("debug.message-view", "true")
        .expect("set");
    container
        .save_search("kept", "from:someone", None, None)
        .expect("saved");
    container
}

/// Everything the provider cannot refill, still there.
fn assert_whole(container: &Container, at: &str) {
    let accounts = container.accounts().expect("read");
    assert_eq!(accounts.len(), ACCOUNTS, "{at}");
    for (n, row) in accounts.iter().enumerate() {
        assert!(
            row.display_name.starts_with(&format!("account {n} ")),
            "{at}"
        );
        assert_eq!(row.writes_enabled, n % 3 == 0, "{at}: account {n}");
    }
    assert_eq!(
        container.setting("debug.message-view").expect("read"),
        Some("true".to_owned()),
        "{at}"
    );
    assert_eq!(container.saved_searches().expect("read").len(), 1, "{at}");
}

/// The registry opens under the secret held and under nothing else: a store holding only the
/// replaced one is refused.
fn assert_only_the_new_secret_opens(root: &Path, store: &Store, replaced: &str) {
    drop(Container::open(root, store).expect("under the new secret"));
    let old = Store::default();
    old.write(INSTALLATION, Item::DatabaseKey, replaced)
        .expect("held");
    assert!(
        Container::open(root, &old).is_err(),
        "the replaced secret still opens the registry"
    );
}

#[test]
fn it_replaces_the_secret_and_keeps_every_account_and_its_authorisation() {
    let root = Scratch::new("whole");
    let store = Store::default();
    let mut container = fill(&root.0, &store);
    let replaced = store.secret();

    container.discard_and_refill(&store).expect("done");

    assert_ne!(store.secret(), replaced);
    assert!(!store.holds_replaced());
    assert_whole(&container, "in the run that did it");
    container
        .register("provider", "written after")
        .expect("the re-sealed registry takes a write");
    drop(container);
    assert_eq!(
        Container::open(&root.0, &store)
            .expect("reopen")
            .accounts()
            .expect("read")
            .len(),
        ACCOUNTS + 1
    );
    assert_only_the_new_secret_opens(&root.0, &store, &replaced);
}

#[test]
fn it_can_be_done_again() {
    let root = Scratch::new("again");
    let store = Store::default();
    let mut container = fill(&root.0, &store);
    for _ in 0..3 {
        let replaced = store.secret();
        container.discard_and_refill(&store).expect("done");
        assert_ne!(store.secret(), replaced);
        assert_whole(&container, "after another");
    }
}

/// The credential store refuses each change in turn — cleanly, and having made it anyway. The
/// run that asked keeps its registry, the next launch keeps it too and finishes, and asking
/// again in either works.
#[test]
fn a_refusal_at_any_change_to_the_credential_store_loses_nothing() {
    for how in [Refusal::Clean, Refusal::Landed] {
        let landed = how == Refusal::Landed;
        // The stale item's delete, the retiring write, the new secret's write, the last delete.
        for nth in 0..4 {
            for relaunch in [true, false] {
                let at = format!("change {nth}, landed {landed}, relaunch {relaunch}");
                let root = Scratch::new(&format!("refused-{nth}-{landed}-{relaunch}"));
                let store = Store::default();
                let mut container = fill(&root.0, &store);
                let replaced = store.secret();

                store.refuse.set(Some((nth, how)));
                assert!(container.discard_and_refill(&store).is_err(), "{at}");
                store.refuse.set(None);
                assert_whole(&container, &at);

                if relaunch {
                    drop(container);
                    container = Container::open(&root.0, &store).expect(&at);
                    assert_whole(&container, &at);
                    assert!(
                        !store.holds_replaced(),
                        "{at}: the launch left it unfinished"
                    );
                }
                container.discard_and_refill(&store).expect(&at);
                assert_whole(&container, &at);
                assert_ne!(store.secret(), replaced, "{at}");
                assert!(!store.holds_replaced(), "{at}");
                drop(container);
                assert_only_the_new_secret_opens(&root.0, &store, &replaced);
            }
        }
    }
}

/// Copy the container as it stands on disk — what a crash at this moment leaves, because
/// nothing is closed first.
fn crash_copy(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("listed") {
        let path = entry.expect("entry").path();
        std::fs::copy(&path, to.join(path.file_name().expect("named"))).expect("copied");
    }
}

/// The process dies with both secrets held, before any page is re-sealed and part-way through
/// the pages: the next launch opens the registry, finishes, and destroys the replaced secret.
#[test]
fn a_crash_with_both_secrets_held_is_finished_by_the_next_launch() {
    use sift_crypto::derive::{Role, file_key, file_key_id};
    let bytes = |text: &str| -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).expect("hex");
        }
        out
    };
    for part_way in [false, true] {
        let root = Scratch::new(&format!("crash-{part_way}"));
        let store = Store::default();
        drop(fill(&root.0, &store));
        let old = store.secret();
        let new = "5a".repeat(32);
        store
            .write(INSTALLATION, Item::RetiringDatabaseKey, &old)
            .expect("first write");
        store
            .write(INSTALLATION, Item::DatabaseKey, &new)
            .expect("second write");

        let after = Scratch::new(&format!("crash-{part_way}-after"));
        let path = root.0.join("installation.registry");
        let old_id = file_key_id(&bytes(&old), Role::Policy);
        if part_way {
            sift_store::vfs::register().expect("registered");
            sift_store::vfs::present_rotating_key(
                &path,
                file_key(&bytes(&new), Role::Policy),
                file_key_id(&bytes(&new), Role::Policy),
                file_key(&bytes(&old), Role::Policy),
                old_id,
            );
            let live = rusqlite::Connection::open_with_flags_and_vfs(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                sift_store::vfs::VFS_NAME,
            )
            .expect("open under both");
            live.execute_batch(
                "PRAGMA temp_store = MEMORY;
                 PRAGMA locking_mode = EXCLUSIVE;
                 PRAGMA journal_mode = WAL;
                 UPDATE account SET kind = kind || '' WHERE ordinal < 3;
                 PRAGMA wal_checkpoint(TRUNCATE);
                 UPDATE account SET kind = kind || '' WHERE ordinal < 5;",
            )
            .expect("some pages rewritten, and some still in the log");
            crash_copy(&root.0, &after.0);
            let left = sift_store::vfs::generations(&after.0.join("installation.registry"))
                .expect("counted");
            assert!(left.len() == 2, "the crash was not part-way: {left:?}");
        } else {
            crash_copy(&root.0, &after.0);
        }

        let container = Container::open(&after.0, &store).expect("the next launch");
        assert_whole(&container, &format!("part way {part_way}"));
        assert_eq!(store.secret(), new);
        assert!(!store.holds_replaced());
        drop(container);
        let left =
            sift_store::vfs::generations(&after.0.join("installation.registry")).expect("counted");
        assert_eq!(left.get(&old_id), None);
        assert_only_the_new_secret_opens(&after.0, &store, &old);
    }
}

/// The credential store's secret is not the one the container was opened under — deleted, or
/// replaced by something else — so what it holds is not this registry's to replace. Refused
/// with both items as they were, and the registry still opens under its own secret.
#[test]
fn a_stored_secret_that_is_not_this_containers_is_refused_and_left_alone() {
    let foreign = "5a".repeat(32);
    let other = "a5".repeat(32);
    for (label, current, retiring) in [
        ("missing", None, None),
        ("missing-retiring", None, Some(&other)),
        ("foreign", Some(&foreign), None),
        ("foreign-retiring", Some(&foreign), Some(&other)),
    ] {
        let root = Scratch::new(&format!("not-ours-{label}"));
        let store = Store::default();
        let mut container = fill(&root.0, &store);
        let ours = store.secret();
        for (item, held) in [
            (Item::DatabaseKey, current),
            (Item::RetiringDatabaseKey, retiring),
        ] {
            match held {
                Some(secret) => store.write(INSTALLATION, item, secret),
                None => store.delete(INSTALLATION, item),
            }
            .expect(label);
        }
        let before = store.items.borrow().clone();

        assert!(container.discard_and_refill(&store).is_err(), "{label}");

        assert_eq!(*store.items.borrow(), before, "{label}");
        assert_whole(&container, label);
        drop(container);
        let own = Store::default();
        own.write(INSTALLATION, Item::DatabaseKey, &ours)
            .expect(label);
        assert_whole(&Container::open(&root.0, &own).expect(label), label);
    }
}

/// A registry the filesystem will not let be rewritten: the run that asked is refused and
/// still reads everything the registry held, takes no write it could not keep, both secrets
/// stay held, and asking again once it can be written finishes it.
#[test]
fn a_registry_that_cannot_be_rewritten_keeps_both_secrets() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = Scratch::new("unwritable");
    let store = Store::default();
    let mut container = fill(&root.0, &store);
    let replaced = store.secret();
    let mode = |bits: u32| {
        std::fs::set_permissions(
            root.0.join("installation.registry"),
            std::fs::Permissions::from_mode(bits),
        )
        .expect("mode");
    };

    mode(0o444);
    assert!(container.discard_and_refill(&store).is_err());
    // Twice, because the second attempt starts from what stood in after the first.
    for at in ["refused", "refused again"] {
        assert_whole(&container, at);
        assert!(
            container
                .set_setting("debug.message-view", "false")
                .is_err(),
            "{at}: a write that would not survive was accepted"
        );
        assert!(container.discard_and_refill(&store).is_err(), "{at}");
    }
    assert_eq!(
        store.read(INSTALLATION, Item::RetiringDatabaseKey),
        Ok(replaced.clone()),
        "the secret its pages are under was destroyed"
    );

    mode(0o644);
    container.discard_and_refill(&store).expect("asked again");
    assert_whole(&container, "asked again");
    assert!(!store.holds_replaced());
    drop(container);
    assert_only_the_new_secret_opens(&root.0, &store, &replaced);
}

/// A retiring item no page needs — one an earlier run re-sealed past and could not destroy —
/// is cleared by the next launch, whatever it holds.
#[test]
fn a_leftover_item_no_page_needs_is_cleared_at_the_next_launch() {
    let root = Scratch::new("leftover");
    let store = Store::default();
    drop(fill(&root.0, &store));
    let secret = store.secret();
    for leftover in ["00".repeat(32), secret.clone()] {
        store
            .write(INSTALLATION, Item::RetiringDatabaseKey, &leftover)
            .expect("left over");
        let container = Container::open(&root.0, &store).expect("open");
        assert_whole(&container, "with a leftover");
        assert_eq!(store.secret(), secret, "a launch replaced the secret");
        assert!(!store.holds_replaced());
    }
}
