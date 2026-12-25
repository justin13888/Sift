//! The corpus is a container the application opens, holding the shape it was asked for.
//!
//! These write a small corpus — the scale corpus's proportions, a thousand times smaller —
//! through the real container, the real sealed files and the real ingest, and then read it back
//! the way a launch does. A test that inspected its own bookkeeping would prove nothing about
//! what a cold start finds.

use sift_app::container::Container;
use sift_corpus::{CorpusError, KIND, Options, Shape, generate};
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;
use sift_store::account::{Account, AccountPaths};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// A credential store in memory. The platform's own would write to the developer's keychain.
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

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "sift-corpus-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        Self(d)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn small() -> Options {
    Options {
        shape: Shape::SCALE.divided(1000).expect("divide"),
        ..Options::scale()
    }
}

fn count(account: &Account, sql: &str) -> i64 {
    account
        .store
        .query_row(sql, [], |r| r.get(0))
        .expect("count")
}

#[test]
fn the_corpus_is_a_container_a_launch_opens_with_the_shape_it_was_asked_for() {
    let scratch = Scratch::new("shape");
    let keys = InMemory::default();
    let options = small();
    let mut pages = 0;
    let report = generate(&scratch.0, &keys, &options, &mut |_| pages += 1).expect("generate");

    assert_eq!(report.messages(), 500);
    assert_eq!(report.accounts.len(), 5);
    assert_eq!(report.accounts[0].inbox, 50);
    assert!(pages >= 5, "progress was never reported");
    assert!(report.index_token_bytes > 0, "no envelope was tokenized");

    // Read it back the way `App::open_container` does: the registry, then each account's
    // sealed files under the key the credential store holds for it.
    let container = Container::open(&scratch.0, &keys).expect("reopen the container");
    let registered = container.accounts().expect("accounts");
    assert_eq!(registered.len(), 5);
    let mut total = 0;
    for (row, written) in registered.iter().zip(&report.accounts) {
        assert_eq!(row.kind, KIND);
        assert_eq!(row.id, written.id);
        let owner = sift_app::container::account_secret(&keys, row.id).expect("key");
        let account =
            Account::open_sealed(&AccountPaths::under(&scratch.0, row.id), row.id, &owner)
                .expect("the account's files authenticate under its key");

        let messages = count(&account, "SELECT count(*) FROM message");
        assert_eq!(u64::try_from(messages).expect("count"), written.messages);
        total += messages;

        let inbox = count(
            &account,
            "SELECT count(*) FROM message_location l JOIN folder f ON f.id = l.folder_id
             WHERE f.special_use = 'Inbox'",
        );
        assert_eq!(u64::try_from(inbox).expect("count"), written.inbox);

        // Synchronized and quiescent: every folder has a cursor and is Live.
        let folders = count(&account, "SELECT count(*) FROM folder");
        let live = count(
            &account,
            "SELECT count(*) FROM folder_sync_state WHERE state = 'Live' AND cursor IS NOT NULL",
        );
        assert_eq!(folders, live, "a folder was left mid-backfill");
        assert_eq!(
            count(&account, "SELECT count(*) FROM folder WHERE watched = 0"),
            0,
            "a filled folder is outside the watched set"
        );

        // Ingest wrote what ingest writes: threads, and the account row a launch reads its
        // capability set from.
        assert!(count(&account, "SELECT count(*) FROM thread") > 0);
        assert_eq!(
            count(
                &account,
                "SELECT count(*) FROM message WHERE thread_id IS NULL OR subject IS NULL"
            ),
            0
        );
        let shape: Vec<u8> = account
            .store
            .query_row("SELECT capabilities FROM account", [], |r| r.get(0))
            .expect("account row");
        assert_eq!(shape, KIND.as_bytes());
    }
    assert_eq!(total, 500);
}

#[test]
fn a_container_that_already_holds_accounts_is_refused_and_left_alone() {
    let scratch = Scratch::new("refuse");
    let keys = InMemory::default();
    generate(&scratch.0, &keys, &small(), &mut |_| {}).expect("first");
    let before = Container::open(&scratch.0, &keys)
        .and_then(|c| c.accounts())
        .expect("accounts")
        .len();
    let second = generate(&scratch.0, &keys, &small(), &mut |_| {});
    assert!(
        matches!(second, Err(CorpusError::NotEmpty { accounts: 5 })),
        "{second:?}"
    );
    let after = Container::open(&scratch.0, &keys)
        .and_then(|c| c.accounts())
        .expect("accounts")
        .len();
    assert_eq!(before, after, "a refused run still registered accounts");
}

/// A credential store that refuses to create any account key after the first `allow`.
struct RefusesAfter {
    inner: InMemory,
    allow: usize,
    written: Mutex<usize>,
}

impl CredentialStore for RefusesAfter {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        if account.as_u128() != 0 {
            let mut n = self
                .written
                .lock()
                .map_err(|_| StoreError::Unavailable("poisoned".into()))?;
            if *n >= self.allow {
                return Err(StoreError::Unavailable("refused by the test".into()));
            }
            *n += 1;
        }
        self.inner.write(account, item, secret)
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.inner.read(account, item)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.inner.delete(account, item)
    }
}

#[test]
fn a_run_that_fails_partway_leaves_the_container_empty_and_a_retry_accepted() {
    let scratch = Scratch::new("rollback");
    // Two accounts are written in full, the third is registered and then refused its key.
    let keys = RefusesAfter {
        inner: InMemory::default(),
        allow: 2,
        written: Mutex::new(0),
    };
    let failed = generate(&scratch.0, &keys, &small(), &mut |_| {});
    assert!(
        matches!(failed, Err(CorpusError::Container(_))),
        "{failed:?}"
    );

    let container = Container::open(&scratch.0, &keys).expect("reopen");
    assert!(
        container.accounts().expect("accounts").is_empty(),
        "a failed run left accounts registered"
    );
    assert!(
        container.orphans().expect("orphans").is_empty(),
        "a failed run left account files behind"
    );
    drop(container);
    let items = keys.inner.items.lock().expect("items");
    assert!(
        items.keys().all(|(account, _)| *account == 0),
        "a failed run left credential items: {:?}",
        items.keys().collect::<Vec<_>>()
    );
    drop(items);

    // And the next run is not refused as NotEmpty.
    *keys.written.lock().expect("count") = 0;
    let keys_ok = RefusesAfter {
        allow: usize::MAX,
        ..keys
    };
    let report = generate(&scratch.0, &keys_ok, &small(), &mut |_| {}).expect("retry");
    assert_eq!(report.accounts.len(), 5);
}

#[test]
fn one_seed_writes_the_same_mail_twice() {
    let keys_a = InMemory::default();
    let keys_b = InMemory::default();
    let a = Scratch::new("seed-a");
    let b = Scratch::new("seed-b");
    let options = Options {
        shape: Shape {
            accounts: 2,
            messages: 300,
            inbox: 40,
        },
        ..Options::scale()
    };
    let ra = generate(&a.0, &keys_a, &options, &mut |_| {}).expect("a");
    let rb = generate(&b.0, &keys_b, &options, &mut |_| {}).expect("b");
    assert_eq!(ra.index_token_bytes, rb.index_token_bytes);

    let content = |root: &PathBuf, keys: &InMemory, id: AccountId| -> Vec<(String, String, i64)> {
        let owner = sift_app::container::account_secret(keys, id).expect("key");
        let account =
            Account::open_sealed(&AccountPaths::under(root, id), id, &owner).expect("open");
        let mut stmt = account
            .store
            .prepare(
                "SELECT remote_id, subject, received_at_millis FROM message ORDER BY remote_id",
            )
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    for (x, y) in ra.accounts.iter().zip(&rb.accounts) {
        assert_eq!(content(&a.0, &keys_a, x.id), content(&b.0, &keys_b, y.id));
    }
}

/// #296: the corpus written into an application's own accounts, with no credential store at
/// all, is one that application searches — envelopes from ingest, and bodies from its own
/// first-fetch indexing — and its files are sealed.
#[test]
fn the_corpus_written_into_an_app_is_sealed_and_searchable_with_no_credential_store() {
    let scratch = Scratch::new("app");
    let mut app = sift_app::App::new();
    let run = sift_corpus::Scratch {
        options: small(),
        opened_percent: 20,
    };
    let out = sift_corpus::into_app(&mut app, &scratch.0, &run, &mut |_| {}).expect("into_app");

    assert_eq!(out.report.messages(), 500);
    assert_eq!(app.account_names().len(), 5);
    // A fifth of 500, give or take what a seeded draw gives.
    assert!(
        (50..=150).contains(&out.opened),
        "{} bodies opened",
        out.opened
    );

    for written in &out.report.accounts {
        let store = AccountPaths::under(&scratch.0, written.id).store;
        let head = std::fs::read(&store).expect("store file");
        assert!(
            !head.starts_with(b"SQLite format 3"),
            "{} is not sealed",
            store.display()
        );
    }

    let envelope = app.search("quarterly", None, 200).expect("search");
    assert!(!envelope.hits.is_empty(), "no envelope matched");
    // A word only a body carries answers only from the bodies that were indexed.
    let body = app.search("ledger", None, 200).expect("search");
    assert!(!body.hits.is_empty(), "no indexed body matched");

    // A fresh application opens what the first one wrote, and finds the same mail in it.
    drop(app);
    let mut relaunched = sift_app::App::new();
    sift_corpus::attach(&mut relaunched, &scratch.0, &run).expect("attach");
    let again = relaunched.search("ledger", None, 200).expect("search");
    assert_eq!(again.hits.len(), body.hits.len());
    drop(relaunched);

    // A directory holding no corpus is refused rather than searched as an empty one.
    let empty = Scratch::new("empty");
    assert!(sift_corpus::attach(&mut sift_app::App::new(), &empty.0, &run).is_err());
}

/// Q-12: what `sift-corpus --unattended` writes opens under the options the footprint protocol's
/// scratch session uses, divided or not, and the recorded inbox beside it holds the newest mail —
/// the one the reading state shows, because a corpus message has no provider to fetch a body from.
#[test]
fn the_measured_corpus_opens_beside_the_recorded_inbox_and_beneath_it() {
    let scratch = Scratch::new("measured");
    let measured = sift_corpus::Scratch::measured();
    let written_with = sift_corpus::Scratch {
        options: Options {
            shape: Shape::SCALE.divided(1000).expect("divide"),
            ..measured.options
        },
        ..measured
    };
    let mut writer = sift_app::App::new();
    sift_corpus::into_app(&mut writer, &scratch.0, &written_with, &mut |_| {}).expect("into_app");
    drop(writer);

    let mut app = sift_app::App::new();
    sift_corpus::attach(&mut app, &scratch.0, &measured).expect("attach");
    app.add_replayed_account("fixtures").expect("fixtures");
    app.sync("fixtures", 10).expect("sync");

    let mut newest = |name: &str| -> (i64, i64) {
        app.account(name)
            .expect("account")
            .store
            .store
            .query_row(
                "SELECT MIN(received_at_millis), MAX(received_at_millis) FROM message",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("dates")
    };
    let (oldest_recorded, _) = newest("fixtures");
    for plan in measured.options.shape.plan().expect("plan") {
        let (_, latest) = newest(&plan.display_name);
        assert!(
            latest < oldest_recorded,
            "{} holds mail newer than the recorded inbox",
            plan.display_name
        );
    }
}

/// Run the binary over `root` with `args`, a thousandth of the size so a refusal that stops
/// working fails here in seconds rather than after writing half a million messages. Only ever
/// `--unattended`, which reaches no credential store.
fn unattended(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_sift-corpus"))
        .arg("--root")
        .arg(root)
        .args(["--unattended", "--divide", "1000"])
        .args(args)
        .output()
        .expect("run sift-corpus")
}

fn entries(dir: &std::path::Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(dir)
        .expect("read the root")
        .map(|e| e.expect("entry").file_name())
        .collect()
}

/// The scratch session opens the corpus with [`sift_corpus::Scratch::measured`] and can be told
/// nothing else, so a corpus written any other way is refused before a file of it exists.
#[test]
fn an_unattended_run_refuses_what_the_scratch_session_could_not_open() {
    for flag in ["--seed", "--accounts"] {
        let scratch = Scratch::new("fixed");
        let out = unattended(&scratch.0, &[flag, "2"]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{flag} was accepted");
        assert!(
            said.contains(&format!("{flag} cannot be combined with --unattended")),
            "{said}"
        );
        assert!(entries(&scratch.0).is_empty(), "{flag} still wrote files");
    }
}

/// It writes into an empty directory only, and into that one it does write.
#[test]
fn an_unattended_run_refuses_a_root_that_is_not_empty_and_fills_one_that_is() {
    let scratch = Scratch::new("occupied");
    std::fs::write(scratch.0.join("theirs"), b"kept").expect("occupy");
    let out = unattended(&scratch.0, &[]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "an occupied root was accepted");
    assert!(said.contains("is not empty"), "{said}");
    assert_eq!(entries(&scratch.0), ["theirs"], "a refused run wrote files");

    let empty = Scratch::new("unattended");
    let out = unattended(&empty.0, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    sift_corpus::attach(
        &mut sift_app::App::new(),
        &empty.0,
        &sift_corpus::Scratch::measured(),
    )
    .expect("what it wrote opens as the scratch session opens it");
}
