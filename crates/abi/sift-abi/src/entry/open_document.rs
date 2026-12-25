use super::*;

use sift_layer::model::{Pressure, PressureTier};

/// FR-29's disclosure: every refused position in an open document, and the rule behind it.
///
/// The rows borrow from the document and are valid until [`sift_close_document`]. That is one
/// lifetime rather than two that can disagree — the revocation that kills the addresses is the
/// same call that frees the rows describing them.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_withheld(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftRows<'static, SiftWithheld<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let open = handle.layer.document(borrowed(token, token_len)?)?;
            handle.lend_document(open, |held| &held.withheld)
        })
    }
}

/// FR-8 — the user allows this message's remote content, once or for this sender.
///
/// **The two controls are different things and this is where the difference lives.**
/// `durable` zero lets the document that is open fetch, and dies with its token, so
/// re-opening the same message asks again. `durable` non-zero writes the sender into the
/// allowance list and survives. A single flag serving both would silently make a transient
/// choice permanent, which is the failure a user can neither see nor undo.
///
/// The shell holds a token, never an origin. Which sender a durable allowance keys on is the
/// layer's to resolve, from what authenticated the message — so a shell cannot name a sender
/// it was not given, and cannot key an allowance on one that authenticated nothing. Where
/// there is nothing to key on this **fails**, and the interface must not have offered the
/// control: `SiftDocument::may_always_allow` is what says so before it is pressed.
///
/// **Answered in the call, because it is bounded** (#262). `durable` zero touches memory
/// only. `durable` non-zero writes one row to the account's own store — a single statement,
/// keyed on the origin so that a repeat writes nothing — which is the same size of store write
/// a triage gesture makes to journal its intent before it returns (D-51). Neither reaches a
/// provider, and the session it takes is held by no job across a round trip (D-122).
///
/// # Safety
/// `app` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_allow_remote_content(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    durable: u8,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.allow_remote_content(borrowed(token, token_len)?, durable != 0) })
}

/// D-93 — the operating system says memory is under pressure.
///
/// `pressure` is 0 normal, 1 warning, 2 critical, and anything else is treated as critical:
/// an unrecognised level from a platform source is not an argument for doing less.
///
/// **Subscribed to, never polled.** Polling free memory is both a wakeup counted against
/// NFR-11 and a worse signal than the one the system already computes, so a shell arms a
/// platform pressure source and calls this from it.
///
/// Returns the tier the governor now holds, so a shell can show it. The sheds are *issued*
/// here and never awaited — NFR-13's deadline is an issue deadline, and at L3 window
/// destruction is a host callback on the shell's own loop, so waiting on it from inside this
/// call would be a deadlock rather than a delay.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_memory_pressure(
    app: *mut SiftApp,
    pressure: u32,
    out: *mut u32,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let level = match pressure {
                0 => Pressure::Normal,
                1 => Pressure::Warning,
                // Including every value the enumeration does not name. A platform that grows a
                // level Sift does not know is telling it about *more* pressure, not less.
                _ => Pressure::Critical,
            };
            Ok(tier_ordinal(layer(app)?.memory_pressure(level)?))
        })
    }
}

/// The tier as a number the boundary can carry. Ordinal rather than a bitfield: the tiers are
/// ordered, and the ordering is what the hysteresis releases one step at a time.
const fn tier_ordinal(tier: PressureTier) -> u32 {
    match tier {
        PressureTier::L0 => 0,
        PressureTier::L1 => 1,
        PressureTier::L2 => 2,
        PressureTier::L3 => 3,
    }
}

/// FR-30: every navigation target, with the destination the confirmation sheet must show.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_links(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftRows<'static, SiftLink<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let open = handle.layer.document(borrowed(token, token_len)?)?;
            handle.lend_document(open, |held| &held.links)
        })
    }
}

/// FR-42: the unsubscribe destination, where the message declares one.
///
/// Fails where there is none, which the shell already knows from `has_unsubscribe`, or from
/// `declares_unsubscribe` where a read behind an open document found one: ask again on that
/// answer, because the destination and its warnings may both have changed. The strings borrow
/// from the document and are valid until [`sift_close_document`].
///
/// **Sift never issues the request.** The historical form is a message, which the no-send
/// constraint forbids outright; the modern form is an HTTP request to an address carrying a
/// per-recipient token, which is precisely what FR-29 treats as evidence that a resource is
/// tracking the reader. This hands the shell a destination to open in a browser, and nothing
/// on this boundary can be made to fetch it.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_unsubscribe(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftUnsubscribe<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let open = layer(app)?.document(borrowed(token, token_len)?)?;
            let offered = open.unsubscribe().ok_or(Failed)?;
            // SAFETY: the layer holds the document until `sift_close_document`.
            Ok(SiftUnsubscribe::of(offered))
        })
    }
}

/// FR-45: the event an open document's message is an invitation to.
///
/// Fails where it is not one, which the shell already knows from `has_invitation`. Nothing is
/// asked of a provider: the event was read with the body. The strings borrow from the document
/// and are valid until [`sift_close_document`].
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_invitation(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftInvitation<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let open = layer(app)?.document(borrowed(token, token_len)?)?;
            let invitation = open.document.invitation.as_ref().ok_or(Failed)?;
            // SAFETY: the layer holds the document until `sift_close_document`.
            Ok(SiftInvitation::of(invitation))
        })
    }
}

/// FR-9's plain-text view of an open document: the text a reader sees, read back from the
/// sanitized tree with a line break wherever a block begins or ends.
///
/// **Inert text, never markup.** A shell draws it as text in a native view and never hands it
/// to the body view, so N-1 and the no-script rule hold by construction rather than by
/// escaping. It is the same text D-81 indexes, so the view and the search agree on what the
/// message says. Empty where the message is sealed (D-39), which the shell already knows from
/// `SiftDocument::sealed`.
///
/// The string borrows from the document and is valid until [`sift_close_document`], the
/// same lifetime as the HTML it was read from.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_text(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let open = layer(app)?.document(borrowed(token, token_len)?)?;
            // SAFETY: the layer holds the document until `sift_close_document` — the call that
            // also tells the shell to stop reading it.
            Ok(SiftStr::new(extend(&open.document.text)))
        })
    }
}

/// NFR-53's plan: where an attachment would be written, resolved and shown before the write.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSavePlan<'a> {
    /// Names the plan. [`sift_write_attachment`] takes this rather than a path, so the path
    /// that is written is the one that was shown — re-deriving at write time is exactly how
    /// those two come apart.
    pub plan: u64,
    /// The **exact** final path, including any disambiguating suffix.
    pub final_path: SiftStr<'a>,
    /// Whether the derived name differs from the sender's, which is worth saying out loud.
    pub renamed: u8,
    pub declared_size: u64,
}

/// Resolve where an attachment would be written. **Writes nothing, and asks no provider.**
///
/// Two calls rather than one, because the requirement is that the exact path be shown
/// *before* the write. One call that saved and then reported would satisfy every test and
/// none of the requirement.
///
/// The directory is the user's and comes from the platform's own chooser; Sift decides only
/// the name, and decides it under NFR-53.
///
/// **Read from the structure the message's open document holds** (#262): a shell lists
/// attachments under the body it drew, so that structure is in hand whenever Save can be
/// pressed, and nothing here reaches a provider. A message with no open document fails. What
/// is left is bounded and local — the directory checked, and at most the disambiguation
/// bound's name probes inside it — which is why this one is answered in the call rather than
/// through a request.
///
/// # Safety
/// `app` and `out` must be valid; `part` and `directory` must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_plan_attachment_save(
    app: *mut SiftApp,
    message: SiftId,
    part: *const u8,
    part_len: usize,
    directory: *const u8,
    directory_len: usize,
    out: *mut SiftSavePlan<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let plan = handle.layer.plan_attachment_save(
                message.message(),
                borrowed(part, part_len)?,
                std::path::Path::new(borrowed(directory, directory_len)?),
            )?;
            let mut paths = handle.plan_paths.lock()?;
            let shown = paths.entry(plan.plan).or_insert(plan.final_path);
            Ok(SiftSavePlan {
                plan: plan.plan,
                // SAFETY: the text lives in `plan_paths` until the plan is spent.
                final_path: SiftStr::new(extend(shown)),
                renamed: u8::from(plan.renamed),
                declared_size: plan.declared_size,
            })
        })
    }
}

/// What a completed save wrote, and what the bytes turned out to be.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftSaveOutcome {
    pub written: u64,
    /// The warning bits again, now including the source that only exists once the content
    /// does. A `.pdf` whose bytes begin `MZ` is the case FR-10 wrote the rule for.
    pub warning: u32,
}

/// The answer to [`sift_request_attachment_save`]: as [`SiftDocumentCallback`], with what was
/// written, valid for the callback only (D-66). Null unless `Ok`.
///
/// **A save is never superseded.** Each is a file somebody confirmed by its path, so a second
/// save from the same context does not make the first stale, and every save is answered with
/// what it did.
pub type SiftSaveCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    retry_after_millis: u64,
    outcome: *const SiftSaveOutcome,
);

/// Fetch the planned part and write it to the planned path (#262).
///
/// **Returns at once, and never waits on a provider or a disk.** The save is queued like a
/// body ([`sift_request_document`]): whoever has the account serves it — a sync between its
/// pages, through the conversation it has open, or the worker borrowing the account for it
/// alone — and both the fetch and the write are made with the session let go of. It is never
/// refused as busy. The answer arrives through `callback`, on the shell's main loop, exactly
/// once for the ticket written to `ticket`: `Ok` with what was written, `Throttled` with the
/// provider's delay, or `Failed`.
///
/// **Nothing is overwritten**, and that is held at the syscall rather than by a check — a
/// check before a write is a race, and the file that appears between the two is the one
/// somebody cared about.
///
/// The plan is consumed by this call, so one plan writes at most one file. A shell that wants
/// a second copy, or to try again after a failure, asks for a second plan, which resolves — and
/// shows — a second path.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_attachment_save(
    app: *mut SiftApp,
    plan: u64,
    callback: SiftSaveCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let handle = handle(app)?;
            handle.plan_paths.lock()?.remove(&plan);
            let reader = context as usize;
            handle
                .layer
                .request_attachment_save(reader, plan, move |ticket, answer| {
                    let context = reader as *mut c_void;
                    let (status, retry_after) = answer_status(&answer);
                    let saved = ready(answer).map(|saved| SiftSaveOutcome {
                        written: saved.written,
                        warning: warning_bits(saved.warning),
                    });
                    let outcome = saved
                        .as_ref()
                        .map_or(core::ptr::null(), core::ptr::from_ref);
                    callback(context, ticket, status, retry_after, outcome);
                })
        })
    }
}

/// Close a document: revoke its token and release what was held for it.
///
/// D-90 revokes at **navigation**, which is earlier and more often than teardown. Message A's
/// addresses are dead before message B's document exists, whether or not the view survives —
/// which is what keeps "two messages share no address space" true across a reused view.
///
/// # Safety
/// `app` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_close_document(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let (handle, name) = unsafe { (handle(app)?, borrowed(token, token_len)?) };
        let closed = handle.layer.close_document(name);
        // The rows point into the document, so they go with it.
        handle.documents.lock()?.remove(name);
        closed
    })
}
