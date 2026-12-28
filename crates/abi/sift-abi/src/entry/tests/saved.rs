use super::*;
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;

/// A credential store in memory: the container asks it for the installation secret, and a
/// test must not reach the developer's login keychain for one.
#[derive(Default)]
pub(super) struct InMemory(
    std::sync::Mutex<std::collections::BTreeMap<(u128, &'static str), String>>,
);

impl CredentialStore for InMemory {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.0
            .lock()
            .expect("items")
            .insert((account.as_u128(), item.name()), secret.to_owned());
        Ok(())
    }

    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.0
            .lock()
            .expect("items")
            .get(&(account.as_u128(), item.name()))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.0
            .lock()
            .expect("items")
            .remove(&(account.as_u128(), item.name()));
        Ok(())
    }
}

/// What a listing crossed: name, query, account, folder, matches, more, uncounted.
type Row = (String, String, u128, i64, u32, u8, u8);

fn saved(app: *mut SiftApp) -> (Vec<i64>, Vec<Row>) {
    let mut rows = SiftRows::<SiftSavedSearch<'static>>::empty();
    assert_eq!(
        unsafe { sift_saved_searches(app, &raw mut rows) },
        SiftStatus::Ok
    );
    let listed = unsafe { rows.as_slice() };
    (
        listed.iter().map(|s| s.id).collect(),
        listed
            .iter()
            .map(|s| {
                (
                    unsafe { s.name.as_str() }.unwrap_or_default().to_owned(),
                    unsafe { s.query.as_str() }.unwrap_or_default().to_owned(),
                    s.account.to_u128(),
                    s.folder,
                    s.matches,
                    s.more,
                    s.uncounted,
                )
            })
            .collect(),
    )
}

fn save(app: *mut SiftApp, name: &str, query: &str, account: SiftId, folder: i64) -> Option<i64> {
    let mut id = 0;
    let status = unsafe {
        sift_save_search(
            app,
            name.as_ptr(),
            name.len(),
            query.as_ptr(),
            query.len(),
            account,
            folder,
            &raw mut id,
        )
    };
    (status == SiftStatus::Ok).then_some(id)
}

/// One account, `mail`, registered in a container at `root` that keeps saved searches, with an
/// invoice in its inbox.
fn registered(app: *mut SiftApp, root: &std::path::Path) -> SiftId {
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        // Registered under the identity the account was added with, as a launch would have
        // it: the registry holds a scope to the accounts it lists.
        let mut opened =
            sift_app::container::Container::open(root, &InMemory::default()).expect("container");
        let identity = AccountId::from_u128(account.to_u128());
        opened
            .register_as(identity, "replayed", name)
            .expect("registered");
        session.app_mut().container = Some(opened);
        let account = session.app_mut().account(name).expect("open");
        let id = account.ids.next();
        let store = &account.store.store;
        store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                     VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                [],
            )
            .expect("folder");
        store
            .execute(
                "INSERT INTO message (id, fallback_digest, digest_rule_version,
                                      received_at_millis, sender, recipients, subject,
                                      provenance)
                     VALUES (?1, X'00', 1, 1, 'billing@example.test', 'me@example.test',
                             'Invoice', 'Delivered')",
                [id.to_bytes().to_vec()],
            )
            .expect("message");
        store
            .execute(
                "INSERT INTO message_location (message_id, folder_id) VALUES (?1, 1)",
                [id.to_bytes().to_vec()],
            )
            .expect("location");
    }
    account
}

#[test]
fn saved_searches_cross_with_their_scope_and_count_and_are_kept_in_the_registry() {
    // FR-44 across the boundary: what a shell draws as a smart folder, and the scope it hands
    // back to `sift_search` when one is selected.
    let root = scratch();
    let app = start(drop_it, ignored_root());
    // Scratch mode keeps nothing, and the boundary says so rather than listing a search that
    // the next launch will not have.
    assert_eq!(
        save(app, "Unread", "is:unread", SiftId::from_u128(0), 0),
        None
    );
    assert!(saved(app).0.is_empty());

    let name = "mail";
    let account = registered(app, &root);

    let everywhere = save(app, "Invoices", "invoice", SiftId::from_u128(0), 0).expect("saved");
    let inbox = save(app, "Inbox bills", "from:billing", account, 1).expect("saved");
    // A folder needs its account, and an account must be one the installation holds.
    assert_eq!(save(app, "x", "invoice", SiftId::from_u128(0), 1), None);
    assert_eq!(save(app, "x", "invoice", SiftId::from_u128(7), 0), None);
    assert_eq!(save(app, " ", "invoice", SiftId::from_u128(0), 0), None);

    // Listed as soon as it is kept, and uncounted until it has been counted (D-152).
    let (ids, rows) = saved(app);
    assert_eq!(ids, [everywhere, inbox]);
    assert!(
        rows.iter().all(|r| (r.4, r.5, r.6) == (0, 0, 1)),
        "{rows:?}"
    );
    refresh_counts(app);
    let (ids, rows) = saved(app);
    assert_eq!(ids, [everywhere, inbox]);
    assert_eq!(
        rows,
        [
            ("Invoices".into(), "invoice".into(), 0, 0, 1, 0, 0),
            (
                "Inbox bills".into(),
                "from:billing".into(),
                account.to_u128(),
                1,
                1,
                0,
                0
            ),
        ]
    );

    let (renamed, query) = ("Bills", "from:billing is:unread");
    assert_eq!(
        unsafe {
            sift_edit_saved_search(
                app,
                inbox,
                renamed.as_ptr(),
                renamed.len(),
                query.as_ptr(),
                query.len(),
                account,
                0,
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(
        unsafe { sift_move_saved_search(app, inbox, 0) },
        SiftStatus::Ok
    );
    let (_, rows) = saved(app);
    assert_eq!(
        rows[0].6, 1,
        "the old query's count crossed as the new one's"
    );
    assert_eq!((rows[1].4, rows[1].6), (1, 0), "the other lost its count");
    refresh_counts(app);
    let (ids, rows) = saved(app);
    assert_eq!(ids, [inbox, everywhere], "the move did not cross");
    assert_eq!(
        rows[0],
        (renamed.into(), query.into(), account.to_u128(), 0, 1, 0, 0),
        "the edit did not cross"
    );

    assert_eq!(
        unsafe { sift_remove_saved_search(app, everywhere) },
        SiftStatus::Ok
    );
    assert_eq!(saved(app).0, [inbox]);

    // A smart folder whose folder is gone is listed, but uncounted: the shell draws no count
    // rather than a zero that says nothing matches.
    {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let account = session.app_mut().account(name).expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                     VALUES (2, 'Filed', NULL, 'Filed', 1)",
                [],
            )
            .expect("folder");
    }
    let filed = save(app, "Filed", "invoice", account, 2).expect("saved");
    {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let account = session.app_mut().account(name).expect("open");
        account
            .store
            .store
            .execute("DELETE FROM folder WHERE id = 2", [])
            .expect("removed");
    }
    refresh_counts(app);
    let (ids, rows) = saved(app);
    assert_eq!(ids, [inbox, filed]);
    assert_eq!(
        rows[1],
        (
            "Filed".into(),
            "invoice".into(),
            account.to_u128(),
            2,
            0,
            0,
            1
        ),
        "a smart folder whose folder is gone crossed with a count"
    );
    assert_eq!(
        rows[0].6, 0,
        "a countable smart folder crossed as uncounted"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_smart_folder_a_store_refused_to_count_keeps_its_count_and_one_whose_folder_is_gone_has_none() {
    // D-152: what could not be read keeps its last value, and the answer says something could
    // not. A folder that is gone was read well enough: there is nothing left to count.
    let root = scratch();
    let app = start(run_inline, ignored_root());
    let account = registered(app, &root);
    let invoices = save(app, "Invoices", "is:unread", account, 0).expect("saved");
    let inbox = save(app, "Inbox", "is:unread", account, 1).expect("saved");
    let refresh = || {
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let mut ticket = 0;
        assert_eq!(
            unsafe {
                sift_request_saved_search_counts(
                    app,
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            },
            SiftStatus::Ok
        );
        settle(app);
        answers.wait(ticket).status
    };
    let store = |statement: &str| {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let account = session.app_mut().account("mail").expect("open");
        account
            .store
            .store
            .execute_batch(statement)
            .expect("changed");
    };
    // Each by identity: how many it matches, and whether it has no count.
    let counts = || {
        let (ids, rows) = saved(app);
        assert_eq!(ids, [invoices, inbox]);
        [(rows[0].4, rows[0].6), (rows[1].4, rows[1].6)]
    };

    store("ALTER TABLE message RENAME TO away");
    assert_eq!(refresh(), SiftStatus::Failed);
    assert_eq!(
        counts(),
        [(0, 1), (0, 1)],
        "never counted, so nothing to keep"
    );
    store("ALTER TABLE away RENAME TO message");
    assert_eq!(refresh(), SiftStatus::Ok);
    assert_eq!(counts(), [(1, 0), (1, 0)]);

    // The folder's own rows can be read and the mail cannot, so both searches are refused.
    store("ALTER TABLE message RENAME TO away");
    assert_eq!(refresh(), SiftStatus::Failed);
    assert_eq!(counts(), [(1, 0), (1, 0)], "a refusal took a count away");

    // One is refused and the other's folder is gone, in one refresh.
    store("UPDATE folder SET retired = 1 WHERE id = 1");
    assert_eq!(refresh(), SiftStatus::Failed);
    assert_eq!(counts(), [(1, 0), (0, 1)]);
    store("ALTER TABLE away RENAME TO message");
    assert_eq!(
        refresh(),
        SiftStatus::Ok,
        "a folder that is gone is not a failure"
    );
    assert_eq!(counts(), [(1, 0), (0, 1)]);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
