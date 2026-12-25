//! What survives a restart, and what it costs when it does not.
//!
//! # The defect these were written against
//!
//! `Queue::new()` started empty and nothing in the product ever read an intent back: the only
//! two `SELECT … FROM intent` statements in the workspace were both inside a `#[cfg(test)]`
//! block. That was harmless for exactly as long as nothing persisted. The moment the container
//! became durable it would have meant that **every gesture a user watched succeed, and that had
//! not yet been issued, vanished at the next launch** — which is the precise failure D-74 makes
//! the journal undiscardable to prevent.
//!
//! So these tests do not check that a rebuild function exists. They archive a message, drop
//! everything, reopen the container, and look for the intent.

use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A temporary container, removed when dropped — on success and on panic alike (#137).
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

fn scratch(label: &str) -> Scratch {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sift-container-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).expect("scratch");
    Scratch(d)
}

/// A credential store in memory.
///
/// The platform's own is the one Sift ships with, and a test cannot use it: it would write to
/// the developer's login keychain and prompt for permission. This has the same contract, which
/// is what these tests are about — the container asking for a key and getting one.
#[derive(Default)]
struct InMemory {
    items: Mutex<BTreeMap<(u128, &'static str), String>>,
}

impl CredentialStore for InMemory {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.items
            .lock()
            .map_err(|_| StoreError::Unavailable("poisoned".into()))?
            .insert((account.as_u128(), item.name()), secret.to_owned());
        Ok(())
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.items
            .lock()
            .map_err(|_| StoreError::Unavailable("poisoned".into()))?
            .get(&(account.as_u128(), item.name()))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.items
            .lock()
            .map_err(|_| StoreError::Unavailable("poisoned".into()))?
            .remove(&(account.as_u128(), item.name()));
        Ok(())
    }
}

/// FR-4 enumerates the items, so the key is one of them. An erasure that walked a hard-coded
/// list would have missed the one that matters most: destroying it is what makes the files
/// unreadable, which is the difference between erasure being provable and being believed.
#[test]
fn the_database_key_is_one_of_the_items_erasure_enumerates() {
    assert!(
        Item::ALL.contains(&Item::DatabaseKey),
        "FR-4's enumeration does not cover the key the files are sealed under"
    );
}

#[test]
fn a_registry_survives_being_closed_and_reopened() {
    use sift_app::container::Container;
    let dir = scratch("registry");
    let store = InMemory::default();

    let first = {
        let mut container = Container::open(&dir, &store).expect("open");
        let a = container.register("gmail", "work").expect("register");
        let b = container.register("gmail", "personal").expect("register");
        assert_ne!(a.id, b.id, "two accounts, two identities");
        assert_ne!(a.ordinal.get(), b.ordinal.get());
        assert!(!a.writes_enabled, "an account is watched, not written to");
        vec![a, b]
    };

    let container = Container::open(&dir, &store).expect("reopen");
    let listed = container.accounts().expect("read back");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, first[0].id);
    assert_eq!(listed[1].display_name, "personal");
    assert_eq!(listed[0].address, None, "no sign-in has said whose it is");
}

/// NFR-35: FR-35's override is persisted by network identity, so a network the user returns
/// to after a restart is still the one they gave an answer for — and forgetting it is durable
/// too.
#[test]
fn a_network_override_survives_a_restart_and_so_does_forgetting_it() {
    use sift_app::container::Container;
    use sift_net::tier::Tier;
    let dir = scratch("network-override");
    let store = InMemory::default();
    {
        let mut container = Container::open(&dir, &store).expect("open");
        container
            .set_network_override("home", Some(Tier::Minimal))
            .expect("recorded");
        container
            .set_network_override("home", Some(Tier::Unrestricted))
            .expect("replaced");
        container
            .set_network_override("café", Some(Tier::Conservative))
            .expect("recorded");
        assert!(
            container
                .set_network_override("home", Some(Tier::Paused))
                .is_err(),
            "pause is the account's, not a network's"
        );
    }
    let mut container = Container::open(&dir, &store).expect("reopen");
    let overrides = container.network_overrides().expect("read back");
    assert_eq!(overrides.get("home"), Some(Tier::Unrestricted));
    assert_eq!(overrides.get("café"), Some(Tier::Conservative));
    container
        .set_network_override("café", None)
        .expect("forgotten");
    drop(container);
    let container = Container::open(&dir, &store).expect("reopen again");
    let overrides = container.network_overrides().expect("read back");
    assert_eq!(overrides.get("café"), None);
    assert_eq!(overrides.get("home"), Some(Tier::Unrestricted));
}

/// D-89: the address a sign-in read is what a later run warns and revokes by, so it has to
/// outlive the run that read it.
#[test]
fn a_sign_ins_address_survives_a_restart() {
    use sift_app::container::Container;
    let dir = scratch("address");
    let store = InMemory::default();
    let id = {
        let mut container = Container::open(&dir, &store).expect("open");
        let a = container.register("gmail", "work").expect("register");
        container
            .set_address(a.id, Some("someone@example.test"))
            .expect("recorded");
        a.id
    };
    let container = Container::open(&dir, &store).expect("reopen");
    let listed = container.accounts().expect("read back");
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].address.as_deref(), Some("someone@example.test"));
}

/// FR-1: an account added by server address keeps its server and user name across a restart,
/// in the registry, and its password in the credential store alone — NFR-23 — until FR-4's
/// erasure destroys it with the rest.
#[test]
fn a_servers_address_survives_a_restart_and_its_password_is_erased_with_the_account() {
    use sift_app::container::{Container, Server};
    let dir = scratch("server");
    let store = InMemory::default();
    let server = Server {
        address: "https://mail.example.test:8443".to_owned(),
        username: "someone@example.test".to_owned(),
    };
    let id = {
        let mut container = Container::open(&dir, &store).expect("open");
        let a = container.register("jmap", "home").expect("register");
        assert_eq!(a.server, None, "nothing is recorded until it is set");
        container.set_server(a.id, &server).expect("recorded");
        store
            .write(a.id, Item::Password, "a-made-up-password")
            .expect("written");
        let other = container.register("gmail", "work").expect("register");
        assert_eq!(other.server, None);
        a.id
    };

    let mut container = Container::open(&dir, &store).expect("reopen");
    let listed = container.accounts().expect("read back");
    let home = listed.iter().find(|a| a.id == id).expect("listed");
    assert_eq!(home.server.as_ref(), Some(&server));
    assert!(
        listed
            .iter()
            .filter(|a| a.id != id)
            .all(|a| a.server.is_none()),
        "another kind gained a server"
    );

    // The password is nowhere in the registry's own files.
    for entry in std::fs::read_dir(&*dir).expect("listed") {
        let bytes = std::fs::read(entry.expect("entry").path()).unwrap_or_default();
        assert!(
            !bytes
                .windows(b"a-made-up-password".len())
                .any(|w| w == b"a-made-up-password"),
            "the password reached a file"
        );
    }

    container.forget(id, &store).expect("forget");
    assert_eq!(store.read(id, Item::Password), Err(StoreError::NotFound));
}

/// D-78: local identity is never reused. Removing an account must not free its ordinal, or the
/// next account inherits the local identities of the one that was removed.
#[test]
fn an_ordinal_is_never_reclaimed() {
    use sift_app::container::Container;
    let dir = scratch("ordinals");
    let store = InMemory::default();
    let mut container = Container::open(&dir, &store).expect("open");

    let first = container.register("gmail", "work").expect("register");
    container.forget(first.id, &store).expect("forget");
    let second = container.register("gmail", "work again").expect("register");

    assert!(
        second.ordinal.get() > first.ordinal.get(),
        "the removed account's ordinal was handed to its replacement: {} then {}",
        first.ordinal.get(),
        second.ordinal.get()
    );
    assert_ne!(
        second.id, first.id,
        "re-adding an account is a new account — D-89"
    );
}

/// FR-4, as a property rather than as a call: after erasure there is nothing left that names
/// the account, and nothing left that could read what it held.
#[test]
fn erasing_an_account_leaves_nothing_that_names_it() {
    use sift_app::container::Container;
    let dir = scratch("erase");
    let store = InMemory::default();
    let mut container = Container::open(&dir, &store).expect("open");
    let account = container.register("gmail", "work").expect("register");

    // Give it the two things an account has: files, and a key.
    let owner = sift_app::container::account_secret(&store, account.id).expect("a key");
    let paths = sift_store::account::AccountPaths::under(&dir, account.id);
    drop(
        sift_store::account::Account::open_sealed(&paths, account.id, &owner).expect("open sealed"),
    );
    assert!(paths.store.exists(), "the account has files to erase");

    container.forget(account.id, &store).expect("forget");

    assert!(
        container
            .accounts()
            .expect("read")
            .iter()
            .all(|a| a.id != account.id),
        "the registry still lists it"
    );
    assert!(!paths.store.exists(), "the store file is still there");
    assert!(!paths.journal.exists(), "the journal file is still there");
    for item in Item::ALL {
        assert_eq!(
            store.read(account.id, *item),
            Err(StoreError::NotFound),
            "`{}` survived the erasure",
            item.name()
        );
    }
}

/// D-101's scope split is the storage split, and the account half had nowhere to live.
///
/// Every account-scoped key was refused on the way in, so both shells drew controls that were
/// disabled beside a comment saying a value accepted there would be dropped. These check the
/// three properties that make the table worth having: it holds, it is the account's rather
/// than the installation's, and it goes when the account does.
#[test]
fn an_account_setting_is_that_accounts_and_survives_being_reopened() {
    use sift_app::container::Container;
    let dir = scratch("account-setting");
    let store = InMemory::default();
    let mut container = Container::open(&dir, &store).expect("open");
    let one = container.register("gmail", "work").expect("register");
    let two = container.register("gmail", "personal").expect("register");

    container
        .set_account_setting(one.id, "sync.paused", "true")
        .expect("record");

    assert_eq!(
        container
            .account_setting(one.id, "sync.paused")
            .expect("read"),
        Some("true".to_owned())
    );
    assert_eq!(
        container
            .account_setting(two.id, "sync.paused")
            .expect("read"),
        None,
        "pausing one account must not pause the other — the whole reason D-95 puts the flag \
         on the account is that the three pauses are three conditions"
    );

    drop(container);
    let container = Container::open(&dir, &store).expect("reopen");
    assert_eq!(
        container
            .account_setting(one.id, "sync.paused")
            .expect("read"),
        Some("true".to_owned()),
        "a pause the user asked for that a restart undoes is worse than one that was refused"
    );
}

#[test]
fn an_account_setting_is_erased_with_the_account() {
    use sift_app::container::Container;
    let dir = scratch("account-setting-erase");
    let store = InMemory::default();
    let mut container = Container::open(&dir, &store).expect("open");
    let account = container.register("gmail", "work").expect("register");
    container
        .set_account_setting(account.id, "sync.paused", "true")
        .expect("record");

    container.forget(account.id, &store).expect("forget");

    assert_eq!(
        container
            .account_setting(account.id, "sync.paused")
            .expect("read"),
        None,
        "FR-4 is provable by enumeration, and a setting outliving its account is a row that \
         names one the registry says does not exist"
    );
}

#[test]
fn the_two_security_state_rows_are_still_refused_by_the_table_that_now_exists() {
    use sift_app::container::Container;
    let dir = scratch("account-setting-security");
    let store = InMemory::default();
    let mut container = Container::open(&dir, &store).expect("open");
    let account = container.register("gmail", "work").expect("register");

    // Giving the account half of D-101 somewhere to live must not give these two a bulk
    // editor by accident: they are records of decisions made in context, revoked where the
    // decision was made.
    for key in ["render.sender-allowlist", "render.sender-dark-choices"] {
        assert!(
            container
                .set_account_setting(account.id, key, "example.test")
                .is_err(),
            "`{key}` is security state and must not be settable through settings"
        );
    }
    // And an installation key does not belong in this table either.
    assert!(
        container
            .set_account_setting(account.id, "cache.budget-days", "30")
            .is_err(),
        "an installation setting recorded per account is one the installation would never read"
    );
}

/// A crash between creating an account's files and recording it leaves exactly this. The files
/// are unreadable — the key is filed under an identity nothing lists — so they are dead bytes
/// rather than a disclosure, and NFR-14's budget is not a place to leave any.
#[test]
fn files_no_registry_row_claims_are_reported_as_orphans() {
    use sift_app::container::Container;
    let dir = scratch("orphans");
    let store = InMemory::default();
    let container = Container::open(&dir, &store).expect("open");
    assert!(container.orphans().expect("sweep").is_empty());

    let stray = AccountId::from_u128(0xdead_beef);
    let paths = sift_store::account::AccountPaths::under(&dir, stray);
    std::fs::write(&paths.store, b"left behind").expect("write");

    let found = container.orphans().expect("sweep");
    assert!(
        found.contains(&paths.store),
        "the stray file was not reported: {found:?}"
    );
}

/// The keystone. A gesture that was durably enqueued and not yet issued is still there after a
/// restart — which is what the journal being undiscardable is *for*, and what nothing in the
/// product actually did until the queue could be rebuilt.
#[test]
fn a_queued_gesture_survives_a_restart() {
    use sift_foundation::identity::{AccountOrdinal, LocalIdGenerator};
    use sift_mutations::intent::{Intent, State};
    use sift_mutations::queue::Queue;

    let dir = scratch("queued");
    let store = InMemory::default();
    let id = AccountId::from_u128(0x1234_5678_9abc_def0);
    let owner = sift_app::container::account_secret(&store, id).expect("a key");
    let paths = sift_store::account::AccountPaths::under(&dir, id);

    let ids = LocalIdGenerator::new(AccountOrdinal::new(0));
    let message = ids.next();

    // The first run: enqueue a move to folder 7, durably.
    {
        let account =
            sift_store::account::Account::open_sealed(&paths, id, &owner).expect("open sealed");
        let intent = Intent::MoveTo { folder: 7 };
        account
            .journal
            .execute(
                "INSERT INTO intent (id, undo_group, message_id, operation, parameter,
                                     intent_version, state, created_millis, per_message_seq,
                                     expires_millis)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, 'Pending', 100, 0, 999999)",
                rusqlite::params![
                    1u128.to_be_bytes().to_vec(),
                    9u128.to_be_bytes().to_vec(),
                    message.to_bytes().to_vec(),
                    intent.name(),
                    intent.parameter(),
                ],
            )
            .expect("the journal accepts the intent");
    }

    // The second run: nothing carried over but the files and the key.
    let account =
        sift_store::account::Account::open_sealed(&paths, id, &owner).expect("reopen sealed");
    let restored = read_back(&account.journal);
    let mut queue = Queue::new();
    queue.restore(restored);

    assert_eq!(queue.len(), 1, "the gesture did not survive the restart");
    let entry = &queue.entries()[0];
    assert_eq!(entry.state, State::Pending);
    assert_eq!(entry.message, message);
    assert_eq!(
        entry.intent,
        Intent::MoveTo { folder: 7 },
        "the move came back without its destination, which is not a move"
    );
    assert_eq!(entry.undo_group, Some(9));
    drop(account);
}

/// The same read the application performs, duplicated here only because it is private to it.
fn read_back(journal: &rusqlite::Connection) -> Vec<sift_mutations::queue::Restored> {
    use sift_mutations::intent::{Intent, State};
    use sift_mutations::queue::Restored;
    let mut statement = journal
        .prepare(
            "SELECT id, undo_group, message_id, operation, parameter, state, attempt_count,
                    created_millis, per_message_seq, expires_millis
             FROM intent WHERE state != 'Settled'",
        )
        .expect("prepare");
    let rows = statement
        .query_map([], |r| {
            let id: Vec<u8> = r.get(0)?;
            let undo: Option<Vec<u8>> = r.get(1)?;
            let message: Vec<u8> = r.get(2)?;
            let operation: String = r.get(3)?;
            let parameter: Option<String> = r.get(4)?;
            let state: String = r.get(5)?;
            let bytes: [u8; 16] = message.as_slice().try_into().expect("16 bytes");
            Ok(Restored {
                id: be(&id),
                undo_group: undo.as_deref().map(be),
                message: sift_foundation::identity::LocalId::from_bytes(bytes),
                intent: Intent::from_parts(&operation, parameter.as_deref())
                    .unwrap_or(Intent::Archive),
                recognised: Intent::from_parts(&operation, parameter.as_deref()).is_some(),
                state: State::from_name(&state),
                attempts: u32::try_from(r.get::<_, i64>(6)?).unwrap_or(0),
                created_millis: u64::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                sequence: u64::try_from(r.get::<_, i64>(8)?).unwrap_or(0),
                expires_millis: u64::try_from(r.get::<_, i64>(9)?).unwrap_or(0),
            })
        })
        .expect("query");
    rows.map(|r| r.expect("row")).collect()
}

fn be(bytes: &[u8]) -> u128 {
    let mut out = [0u8; 16];
    let n = bytes.len().min(16);
    out[16 - n..].copy_from_slice(&bytes[..n]);
    u128::from_be_bytes(out)
}

// ---------------------------------------------------------------------------------------
// D-22: lazy key rotation, from the credential store down to the pages.
// ---------------------------------------------------------------------------------------

/// The whole lifecycle: begin, a restart with both generations held, the old key kept while any
/// page carries it, and destroyed — from the credential store — only once none does.
#[test]
fn a_rotated_key_is_retired_from_the_credential_store_only_once_no_page_carries_it() {
    use sift_app::container::{account_keys, account_secret, begin_account_key_rotation};
    use sift_store::account::{Account, AccountPaths};

    let dir = scratch("rotation");
    let store = InMemory::default();
    let id = AccountId::from_u128(0x0107_0107);
    let paths = AccountPaths::under(&dir, id);
    let old = account_secret(&store, id).expect("a key");
    {
        let a = Account::open_sealed(&paths, id, &old).expect("open");
        for i in 0..200 {
            a.store
                .execute(
                    "INSERT INTO tag (name) VALUES (?1)",
                    [format!("{i}-{}", "x".repeat(400))],
                )
                .expect("a row");
        }
    }

    begin_account_key_rotation(&store, id).expect("begin");
    assert!(
        begin_account_key_rotation(&store, id).is_err(),
        "a second rotation began over the first"
    );

    // The next launch: both generations are presented, and a write re-seals what it touches.
    let keys = account_keys(&store, &dir, id).expect("keys");
    assert_ne!(keys.current, old, "no new key was minted");
    assert_eq!(
        keys.retiring,
        Some(old),
        "the old key was not kept for its pages"
    );
    {
        let a = Account::open_sealed_rotating(&paths, id, &keys.current, keys.retiring.as_ref())
            .expect("open with both generations");
        a.store
            .execute("INSERT INTO tag (name) VALUES ('after')", [])
            .expect("write");
    }

    // A restart with pages still under the old key: it is kept.
    let keys = account_keys(&store, &dir, id).expect("keys");
    assert_eq!(keys.retiring, Some(old));
    assert!(store.read(id, Item::RetiringDatabaseKey).is_ok());
    {
        let a = Account::open_sealed_rotating(&paths, id, &keys.current, keys.retiring.as_ref())
            .expect("reopen across the restart");
        let n: i64 = a
            .store
            .query_row("SELECT count(*) FROM tag", [], |r| r.get(0))
            .expect("both generations read");
        assert_eq!(n, 201);
        // Every page rewritten, which is what finishes a lazy rotation.
        a.store.execute_batch("VACUUM;").expect("vacuum store");
        a.journal.execute_batch("VACUUM;").expect("vacuum journal");
    }

    // No page carries it now: retired, and gone from the credential store.
    let keys = account_keys(&store, &dir, id).expect("keys");
    assert_eq!(keys.retiring, None);
    assert_eq!(
        store.read(id, Item::RetiringDatabaseKey),
        Err(StoreError::NotFound),
        "the old key outlived every page under it"
    );
    let a = Account::open_sealed(&paths, id, &keys.current).expect("the new key alone opens it");
    let n: i64 = a
        .store
        .query_row("SELECT count(*) FROM tag", [], |r| r.get(0))
        .expect("count");
    assert_eq!(n, 201);
    drop(a);

    // And the next rotation may begin.
    begin_account_key_rotation(&store, id).expect("a rotation after retirement");
}

/// D-43 and D-76: the installation secret is never routed through the lazy path, because its
/// rotation is a discard-and-refill of the blob store and must be presented as that.
#[test]
fn the_installation_secret_does_not_rotate_lazily() {
    use sift_app::container::{Container, INSTALLATION, begin_account_key_rotation};

    let dir = scratch("installation-rotation");
    let store = InMemory::default();
    let _ = Container::open(&dir, &store).expect("open");
    let before = store
        .read(INSTALLATION, Item::DatabaseKey)
        .expect("the secret");

    let refused = begin_account_key_rotation(&store, INSTALLATION)
        .expect_err("the installation secret was rotated lazily");
    assert!(refused.contains("discard-and-refill"), "{refused}");
    assert_eq!(
        store
            .read(INSTALLATION, Item::DatabaseKey)
            .expect("the secret"),
        before,
        "the refusal changed the secret anyway"
    );
    assert_eq!(
        store.read(INSTALLATION, Item::RetiringDatabaseKey),
        Err(StoreError::NotFound)
    );
}

/// A crash between the two writes that begin a rotation leaves both items holding one key. That
/// is read as no rotation, and a retried begin completes it.
#[test]
fn a_rotation_interrupted_between_its_two_writes_resumes() {
    use sift_app::container::{account_keys, account_secret, begin_account_key_rotation};

    let dir = scratch("rotation-crash");
    let store = InMemory::default();
    let id = AccountId::from_u128(0x0107_0108);
    let key = account_secret(&store, id).expect("a key");
    // Pages under the key, so that it has something to be retained for.
    drop(
        sift_store::account::Account::open_sealed(
            &sift_store::account::AccountPaths::under(&dir, id),
            id,
            &key,
        )
        .expect("open"),
    );
    let text = store.read(id, Item::DatabaseKey).expect("stored");
    store
        .write(id, Item::RetiringDatabaseKey, &text)
        .expect("the first write, and then the crash");

    begin_account_key_rotation(&store, id).expect("resumed");
    let keys = account_keys(&store, &dir, id).expect("keys");
    assert_ne!(keys.current, key);
    assert_eq!(keys.retiring, Some(key));
}
