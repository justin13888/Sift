use super::*;

use sift_layer::{BodyAnswer, OpenDocument};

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
/// **Returns at once, and never waits on a provider or on a render.** A body the cache holds is
/// rendered on a lane of its own, with the session let go of, no provider asked and no adapter
/// lent (#492). Otherwise the request is queued for whoever has the account: a job that has it
/// lent — a sync between its pages, a flush or a server search between its round trips — serves
/// it through the conversation it already has open, and otherwise the worker borrows the
/// account for it alone; what it fetched is then rendered in the same way. It is never refused
/// as busy (D-122 as amended).
///
/// The answer arrives through `callback`, on the shell's main loop, exactly once for the
/// ticket written to `ticket`. A newer request with the same `context` supersedes this one,
/// which is then answered as failed without waiting for its fetch or its render, and registers
/// no document; one rendered and not yet handed over is revoked. A shell may therefore retain
/// `context` for the request and release it in the callback.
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
            let reader = context as usize;
            layer(app)?.request_document(
                reader,
                message.message(),
                dark != 0,
                increased_contrast != 0,
                move |ticket, answer| {
                    let context = reader as *mut c_void;
                    let (status, retry_after) = answer_status(&answer);
                    // The strings are the layer's, which holds the document until the shell closes it.
                    let view = ready(answer).map(|open| SiftDocument::of(&open));
                    let document = view.as_ref().map_or(core::ptr::null(), core::ptr::from_ref);
                    callback(context, ticket, status, retry_after, document);
                },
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
    /// Nonzero where the message's own header declares FR-42's destination. Whatever this says,
    /// a shell showing one reads it again with [`sift_document_unsubscribe`], because the
    /// verdict also decides its warning.
    pub declares_unsubscribe: u8,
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
            let reader = context as usize;
            layer(app)?.request_verdict(reader, message.message(), move |ticket, answer| {
                let context = reader as *mut c_void;
                let (status, retry_after) = answer_status(&answer);
                let answer = ready(answer).map(|r| SiftReconsidered {
                    may_always_allow: u8::from(r.may_always_allow),
                    permits_more: u8::from(r.permits_more),
                    declares_unsubscribe: u8::from(r.unsubscribe.is_some()),
                });
                let reconsidered = answer
                    .as_ref()
                    .map_or(core::ptr::null(), core::ptr::from_ref);
                callback(context, ticket, status, retry_after, reconsidered);
            })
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
            let reader = context as usize;
            layer(app)?.request_source(reader, message.message(), move |ticket, answer| {
                let context = reader as *mut c_void;
                let (status, retry_after) = answer_status(&answer);
                // Owned here and lent for the callback only — D-66. Nothing of it is kept.
                let source = ready(answer);
                let source = source.as_deref().map_or_else(SiftStr::null, SiftStr::new);
                callback(context, ticket, status, retry_after, source);
            })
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
            let reader = context as usize;
            layer(app)?.request_attachments(reader, message.message(), move |ticket, answer| {
                let context = reader as *mut c_void;
                let (status, retry_after) = answer_status(&answer);
                let listed = ready(answer);
                let rows: Option<Vec<SiftAttachment<'_>>> = listed
                    .as_ref()
                    // SAFETY: the rows borrow from `listed`, which outlives the callback they
                    // are lent to and is dropped after it.
                    .map(|listed| listed.iter().map(|a| SiftAttachment::of(a)).collect());
                let rows = rows.as_deref().map_or_else(SiftRows::empty, SiftRows::new);
                callback(context, ticket, status, retry_after, rows);
            })
        })
    }
}

/// The two words every reader's answer carries beside what it holds: its status, and how long
/// a throttle asked to wait.
pub(super) const fn answer_status<T>(answer: &BodyAnswer<T>) -> (SiftStatus, u64) {
    match answer {
        BodyAnswer::Ready(_) => (SiftStatus::Ok, 0),
        BodyAnswer::Throttled { retry_after_millis } => {
            (SiftStatus::Throttled, *retry_after_millis)
        }
        BodyAnswer::Failed => (SiftStatus::Failed, 0),
    }
}

/// What a reader's answer holds, where it holds anything.
pub(super) fn ready<T>(answer: BodyAnswer<T>) -> Option<T> {
    match answer {
        BodyAnswer::Ready(held) => Some(held),
        BodyAnswer::Throttled { .. } | BodyAnswer::Failed => None,
    }
}

impl SiftDocument<'static> {
    /// # Safety
    /// The layer must hold `open` until the document is closed — the call that also tells the
    /// shell to stop using it.
    unsafe fn of(open: &OpenDocument) -> Self {
        let document = &open.document;
        let (sealed, scheme) = sealed_words(document.sealed);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        // SAFETY: the caller's obligation.
        let (html, token) = unsafe { (extend(&document.html), extend(&document.token)) };
        Self {
            html: SiftStr::new(html),
            token: SiftStr::new(token),
            fetching_positions: count(document.fetching_positions),
            blocked: count(document.blocked),
            images_held_seconds: document
                .images_held
                .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX)),
            links: count(document.links.len()),
            may_always_allow: u8::from(document.may_always_allow),
            has_unsubscribe: u8::from(open.unsubscribe().is_some()),
            has_invitation: u8::from(document.invitation.is_some()),
            verifying: u8::from(document.verifying),
            sealed,
            scheme,
        }
    }
}
