use super::*;

/// #262, #182, D-122 — a server search lets go of the session across its provider round
/// trip. While the worker is inside the provider's search, every call the shell's loop makes
/// that takes the session — the next keystroke's local search, a selection, a thread, a
/// query check, a gesture — returns at once.
///
/// And correctness holds across the gap: a local search made meanwhile supersedes the
/// server half, whose answer is then never delivered; and an account removed while its
/// request was out contributes nothing and is written to by nothing, its half reported as
/// not completed rather than failing the search.
#[test]
fn a_server_search_lets_go_of_the_session_across_its_round_trip() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (entering, release) = Gated::install(layer, "mail", &["search"]);
    let answers: &'static Answers = Box::leak(Box::default());

    // The query changes while the provider is being asked.
    let _ = ask_server(app, "quokka", answers);
    entered(&entering, "search");
    let handle = app as usize;
    let calls: [(&str, LoopCall); 6] = [
        ("sift_search", |app, _| {
            let founds: &'static search::Founds = Box::leak(Box::default());
            search::ask_local(app, "quokka", search::EVERYWHERE, None, 20, founds).0
        }),
        ("sift_select", |app, message| unsafe {
            sift_select(app, &raw const message, 1)
        }),
        ("sift_thread_rows", |app, message| {
            let mut out = core::mem::MaybeUninit::uninit();
            unsafe { sift_thread_rows(app, message, 10, out.as_mut_ptr()) }
        }),
        ("sift_check_query", |app, _| {
            let query = "from:alice";
            let mut out = core::mem::MaybeUninit::uninit();
            unsafe { sift_check_query(app, query.as_ptr(), query.len(), out.as_mut_ptr()) }
        }),
        ("sift_invoke_action", |app, _| {
            do_action(app, "message.mark-read")
        }),
        ("sift_message_row", |app, message| {
            let mut out = core::mem::MaybeUninit::uninit();
            unsafe { sift_message_row(app, message, out.as_mut_ptr()) }
        }),
    ];
    for (entry, call) in calls {
        assert!(
            returns_promptly(move || {
                let _ = call(handle as *mut SiftApp, message);
            }),
            "{entry} waited for a server search's round trip"
        );
    }
    release.send(()).expect("released");
    settle(app);
    assert!(
        answers.lock().expect("answers").is_empty(),
        "an answer to a query superseded during its round trip was delivered"
    );

    // The account goes while the provider is being asked.
    let account = {
        let session = layer.session.lock().expect("session");
        session
            .app()
            .accounts()
            .find(|(n, _)| n.as_str() == "mail")
            .expect("the account")
            .1
            .id
            .as_u128()
    };
    let generation = ask_server(app, "quokka", answers);
    entered(&entering, "search");
    let removals: &'static AccountAnswers = Box::leak(Box::default());
    let (asked, asking) = std::sync::mpsc::channel();
    assert!(
        returns_promptly(move || {
            let _ = asked.send(ask_forget(handle as *mut SiftApp, account, removals));
        }),
        "asking for an account's removal waited for its search's round trip"
    );
    // #271: the removal runs on its own lane, beside the search, and is answered while the
    // search is still inside the provider.
    let removal = asking.recv().expect("a ticket");
    assert_eq!(removals.wait(removal).status, SiftStatus::Ok);
    release.send(()).expect("released");
    settle(app);
    let answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0].generation, generation);
    assert_eq!(answers[0].status, SiftStatus::Ok, "{answers:?}");
    assert_eq!(
        answers[0].rows, 0,
        "the removed account's mail was answered"
    );
    assert_eq!(answers[0].failed, 1, "{answers:?}");
    assert!(
        layer
            .session
            .lock()
            .expect("session")
            .app()
            .accounts()
            .next()
            .is_none(),
        "the search brought the removed account back"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// #464, D-158 — a search and its next page read no store in the call that asks for them. While
/// something else holds the session both return at once, the later takes the earlier one's place,
/// and its answer comes on the hop and nowhere else. A selection of every hit is answered there
/// too.
#[test]
fn a_search_is_asked_and_answered_on_the_hop() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, "mail".as_ptr(), 4, &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, "mail");
    run_posted(posted);
    let founds: &'static search::Founds = Box::leak(Box::default());
    let query = "before:2999-01-01";
    let layer = unsafe { layer(app) }.expect("a live layer");

    let held = layer.session.lock().expect("session");
    let handle = app as usize;
    let (told, asked) = std::sync::mpsc::channel();
    assert!(
        returns_promptly(move || {
            let app = handle as *mut SiftApp;
            let top = SiftSearchCursor::of(None);
            for after in [Some(top), None] {
                let _ = told.send(search::ask_local(
                    app,
                    query,
                    search::EVERYWHERE,
                    after,
                    20,
                    founds,
                ));
            }
        }),
        "a search waited for the session"
    );
    drop(held);
    let asked: Vec<_> = asked.iter().collect();
    assert_eq!(asked, [(SiftStatus::Ok, 1), (SiftStatus::Ok, 2)]);
    settle(app);
    assert!(
        founds.lock().expect("founds").is_empty(),
        "answered somewhere other than the shell's loop"
    );
    run_posted(posted);
    let found = std::mem::take(&mut *founds.lock().expect("founds"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].ticket, found[0].status), (2, SiftStatus::Ok));

    let selected: &'static search::Selected = Box::leak(Box::default());
    let ticket = search::ask_every_hit(app, query, SiftId::from_u128(0), selected).expect("asked");
    settle(app);
    assert!(selected.lock().expect("selected").is_empty());
    run_posted(posted);
    let answers = selected.lock().expect("selected");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, ticket);
    assert!(answers[0].1.expect("selected") > 0);
    let _ = unsafe { sift_shutdown(app) };
}

/// #262 — the runtime panel's flush is asked, not made: the call returns at once, the
/// round trip runs on the worker with the session let go of, and the answer — with its
/// counts — arrives on the hop.
#[test]
fn a_flush_returns_at_once_and_is_answered_on_the_hop() {
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let message = hostile_message(app);
    assert_eq!(
        unsafe { sift_set_writes_enabled(app, name.as_ptr(), name.len(), 1) },
        SiftStatus::Ok
    );
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (entering, release) = Gated::install(layer, name, &["apply"]);

    let flushes: &'static Flushes = Box::leak(Box::default());
    let ticket = ask_flush(app, name, flushes);
    entered(&entering, "apply");
    // The provider is being asked. Nothing has been answered, and the session is free.
    assert!(
        flushes.take(ticket).is_none(),
        "answered before it was sent"
    );
    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
            drop(live.session.lock().expect("session"));
        }),
        "the flush held the session across its round trip"
    );
    release.send(()).expect("released");
    settle(app);
    let answered = flushes.take(ticket).expect("the flush was answered");
    assert_eq!(answered.status, SiftStatus::Ok);
    let flushed = answered
        .flush
        .expect("an answer with Ok carries its counts");
    assert_eq!(flushed.authorized, 1);
    assert_eq!(flushed.issued, 1, "the archive was not sent");
    let _ = unsafe { sift_shutdown(app) };
}

/// #262 — a save of an attachment returns before the part is fetched: the worker is held
/// inside the fetch, the call has already returned, the session is free, and nothing is on
/// disk until the provider answers. Then the file is written and the answer arrives.
#[test]
fn a_save_returns_before_its_fetch_and_is_written_off_the_loop() {
    let directory = scratch();
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let _document = open(app, message);
    let (status, plan) = plan_save(app, message, "2", directory.to_str().expect("utf-8"));
    assert_eq!(status, SiftStatus::Ok);
    let shown = std::path::PathBuf::from(text(plan.final_path));
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (entering, release) = Gated::install(layer, "mail", &["fetch_part"]);

    let heard: &'static Heard = Box::leak(Box::default());
    let (status, ticket) = ask_save(app, plan.plan, heard);
    assert_eq!(status, SiftStatus::Ok);
    entered(&entering, "fetch_part");
    assert!(
        heard.take(ticket).is_none(),
        "answered before it was fetched"
    );
    assert!(!shown.exists(), "written before the part arrived");
    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
            drop(live.session.lock().expect("session"));
        }),
        "the save held the session across its fetch"
    );
    release.send(()).expect("released");
    let saved = heard.answer(app, ticket);
    assert_eq!(saved.status, SiftStatus::Ok);
    assert!(shown.exists(), "the shown path was not written");
    let _ = unsafe { sift_shutdown(app) };
}

/// #262's guard — a provider round trip made on the thread that initialized the layer, the
/// shell's loop, fails a debug build; the same round trip on a job's thread does not. And a
/// blocking stream call made there is answered with the caught-panic status rather than
/// run.
#[test]
#[cfg(debug_assertions)]
fn a_round_trip_on_the_shells_loop_fails_a_debug_build() {
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);
    let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
    let layer = unsafe { layer(app) }.expect("a live layer");

    // The synchronous open the harness drives reaches the provider in the calling thread.
    let on_the_loop = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut session = layer.session.lock().expect("session");
        session.app_mut().open_document(id, false, false)
    }));
    assert!(
        on_the_loop.is_err(),
        "a provider round trip on the shell's loop went unnoticed"
    );
    let in_a_job = as_a_job(move || {
        let mut session = layer.session.lock().unwrap_or_else(|p| p.into_inner());
        session.app_mut().open_document(id, false, false).is_ok()
    });
    assert!(in_a_job, "the same round trip off the loop was refused");

    let mut mime = SiftStr::null();
    let status = unsafe { sift_resource_begin(core::ptr::null_mut(), &raw mut mime) };
    assert_eq!(
        status,
        SiftStatus::Panicked,
        "a blocking stream call on the shell's loop was run"
    );
    let _ = unsafe { sift_shutdown(app) };
}

// ── #271: account work is asked, not made ─────────────────────────────────────────────

/// A layer whose hops wait for the test to run them, configured with one browser kind's
/// client and the scheme it returns on.
fn start_holding_configured(posted: &'static Posted, kind: &str) -> *mut SiftApp {
    ephemeral();
    let clients: &'static str = Box::leak(format!("{kind}={DERIVED_CLIENT}").into_boxed_str());
    let schemes: &'static str = Box::leak(
        sift_foundation::identifiers::callback_scheme_for(DERIVED_CLIENT).into_boxed_str(),
    );
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: hold_post,
        schedule_context: core::ptr::from_ref(posted).cast_mut().cast(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(clients),
        registered_schemes: SiftStr::new(schemes),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Ok
    );
    app
}

/// The launch's open is a request: answered on the hop, and asked once.
#[test]
fn the_launch_is_opened_on_the_worker_and_answered_on_the_hop() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let mut ticket = 0;
    assert_eq!(
        unsafe { sift_request_open(app, heard_answer, answers.context(), &raw mut ticket) },
        SiftStatus::Ok
    );
    settle(app);
    assert!(
        answers.take(ticket).is_none(),
        "the open was answered somewhere other than the shell's loop"
    );
    run_posted(posted);
    assert_eq!(answers.wait(ticket).status, SiftStatus::Ok);
    let mut again = 0;
    assert_eq!(
        unsafe { sift_request_open(app, heard_answer, answers.context(), &raw mut again) },
        SiftStatus::Failed,
        "the container was opened twice"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A browser sign-in's completion returns at once with a ticket, runs on the worker, and is
/// answered on the hop. A callback that matches no flow adds nothing and reaches no token
/// endpoint; one with no flow begun is refused in the call.
#[test]
fn a_sign_in_is_completed_on_the_worker_and_answered_on_the_hop() {
    let kind = kinds()[0];
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding_configured(posted, kind);
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let ask = |callback: &str| {
        let name = "Work";
        let mut ticket = 0;
        let status = unsafe {
            sift_request_authorization(
                app,
                callback.as_ptr(),
                callback.len(),
                name.as_ptr(),
                name.len(),
                heard_answer,
                answers.context(),
                &raw mut ticket,
            )
        };
        (status, ticket)
    };
    let forged = format!(
        "{}?state=not-the-state&code=a-code",
        sift_app::authorize::redirect_uri(DERIVED_CLIENT)
    );

    // No flow begun: nothing to complete, and nothing queued.
    assert_eq!(ask(&forged).0, SiftStatus::Failed);

    begin(app, kind).expect("began");
    let (status, ticket) = ask(&forged);
    assert_eq!(status, SiftStatus::Ok, "the call itself refused");
    assert_ne!(ticket, 0);
    settle(app);
    assert!(
        answers.take(ticket).is_none(),
        "the completion was answered somewhere other than the shell's loop"
    );
    run_posted(posted);
    let answered = answers.wait(ticket);
    assert_eq!(answered.status, SiftStatus::Failed);
    assert_eq!(answered.account, 0);
    assert_eq!(
        unsafe { sift_account_count(app) },
        0,
        "a forged callback added an account"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A new password is written on the worker and answered on the hop, and a label no account
/// has is answered as failed there rather than refused in the call.
#[test]
fn a_new_password_is_written_on_the_worker_and_answered_on_the_hop() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    replayed_servers(app);
    let kind = sift_app::authorize::password_kinds()
        .next()
        .expect("a password kind")
        .kind
        .as_str();
    let signins: &'static SignIns = Box::leak(Box::default());
    assert_eq!(
        begin_password_account(
            app,
            kind,
            "mail.example.com",
            "someone",
            "a-password",
            "home",
            signins
        ),
        SiftStatus::Ok
    );
    settle(app);
    run_posted(posted);
    assert_eq!(unsafe { sift_account_count(app) }, 1);

    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let set = |label: &str| {
        let password = "another-password";
        let mut ticket = 0;
        assert_eq!(
            unsafe {
                sift_request_set_password(
                    app,
                    label.as_ptr(),
                    label.len(),
                    password.as_ptr(),
                    password.len(),
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            },
            SiftStatus::Ok
        );
        ticket
    };
    let home = set("home");
    let nobody = set("nobody");
    settle(app);
    assert!(
        answers.take(home).is_none() && answers.take(nobody).is_none(),
        "a new password was answered somewhere other than the shell's loop"
    );
    run_posted(posted);
    assert_eq!(answers.wait(home).status, SiftStatus::Ok);
    assert_eq!(answers.wait(nobody).status, SiftStatus::Failed);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// FR-4 while a sync has the account lent: the removal runs on its own lane, beside the
/// sync that is inside a round trip, and is answered before that round trip ends. The sync
/// then finds no account, writes nothing, and drops its adapter.
#[test]
fn a_removal_is_made_beside_a_lent_sync_and_is_safe() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (account, root) = {
        let session = layer.session.lock().expect("session");
        let id = session
            .app()
            .accounts()
            .find(|(n, _)| n.as_str() == "mail")
            .expect("the account")
            .1
            .id
            .as_u128();
        (id, session.app().root.clone().expect("a scratch root"))
    };
    let naming = move || -> Vec<String> {
        let stem = format!(
            "{}",
            sift_foundation::identity::AccountId::from_u128(account)
        );
        std::fs::read_dir(&root)
            .expect("readable")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(&stem))
            .collect()
    };
    assert!(!naming().is_empty(), "the account wrote nothing to remove");

    let (entering, release) = Gated::install(layer, "mail", &["delta"]);
    let name = "mail";
    assert_eq!(
        unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
        SiftStatus::Ok
    );
    entered(&entering, "delta");
    assert!(
        layer.session.lock().expect("session").app().any_lent(),
        "the sync did not have the account lent"
    );

    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let ticket = ask_forget(app, account, answers);
    // Answered while the sync is still inside the provider: nothing on the loop, and
    // nothing on the account lane, waited for it.
    assert_eq!(answers.wait(ticket).status, SiftStatus::Ok);
    assert_eq!(unsafe { sift_account_count(app) }, 0);
    assert!(naming().is_empty(), "files survived: {:?}", naming());

    // The sync comes back to nothing.
    for _ in 0..16 {
        let _ = release.send(());
    }
    settle(app);
    assert_eq!(unsafe { sift_account_count(app) }, 0);
    assert!(
        !layer.session.lock().expect("session").app().any_lent(),
        "the removed account's adapter is still counted as out"
    );
    assert!(
        naming().is_empty(),
        "the sync wrote into the removed account: {:?}",
        naming()
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #262's guard covers the work the requests above moved (#271): made directly on the
/// thread that initialized the layer — the shell's loop — a removal and a new password
/// fail a debug build before they reach the disk or the credential store. Asked for
/// through their requests, the same work runs on the worker and succeeds.
#[test]
#[cfg(debug_assertions)]
fn account_work_on_the_shells_loop_fails_a_debug_build() {
    let app = start(run_inline, ignored_root());
    replayed_servers(app);
    let kind = sift_app::authorize::password_kinds()
        .next()
        .expect("a password kind")
        .kind
        .as_str();
    let (outcome, ..) = add_password_account(
        app,
        kind,
        "mail.example.com",
        "someone",
        "a-password",
        "home",
    )
    .expect("asked");
    assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let on_the_loop = |work: &dyn Fn() -> Result<(), String>| -> String {
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .expect_err("it ran on the shell's loop and nothing failed");
        caught.downcast_ref::<String>().cloned().unwrap_or_default()
    };
    let why = on_the_loop(&|| {
        sift_app::App::set_password_held(&mut layer.held(), "home", "another-password")
    });
    assert!(why.contains("shell's loop"), "{why}");
    let why =
        on_the_loop(&|| sift_app::App::forget_account_held(&mut layer.held(), "home").map(|_| ()));
    assert!(why.contains("shell's loop"), "{why}");

    // The account the failed removal had taken out of the list is back in it (D-147), and the
    // request path removes a second one without tripping anything.
    assert!(
        super::accounts::listed(app)
            .iter()
            .any(|(name, ..)| name == "home")
    );
    let (outcome, second, _) = add_password_account(
        app,
        kind,
        "mail.example.com",
        "someone",
        "a-password",
        "work",
    )
    .expect("asked");
    assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
    assert_eq!(forget(app, second), SiftStatus::Ok);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #460, D-152 — the sidebar's counts are read by a request, never by the call that lists
/// them. While something else holds the session, asking and listing both return at once: the
/// request is answered once, when the reading it asked for is done, and until then a listing
/// says it has nothing rather than that there is nothing.
#[test]
fn the_sidebars_counts_are_asked_and_the_lists_wait_for_nothing() {
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, name);
    let folders = move |handle: usize| {
        let mut rows = SiftRows::<SiftFolder<'static>>::empty();
        let status = unsafe { sift_folders(handle as *mut SiftApp, account, &raw mut rows) };
        (status, unsafe { rows.as_slice() }.len())
    };
    let tags = move |handle: usize| {
        let app = handle as *mut SiftApp;
        let mut rows = SiftRows::<SiftTag<'static>>::empty();
        let mut tree = SiftRows::<SiftTagNode<'static>>::empty();
        unsafe {
            [
                sift_account_tags(app, account, &raw mut rows),
                sift_account_tag_tree(app, account, &raw mut tree),
            ]
        }
    };
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let handle = app as usize;
    let layer = unsafe { layer(app) }.expect("a live layer");

    let held = layer.session.lock().expect("session");
    let (tell, told) = std::sync::mpsc::channel();
    assert!(
        returns_promptly(move || {
            let mut ticket = 0;
            let asked = unsafe {
                sift_request_counts(
                    handle as *mut SiftApp,
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            };
            let _ = tell.send((asked, ticket, folders(handle), tags(handle)));
        }),
        "asking for the counts, or listing them, waited for the session"
    );
    let (asked, ticket, before, tags_before) = told.recv().expect("both returned");
    assert_eq!(asked, SiftStatus::Ok);
    assert_eq!(before, (SiftStatus::Failed, 0), "read by the call itself");
    assert_eq!(tags_before, [SiftStatus::Failed; 2]);
    assert_eq!(answers.take(ticket), None, "answered before it was read");
    drop(held);

    let answer = answers.wait(ticket);
    assert_eq!((answer.status, answer.account), (SiftStatus::Ok, 0));
    let (status, listed) = folders(handle);
    assert_eq!(status, SiftStatus::Ok);
    assert!(listed > 0, "the account's folders were not read");
    assert_eq!(tags(handle), [SiftStatus::Ok; 2]);
    settle(app);
    assert_eq!(answers.take(ticket), None, "one ticket was answered twice");
    let _ = unsafe { sift_shutdown(app) };
}
