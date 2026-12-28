use super::*;

/// Add the replayed account, sync it, and hand back the hostile message's identity.
///
/// The layer must have been started with [`run_inline`], because the delivery this reads
/// arrives through D-48's hop and a schedule that drops the ticket delivers nothing.
pub(super) fn hostile_message(app: *mut SiftApp) -> SiftId {
    SiftId::from_u128(synced_ends(app).oldest)
}

/// As [`hostile_message`], but the newest message: an ordinary one, whose body carries
/// the corpus's between-the-thresholds colour pair.
pub(super) fn ordinary_message(app: *mut SiftApp) -> SiftId {
    SiftId::from_u128(synced_ends(app).newest)
}

pub(super) fn synced_ends(app: *mut SiftApp) -> Ends {
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, name);

    // The oldest of the three, which is the hostile one. Read through the same row
    // projection the list draws from rather than through a test-only path — the point of
    // driving the boundary is that nothing here is a second way in.
    //
    // The accumulator travels as the callback's own context rather than as a static,
    // because these tests run in parallel and a static would make them one test with a
    // race in it.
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
                SiftId::from_u128(0),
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
    assert_ne!(
        ends.oldest_at,
        u64::MAX,
        "the observation delivered no rows"
    );
    let _ = unsafe { sift_cancel_observation(app, observation) };
    ends
}

pub(super) fn open(app: *mut SiftApp, message: SiftId) -> SiftDocument<'static> {
    open_as(app, message, 0, 0)
}

fn open_as(
    app: *mut SiftApp,
    message: SiftId,
    dark: u8,
    increased_contrast: u8,
) -> SiftDocument<'static> {
    let heard: &'static Heard = Box::leak(Box::default());
    let ticket = ask_document(app, message, dark, increased_contrast, heard);
    let answer = heard.answer(app, ticket);
    assert_eq!(answer.status, SiftStatus::Ok, "the body was not opened");
    answer
        .document
        .expect("an opened body carries its document")
}

/// What one body request was answered with, copied out of the callback.
pub(super) struct Answer {
    ticket: u64,
    pub(super) status: SiftStatus,
    pub(super) retry_after: u64,
    /// The document's strings live in the layer until it is closed, so the record itself
    /// is kept rather than copied.
    pub(super) document: Option<SiftDocument<'static>>,
    pub(super) source: Option<String>,
    /// Media type, file name, display name and warning bits — the strings copied, because
    /// the rows are the callback's alone.
    pub(super) attachments: Vec<(String, String, String, u32)>,
    /// What a save wrote: its byte count and its warning bits.
    pub(super) saved: Option<(u64, u32)>,
    /// What a verdict changes: *always allow*, whether to open the body again, and whether the
    /// header declares where to unsubscribe.
    pub(super) reconsidered: Option<(u8, u8, u8)>,
}

/// The answers one test's requests were given — the callbacks' context, per test.
#[derive(Default)]
pub(super) struct Heard(std::sync::Mutex<Vec<Answer>>);

impl Heard {
    pub(super) fn context(&'static self) -> *mut c_void {
        core::ptr::from_ref(self).cast_mut().cast()
    }

    fn push(context: *mut c_void, answer: Answer) {
        // SAFETY: the context is a test's leaked `Heard`, which outlives the layer.
        let heard = unsafe { &*context.cast::<Self>() };
        heard.0.lock().expect("heard").push(answer);
    }

    /// The answer to `ticket`, once the worker has done what it was handed — bounded, so a
    /// request nobody answers fails the test rather than hanging it.
    pub(super) fn answer(&self, app: *mut SiftApp, ticket: u64) -> Answer {
        settle(app);
        self.take(ticket)
            .unwrap_or_else(|| panic!("ticket {ticket} was never answered"))
    }

    pub(super) fn take(&self, ticket: u64) -> Option<Answer> {
        let mut heard = self.0.lock().expect("heard");
        let at = heard.iter().position(|a| a.ticket == ticket)?;
        Some(heard.remove(at))
    }

    pub(super) fn count(&self) -> usize {
        self.0.lock().expect("heard").len()
    }
}

fn answer(ticket: u64, status: SiftStatus, retry_after: u64) -> Answer {
    Answer {
        ticket,
        status,
        retry_after,
        document: None,
        source: None,
        attachments: Vec::new(),
        saved: None,
        reconsidered: None,
    }
}

pub(super) extern "C" fn heard_verdict(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after: u64,
    reconsidered: *const SiftReconsidered,
) {
    let mut heard = answer(ticket, status, retry_after);
    // SAFETY: valid for this callback, and copied before it returns.
    heard.reconsidered = (!reconsidered.is_null()).then(|| {
        let r = unsafe { *reconsidered };
        (r.may_always_allow, r.permits_more, r.declares_unsubscribe)
    });
    Heard::push(context, heard);
}

/// #269, on the boundary — the reader's request to hear what a verdict changes is answered
/// exactly once, through its own callback. The corpus's account declares its verdict comes
/// with the envelope, so a cached open with none stored is final: not verifying, and the
/// request is answered that nothing changes and the body is not to be opened again.
#[test]
fn a_cached_open_without_a_verdict_is_answered_what_the_verdict_changes() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let first = open(app, message);
    assert_eq!(first.verifying, 0, "a fetched open read the verdict itself");
    {
        let layer = unsafe { layer(app) }.expect("a live layer");
        let mut session = layer.session.lock().expect("session");
        session
            .app_mut()
            .account("mail")
            .expect("open")
            .store
            .store
            .execute("DELETE FROM authentication_result", ())
            .expect("cleared");
    }
    let cached = open(app, message);
    assert_eq!(
        cached.verifying, 0,
        "an account that does not declare the per-message read was to be asked"
    );

    let heard: &'static Heard = Box::leak(Box::default());
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_verdict(
                app,
                message,
                heard_verdict,
                heard.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    let answer = heard.answer(app, ticket);
    assert_eq!(answer.status, SiftStatus::Ok);
    assert_eq!(answer.reconsidered, Some((0, 0, 0)));
    assert_eq!(heard.count(), 0, "answered more than once");
    let _ = unsafe { sift_shutdown(app) };
}

extern "C" fn heard_save(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after: u64,
    outcome: *const SiftSaveOutcome,
) {
    let mut heard = answer(ticket, status, retry_after);
    // SAFETY: non-null only with `Ok`, and valid for this callback.
    heard.saved = (!outcome.is_null()).then(|| {
        let outcome = unsafe { &*outcome };
        (outcome.written, outcome.warning)
    });
    Heard::push(context, heard);
}

pub(super) fn ask_save(app: *mut SiftApp, plan: u64, heard: &'static Heard) -> (SiftStatus, u64) {
    let mut ticket = 0;
    let status = unsafe {
        sift_request_attachment_save(app, plan, heard_save, heard.context(), &raw mut ticket)
    };
    (status, ticket)
}

/// Run `work` on a thread that is not the shell's loop — where a job runs — and wait for
/// it. A test drives a job's steps by hand, and #262's guard fails any provider round
/// trip made on the thread that initialized the layer.
pub(super) fn as_a_job<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    std::thread::scope(|scope| scope.spawn(work).join().expect("the job's thread"))
}

/// What one flush was answered with.
#[derive(Debug, Clone, Copy)]
pub(super) struct FlushHeard {
    ticket: u64,
    pub(super) status: SiftStatus,
    pub(super) flush: Option<SiftFlush>,
}

#[derive(Default)]
pub(super) struct Flushes(std::sync::Mutex<Vec<FlushHeard>>);

extern "C" fn heard_flush(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    flush: *const SiftFlush,
) {
    // SAFETY: the context is a test's leaked `Flushes`; `flush` is valid for this callback.
    let flushes = unsafe { &*context.cast::<Flushes>() };
    let flush = (!flush.is_null()).then(|| unsafe { *flush });
    flushes.0.lock().expect("flushes").push(FlushHeard {
        ticket,
        status,
        flush,
    });
}

pub(super) fn ask_flush(app: *mut SiftApp, name: &str, flushes: &'static Flushes) -> u64 {
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_flush(
                app,
                name.as_ptr(),
                name.len(),
                heard_flush,
                core::ptr::from_ref(flushes).cast_mut().cast(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    ticket
}

impl Flushes {
    pub(super) fn take(&self, ticket: u64) -> Option<FlushHeard> {
        let mut heard = self.0.lock().expect("flushes");
        let at = heard.iter().position(|f| f.ticket == ticket)?;
        Some(heard.remove(at))
    }
}

extern "C" fn heard_document(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after: u64,
    document: *const SiftDocument<'_>,
) {
    let mut heard = answer(ticket, status, retry_after);
    // SAFETY: non-null only with `Ok`, and its strings live until the document is closed.
    heard.document = (!document.is_null())
        .then(|| unsafe { core::ptr::read(document.cast::<SiftDocument<'static>>()) });
    Heard::push(context, heard);
}

extern "C" fn heard_source(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after: u64,
    source: SiftStr<'_>,
) {
    let mut heard = answer(ticket, status, retry_after);
    // SAFETY: valid for this callback, and copied before it returns.
    heard.source = unsafe { source.as_str() }.map(str::to_owned);
    Heard::push(context, heard);
}

extern "C" fn heard_attachments(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after: u64,
    rows: SiftRows<'_, SiftAttachment<'_>>,
) {
    let mut heard = answer(ticket, status, retry_after);
    // SAFETY: valid for this callback, and copied before it returns.
    heard.attachments = unsafe { rows.as_slice() }
        .iter()
        .map(|row| {
            (
                text(row.media_type),
                text(row.file_name),
                text(row.display_name),
                row.warning,
            )
        })
        .collect();
    Heard::push(context, heard);
}

pub(super) fn ask_document(
    app: *mut SiftApp,
    message: SiftId,
    dark: u8,
    increased_contrast: u8,
    heard: &'static Heard,
) -> u64 {
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_document(
                app,
                message,
                dark,
                increased_contrast,
                heard_document,
                heard.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    ticket
}

pub(super) fn ask_source(app: *mut SiftApp, message: SiftId, heard: &'static Heard) -> u64 {
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_source(app, message, heard_source, heard.context(), &raw mut ticket)
        },
        SiftStatus::Ok
    );
    ticket
}

pub(super) fn ask_attachments(app: *mut SiftApp, message: SiftId, heard: &'static Heard) -> u64 {
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_attachments(
                app,
                message,
                heard_attachments,
                heard.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    ticket
}

#[test]
fn the_increased_contrast_preference_reaches_the_repair_across_the_boundary() {
    // The UI shell: the system's increased-contrast preference raises the threshold the
    // dark transform's repair targets. The ordinary fixture's `#383838` on white
    // transforms to a pair between the two thresholds, so the three renders differ
    // exactly where the preference is honoured: dark changes the body, and the preference
    // then changes it again. Light with the preference set is light — it is a threshold,
    // not a transform of its own.
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);

    // Each render is a new document, so its image addresses carry its own token (#279):
    // compared with the token taken out, so only what the transform wrote can differ.
    let body =
        |document: SiftDocument<'static>| text(document.html).replace(&text(document.token), "");
    let light = body(open_as(app, message, 0, 0));
    let light_raised = body(open_as(app, message, 0, 1));
    let ordinary = body(open_as(app, message, 1, 0));
    let raised = body(open_as(app, message, 1, 1));

    assert_eq!(
        light, light_raised,
        "the preference acted with dark mode off"
    );
    assert_ne!(light, ordinary, "the dark transform did not run");
    assert_ne!(
        ordinary, raised,
        "the preference did not reach the transform's contrast repair"
    );
    let _ = unsafe { sift_shutdown(app) };
}
