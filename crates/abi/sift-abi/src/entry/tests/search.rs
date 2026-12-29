use super::*;

/// A local search's answer, copied out of the callback the way a shell copies it.
#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) ticket: u64,
    pub(super) status: SiftStatus,
    ids: Vec<SiftId>,
    interpretation: String,
    pub(super) caveats: String,
    pub(super) delegable: u32,
    more: u8,
    next: SiftSearchCursor,
}

pub(super) type Founds = std::sync::Mutex<Vec<Found>>;

extern "C" fn record_found(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    result: SiftSearch<'_>,
) {
    // SAFETY: every test hands a leaked `Founds` as the context.
    let founds = unsafe { &*(context as *const Founds) };
    // SAFETY: valid for the callback, which is where it is read.
    let rows = unsafe { result.rows.as_slice() };
    founds.lock().expect("founds").push(Found {
        ticket,
        status,
        ids: rows.iter().map(|r| r.id).collect(),
        interpretation: text(result.interpretation),
        caveats: text(result.caveats),
        delegable: result.delegable_accounts,
        more: result.more,
        next: result.next,
    });
}

/// Ask for a local search, or for the page after a cursor, and answer the call's own status and
/// the ticket it wrote.
pub(super) fn ask_local(
    app: *mut SiftApp,
    query: &str,
    (account, folder): (SiftId, i64),
    after: Option<SiftSearchCursor>,
    limit: u32,
    founds: &'static Founds,
) -> (SiftStatus, u64) {
    let context: *mut c_void = core::ptr::from_ref(founds).cast_mut().cast();
    let (text, len) = (query.as_ptr(), query.len());
    let mut ticket = 0;
    let out = &raw mut ticket;
    let status = unsafe {
        match after {
            None => sift_search(
                app,
                text,
                len,
                account,
                folder,
                limit,
                record_found,
                context,
                out,
            ),
            Some(after) => sift_search_more(
                app,
                text,
                len,
                account,
                folder,
                after,
                limit,
                record_found,
                context,
                out,
            ),
        }
    };
    (status, ticket)
}

/// Every account, and every folder of each.
pub(super) const EVERYWHERE: (SiftId, i64) = (SiftId::from_u128(0), 0);

/// Search what is held and wait for the answer, where the hop runs as soon as it is posted.
pub(super) fn found(
    app: *mut SiftApp,
    query: &str,
    after: Option<SiftSearchCursor>,
    limit: u32,
) -> Found {
    let founds: &'static Founds = Box::leak(Box::default());
    let (status, ticket) = ask_local(app, query, EVERYWHERE, after, limit, founds);
    assert_eq!(status, SiftStatus::Ok);
    settle(app);
    let found = std::mem::take(&mut *founds.lock().expect("founds"));
    assert_eq!(found.len(), 1, "a search is answered once: {found:?}");
    assert_eq!(found[0].ticket, ticket);
    assert_eq!(found[0].status, SiftStatus::Ok);
    found[0].clone()
}

/// FR-20's operators, executed, with the two things a shell must show beside the results.
#[test]
fn a_search_carries_how_it_was_read_and_what_it_could_not_answer() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);

    let found = found(app, "from:someone has:attachment", None, 50);
    let read = found.interpretation;
    assert!(read.contains("from: someone"), "{read}");
    assert!(read.contains("with an attachment"), "{read}");

    // The caveat is the point. Without it, "no results" and "that filter was never
    // evaluated" are the same sentence to a user.
    let caveats = found.caveats;
    assert!(
        caveats.contains("has:attachment"),
        "an unevaluated filter said nothing about itself: {caveats:?}"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// A typo that looks like an operator is read as text, and **says so**. `form:alice` is a
/// plausible mistake for `from:alice`, and the two produce very different result sets.
#[test]
fn an_operator_this_build_does_not_know_is_read_as_text_and_reported_as_such() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let read = found(app, "form:alice", None, 50).interpretation;
    assert!(read.contains("read as text, not as an operator"), "{read}");
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-21's count. This call is the local half and asks no provider; the count is how many
/// accounts the server half would ask, so a shell knows there is a second half to run
/// rather than inferring it from the absence of server results.
#[test]
fn a_search_says_how_many_providers_its_server_half_would_ask() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let found = found(app, "receipt", None, 50);
    assert_eq!(
        found.delegable, 1,
        "the replayed account's provider searches text, and was not counted"
    );
    assert!(!found.ids.is_empty(), "the local search found nothing");
    let _ = unsafe { sift_shutdown(app) };
}

/// One server-half delivery, copied out of the callback the way a shell copies it.
#[derive(Debug)]
pub(super) struct Answered {
    pub(super) generation: u64,
    pub(super) status: SiftStatus,
    pub(super) sources: Vec<u32>,
    pub(super) rows: usize,
    pub(super) caveats: String,
    delegable: u32,
    pub(super) failed: u32,
}

pub(super) type Answers = std::sync::Mutex<Vec<Answered>>;

extern "C" fn record_answer(
    context: *mut c_void,
    generation: u64,
    status: SiftStatus,
    result: SiftSearch<'_>,
) {
    // SAFETY: every test hands a leaked `Answers` as the context.
    let answers = unsafe { &*(context as *const Answers) };
    answers.lock().expect("answers").push(Answered {
        generation,
        status,
        // SAFETY: valid for the callback, which is where it is read.
        sources: unsafe { result.sources.as_slice() }.to_vec(),
        rows: result.rows.len(),
        caveats: text(result.caveats),
        delegable: result.delegable_accounts,
        failed: result.failed_accounts,
    });
}

pub(super) fn ask_server(app: *mut SiftApp, query: &str, answers: &'static Answers) -> u64 {
    ask_server_in(app, query, SiftId::from_u128(0), answers)
}

fn ask_server_in(
    app: *mut SiftApp,
    query: &str,
    account: SiftId,
    answers: &'static Answers,
) -> u64 {
    let mut generation = 0;
    assert_eq!(
        unsafe {
            sift_search_server(
                app,
                query.as_ptr(),
                query.len(),
                account,
                0,
                20,
                record_answer,
                core::ptr::from_ref(answers).cast_mut().cast(),
                &raw mut generation,
            )
        },
        SiftStatus::Ok
    );
    generation
}

/// FR-21 through the boundary: a word only in a body nobody opened is found by the
/// provider, on the worker, and the row says so.
#[test]
fn the_server_half_runs_on_the_worker_and_labels_what_only_the_provider_found() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let answers: &'static Answers = Box::leak(Box::default());

    let generation = ask_server(app, "quokka", answers);
    settle(app);

    let answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1, "{answers:?}");
    let answer = &answers[0];
    assert_eq!(answer.generation, generation);
    assert_eq!(answer.status, SiftStatus::Ok);
    assert_eq!(answer.sources.len(), answer.rows, "sources out of step");
    assert!(
        answer.sources.contains(&SIFT_SOURCE_SERVER),
        "nothing was labelled as the server's: {answer:?}"
    );
    assert_eq!(answer.delegable, 0, "the second half asked to be run again");
    assert_eq!(
        answer.failed, 0,
        "a server that answered was counted as failing"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// A provider with no answer is counted, so a shell can offer to ask again without
/// reading the caveat's sentence for it.
#[test]
fn a_server_that_did_not_answer_is_counted_for_the_shell_to_offer_again() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let answers: &'static Answers = Box::leak(Box::default());

    let _ = ask_server(app, "receipt", answers);
    settle(app);

    let answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0].status, SiftStatus::Ok, "{answers:?}");
    assert_eq!(answers[0].failed, 1, "{answers:?}");
    assert!(
        answers[0].caveats.contains("did not complete"),
        "{answers:?}"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-20's vocabulary crosses as the grammar's own words, and every one the shell is
/// offered is one the search reads as an operator.
#[test]
fn the_vocabulary_is_the_grammar_and_offers_only_what_parses() {
    let app = start(run_inline, ignored_root());
    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_query_operators(app, &raw mut rows) },
        SiftStatus::Ok
    );
    let listed: Vec<(String, u32, String, u8)> = unsafe { rows.as_slice() }
        .iter()
        .map(|o| (text(o.name), o.values, text(o.choices), o.canonical))
        .collect();
    let find = |name: &str| listed.iter().find(|o| o.0 == name).cloned().unwrap();
    assert_eq!(find("from").1, SIFT_QUERY_VALUES_TEXT);
    assert_eq!(
        find("is"),
        (
            "is".into(),
            SIFT_QUERY_VALUES_ONE_OF,
            "unread\nread".into(),
            1
        )
    );
    assert_eq!(find("has").2, "attachment");
    assert_eq!(find("in").1, SIFT_QUERY_VALUES_FOLDER);
    assert_eq!(find("before").1, SIFT_QUERY_VALUES_DATE);
    assert_eq!(find("sender").3, 0, "an alias was offered as a name");

    for (name, values, choices, _) in &listed {
        let samples: Vec<String> = match *values {
            SIFT_QUERY_VALUES_ONE_OF => choices.lines().map(str::to_owned).collect(),
            SIFT_QUERY_VALUES_DATE => vec!["2026-01-01".into()],
            _ => vec!["x".into()],
        };
        for value in samples {
            let query = format!("{name}:{value}");
            let mut read = SiftRows::empty();
            assert_eq!(
                unsafe { sift_check_query(app, query.as_ptr(), query.len(), &raw mut read) },
                SiftStatus::Ok
            );
            let read = unsafe { read.as_slice() };
            assert_eq!(read.len(), 1, "{query}");
            assert_eq!(read[0].reading, SIFT_TOKEN_OPERATOR, "{query}");
        }
    }
    let _ = unsafe { sift_shutdown(app) };
}

/// The check says where each token is and how it will be read, so a typo can be named
/// beside the field before anything is run.
#[test]
fn a_checked_query_names_its_typos_where_they_are() {
    let app = start(run_inline, ignored_root());
    let query = "form:alice is:flagged invoice";
    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_check_query(app, query.as_ptr(), query.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    let read: Vec<(&str, u32, String)> = unsafe { rows.as_slice() }
        .iter()
        .map(|t| {
            (
                &query[t.start..t.start + t.len],
                t.reading,
                text(t.suggestion),
            )
        })
        .collect();
    assert_eq!(
        read,
        vec![
            ("form:alice", SIFT_TOKEN_UNKNOWN_OPERATOR, "from".to_owned()),
            ("is:flagged", SIFT_TOKEN_UNACCEPTED_VALUE, String::new()),
            ("invoice", SIFT_TOKEN_TEXT, String::new()),
        ]
    );

    // Not UTF-8 is refused rather than guessed at.
    let bad = [0xFF_u8, 0xFE];
    assert_ne!(
        unsafe { sift_check_query(app, bad.as_ptr(), bad.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// Typing: a newer search makes an older server answer stale, and a stale answer is never
/// delivered — it would replace fresher rows with an older query's.
#[test]
fn a_newer_search_supersedes_an_older_server_answer() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let answers: &'static Answers = Box::leak(Box::default());
    let layer = unsafe { layer(app) }.expect("a live layer");

    // The worker cannot finish while the session is held, so both requests are made
    // before either answer exists, whichever of them the worker has already taken.
    let held = layer.session.lock().expect("session");
    let first = ask_server(app, "quokka", answers);
    let second = ask_server(app, "quokka", answers);
    drop(held);
    settle(app);

    let got: Vec<u64> = answers
        .lock()
        .expect("answers")
        .iter()
        .map(|a| a.generation)
        .collect();
    assert!(!got.contains(&first), "a superseded answer was delivered");
    assert_eq!(got, vec![second]);

    // And a cancellation leaves nothing to deliver at all.
    answers.lock().expect("answers").clear();
    let held = layer.session.lock().expect("session");
    let _ = ask_server(app, "quokka", answers);
    assert_eq!(unsafe { sift_cancel_search(app) }, SiftStatus::Ok);
    drop(held);
    settle(app);
    assert!(answers.lock().expect("answers").is_empty());
    let _ = unsafe { sift_shutdown(app) };
}

/// The hops a layer posted to the shell's loop, held until the test runs them — a main
/// loop the test turns by hand, so the worker's answer can exist before it is delivered.
pub(super) type Posted = std::sync::Mutex<Vec<(crate::layer::SiftRun, u64)>>;

pub(super) extern "C" fn hold_post(context: *mut c_void, run: crate::layer::SiftRun, ticket: u64) {
    // SAFETY: the context is the test's own leaked `Posted`, which outlives the layer.
    let posted = unsafe { &*context.cast::<Posted>() };
    posted.lock().expect("posted").push((run, ticket));
}

/// Turn the hand-driven loop once: run every hop posted so far, on this thread.
pub(super) fn run_posted(posted: &Posted) {
    let due = std::mem::take(&mut *posted.lock().expect("posted"));
    for (run, ticket) in due {
        run(ticket);
    }
}

pub(super) fn start_holding(posted: &'static Posted) -> *mut SiftApp {
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: hold_post,
        schedule_context: core::ptr::from_ref(posted).cast_mut().cast(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Ok
    );
    app
}

/// Typing after the server half was asked: the next keystroke's local search makes the
/// server's answer stale even once the worker has it, so it never replaces those rows.
#[test]
fn a_local_search_after_the_server_half_drops_its_answer() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, name);
    run_posted(posted);
    let answers: &'static Answers = Box::leak(Box::default());

    // The control: with nothing typed in between, the answer is delivered.
    let delivered = ask_server(app, "quokka", answers);
    settle(app);
    run_posted(posted);
    let got: Vec<u64> = answers
        .lock()
        .expect("answers")
        .iter()
        .map(|a| a.generation)
        .collect();
    assert_eq!(got, vec![delivered]);
    answers.lock().expect("answers").clear();

    // The worker has answered and the hop is waiting on the loop when the local search
    // is asked for; the loop turns only after it.
    let _ = ask_server(app, "quokka", answers);
    settle(app);
    let founds: &'static Founds = Box::leak(Box::default());
    let (status, ticket) = ask_local(app, "quokka", EVERYWHERE, None, 20, founds);
    assert_eq!(status, SiftStatus::Ok);
    settle(app);
    assert!(
        founds.lock().expect("founds").is_empty(),
        "a search was answered somewhere other than the shell's loop"
    );
    run_posted(posted);
    assert!(
        answers.lock().expect("answers").is_empty(),
        "a server answer replaced a fresher local search"
    );
    let found: Vec<u64> = founds
        .lock()
        .expect("founds")
        .iter()
        .map(|f| f.ticket)
        .collect();
    assert_eq!(found, vec![ticket]);
    let _ = unsafe { sift_shutdown(app) };
}

/// The failure delivery: a server half scoped to an account that no longer exists
/// answers `Failed` with an empty result, so the shell keeps the local rows it shows.
#[test]
fn a_server_half_for_an_account_that_is_gone_answers_failed_and_empty() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let answers: &'static Answers = Box::leak(Box::default());

    let generation = ask_server_in(app, "quokka", SiftId::from_u128(0xdead_beef), answers);
    settle(app);

    let answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1, "{answers:?}");
    let answer = &answers[0];
    assert_eq!(answer.generation, generation);
    assert_eq!(answer.status, SiftStatus::Failed);
    assert_eq!(answer.rows, 0, "a failed answer carried rows");
    assert!(answer.sources.is_empty(), "a failed answer carried sources");
    let _ = unsafe { sift_shutdown(app) };
}

/// #293 across the boundary: a page cut at its limit says so, and `sift_search_more` walks the
/// rest of the same order with the cursor it is handed, to an answer that says it is complete.
#[test]
fn a_cut_search_says_more_exist_and_the_next_pages_finish_it() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let query = "before:2999-01-01";
    let whole = found(app, query, None, 50);
    assert_eq!(whole.more, 0, "every match fits, and the answer said more");
    let whole = whole.ids;
    assert!(
        whole.len() > 1,
        "the corpus has too few messages to page: {whole:?}"
    );

    let first = found(app, query, None, 1);
    assert_eq!(
        first.more,
        1,
        "one of {} said it was all of them",
        whole.len()
    );
    let mut paged = first.ids;
    let mut next = first.next;
    loop {
        let page = found(app, query, Some(next), 1);
        assert_eq!(page.delegable, 0, "a next page offered the server half");
        paged.extend(page.ids);
        if page.more == 0 {
            break;
        }
        next = page.next;
        assert!(paged.len() <= whole.len(), "paging did not end");
    }
    assert_eq!(paged, whole);
    let _ = unsafe { sift_shutdown(app) };
}

fn available(app: *mut SiftApp, id: &str) -> u8 {
    let mut available = u8::MAX;
    assert_eq!(
        unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
        SiftStatus::Ok
    );
    available
}

/// What a selection of every hit was answered with: its ticket, and how many are selected.
pub(super) type Selected = std::sync::Mutex<Vec<(u64, Result<u32, SiftStatus>)>>;

extern "C" fn record_selected(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    selected: SiftRows<'_, SiftId>,
) {
    // SAFETY: every test hands a leaked `Selected` as the context.
    let answers = unsafe { &*(context as *const Selected) };
    let answer = match status {
        SiftStatus::Ok => Ok(u32::try_from(selected.len()).expect("few")),
        failed => Err(failed),
    };
    answers.lock().expect("selected").push((ticket, answer));
}

/// Ask for every hit, with nothing drawn, and answer the ticket.
pub(super) fn ask_every_hit(
    app: *mut SiftApp,
    query: &str,
    account: SiftId,
    answers: &'static Selected,
) -> Result<u64, SiftStatus> {
    ask_every_hit_beside(app, query, account, [&[], &[]], answers)
}

/// The same with rows drawn: those the local index found, then those only a server did.
fn ask_every_hit_beside(
    app: *mut SiftApp,
    query: &str,
    account: SiftId,
    [local, server]: [&[SiftId]; 2],
    answers: &'static Selected,
) -> Result<u64, SiftStatus> {
    let mut ticket = 0;
    match unsafe {
        sift_select_every_hit(
            app,
            query.as_ptr(),
            query.len(),
            account,
            0,
            local.as_ptr(),
            local.len(),
            server.as_ptr(),
            server.len(),
            record_selected,
            core::ptr::from_ref(answers).cast_mut().cast(),
            &raw mut ticket,
        )
    } {
        SiftStatus::Ok => Ok(ticket),
        failed => Err(failed),
    }
}

fn select_every_hit(app: *mut SiftApp, query: &str, account: SiftId) -> Result<u32, SiftStatus> {
    let answers: &'static Selected = Box::leak(Box::default());
    let ticket = ask_every_hit(app, query, account, answers)?;
    settle(app);
    let answers = answers.lock().expect("selected");
    assert_eq!(
        answers.len(),
        1,
        "a selection is answered once: {answers:?}"
    );
    assert_eq!(answers[0].0, ticket);
    answers[0].1
}

/// #484: which of the two lists a drawn row crosses in decides whether it is asked the query's
/// operators again.
#[test]
fn a_drawn_row_is_asked_again_only_where_it_crossed_as_a_local_one() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let drawn = found(app, "before:2999-01-01", None, 1).ids;
    for (rows, selected) in [([&drawn[..], &[]], 0), ([&[], &drawn[..]], 1)] {
        let answers: &'static Selected = Box::leak(Box::default());
        let every = SiftId::from_u128(0);
        let ticket =
            ask_every_hit_beside(app, "before:1970-01-02", every, rows, answers).expect("asked");
        settle(app);
        assert_eq!(*answers.lock().expect("selected"), [(ticket, Ok(selected))]);
    }
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-17 over search results (#294): Select All is every hit, permanent delete is absent over
/// it, and one gesture and one undo cover all of it.
#[test]
fn every_hit_is_selected_acted_on_and_undone_as_one_gesture() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    let query = "before:2999-01-01";
    // A page of one, so every hit is more than the shell has drawn.
    let first = found(app, query, None, 1);
    assert_eq!(first.more, 1, "the corpus has too few messages to page");
    let first = first.ids;

    // Whether the selection was made over search results crosses with it: that is what the
    // presentation layer withholds permanent delete from several hits on.
    let from_search = || {
        // SAFETY: `app` is the live layer this test started.
        let layer = unsafe { layer(app) }.expect("a layer");
        layer
            .session
            .lock()
            .expect("session")
            .app()
            .selection_from_search
    };
    let every = select_every_hit(app, query, SiftId::from_u128(0)).expect("selected");
    assert!(every > 1, "{every}");
    assert!(from_search(), "every hit was not marked as search results");
    assert_eq!(available(app, "message.permanently-delete"), 0);
    assert_eq!(available(app, "message.archive"), 1);
    assert_eq!(
        unsafe { sift_select(app, first.as_ptr(), first.len()) },
        SiftStatus::Ok
    );
    assert!(
        !from_search(),
        "a folder's selection read as search results"
    );
    assert_eq!(
        unsafe { sift_select_hits(app, first.as_ptr(), first.len()) },
        SiftStatus::Ok
    );
    assert!(
        from_search(),
        "picked hits were not marked as search results"
    );

    assert_eq!(
        select_every_hit(app, query, SiftId::from_u128(0)),
        Ok(every)
    );
    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    let id = "message.archive";
    let status = unsafe {
        sift_invoke_action(
            app,
            id.as_ptr(),
            id.len(),
            core::ptr::null(),
            0,
            0,
            &raw mut gesture,
        )
    };
    assert_eq!(status, SiftStatus::Ok);
    assert_eq!(gesture.enqueued, every, "not every hit was archived");
    let mut record = SiftUndoable {
        messages: 0,
        timed: 0,
        remaining_millis: 0,
        intent: SiftStr::new(""),
        junk_reporting: SiftJunkReporting(u32::MAX),
    };
    assert_eq!(
        unsafe { sift_undoable(app, &raw mut record) },
        SiftStatus::Ok
    );
    assert_eq!(record.messages, every, "the undo is not the whole gesture");
    // Archived, so nothing is a hit any more.
    assert_eq!(select_every_hit(app, query, SiftId::from_u128(0)), Ok(0));

    let mut reversal = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    assert_eq!(
        unsafe { sift_undo_last(app, &raw mut reversal) },
        SiftStatus::Ok
    );
    assert_eq!(
        reversal.enqueued, every,
        "one undo did not restore every hit"
    );

    // An account the installation does not hold is refused, not read as every account.
    assert_eq!(
        select_every_hit(app, query, SiftId::from_u128(u128::MAX)),
        Err(SiftStatus::Failed)
    );
    let _ = unsafe { sift_shutdown(app) };
}
