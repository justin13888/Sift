use super::*;

/// D-67's callbacks were registered and never invoked.
///
/// The set was stored whole at initialization behind an `allow(dead_code)`, and nothing on
/// the layer's side ever called one — so FR-2's requirement that re-authentication reach
/// the user *with no window open* could not be met by any shell, because the only thing
/// that could have woken one never fired.
#[test]
fn a_condition_that_changes_reaches_the_shell_once() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEEN: AtomicU32 = AtomicU32::new(0);
    static CONDITION: AtomicU32 = AtomicU32::new(u32::MAX);

    extern "C" fn note(_: *mut c_void, _: SiftId, condition: u32) {
        SEEN.fetch_add(1, Ordering::Relaxed);
        CONDITION.store(condition, Ordering::Relaxed);
    }

    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let mut callbacks = callbacks();
    callbacks.account_condition_changed = note;
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );

    let message = hostile_message(app);
    assert!(
        SEEN.load(Ordering::Relaxed) > 0,
        "an account that appeared is a condition the shell has never been told"
    );
    assert_eq!(
        CONDITION.load(Ordering::Relaxed),
        SiftCondition::HEALTHY.0,
        "a freshly synced account with nothing queued is healthy"
    );

    // Triage on an account that is only being watched is a change, and it is the one a
    // person sees first: the queue grows, nothing leaves, and that is the state they
    // chose — which they have to be able to see they chose.
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    assert_eq!(
        CONDITION.load(Ordering::Relaxed),
        SiftCondition::ATTENTION.0,
        "the condition the shell was told is not the one that is now true"
    );

    // An unchanged condition is not re-announced as a transition. A callback that fires on
    // every delivery with the same answer is a wakeup NFR-11 counts and a badge that redraws
    // for nothing — the one exception is the status beside it (#250): a sync that ends in a
    // new minute restates the same condition once, so *synced N min ago* stays true.
    let before = SEEN.load(Ordering::Relaxed);
    let name = "mail";
    sync_and_settle(app, name);
    assert!(
        SEEN.load(Ordering::Relaxed) <= before + 1,
        "the same condition was announced more than once for one sync"
    );
    assert_eq!(
        CONDITION.load(Ordering::Relaxed),
        SiftCondition::ATTENTION.0,
        "a restatement carried another condition"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #250 — an account whose server is out of reach says so in its row, with the reason, and
/// the shell is told; a later minute of syncing restates the status without a transition.
#[test]
fn an_unreachable_server_reaches_the_row_and_the_shell_with_its_reason() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static CONDITION: AtomicU32 = AtomicU32::new(u32::MAX);
    extern "C" fn note(_: *mut c_void, _: SiftId, condition: u32) {
        CONDITION.store(condition, Ordering::Relaxed);
    }
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let mut callbacks = callbacks();
    callbacks.account_condition_changed = note;
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );
    let _ = hostile_message(app);
    let row = |app: *mut SiftApp| {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
        let row = &unsafe { out.as_slice() }[0];
        (
            row.condition,
            row.unreachable,
            row.last_synced,
            row.network_offline,
        )
    };
    let (condition, unreachable, synced, offline) = row(app);
    assert_eq!(condition, SiftCondition::HEALTHY);
    assert_eq!(unreachable, SIFT_UNREACHABLE_NONE);
    assert!(synced > 0, "a synced account says when");
    assert_eq!(offline, 0, "no path was reported as down");

    let layer = unsafe { layer(app) }.expect("a live layer");
    layer
        .session
        .lock()
        .expect("session")
        .app_mut()
        .account("mail")
        .expect("open")
        .server_unreachable = Some(sift_app::OutOfReach::NameUnresolved);
    let (condition, unreachable, _, _) = row(app);
    assert_eq!(condition, SiftCondition::SERVER_UNREACHABLE);
    assert_eq!(unreachable, SIFT_UNREACHABLE_NAME_UNRESOLVED);
    layer.announce_conditions();
    assert_eq!(
        CONDITION.load(Ordering::Relaxed),
        SiftCondition::SERVER_UNREACHABLE.0,
        "the shell was not told"
    );

    // A server that answers clears *unreachable*; one that answers with an account-level
    // refusal is *access refused*, and the row says why.
    {
        let mut session = layer.session.lock().expect("session");
        let account = session.app_mut().account("mail").expect("open");
        account.server_unreachable = None;
        account.access_refused = Some(sift_app::AccessRefusal::ServiceDisabled);
    }
    assert_eq!(row(app).0, SiftCondition::ACCESS_REFUSED);
    let refused = |app: *mut SiftApp| {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
        let rows = unsafe { out.as_slice() };
        rows[0].refused
    };
    assert_eq!(refused(app), SIFT_REFUSED_SERVICE_DISABLED);
    layer.announce_conditions();
    assert_eq!(
        CONDITION.load(Ordering::Relaxed),
        SiftCondition::ACCESS_REFUSED.0,
        "the shell was not told"
    );
    // A grant that does not cover mail is a sign-in, and carries no refusal reason.
    layer
        .session
        .lock()
        .expect("session")
        .app_mut()
        .account("mail")
        .expect("open")
        .access_refused = Some(sift_app::AccessRefusal::NotGranted);
    assert_eq!(row(app).0, SiftCondition::NEEDS_AUTHENTICATION);
    assert_eq!(refused(app), SIFT_REFUSED_NONE);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #453 — what *attention* stands for and whether an account is paused cross beside its
/// condition, the gesture over every account is the core's, and the shell is told of a change
/// to either that leaves the condition as it was.
#[test]
fn why_an_account_needs_attention_and_its_pause_cross_beside_its_condition() {
    use super::accounts::annunciator;
    use std::sync::atomic::{AtomicU32, Ordering};
    static TOLD: AtomicU32 = AtomicU32::new(0);
    extern "C" fn note(_: *mut c_void, _: SiftId, _: u32) {
        TOLD.fetch_add(1, Ordering::Relaxed);
    }
    let told = || TOLD.swap(0, Ordering::Relaxed);

    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let mut callbacks = callbacks();
    callbacks.account_condition_changed = note;
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );
    let message = hostile_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let row = |app: *mut SiftApp| {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
        let row = &unsafe { out.as_slice() }[0];
        (row.condition, row.attention, row.paused)
    };
    let offers = |app: *mut SiftApp| {
        let shown = annunciator(app);
        (shown.offers_pause, shown.offers_resume)
    };
    assert_eq!(
        row(app),
        (SiftCondition::HEALTHY, SIFT_ACCOUNT_ATTENTION_NONE, 0)
    );

    // Watched, with a change queued; then that change stops, which leaves the condition alone.
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    assert_eq!(
        row(app),
        (
            SiftCondition::ATTENTION,
            SIFT_ACCOUNT_ATTENTION_HELD_WHILE_WATCHING,
            0
        )
    );
    told();
    {
        let mut session = layer.session.lock().expect("session");
        let account = session.app_mut().account("mail").expect("open");
        let id = account.queue.entries()[0].id;
        assert!(account.queue.quarantine(id));
    }
    layer.announce_conditions();
    assert_eq!(told(), 1, "a second reason was not told");
    layer.announce_conditions();
    assert_eq!(told(), 0, "nothing changed");
    assert_eq!(
        row(app),
        (SiftCondition::ATTENTION, SIFT_ACCOUNT_ATTENTION_BOTH, 0)
    );
    assert_eq!(annunciator(app).attention, SIFT_ACCOUNT_ATTENTION_BOTH);

    // No container yet, so there is nowhere to store a pause: a failure, never a success.
    assert_eq!(offers(app), (1, 0));
    assert_eq!(do_action(app, "app.pause-sync"), SiftStatus::Failed);
    assert_eq!(row(app).2, 0);

    let root = scratch();
    {
        let mut session = layer.session.lock().expect("session");
        let id = session.app_mut().account("mail").expect("open").id;
        let mut container =
            sift_app::container::Container::open(&root, &super::saved::InMemory::default())
                .expect("container");
        container
            .register_as(id, "replayed", "mail")
            .expect("registered");
        session.app_mut().container = Some(container);
        // It outranks a pause, so the condition alone never says there is one.
        session
            .app_mut()
            .account("mail")
            .expect("open")
            .needs_authentication = true;
    }
    layer.announce_conditions();
    told();
    assert_eq!(do_action(app, "app.pause-sync"), SiftStatus::Ok);
    assert_eq!(told(), 1, "a pause behind the condition was not told");
    assert_eq!(
        row(app),
        (
            SiftCondition::NEEDS_AUTHENTICATION,
            SIFT_ACCOUNT_ATTENTION_BOTH,
            1
        )
    );
    assert_eq!(annunciator(app).attention, SIFT_ACCOUNT_ATTENTION_NONE);
    assert_eq!(offers(app), (0, 1));

    // One account resumed by its own setting is told the same way.
    let (name, key, value) = ("mail", "sync.paused", "false");
    assert_eq!(
        unsafe {
            sift_set_account_setting(
                app,
                name.as_ptr(),
                name.len(),
                key.as_ptr(),
                key.len(),
                value.as_ptr(),
                value.len(),
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(told(), 1);
    assert_eq!(do_action(app, "app.pause-sync"), SiftStatus::Ok);
    assert_eq!(do_action(app, "app.resume-sync"), SiftStatus::Ok);
    assert_eq!(row(app).2, 0);
    assert_eq!(offers(app), (1, 0));
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// What one `new_mail` call carried, copied out inside the call as D-66 requires.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Announced {
    account: u128,
    delivered: u32,
    newest: Option<(u128, String)>,
}

extern "C" fn record_new_mail(
    context: *mut c_void,
    account: SiftId,
    delivered: u32,
    newest: SiftRows<'_, SiftMessageRow<'_>>,
) {
    // SAFETY: the context is the `Mutex` the test leaked for exactly this.
    let seen = unsafe { &*context.cast::<std::sync::Mutex<Vec<Announced>>>() };
    let row = unsafe { newest.as_slice() }.first().map(|r| {
        (
            r.id.to_u128(),
            unsafe { r.subject.as_str() }.unwrap_or("").to_owned(),
        )
    });
    seen.lock().expect("seen").push(Announced {
        account: account.to_u128(),
        delivered,
        newest: row,
    });
}

/// FR-23, #53 — the seventh host callback, and the merge that keeps what it is owed
/// bounded.
///
/// The wheel's own timing is `sift-app`'s to test with a hand-moved clock; what is tested
/// here is the boundary's half — that a fire's new mail is held for the hop, merged per
/// account, announced once with the newest row, and then forgotten.
#[test]
fn new_mail_is_held_merged_per_account_and_announced_once() {
    ephemeral();
    let seen: &'static std::sync::Mutex<Vec<Announced>> =
        Box::leak(Box::new(std::sync::Mutex::new(Vec::new())));
    let mut callbacks = callbacks();
    callbacks.context = core::ptr::from_ref(seen).cast_mut().cast::<c_void>();
    callbacks.new_mail = record_new_mail;
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );
    let message = hostile_message(app);
    assert!(
        seen.lock().expect("seen").is_empty(),
        "a sync a person asked for is not the wheel, and a backfill is not new mail"
    );

    let layer = unsafe { layer(app) }.expect("a live layer");
    let (older, newer) = {
        let session = layer.session.lock().expect("session");
        let mut rows = sift_app::list_messages(session.app().accounts().next().expect("one").1)
            .expect("list")
            .into_iter()
            .map(|(id, _)| session.app().message_row(id).expect("read").expect("row"))
            .collect::<Vec<_>>();
        rows.sort_by_key(|r| r.received_millis);
        (rows[0].clone(), rows[rows.len() - 1].clone())
    };
    assert!(newer.received_millis > older.received_millis);
    let account = newer.account;

    // Two fires before one hop, the newer arrival reported first: one announcement, the
    // counts summed, and the newest row whichever order they came in.
    layer.hold_new_mail(vec![sift_app::NewMail {
        account,
        delivered: 2,
        newest: Some(newer.clone()),
    }]);
    layer.hold_new_mail(vec![sift_app::NewMail {
        account,
        delivered: 1,
        newest: Some(older),
    }]);
    assert_eq!(
        layer.new_mail.lock().expect("held").len(),
        1,
        "two fires for one account were held as two announcements"
    );
    layer.deliver();
    let announced = core::mem::take(&mut *seen.lock().expect("seen"));
    assert_eq!(
        announced,
        vec![Announced {
            account: account.as_u128(),
            delivered: 3,
            newest: Some((newer.id.as_u128(), newer.subject.clone())),
        }]
    );

    // Announced is forgotten: the next hop has nothing to say.
    layer.deliver();
    assert!(
        seen.lock().expect("seen").is_empty(),
        "the same new mail was announced twice"
    );

    // And the row it named is the row activation finds, by identity alone.
    let placeholder: &'static sift_app::rows::MessageRow = Box::leak(Box::new(newer.clone()));
    let mut row = row_of(placeholder);
    assert_eq!(
        unsafe { sift_message_row(app, SiftId::from_u128(newer.id.as_u128()), &raw mut row) },
        SiftStatus::Ok
    );
    assert_eq!(row.id.to_u128(), newer.id.as_u128());
    assert_eq!(
        unsafe { row.subject.as_str() },
        Some(newer.subject.as_str())
    );
    assert_eq!(
        unsafe { sift_message_row(app, message, &raw mut row) },
        SiftStatus::Ok,
        "a message the list holds could not be found by identity"
    );
    assert_eq!(
        unsafe { sift_message_row(app, SiftId::from_u128(u128::MAX), &raw mut row) },
        SiftStatus::Failed,
        "a message nobody holds was found"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// D-54's native rows across the boundary (#199): a thread lists oldest first from any
/// member, and the two thread gestures appear exactly when the selection is one.
#[test]
fn a_thread_crosses_as_rows_and_its_gestures_follow_the_selection() {
    let app = start(run_inline, ignored_root());
    let ends = synced_ends(app);
    let (older, newer) = (
        SiftId::from_u128(ends.oldest),
        SiftId::from_u128(ends.newest),
    );
    let thread = |message: SiftId| -> Vec<u128> {
        let mut out = SiftRows::empty();
        assert_eq!(
            unsafe { sift_thread_rows(app, message, 50, &raw mut out) },
            SiftStatus::Ok
        );
        unsafe { out.as_slice() }
            .iter()
            .map(|r| r.id.to_u128())
            .collect()
    };
    let offered = |id: &str| -> u8 {
        let mut available = 0u8;
        assert_eq!(
            unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
            SiftStatus::Ok
        );
        available
    };

    // The corpus holds one conversation of two — its oldest message and a reply — and
    // its newest message alone. The conversation lists oldest first from either member.
    let members = thread(older);
    assert_eq!(members.len(), 2, "the corpus's conversation");
    assert_eq!(members[0], older.to_u128(), "oldest first");
    assert_eq!(thread(SiftId::from_u128(members[1])), members);
    assert_eq!(
        thread(newer),
        [newer.to_u128()],
        "a thread of one lists itself"
    );

    // The two gestures follow the selection: offered over the conversation, absent over a
    // message that is its own thread.
    assert_eq!(
        unsafe { sift_select(app, &raw const older, 1) },
        SiftStatus::Ok
    );
    assert_eq!(offered("read.expand-thread"), 1, "a thread was not offered");
    assert_eq!(offered("read.collapse-thread"), 1);
    assert_eq!(
        unsafe { sift_select(app, &raw const newer, 1) },
        SiftStatus::Ok
    );
    assert_eq!(
        offered("read.expand-thread"),
        0,
        "a thread of one was offered"
    );
    assert_eq!(offered("read.collapse-thread"), 0);

    // A message nobody holds lists nothing, and is not an error.
    assert!(thread(SiftId::from_u128(u128::MAX)).is_empty());

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #284: a lost exchange reaches the row by where it was lost, wherever a person reads it
/// differently, and the values a shell already words keep their numbers.
#[test]
fn an_exchange_lost_with_no_answer_says_where_on_the_row() {
    use sift_app::{OutOfReach, Stage};
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    let layer = unsafe { layer(app) }.expect("a live layer");
    let unreachable = |why| {
        layer
            .session
            .lock()
            .expect("session")
            .app_mut()
            .account(name)
            .expect("open")
            .server_unreachable = Some(why);
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
        // SAFETY: the rows are held by the layer until the next call.
        let rows = unsafe { out.as_slice() };
        rows[0].unreachable
    };
    for (stage, wire) in [
        (Stage::Tls, SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED),
        (Stage::Reset, SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER),
        (Stage::FirstByte, SIFT_UNREACHABLE_NO_ANSWER_IN_TIME),
        (Stage::Write, SIFT_UNREACHABLE_NO_ANSWER),
        (Stage::Answer, SIFT_UNREACHABLE_NO_ANSWER),
    ] {
        assert_eq!(unreachable(OutOfReach::NoAnswer(stage)), wire, "{stage:?}");
    }
    // #405: a certificate that is not trusted is not a handshake that failed some other way.
    assert_eq!(
        unreachable(OutOfReach::CertificateUntrusted),
        SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED
    );
    assert_eq!(
        [
            SIFT_UNREACHABLE_NONE,
            SIFT_UNREACHABLE_NAME_UNRESOLVED,
            SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED,
            SIFT_UNREACHABLE_NO_ANSWER,
            SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED,
            SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER,
            SIFT_UNREACHABLE_NO_ANSWER_IN_TIME,
            SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED,
        ],
        [0, 1, 2, 3, 4, 5, 6, 7],
        "a value an earlier shell words was renumbered"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
