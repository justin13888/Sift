use super::*;

/// The answer to [`sift_request_document`], delivered on the shell's main loop (D-48).
///
/// `ticket` is the one the request returned. `status` is [`SiftStatus::Ok`] with `document`
/// non-null; [`SiftStatus::Throttled`] with `retry_after_millis` the delay the provider asked
/// for, after which the shell may ask again; or [`SiftStatus::Failed`] — which is also how a
/// request a newer one from the same `context` superseded is answered, so a shell that
/// compares tickets discards it. `document` is null unless the status is `Ok`.
///
/// **The document stays open** until [`sift_close_document`], exactly as an open always has:
/// its strings outlive the callback, and a shell that drops one must close its token. Receive,
/// record, return — D-48.
pub type SiftDocumentCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after_millis: u64,
    document: *const SiftDocument<'_>,
);

/// The answer to [`sift_request_source`]: as [`SiftDocumentCallback`], with the message's
/// whole source as inert text, valid for the callback only (D-66). Null unless `Ok`.
pub type SiftSourceCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after_millis: u64,
    source: SiftStr<'_>,
);

/// The answer to [`sift_request_attachments`]: as [`SiftDocumentCallback`], with FR-10's
/// rows, valid for the callback only (D-66). Empty unless `Ok`.
pub type SiftAttachmentsCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after_millis: u64,
    rows: SiftRows<'_, SiftAttachment<'_>>,
);

/// Ask for a message's body: its chosen part, run through the seven stages (#258).
///
/// **Returns at once, and never waits on a provider.** A body the cache holds is rendered and
/// answered on the next hop with no provider asked and no adapter lent. Otherwise the request
/// is queued for whoever has the account: a job that has it lent — a sync between its pages, a
/// flush or a server search between its round trips — serves it through the conversation it
/// already has open, and otherwise the worker borrows the account for it alone. It is never
/// refused as busy (D-122 as amended).
///
/// The answer arrives through `callback`, on the shell's main loop, exactly once for the
/// ticket written to `ticket`. A newer request with the same `context` supersedes this one,
/// which is then answered as failed, and its document — where one was rendered — revoked
/// rather than handed over. A shell may therefore retain `context` for the request and release
/// it in the callback.
///
/// `dark` asks for the dark transform. `increased_contrast` is the system's increased-contrast
/// preference, which raises the threshold the transform's contrast repair targets. Each is
/// nonzero for true.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_document(
    app: *mut SiftApp,
    message: SiftId,
    dark: u8,
    increased_contrast: u8,
    callback: SiftDocumentCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            request_body(
                layer,
                message,
                sift_app::body::Kind::Document {
                    dark: dark != 0,
                    increased_contrast: increased_contrast != 0,
                },
                crate::layer::Reply::Document(callback),
                context,
            )
        })
    }
}

/// What a sender's FR-28 verdict, read after its body was drawn, changes for the reader (#269)
/// — and what the filter engine does, where it was built after the body was drawn (#120).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftReconsidered {
    /// Nonzero where "always load from this sender" now has an attested sender to key on. The
    /// document on screen is judged by the verdict from now on, so the bar's button acts on it
    /// without the body being opened again.
    pub may_always_allow: u8,
    /// Nonzero where the verdict, or the engine, permits content the document on screen was
    /// drawn withholding — the one case to open the body again, because only a new document can
    /// load what the body view was already refused. Zero means the body stays as it is.
    pub permits_more: u8,
}

/// The answer to [`sift_request_verdict`]: as [`SiftDocumentCallback`], with what the verdict
/// changes, valid for the callback only (D-66). Null unless `Ok`.
pub type SiftVerdictCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after_millis: u64,
    reconsidered: *const SiftReconsidered,
);

/// Ask what a message's FR-28 verdict changes, for a document that arrived with `verifying`
/// set (#269).
///
/// The read itself is already queued — the cached open queued it — and this takes it over
/// rather than adding a second, so a shell may ask for every such document. As
/// [`sift_request_document`] otherwise: it returns at once, is answered exactly once through
/// `callback` on the main loop, and a newer request with the same `context` supersedes it.
/// Answered at once where the verdict is stored already — unless the document was refused
/// something only because the filter engine is still being built, and then when the build comes
/// back, whatever it came to (#120).
///
/// # Safety
/// As [`sift_request_document`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_verdict(
    app: *mut SiftApp,
    message: SiftId,
    callback: SiftVerdictCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            request_body(
                layer,
                message,
                sift_app::body::Kind::Verdict,
                crate::layer::Reply::Verdict(callback),
                context,
            )
        })
    }
}

/// FR-9's raw view: ask for a message's whole RFC 5322 source — D-126's one whole-message
/// fetch, made now because the person asked to see it (#258).
///
/// As [`sift_request_document`]: it returns at once, is queued for whoever has the account,
/// and is answered once through `callback` on the main loop. **Inert text, never markup** — a
/// shell draws it as text in a native view and never hands it to the body view, so N-1 and the
/// no-script rule hold by construction. Bytes that are not UTF-8 arrive replaced.
///
/// Refused past L-36 rather than truncated, and where the provider has no whole-message form.
/// Read by message rather than through a document, so a sealed message has a source like any
/// other. Nothing is kept: the text is the callback's, and asking again fetches again.
///
/// # Safety
/// As [`sift_request_document`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_source(
    app: *mut SiftApp,
    message: SiftId,
    callback: SiftSourceCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            request_body(
                layer,
                message,
                sift_app::body::Kind::Source,
                crate::layer::Reply::Source(callback),
                context,
            )
        })
    }
}

/// FR-10's list: ask for a message's attachments (#258).
///
/// **Read from the structure its open already fetched** where a document of the message is
/// open, and answered on the next hop with nothing asked of anyone — which is the case a reader
/// asks in, under the body it just drew. Otherwise queued, as [`sift_request_document`] is,
/// for the structure alone: nothing is downloaded.
///
/// # Safety
/// As [`sift_request_document`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_attachments(
    app: *mut SiftApp,
    message: SiftId,
    callback: SiftAttachmentsCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            request_body(
                layer,
                message,
                sift_app::body::Kind::Attachments,
                crate::layer::Reply::Attachments(callback),
                context,
            )
        })
    }
}

/// The three reads' one body: issue a ticket, supersede the reader's older request of the
/// same kind, and either answer at once or queue for whoever has the account (#258).
fn request_body(
    layer: &Layer,
    message: SiftId,
    kind: sift_app::body::Kind,
    reply: crate::layer::Reply,
    context: *mut c_void,
) -> Result<u64, ()> {
    let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
    request(layer, reply, context, |app, ticket| {
        app.request_body(sift_app::body::Request {
            ticket,
            message: id,
            kind,
        })
    })
}

/// Every request's one body — a read's or a save's: issue a ticket, supersede the reader's
/// older request of the same kind where the kind supersedes, and let `ask` answer it at once
/// or queue it for whoever has the account. `ask` says whether it queued.
///
/// **The session, then the sinks** — the order every path that takes both takes them in.
pub(super) fn request(
    layer: &Layer,
    reply: crate::layer::Reply,
    context: *mut c_void,
    ask: impl FnOnce(&mut sift_app::App, u64) -> bool,
) -> Result<u64, ()> {
    let (ticket, queued, answered) = {
        let mut session = layer.session.lock().map_err(|_| ())?;
        let mut sinks = layer.bodies.lock().map_err(|_| ())?;
        sinks.next += 1;
        let ticket = sinks.next;
        if reply.supersedes() {
            let key = (context as usize, reply.kind());
            if let Some(older) = sinks.current.insert(key, ticket) {
                // Still waiting: withdrawn, and answered as failed. Already being served: its
                // answer is found stale at the hop.
                session.app_mut().withdraw_body(older);
            }
        }
        sinks.sinks.insert(
            ticket,
            crate::layer::BodySink {
                context: context as usize,
                reply,
            },
        );
        drop(sinks);
        let app = session.app_mut();
        let queued = ask(app, ticket);
        (ticket, queued, app.bodies_answered())
    };
    if queued && !layer.dispatch(crate::layer::Job::Bodies) {
        // Nothing will serve it, which happens only once the layer is shutting down.
        if let Ok(mut session) = layer.session.lock() {
            session.app_mut().withdraw_body(ticket);
        }
    }
    if answered || queued {
        // Posted rather than run: answering inside the call that asked would hand the shell a
        // callback from inside its own call, which is D-48's reentrancy. Where the request is
        // queued this hop only delivers the supersession it may have caused; the answer itself
        // is hopped by whoever serves it.
        crate::layer::post(
            layer,
            Task::Answered {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    }
    Ok(ticket)
}

/// One answer, decided under the locks and handed over with none held.
struct Ready {
    ticket: u64,
    sink: crate::layer::BodySink,
    result: Result<sift_app::body::Answer, sift_app::body::Failure>,
    message: sift_foundation::identity::LocalId,
}

/// Hand every body request's answer to the reader that asked — #258, on the shell's loop.
///
/// An answer to a ticket that is no longer its reader's newest is **stale**: the selection
/// moved on while it was fetched. Its document is revoked here rather than handed over, so no
/// token outlives a reader that never saw it, and the reader is answered with a failure it
/// discards. Every lock is let go of before a callback, for the reason [`deliver`] gives.
pub(super) fn deliver_bodies(layer: &Layer) {
    use sift_app::body::{Answer, Failure};
    let replies: Vec<Ready> = {
        let Ok(mut session) = layer.session.lock() else {
            return;
        };
        let answered = session.app_mut().take_answered();
        if answered.is_empty() {
            return;
        }
        let Ok(mut sinks) = layer.bodies.lock() else {
            return;
        };
        let mut replies = Vec::with_capacity(answered.len());
        for answer in answered {
            let sink = sinks.sinks.remove(&answer.ticket);
            let current = sink.is_some_and(|sink| {
                // A save is never stale: the file it wrote is there either way.
                if !sink.reply.supersedes() {
                    return true;
                }
                let key = (sink.context, sink.reply.kind());
                let current = sinks.current.get(&key) == Some(&answer.ticket);
                if current {
                    sinks.current.remove(&key);
                }
                current
            });
            let result = match answer.result {
                Ok(Answer::Document(document)) if !current => {
                    session.app_mut().close_document(&document.token);
                    Err(Failure::Failed("superseded".to_owned()))
                }
                Ok(Answer::Document(document)) => {
                    // **What makes D-98's `OpenMessage` scope reachable**: every action scoped
                    // to an open message reads this.
                    session.app_mut().open_message = Some(answer.message);
                    Ok(Answer::Document(document))
                }
                Ok(_) if !current => Err(Failure::Failed("superseded".to_owned())),
                result => result,
            };
            // A sink is missing only for a ticket nobody holds — there is no one to answer.
            if let Some(sink) = sink {
                replies.push(Ready {
                    ticket: answer.ticket,
                    sink,
                    result,
                    message: answer.message,
                });
            }
        }
        replies
    };
    for reply in replies {
        answer_reader(layer, reply);
    }
}

/// One reader's answer, through the callback its kind takes.
fn answer_reader(layer: &Layer, reply: Ready) {
    use crate::layer::Reply as Callback;
    use sift_app::body::{Answer, Failure};
    let context = reply.sink.context as *mut c_void;
    let (status, retry_after) = match &reply.result {
        Ok(_) => (SiftStatus::Ok, 0),
        Err(Failure::Throttled { retry_after_millis }) => {
            (SiftStatus::Throttled, *retry_after_millis)
        }
        Err(Failure::Failed(_)) => (SiftStatus::Failed, 0),
    };
    match (reply.sink.reply, reply.result) {
        (Callback::Document(callback), Ok(Answer::Document(document))) => {
            let Some(view) = hold_document(layer, reply.message, *document) else {
                callback(
                    context,
                    reply.ticket,
                    SiftStatus::Failed,
                    0,
                    core::ptr::null(),
                );
                return;
            };
            callback(context, reply.ticket, SiftStatus::Ok, 0, &raw const view);
        }
        (Callback::Source(callback), Ok(Answer::Source(source))) => {
            // Owned here and lent for the callback only — D-66. Nothing of it is kept.
            callback(
                context,
                reply.ticket,
                SiftStatus::Ok,
                0,
                SiftStr::new(&source),
            );
        }
        (Callback::Attachments(callback), Ok(Answer::Attachments(listed))) => {
            // SAFETY: the rows borrow from `listed`, which outlives the callback they are lent
            // to and is dropped after it.
            let rows: Vec<SiftAttachment<'_>> = listed
                .iter()
                .map(|a| unsafe { SiftAttachment::of(a) })
                .collect();
            callback(
                context,
                reply.ticket,
                SiftStatus::Ok,
                0,
                SiftRows::new(&rows),
            );
        }
        (Callback::Save(callback), Ok(Answer::Saved { written, warning })) => {
            let outcome = SiftSaveOutcome {
                written,
                warning: warning_bits(warning),
            };
            callback(context, reply.ticket, SiftStatus::Ok, 0, &raw const outcome);
        }
        (Callback::Verdict(callback), Ok(Answer::Reconsidered(reconsidered))) => {
            let answer = SiftReconsidered {
                may_always_allow: u8::from(reconsidered.may_always_allow),
                permits_more: u8::from(reconsidered.permits_more),
            };
            callback(context, reply.ticket, SiftStatus::Ok, 0, &raw const answer);
        }
        (Callback::Verdict(callback), _) => {
            let status = if status == SiftStatus::Ok {
                SiftStatus::Failed
            } else {
                status
            };
            callback(
                context,
                reply.ticket,
                status,
                retry_after,
                core::ptr::null(),
            );
        }
        // A failure, or — which the queue never produces — an answer of another kind.
        (Callback::Save(callback), _) => {
            let status = if status == SiftStatus::Ok {
                SiftStatus::Failed
            } else {
                status
            };
            callback(
                context,
                reply.ticket,
                status,
                retry_after,
                core::ptr::null(),
            );
        }
        (Callback::Document(callback), _) => {
            let status = if status == SiftStatus::Ok {
                SiftStatus::Failed
            } else {
                status
            };
            callback(
                context,
                reply.ticket,
                status,
                retry_after,
                core::ptr::null(),
            );
        }
        (Callback::Source(callback), _) => {
            let status = if status == SiftStatus::Ok {
                SiftStatus::Failed
            } else {
                status
            };
            callback(context, reply.ticket, status, retry_after, SiftStr::null());
        }
        (Callback::Attachments(callback), _) => {
            let status = if status == SiftStatus::Ok {
                SiftStatus::Failed
            } else {
                status
            };
            callback(
                context,
                reply.ticket,
                status,
                retry_after,
                SiftRows::empty(),
            );
        }
    }
}

/// Keep a rendered document until [`sift_close_document`], and answer the view of it a reader
/// is handed. The strings outlive the callback, so they are held by the layer and keyed on the
/// token — closing the document is what frees them, which is the same gesture that revokes the
/// token: one lifetime, not two.
fn hold_document(
    layer: &Layer,
    message: sift_foundation::identity::LocalId,
    document: sift_app::document::Document,
) -> Option<SiftDocument<'static>> {
    let blocked = u32::try_from(document.blocked).unwrap_or(u32::MAX);
    let images_held_seconds = document
        .images_held
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX));
    let positions = u32::try_from(document.fetching_positions).unwrap_or(u32::MAX);
    let links = u32::try_from(document.links.len()).unwrap_or(u32::MAX);
    let may_always_allow = u8::from(document.may_always_allow);
    let has_unsubscribe = u8::from(document.unsubscribe.is_some());
    let has_invitation = u8::from(document.invitation.is_some());
    let verifying = u8::from(document.verifying);
    let (sealed, scheme) = sealed_words(document.sealed);
    let token = document.token.clone();
    let mut open = layer.documents.lock().ok()?;
    let entry = open.entry(token).or_insert_with(|| {
        let mut held = OpenDocument {
            message,
            document,
            withheld: Vec::new(),
            links: Vec::new(),
            undelivered: Vec::new(),
        };
        // SAFETY: the rows borrow from `held.document`, which is moved into the map in this
        // same expression and removed only by `sift_close_document` — the call that also tells
        // the shell to stop using them.
        held.withheld = held
            .document
            .withheld
            .iter()
            .map(|w| unsafe { SiftWithheld::of(w) })
            .collect();
        held.links = held
            .document
            .links
            .iter()
            .map(|l| unsafe { SiftLink::of(l) })
            .collect();
        held
    });
    // SAFETY: as above — the strings live in `layer.documents` until the document is closed.
    Some(unsafe {
        SiftDocument {
            html: SiftStr::new(extend(&entry.document.html)),
            token: SiftStr::new(extend(&entry.document.token)),
            fetching_positions: positions,
            blocked,
            images_held_seconds,
            links,
            may_always_allow,
            has_unsubscribe,
            has_invitation,
            verifying,
            sealed,
            scheme,
        }
    })
}

/// Serve every body request waiting for a provider, on the worker — #258. Each answer is hopped
/// to the shell's loop as it is made, by the hold itself.
pub(super) fn serve_bodies(layer: &Layer) {
    sift_app::App::serve_bodies_held(&mut crate::layer::Held::new(layer), None);
}

/// After a job that lent adapters: anything still waiting for one of them is served now.
pub(super) fn serve_waiting(layer: &Layer) {
    let waiting = layer
        .session
        .lock()
        .is_ok_and(|session| session.app().bodies_pending());
    if waiting {
        let _ = layer.dispatch(crate::layer::Job::Bodies);
    }
}
