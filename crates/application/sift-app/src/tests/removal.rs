//! #430 — a removal the credential store or the registry refused: the account stays, and so
//! does everybody else's.

use super::*;
use sift_credentials::store::{Item, StoreError};

/// [`Keys`], shared across launches, refusing to delete the items named in `refusing` — a
/// keychain that is locked, or that turned the deletion down.
#[derive(Clone, Default)]
struct RefusesDeletes {
    keys: std::sync::Arc<Keys>,
    refusing: std::sync::Arc<std::sync::Mutex<Vec<Item>>>,
}

impl RefusesDeletes {
    fn refuse(&self, items: &[Item]) {
        *self.refusing.lock().expect("refusing") = items.to_vec();
    }

    fn held(&self, id: AccountId) -> Vec<Item> {
        Item::ALL
            .iter()
            .copied()
            .filter(|item| self.keys.read(id, *item).is_ok())
            .collect()
    }
}

impl sift_credentials::store::CredentialStore for RefusesDeletes {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.keys.write(account, item, secret)
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.keys.read(account, item)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        if self.refusing.lock().expect("refusing").contains(&item) {
            return Err(StoreError::Unavailable("refused".into()));
        }
        self.keys.delete(account, item)
    }
}

/// An installation holding `home`, a password account, and `other`, the recorded corpus.
struct Two {
    // Declared first so it drops last, after the container that holds its registry open.
    app: App,
    store: RefusesDeletes,
    home: AccountId,
    scratch: Scratch,
}

fn open(root: &std::path::Path, store: &RefusesDeletes) -> App {
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(store.clone()));
    app.broker =
        sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(store.clone())));
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    app.open_container(root).expect("container");
    app
}

impl Two {
    fn new(tag: &str) -> Self {
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-removal-{tag}-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&scratch.0);
        let store = RefusesDeletes::default();
        let mut app = open(&scratch.0, &store);
        let kind = crate::authorize::password_kinds()
            .next()
            .expect("the register has a kind added by password")
            .kind;
        let home = app
            .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect("added");
        app.add_replayed_account("other").expect("added");
        app.sync("home", 5).expect("synced");
        app.sync("other", 5).expect("synced");
        Self {
            app,
            store,
            home,
            scratch,
        }
    }

    /// Quit, and open the installation again.
    fn relaunch(self) -> Self {
        let Self {
            app,
            store,
            home,
            scratch,
        } = self;
        drop(app);
        Self {
            app: open(&scratch.0, &store),
            store,
            home,
            scratch,
        }
    }

    fn files(&self) -> Vec<String> {
        let stem = format!("{}", self.home);
        std::fs::read_dir(&self.scratch.0)
            .expect("readable")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(&stem))
            .collect()
    }

    /// FR-4's proof: nothing anywhere names the account, and the other one is untouched.
    fn assert_erased(&self) {
        assert_eq!(self.app.account_names(), ["other"]);
        let registered = self.app.container.as_ref().expect("open").accounts();
        assert!(
            registered
                .expect("registry")
                .iter()
                .all(|a| a.id != self.home),
            "the registry still lists it"
        );
        assert_eq!(self.files(), Vec::<String>::new());
        assert_eq!(self.store.held(self.home), []);
    }
}

/// The items that seal the account's files, which go last.
const KEYS: [Item; 2] = [Item::RetiringDatabaseKey, Item::DatabaseKey];

fn mail_in(app: &mut App, name: &str) -> usize {
    crate::list_messages(app.account(name).expect("listed"))
        .expect("readable")
        .len()
}

#[test]
fn a_removal_the_store_refused_leaves_the_account_listed_and_can_be_asked_for_again() {
    for item in Item::ALL {
        let mut two = Two::new(&format!("retry-{}", item.name()));
        let held = mail_in(&mut two.app, "home");
        two.store.refuse(&[*item]);
        let why = two.app.forget_account("home").expect_err("refused");
        assert!(why.contains("refused"), "{why}");
        assert_eq!(two.app.account_names(), ["home", "other"], "{item:?}");
        assert_eq!(
            mail_in(&mut two.app, "home"),
            held,
            "{item:?} lost its mail"
        );
        assert!(!KEYS.contains(item) || two.store.held(two.home).contains(&Item::DatabaseKey));

        two.store.refuse(&[]);
        let forgotten = two.app.forget_account("home").expect("removed");
        assert_eq!(forgotten.id, two.home);
        two.assert_erased();
        two.relaunch().assert_erased();
    }
}

#[test]
fn a_quit_after_any_refused_deletion_never_costs_the_other_accounts() {
    // The order the items are deleted in decides what the next launch finds. A key deleted
    // before a refusal was minted again there, could not open the old files, and refused the
    // whole installation.
    for item in Item::ALL {
        let mut two = Two::new(&format!("quit-{}", item.name()));
        two.store.refuse(&[*item]);
        two.app.forget_account("home").expect_err("refused");
        two.store.refuse(&[]);
        let mut two = two.relaunch();
        if KEYS.contains(item) {
            // Its keys had begun to go, so the launch finished what was asked.
            two.assert_erased();
        } else {
            assert_eq!(two.app.account_names(), ["home", "other"], "{item:?}");
            assert!(mail_in(&mut two.app, "home") > 0, "{item:?} lost its mail");
        }
    }
}

#[test]
fn a_launch_that_is_refused_too_opens_everything_and_asks_again_at_the_next() {
    // Mid-rotation, so there are two keys: the first goes, the second is refused, and pages
    // under the first can never be read again.
    let two = Two::new("launch-refused");
    container::begin_account_key_rotation(&two.store, two.home).expect("rotating");
    let mut two = two.relaunch();
    assert!(
        two.store
            .held(two.home)
            .contains(&Item::RetiringDatabaseKey),
        "no page is under the retiring key, so this proves nothing"
    );
    two.store.refuse(&[Item::DatabaseKey]);
    two.app.forget_account("home").expect_err("refused");
    assert_eq!(two.store.held(two.home), [Item::DatabaseKey]);

    let mut two = two.relaunch();
    assert_eq!(two.app.account_names(), ["home", "other"]);
    assert_eq!(mail_in(&mut two.app, "home"), 0);
    assert!(mail_in(&mut two.app, "other") > 0);

    two.store.refuse(&[]);
    two.relaunch().assert_erased();
}

#[test]
fn a_removal_the_registry_refused_leaves_the_account_listed_and_can_be_asked_for_again() {
    for (step, erased) in [
        // Recording the removal, before any key goes; and the rows, after everything has.
        ("UPDATE OF removing", false),
        ("DELETE", true),
    ] {
        let mut two = Two::new(&format!("registry-{erased}"));
        let run = |app: &App, sql: &str| {
            let container = app.container.as_ref().expect("open");
            container.run_for_test(sql);
        };
        run(
            &two.app,
            &format!(
                "CREATE TEMP TRIGGER refuses BEFORE {step} ON main.account
                 BEGIN SELECT RAISE(ABORT, 'refused'); END"
            ),
        );
        two.app.forget_account("home").expect_err("refused");
        assert_eq!(two.app.account_names(), ["home", "other"], "{step}");
        assert_eq!(two.store.held(two.home).is_empty(), erased, "{step}");
        assert!(mail_in(&mut two.app, "home") > 0, "{step}");

        run(&two.app, "DROP TRIGGER refuses");
        two.app.forget_account("home").expect("removed");
        two.assert_erased();
        two.relaunch().assert_erased();
    }
}

#[test]
fn a_refused_removal_puts_the_account_back_on_the_wheel_with_its_allowances() {
    let mut two = Two::new("wheel");
    two.app.forget_account("other").expect("removed");
    two.app
        .account("home")
        .expect("open")
        .store
        .store
        .execute(
            "INSERT INTO sender_allowlist (attested_origin, allowed_at_millis)
             VALUES ('signer.test', 1)",
            [],
        )
        .expect("allowed");
    two.store.refuse(&[Item::Password]);
    let forgetting = two.app.begin_forget("home").expect("begun");
    assert_eq!(two.app.next_wake(), None, "the wheel still names it");
    assert!(two.app.resources.allowances().is_empty());
    App::complete_forget_held(&mut two.app, forgetting).expect_err("refused");
    assert!(two.app.next_wake().is_some(), "nothing polls it any more");
    assert_eq!(
        two.app.resources.allowances(),
        [("home".to_owned(), "signer.test".to_owned())]
    );
}

#[test]
fn an_account_being_removed_keeps_its_name() {
    let mut two = Two::new("name");
    two.store.refuse(&[Item::Password]);
    let forgetting = two.app.begin_forget("home").expect("begun");
    assert_eq!(two.app.account_names(), ["other"]);
    two.app
        .add_replayed_account("home")
        .expect_err("the name may be needed again");
    two.app
        .begin_forget("home")
        .expect_err("it is already being removed");
    App::complete_forget_held(&mut two.app, forgetting).expect_err("refused");
    assert_eq!(two.app.account("home").expect("listed").id, two.home);
}

#[test]
fn an_adapter_out_across_a_refused_removal_is_neither_lost_nor_doubled() {
    // Given back while the account is being removed, and after it is listed again.
    for returned_first in [true, false] {
        let mut two = Two::new(&format!("adapter-{returned_first}"));
        two.store.refuse(&[Item::Password]);
        let (id, adapter) = two.app.lend("home").expect("lent");
        let forgetting = two.app.begin_forget("home").expect("begun");
        let mut out = Some(adapter);
        if returned_first {
            two.app.give_back(id, out.take().expect("out"));
        }
        App::complete_forget_held(&mut two.app, forgetting).expect_err("refused");
        if let Some(adapter) = out {
            // Still out: nothing else may open a second conversation meanwhile.
            assert!(two.app.lend("home").is_err(), "lent twice");
            assert!(two.app.reconnect("home").is_err(), "reconnected around it");
            two.app.give_back(id, adapter);
        }
        let account = two.app.account("home").expect("listed");
        assert!(!account.lent, "busy for ever");
        assert!(account.adapter.is_some(), "its adapter was dropped");
    }
}

/// What the account's own store says it can do.
fn stored_capabilities(account: &OpenAccount) -> Vec<u8> {
    account
        .store
        .store
        .query_row("SELECT capabilities FROM account", [], |r| r.get(0))
        .expect("read")
}

#[test]
fn what_an_adapter_declares_is_written_only_once_the_account_is_listed_again() {
    // Returned by a sync or a flush, and rebuilt by a reconnect.
    for reconnected in [false, true] {
        let mut two = Two::new(&format!("declared-{reconnected}"));
        if reconnected {
            two = two.relaunch();
        }
        two.store.refuse(&[Item::Password]);
        let account = two.app.account("home").expect("open");
        // Unlike what the adapter declares, so there is something to write.
        account.capabilities = Capabilities::undeclared();
        account
            .store
            .store
            .execute("UPDATE account SET capabilities = X'00'", [])
            .expect("staled");

        let forgetting = if reconnected {
            let mut held = RemovedWhileLent {
                app: two.app,
                forgetting: None,
            };
            let _ = App::reconnect_held(&mut held, "home").expect("reachable");
            two.app = held.app;
            held.forgetting.expect("removed while it was out")
        } else {
            let (id, adapter) = two.app.lend("home").expect("lent");
            let forgetting = two.app.begin_forget("home").expect("begun");
            two.app.give_back(id, adapter);
            forgetting
        };
        let leaving = two.app.leaving.get("home").expect("being removed");
        assert!(leaving.adapter.is_some() && !leaving.lent);
        assert_eq!(stored_capabilities(leaving), [0], "written while leaving");

        App::complete_forget_held(&mut two.app, forgetting).expect_err("refused");
        let account = two.app.account("home").expect("listed");
        let declares = account.adapter.as_ref().expect("returned").capabilities();
        assert_eq!(
            stored_capabilities(account),
            declares.encode().into_bytes(),
            "never made up"
        );
    }
}

/// The application, with `home`'s removal begun in the gap after the step that lends it.
struct RemovedWhileLent {
    app: App,
    forgetting: Option<Forgetting>,
}

impl Locked for RemovedWhileLent {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        let r = step(&mut self.app);
        if self.forgetting.is_none() && self.app.account("home").is_ok_and(|a| a.lent) {
            self.forgetting = Some(self.app.begin_forget("home").expect("begun"));
        }
        Some(r)
    }
}

#[test]
fn a_reconnect_out_across_a_refused_removal_gives_the_account_up() {
    let mut two = Two::new("reconnect").relaunch();
    assert!(two.app.account("home").expect("open").adapter.is_none());
    two.store.refuse(&[Item::Password]);
    let mut held = RemovedWhileLent {
        app: two.app,
        forgetting: None,
    };
    let reached = App::reconnect_held(&mut held, "home").expect("reachable");
    assert!(reached.is_ok(), "its answer had nowhere to go");
    let forgetting = held.forgetting.take().expect("removed while it was out");
    App::complete_forget_held(&mut held.app, forgetting).expect_err("refused");
    let account = held.app.account("home").expect("listed");
    assert!(!account.lent && account.adapter.is_some());
}

#[test]
fn a_flush_answered_while_the_account_is_being_removed_is_settled() {
    let mut two = Two::new("flush");
    two.app.set_writes_enabled("home", true).expect("allowed");
    let message =
        crate::list_messages(two.app.account("home").expect("open")).expect("readable")[0].0;
    two.app
        .enqueue_intent(
            "home",
            message,
            &sift_mutations::intent::Intent::Flag,
            1,
            two.app.clock.wall_millis(),
        )
        .expect("queued");
    two.store.refuse(&[Item::Password]);

    let mut held = RemovedWhileLent {
        app: two.app,
        forgetting: None,
    };
    let flushed = App::flush_held(&mut held, "home").expect("the answer was kept");
    assert_eq!(flushed.report.issued, 1, "{flushed:?}");
    let forgetting = held.forgetting.take().expect("removed while it was out");
    App::complete_forget_held(&mut held.app, forgetting).expect_err("refused");

    let account = held.app.account("home").expect("listed");
    assert!(account.queue.is_empty(), "left marked as sent");
    assert!(!account.lent && account.adapter.is_some());
    let rows: i64 = account
        .store
        .journal
        .query_row("SELECT COUNT(*) FROM intent", [], |r| r.get(0))
        .expect("counted");
    assert_eq!(rows, 0, "the next launch would send it again");
}
