use super::*;

#[test]
fn the_account_list_names_what_a_shell_must_name_to_reach_it() {
    let app = start(drop_it, ignored_root());
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );

    let mut rows = SiftRows::<SiftAccount<'static>>::empty();
    assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
    let listed = unsafe { rows.as_slice() };
    assert_eq!(
        listed.len(),
        1,
        "one account was added and one should be listed"
    );

    let row = &listed[0];
    assert_eq!(unsafe { row.name.as_str() }, Some(name));
    assert_eq!(
        row.id.bytes, id.bytes,
        "the listed identity must be the one adding it handed back, or an observation \
         anchored on it would watch a different account"
    );
    assert_eq!(
        row.writes_enabled, 0,
        "an account is added watching and nothing else"
    );
    assert_eq!(row.held, 0, "nothing has been queued yet");

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn the_selections_tags_and_the_accounts_tags_cross_the_boundary_by_name() {
    // #312: Remove Tag chooses from what the selection carries, and Add Tag offers what the
    // account already uses.
    let app = start(drop_it, ignored_root());
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    let message = sift_foundation::identity::LocalId::from_u128(41);
    // As ingest stores a tag name: isolated for display.
    let stored = |name: &str| {
        sift_foundation::normalize::for_display(name)
            .as_str()
            .to_owned()
    };
    {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let account = session.app_mut().account(name).expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                [],
            )
            .expect("folder");
        sift_app::insert_message(account, message, "tagged", 100).expect("insert");
        let other = sift_foundation::identity::LocalId::from_u128(42);
        sift_app::insert_message(account, other, "also tagged", 200).expect("insert");
        let store = &account.store.store;
        for (on, tag) in [(message, "Receipts"), (other, "travel")] {
            store
                .execute(
                    "INSERT OR IGNORE INTO tag (name) VALUES (?1)",
                    [stored(tag)],
                )
                .expect("tag");
            store
                .execute(
                    "INSERT INTO message_tag (message_id, tag_id)
                     SELECT ?1, id FROM tag WHERE name = ?2",
                    (on.to_bytes().to_vec(), stored(tag)),
                )
                .expect("message tag");
        }
    }
    let read = |rows: &SiftRows<'static, SiftTag<'static>>| -> Vec<(String, String)> {
        unsafe { rows.as_slice() }
            .iter()
            .map(|t| {
                (
                    unsafe { t.name.as_str() }.unwrap_or_default().to_owned(),
                    unsafe { t.value.as_str() }.unwrap_or_default().to_owned(),
                )
            })
            .collect()
    };
    let tag = |value: &str| (format!("\u{2068}{value}\u{2069}"), value.to_owned());

    let selected = SiftId::from_u128(message.as_u128());
    assert_eq!(
        unsafe { sift_select(app, &raw const selected, 1) },
        SiftStatus::Ok
    );
    let mut rows = SiftRows::<SiftTag<'static>>::empty();
    assert_eq!(
        unsafe { sift_selection_tags(app, &raw mut rows) },
        SiftStatus::Ok
    );
    assert_eq!(read(&rows), [tag("Receipts")]);

    let mut rows = SiftRows::<SiftTag<'static>>::empty();
    assert_eq!(
        unsafe { sift_account_tags(app, id, &raw mut rows) },
        SiftStatus::Failed,
        "tags nobody has read yet were answered as none (D-152)"
    );
    refresh_counts(app);
    assert_eq!(
        unsafe { sift_account_tags(app, id, &raw mut rows) },
        SiftStatus::Ok
    );
    assert_eq!(read(&rows), [tag("Receipts"), tag("travel")]);

    // An account nobody added has no tags to list.
    let mut none = SiftRows::<SiftTag<'static>>::empty();
    assert_ne!(
        unsafe { sift_account_tags(app, SiftId::from_u128(7), &raw mut none) },
        SiftStatus::Ok
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn an_accounts_folders_cross_the_boundary_and_scope_what_takes_one() {
    // #196: sync discovered folders and nothing listed them back, so no shell could move
    // to one, step between them, or narrow a search to one.
    let app = start(drop_it, ignored_root());
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let store = &session.app_mut().account(name).expect("open").store.store;
        for (folder, remote, role, display, retired) in [
            (1, "INBOX", Some("Inbox"), "Inbox", 0),
            (2, "Projects", None, "Projects", 0),
            (3, "Old", None, "Old", 1),
        ] {
            store
                .execute(
                    "INSERT INTO folder (id, remote_id, special_use, display_name, watched,
                                             retired)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (folder, remote, role, display, folder == 1, retired),
                )
                .expect("folder");
        }
        // #285: nested beneath Projects, so the tree crosses too.
        store
            .execute(
                "INSERT INTO folder (id, remote_id, display_name, parent_id)
                     VALUES (4, 'Sub', 'Sub', 2)",
                [],
            )
            .expect("nested");
    }

    let mut rows = SiftRows::<SiftFolder<'static>>::empty();
    // D-152: not read yet is an answer of its own, so a shell keeps what it last drew. It is
    // never an account with no folders.
    assert_eq!(
        unsafe { sift_folders(app, id, &raw mut rows) },
        SiftStatus::Failed
    );
    refresh_counts(app);
    assert_eq!(
        unsafe { sift_folders(app, id, &raw mut rows) },
        SiftStatus::Ok
    );
    let listed: Vec<(i64, String, String, u8, u32, i64)> = unsafe { rows.as_slice() }
        .iter()
        .map(|f| {
            (
                f.id,
                unsafe { f.name.as_str() }.unwrap_or_default().to_owned(),
                unsafe { f.role.as_str() }.unwrap_or_default().to_owned(),
                f.watched,
                f.depth,
                f.parent,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (1, "Inbox".to_owned(), "Inbox".to_owned(), 1, 0, 0),
            (2, "Projects".to_owned(), String::new(), 0, 0, 0),
            (4, "Sub".to_owned(), String::new(), 0, 1, 2),
        ],
        "the retired folder is listed, or a role, the watched flag or the tree did not cross"
    );
    // An account nobody added has no folders to list.
    let mut none = SiftRows::<SiftFolder<'static>>::empty();
    assert_ne!(
        unsafe { sift_folders(app, SiftId::from_u128(7), &raw mut none) },
        SiftStatus::Ok
    );

    // A folder scope needs the account it belongs to, and must be one of its folders.
    let query = "anything";
    let search = |account: SiftId, folder: i64| {
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
            more: 0,
            next: SiftSearchCursor::of(None),
        };
        unsafe {
            sift_search(
                app,
                query.as_ptr(),
                query.len(),
                account,
                folder,
                20,
                &raw mut found,
            )
        }
    };
    assert_eq!(search(id, 2), SiftStatus::Ok);
    assert_ne!(search(SiftId::from_u128(0), 2), SiftStatus::Ok);
    assert_ne!(
        search(id, 3),
        SiftStatus::Ok,
        "a retired folder is no scope"
    );
    let mut observation = SiftObservation::NONE;
    assert_ne!(
        unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                2,
                50,
                noop_rows,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok,
        "a folder under the unified anchor means nothing"
    );
    assert_eq!(
        unsafe {
            sift_observe_messages(
                app,
                id,
                2,
                50,
                noop_rows,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_sign_in_to_a_mailbox_already_configured_names_the_other_account() {
    let app = start(drop_it, ignored_root());
    let same = |label: &str| {
        let mut out = SiftStr::new("");
        let status = unsafe { sift_same_mailbox(app, label.as_ptr(), label.len(), &raw mut out) };
        (
            status,
            unsafe { out.as_str() }.unwrap_or_default().to_owned(),
        )
    };
    // Two sign-ins over the recorded corpus, whose profile names one mailbox — the path
    // `sift_request_authorization` takes once the token exchange is done. On a job's
    // thread, because adding one asks its provider for the mailbox's address.
    let layer = unsafe { layer(app) }.expect("a layer");
    as_a_job(|| {
        let mut session = layer.session.lock().expect("the session");
        // The kind the corpus is recorded from: the register's first.
        let kind = sift_app::authorize::offered(|_| true)
            .next()
            .expect("a kind")
            .kind;
        for name in ["work", "work again"] {
            session
                .app_mut()
                .add_provider_account(name, kind, sift_app::authorize::replayed())
                .expect("added");
        }
    });
    assert_eq!(same("work again"), (SiftStatus::Ok, "work".to_owned()));

    // The recorded corpus added as itself is not a sign-in, and says nothing.
    let name = "fixtures";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    assert_eq!(same("fixtures"), (SiftStatus::Ok, String::new()));
    assert_ne!(same("nobody").0, SiftStatus::Ok, "no such account");
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn an_account_that_was_never_added_is_not_listed() {
    let app = start(drop_it, ignored_root());
    let mut rows = SiftRows::<SiftAccount<'static>>::empty();
    assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
    assert_eq!(
        unsafe { rows.as_slice() }.len(),
        0,
        "the account-less state is what makes the add-account flow the right first screen"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// Every account the layer lists, copied out of the borrowed rows.
pub(super) fn listed(app: *mut SiftApp) -> Vec<(String, u128, u32, u32)> {
    let mut rows = SiftRows::<SiftAccount<'static>>::empty();
    assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
    unsafe { rows.as_slice() }
        .iter()
        .map(|r| {
            (
                unsafe { r.name.as_str() }.unwrap_or_default().to_owned(),
                r.id.to_u128(),
                r.held,
                r.queued,
            )
        })
        .collect()
}

pub(super) fn annunciator(app: *mut SiftApp) -> SiftAnnunciator {
    let mut out = SiftAnnunciator {
        condition: SiftCondition::HEALTHY,
        accounts: 0,
        asks_something_of_the_user: 0,
        reaches_the_user_without_a_window: 0,
        attention: SIFT_ACCOUNT_ATTENTION_NONE,
        offers_pause: 0,
        offers_resume: 0,
    };
    assert_eq!(
        unsafe { sift_annunciator(app, &raw mut out) },
        SiftStatus::Ok
    );
    out
}

/// FR-4's acceptance, driven through the boundary a shell uses: after removal there is no
/// file naming the account, no sidebar row, no annunciator contribution, no live
/// observation, and nothing a later sync can bring back.
///
/// The credential half is proved against a store a test can read, in `sift-app`'s container
/// tests; this layer runs without one, because reaching the login keychain would prompt.
#[test]
fn a_removed_account_is_gone_from_every_surface_and_from_the_disk() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let other = "other";
    let mut kept = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, other.as_ptr(), other.len(), &raw mut kept) },
        SiftStatus::Ok
    );

    // Triage that has not reached the provider: what the confirmation must state first.
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    let before = listed(app);
    let (_, mail, held, queued) = before
        .iter()
        .find(|(name, ..)| name == "mail")
        .cloned()
        .expect("the account is listed");
    assert_eq!(
        (held, queued),
        (1, 1),
        "the pending gesture is not reported"
    );
    assert_ne!(
        annunciator(app).condition,
        SiftCondition::HEALTHY,
        "a watched account holding triage draws a condition"
    );

    let mut observation = SiftObservation::NONE;
    assert_eq!(
        unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(mail),
                0,
                50,
                noop_rows,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok
    );

    let root = {
        let layer = unsafe { layer(app) }.expect("a live layer");
        let session = layer.session.lock().expect("session");
        session.app().root.clone().expect("a scratch root")
    };
    let naming = || -> Vec<String> {
        let stem = format!("{}", sift_foundation::identity::AccountId::from_u128(mail));
        std::fs::read_dir(&root)
            .expect("readable")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(&stem))
            .collect()
    };
    assert!(!naming().is_empty(), "the account wrote nothing to remove");

    assert_eq!(forget(app, mail), SiftStatus::Ok);
    settle(app);

    assert!(naming().is_empty(), "files survived: {:?}", naming());
    let after = listed(app);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].0, other, "the other account went with it");
    assert_eq!(unsafe { sift_account_count(app) }, 1);
    assert_eq!(
        annunciator(app).condition,
        SiftCondition::HEALTHY,
        "a removed account still contributes to the annunciator"
    );
    assert_eq!(
        unsafe { sift_cancel_observation(app, observation) },
        SiftStatus::Failed,
        "an observation anchored on the removed account is still live"
    );

    // A sync asked for by the old label afterwards — a queued one, say — finds nothing to
    // sync and brings nothing back.
    sync_and_settle(app, "mail");
    assert_eq!(unsafe { sift_account_count(app) }, 1);
    assert!(
        naming().is_empty(),
        "a later sync recreated the account's files"
    );

    // The identity is spent. A second removal is a refusal rather than an erasure of
    // something else.
    assert_eq!(forget(app, mail), SiftStatus::Failed);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A flush against the recorded corpus, before and after the posture is changed.
///
/// The corpus is a real adapter over recorded exchanges, so this drives the same path a
/// real mailbox does — including the one step an account that is only watched skips.
#[test]
fn a_watched_account_issues_nothing_and_says_how_much_it_is_holding() {
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let message = hostile_message(app);

    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

    // #262: asked, not made — the flush runs on the worker and is answered on the hop.
    let flushes: &'static Flushes = Box::leak(Box::default());
    let ticket = ask_flush(app, name, flushes);
    settle(app);
    let answered = flushes.take(ticket).expect("the flush was answered");
    assert_eq!(answered.status, SiftStatus::Ok);
    let flushed = answered
        .flush
        .expect("an answer with Ok carries its counts");
    assert_eq!(
        flushed.authorized, 0,
        "an account is added watching, so the one step that cannot be taken back is the \
         one step it does not take"
    );
    assert_eq!(
        flushed.issued, 0,
        "nothing may leave an unauthorized account"
    );
    assert_eq!(
        flushed.held, 1,
        "the intent is durably recorded and held, and the count is what makes that \
         checkable rather than something a user is told"
    );

    assert_eq!(
        unsafe { sift_set_writes_enabled(app, name.as_ptr(), name.len(), 1) },
        SiftStatus::Ok
    );
    let mut rows = SiftRows::<SiftAccount<'static>>::empty();
    assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
    assert_eq!(
        unsafe { rows.as_slice() }[0].writes_enabled,
        1,
        "the posture the list reports is the one that was just set"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

fn no_undoable() -> SiftUndoable<'static> {
    SiftUndoable {
        messages: 0,
        timed: 0,
        remaining_millis: 0,
        intent: SiftStr::new(""),
        junk_reporting: SiftJunkReporting(u32::MAX),
    }
}

#[test]
fn the_junk_reporting_capability_crosses_for_the_selection_and_the_undo_record() {
    // D-40 (#313): a shell words the junk affordance from the declared capability, so the
    // value has to cross — for the selection the menu is drawn over, and for the gesture the
    // undo bar describes after the selection has moved on.
    let app = start(run_inline, ignored_root());
    let mut junk = SiftJunkReporting(u32::MAX);
    assert_eq!(
        unsafe { sift_selection_junk_reporting(app, &raw mut junk) },
        SiftStatus::Ok
    );
    assert_eq!(junk, SiftJunkReporting::NONE, "nothing is selected");

    let message = hostile_message(app);
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(
        unsafe { sift_selection_junk_reporting(app, &raw mut junk) },
        SiftStatus::Ok
    );
    assert_eq!(
        junk,
        SiftJunkReporting::NATIVE_REPORT,
        "the replayed account files a native report"
    );

    assert_eq!(do_action(app, "message.report-junk"), SiftStatus::Ok);
    assert_eq!(
        unsafe { sift_select(app, core::ptr::null(), 0) },
        SiftStatus::Ok
    );
    let mut undoable = no_undoable();
    assert_eq!(
        unsafe { sift_undoable(app, &raw mut undoable) },
        SiftStatus::Ok
    );
    assert_eq!(unsafe { undoable.intent.as_str() }, Some("report-junk"));
    assert_eq!(
        undoable.junk_reporting,
        SiftJunkReporting::NATIVE_REPORT,
        "the record keeps what the gesture's accounts declared, not the empty selection now"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_folder_move_only_account_crosses_as_a_move_and_wins_a_mixed_selection() {
    // D-40, D-99 (#313): an account that can only move to its junk folder crosses as
    // FOLDER_MOVE_ONLY, so a shell words its junk pair as a move; and a selection spanning it
    // and an account that reports natively is the intersection, which is the move too.
    let app = start(run_inline, ignored_root());
    let reports = hostile_message(app);

    // A second account over the same corpus, declaring only a folder move. No adapter in this
    // build declares that value, so it is set on the open account's declared set — the one
    // the selection's capabilities are read from.
    let name = "moves";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, name);
    {
        let layer = unsafe { layer(app) }.expect("a live layer");
        let mut session = layer.session.lock().expect("session");
        session
            .app_mut()
            .account(name)
            .expect("open")
            .capabilities
            .junk_reporting = sift_provider::capability::JunkReporting::FolderMoveOnly;
    }
    let mut ends = Ends {
        oldest_at: u64::MAX,
        oldest: 0,
        newest_at: 0,
        newest: 0,
    };
    let mut observation = SiftObservation::NONE;
    assert_eq!(
        unsafe {
            sift_observe_messages(
                app,
                account,
                0,
                50,
                keep_ends,
                (&raw mut ends).cast::<c_void>(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok
    );
    settle(app);
    let _ = unsafe { sift_cancel_observation(app, observation) };
    assert_ne!(ends.oldest_at, u64::MAX, "the account delivered no rows");
    let moves = SiftId::from_u128(ends.oldest);
    assert_ne!(moves.bytes, reports.bytes, "two accounts, two messages");

    let junk_over = |selection: &[SiftId]| {
        assert_eq!(
            unsafe { sift_select(app, selection.as_ptr(), selection.len()) },
            SiftStatus::Ok
        );
        let mut junk = SiftJunkReporting(u32::MAX);
        assert_eq!(
            unsafe { sift_selection_junk_reporting(app, &raw mut junk) },
            SiftStatus::Ok
        );
        junk
    };
    assert_eq!(
        junk_over(&[moves]),
        SiftJunkReporting::FOLDER_MOVE_ONLY,
        "an account that only moves is worded as a move, never as a report (FR-39)"
    );
    assert_eq!(
        junk_over(&[reports]),
        SiftJunkReporting::NATIVE_REPORT,
        "the other account still reports"
    );
    assert_eq!(
        junk_over(&[reports, moves]),
        SiftJunkReporting::FOLDER_MOVE_ONLY,
        "a selection spanning both is the intersection, which is the move"
    );

    assert_eq!(do_action(app, "message.report-junk"), SiftStatus::Ok);
    assert_eq!(
        unsafe { sift_select(app, core::ptr::null(), 0) },
        SiftStatus::Ok
    );
    let mut undoable = no_undoable();
    assert_eq!(
        unsafe { sift_undoable(app, &raw mut undoable) },
        SiftStatus::Ok
    );
    assert_eq!(undoable.messages, 2, "the gesture covered both messages");
    assert_eq!(
        undoable.junk_reporting,
        SiftJunkReporting::FOLDER_MOVE_ONLY,
        "the undo bar words the mixed gesture as a move"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn undo_reverses_the_gesture_the_register_could_only_report() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

    let mut undoable = no_undoable();
    assert_eq!(
        unsafe { sift_undoable(app, &raw mut undoable) },
        SiftStatus::Ok
    );
    assert_eq!(
        undoable.messages, 1,
        "an archive over one message is reversible"
    );

    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    assert_eq!(
        unsafe { sift_undo_last(app, &raw mut gesture) },
        SiftStatus::Ok
    );
    assert_eq!(
        gesture.enqueued, 1,
        "the reversal is its own gesture with its own intent — invoking the register \
         entry returned success and enqueued nothing"
    );

    // Nothing to undo is an identified failure rather than a zero row: the affordance
    // is absent, and `SiftUndoable` has no way to say "none" that a shell could not
    // mistake for a gesture over no messages.
    assert_eq!(
        unsafe { sift_undoable(app, &raw mut undoable) },
        SiftStatus::Failed,
        "the record is spent once it has been used"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// D-98's `OpenMessage` scope, which nothing ever satisfied.
///
/// The field behind it was initialized to `None` and assigned nowhere, so every action
/// scoped to an open message was absent from every menu and every palette for the life of
/// the process — and the register's reconciliation could not see it, because both sides
/// agreed the identifiers existed. Only availability disagreed, with nobody.
#[test]
fn opening_a_message_is_what_makes_the_open_message_scope_true() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);

    let mut available: u8 = 1;
    let id = "read.toggle-dark-transform";
    assert_eq!(
        unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
        SiftStatus::Ok
    );
    assert_eq!(
        available, 0,
        "nothing is open yet, so an action over an open message must be absent"
    );

    let document = open(app, message);
    let token = unsafe { document.token.as_str() }
        .expect("a token")
        .to_owned();

    assert_eq!(
        unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
        SiftStatus::Ok
    );
    assert_eq!(
        available, 1,
        "a message is open, so the actions over one are reachable"
    );

    assert_eq!(
        unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
        SiftStatus::Ok
    );
    assert_eq!(
        unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
        SiftStatus::Ok
    );
    assert_eq!(
        available, 0,
        "a reader that closed its message must not go on offering gestures over it"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
