use super::*;
use crate::search::Source;
use crate::tests::Keys;
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::LocalId;
use sift_foundation::limits::L43_SAVED_SEARCH_COUNT;

/// A container directory the test owns, removed on drop whether or not it passed (#137).
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sift-app-saved-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// [`Keys`], recording every secret anything writes, so a test can say what never reached
/// the credential store.
#[derive(Default)]
struct Recording {
    keys: Keys,
    written: std::sync::Mutex<Vec<String>>,
}

impl CredentialStore for Recording {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.written
            .lock()
            .expect("written")
            .push(secret.to_owned());
        self.keys.write(account, item, secret)
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.keys.read(account, item)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.keys.delete(account, item)
    }
}

/// An application with one account, `work`, whose identity the container at `root` issued.
fn with_container(root: &std::path::Path, keys: &Recording) -> App {
    // A clock that does not move, so the wheel's next fire is a value a test can compare.
    struct Still;
    impl sift_scheduler::clock::Clock for Still {
        fn monotonic(&self) -> sift_scheduler::clock::Monotonic {
            sift_scheduler::clock::Monotonic(1_000_000_000)
        }
        fn wall_millis(&self) -> u64 {
            1_000
        }
    }
    let mut app = App::with_clock(Box::new(Still));
    app.add_account("work", "rich").expect("account");
    let mut container = container::Container::open(root, keys).expect("container");
    let registered = container.register("rich", "work").expect("register");
    app.accounts.get_mut("work").expect("open").id = registered.id;
    app.container = Some(container);
    app
}

/// A message written the way ingest writes one, in folder `folder`.
fn put(app: &mut App, subject: &str, received: i64, folder: i64) -> LocalId {
    let account = app.account("work").expect("account");
    let id = account.ids.next();
    let store = &account.store.store;
    store
        .execute(
            "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                                  sender, recipients, subject, provenance)
             VALUES (?1, X'00', 1, ?2, 'billing@example.test', 'me@example.test', ?3,
                     'Delivered')",
            rusqlite::params![id.to_bytes().to_vec(), received, subject],
        )
        .expect("message");
    store
        .execute(
            "INSERT INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
            rusqlite::params![id.to_bytes().to_vec(), folder],
        )
        .expect("location");
    id
}

/// Every file under `dir`, read whole.
fn every_byte_under(dir: &std::path::Path) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(every_byte_under(&path));
        } else if let Ok(bytes) = std::fs::read(&path) {
            out.push(bytes);
        }
    }
    out
}

#[test]
fn a_saved_search_survives_a_restart_and_is_kept_nowhere_in_the_clear() {
    // FR-44: the query is retained because the user asked, in the sealed registry — never in
    // the credential store, never in the log, and never readable from the files at rest.
    let scratch = Scratch::new("restart");
    let keys = Recording::default();
    let query = "from:billing has:attachment invoice-quartz";
    let mut app = with_container(&scratch.0, &keys);
    app.open_diagnostic_log(true).ok();
    let billing = app
        .save_search("Billing", query, None, None)
        .expect("saved");
    let mine = app
        .save_search("Mine", "is:unread", Some("work"), Some(1))
        .expect("saved");
    app.edit_saved_search(billing, "Bills", query, None, None)
        .expect("renamed");
    app.move_saved_search(mine, 0).expect("moved");
    let before = app.saved_searches().expect("listed");
    let work = app.accounts["work"].id;
    drop(app);

    let reopened = container::Container::open(&scratch.0, &keys).expect("reopened");
    let after = reopened.saved_searches().expect("listed");
    assert_eq!(after, before, "a restart changed what was kept");
    assert_eq!(
        after
            .iter()
            .map(|s| (s.name.as_str(), s.account, s.folder))
            .collect::<Vec<_>>(),
        [("Mine", Some(work), Some(1)), ("Bills", None, None)],
        "the rename, the scope or the order was not kept"
    );
    drop(reopened);

    assert!(
        keys.written
            .lock()
            .expect("written")
            .iter()
            .all(|secret| !secret.contains("invoice-quartz")),
        "a saved query reached the credential store"
    );
    assert!(
        every_byte_under(&scratch.0)
            .iter()
            .all(|bytes| !bytes.windows(14).any(|w| w == b"invoice-quartz")),
        "a saved query is readable in the clear from a file at rest"
    );
}

#[test]
fn running_a_saved_search_is_typing_its_query() {
    // The same hits, the same D-79 order and the same FR-21 labels as the search it keeps,
    // with its scope applied exactly as a typed search's is.
    let scratch = Scratch::new("run");
    let keys = Recording::default();
    let mut app = with_container(&scratch.0, &keys);
    app.account("work")
        .expect("account")
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
             VALUES (2, 'filed', NULL, 'Filed', 1)",
            [],
        )
        .expect("folder");
    put(&mut app, "Invoice for March", 3, 1);
    put(&mut app, "Your invoice is ready", 2, 2);
    put(&mut app, "Lunch", 1, 1);
    put(&mut app, "invoice reminder", 4, 1);

    for (account, folder) in [(None, None), (Some("work"), None), (Some("work"), Some(2))] {
        let id = app
            .save_search("Invoices", "invoice from:billing", account, folder)
            .expect("saved");
        let typed = app
            .search_in("invoice from:billing", account, folder, 50)
            .expect("typed");
        let kept = app.run_saved_search(id, 50).expect("run");
        let shape = |r: &Report| -> Vec<(LocalId, Source)> {
            r.hits.iter().map(|h| (h.row.id, h.source)).collect()
        };
        assert!(!typed.hits.is_empty(), "the fixture found nothing");
        assert_eq!(shape(&kept), shape(&typed), "scope {account:?} {folder:?}");
        assert_eq!(kept.interpretation, typed.interpretation);
        assert_eq!(kept.caveats, typed.caveats);
        assert_eq!(kept.next, typed.next);
    }
}

#[test]
fn a_count_reads_to_its_bound_and_then_says_more() {
    let scratch = Scratch::new("count");
    let keys = Recording::default();
    let mut app = with_container(&scratch.0, &keys);
    let bound = i64::try_from(L43_SAVED_SEARCH_COUNT).expect("small");
    for n in 0..bound {
        put(&mut app, "receipt", n, 1);
    }
    let id = app
        .save_search("Receipts", "receipt", None, None)
        .expect("saved");
    let saved = app.saved(id).expect("listed");
    assert_eq!(
        app.saved_search_count(&saved).expect("counted"),
        Count {
            matches: u32::try_from(bound).expect("small"),
            more: false
        },
        "exactly the bound is a count, not a floor"
    );
    put(&mut app, "receipt", bound, 1);
    assert_eq!(
        app.saved_search_count(&saved).expect("counted"),
        Count {
            matches: u32::try_from(bound).expect("small"),
            more: true
        },
        "past the bound the count says more"
    );
}

#[test]
fn a_search_whose_folder_is_gone_is_kept_but_not_counted() {
    // The shell draws no count for it rather than a zero that says nothing matches, and
    // running it says why instead of returning nothing.
    let scratch = Scratch::new("gone");
    let keys = Recording::default();
    let mut app = with_container(&scratch.0, &keys);
    let store = |app: &mut App, sql: &str| {
        app.account("work")
            .expect("account")
            .store
            .store
            .execute(sql, [])
            .expect("store");
    };
    store(
        &mut app,
        "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
         VALUES (2, 'filed', NULL, 'Filed', 1)",
    );
    put(&mut app, "receipt", 1, 1);
    let id = app
        .save_search("Filed", "receipt", Some("work"), Some(2))
        .expect("saved");
    let saved = app.saved(id).expect("listed");
    assert_eq!(
        app.saved_search_count(&saved).expect("counted"),
        Count {
            matches: 0,
            more: false
        }
    );
    store(&mut app, "DELETE FROM folder WHERE id = 2");
    assert!(
        app.saved_search_count(&saved).is_err(),
        "a search whose folder is gone was counted"
    );
    assert!(app.run_saved_search(id, 10).is_err());
    assert_eq!(
        app.saved_searches().expect("listed"),
        [saved],
        "a search whose folder is gone was dropped"
    );
}

#[test]
fn saving_and_counting_arm_nothing_on_the_wheel() {
    // D-130: a smart folder has no timer of its own. Its count is read on a refresh something
    // else caused, so a saved search adds no wakeup — and an installation with nothing else
    // to do still takes none.
    let scratch = Scratch::new("wheel");
    let keys = Recording::default();
    let mut app = App::new();
    app.container = Some(container::Container::open(&scratch.0, &keys).expect("container"));
    app.arm_periodic();
    assert_eq!(app.next_wake(), None, "an empty installation is armed");
    let id = app
        .save_search("Unread", "is:unread", None, None)
        .expect("saved");
    let saved = app.saved(id).expect("listed");
    app.saved_search_count(&saved).expect("counted");
    app.arm_periodic();
    assert_eq!(app.next_wake(), None, "a saved search armed a wakeup");

    let with_account = Scratch::new("wheel-account");
    let mut app = with_container(&with_account.0, &keys);
    app.arm_periodic();
    let armed = app.wheel.armed();
    let next = app.next_wake();
    for n in 0..5 {
        let id = app
            .save_search(&format!("search {n}"), "is:unread", Some("work"), None)
            .expect("saved");
        let saved = app.saved(id).expect("listed");
        app.saved_search_count(&saved).expect("counted");
    }
    app.arm_periodic();
    assert_eq!(app.wheel.armed(), armed, "saved searches added timers");
    assert_eq!(app.next_wake(), next, "saved searches moved the next fire");
}

#[test]
fn removing_an_account_takes_its_scoped_searches_and_leaves_the_rest() {
    // FR-4's erasure is by enumeration, and a search scoped to the account is the account's.
    let scratch = Scratch::new("forget");
    let keys = Recording::default();
    let mut app = with_container(&scratch.0, &keys);
    let everywhere = app
        .save_search("Everywhere", "is:unread", None, None)
        .expect("saved");
    app.save_search("Work", "is:unread", Some("work"), None)
        .expect("saved");
    let work = app.accounts["work"].id;
    app.container
        .as_mut()
        .expect("container")
        .forget_row(work)
        .expect("forgotten");
    let left: Vec<i64> = app
        .saved_searches()
        .expect("listed")
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(left, [everywhere]);
}

#[test]
fn a_search_is_kept_only_whole_and_only_where_it_can_be() {
    let scratch = Scratch::new("refused");
    let keys = Recording::default();
    let mut app = with_container(&scratch.0, &keys);
    assert!(app.save_search("  ", "is:unread", None, None).is_err());
    assert!(app.save_search("Unread", " ", None, None).is_err());
    assert!(
        app.save_search("Unread", "is:unread", Some("home"), None)
            .is_err()
    );
    assert!(
        app.save_search("Unread", "is:unread", None, Some(1))
            .is_err()
    );
    assert!(
        app.save_search("Unread", "is:unread", Some("work"), Some(9))
            .is_err()
    );
    assert!(
        app.edit_saved_search(42, "Unread", "is:unread", None, None)
            .is_err()
    );
    assert!(app.move_saved_search(42, 0).is_err());
    assert!(app.run_saved_search(42, 10).is_err());
    assert!(app.saved_searches().expect("listed").is_empty());

    // Scratch mode keeps nothing, and says so rather than keeping it until the process ends.
    let mut scratch_app = App::new();
    assert!(
        scratch_app
            .save_search("Unread", "is:unread", None, None)
            .is_err()
    );
    assert!(scratch_app.saved_searches().expect("listed").is_empty());
}
