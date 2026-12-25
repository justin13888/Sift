use super::*;

use sift_layer::FlushAnswer;

/// Authorize, or withdraw authorization for, writes to one account.
///
/// **An account is added watching and nothing else**, and this is the only thing that changes
/// it. Until it existed, triage on a macOS account was journaled durably, applied
/// optimistically, and could never be issued — the posture was settable from the test harness
/// and from nowhere a person could reach.
///
/// Withdrawing takes effect immediately for anything not yet issued. Intents already on the
/// wire are not recalled: a request that has left cannot be unsent, and pretending otherwise
/// is the one lie a mutation queue must not tell.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_writes_enabled(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    enabled: u8,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.set_writes_enabled(borrowed(label, label_len)?, enabled != 0) })
}

/// Try a stopped change again — D-85, over a row of [`sift_queue`] whose `can_retry` is set.
///
/// It is `Pending` once more with the whole of L-17, takes its place as the latest gesture
/// against its message, and is sent by the account's next flush. Nothing is sent here.
///
/// `confirmed` is nonzero where the person was asked. Only a permanent delete needs it, and
/// without it one is refused.
///
/// `Failed` where the change is not one that can be tried again, or it could not be recorded;
/// either way it is as it was.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_retry_intent(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    intent: SiftId,
    confirmed: u8,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe {
        layer(app)?.retry_intent(
            borrowed(label, label_len)?,
            intent.to_u128(),
            confirmed != 0,
        )
    })
}

/// Let a stopped change go — D-85: out of the queue, never sent, and the message stays as the
/// server has it. Taken for any `Expired` or `Quarantined` row, `unrecognised` included.
///
/// `Failed` where the change has not stopped, or its removal could not be recorded; either way
/// it is still queued.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_dismiss_intent(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    intent: SiftId,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.dismiss_intent(borrowed(label, label_len)?, intent.to_u128()) })
}

/// What one turn of the flush did.
///
/// **`authorized` is not a failure.** An account that is only being watched has a queue that
/// grows and sends nothing, and that is the state the user chose — so it crosses as a result
/// with a count in it rather than as an error, which is what lets a surface say *nothing has
/// been sent, and nothing will be until you say so* instead of drawing a fault.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftFlush {
    /// Zero where writes are not authorized for this account. Nothing was issued.
    pub authorized: u8,
    /// Intents held because writes are not authorized. Zero once they are.
    pub held: u32,
    pub issued: u32,
    pub applied: u32,
    /// The provider refused, in its own terms. Settled: retrying changes nothing.
    pub refused: u32,
    /// Left for the scheduler to try again.
    pub deferred: u32,
    /// The request went out and no answer came back — D-85's `Reconciling`.
    pub reconciling: u32,
    /// Held rather than executed: unrecognised, or its gating capability has gone away.
    pub quarantined: u32,
    /// What is still queued afterwards.
    pub queued: u32,
    /// Whether the flush ended in a stated failure. **The state, not the sentence** — D-56
    /// keeps prose on the shell's side of this boundary.
    pub failed: u8,
}

/// The answer to [`sift_request_flush`], delivered on the shell's main loop (D-48).
///
/// `status` is [`SiftStatus::Ok`] with `flush` non-null; [`SiftStatus::Busy`] where another job
/// had the account's adapter out, after which the `account_returned` host callback says when to
/// ask again; or [`SiftStatus::Failed`]. `flush` is valid for the callback only (D-66).
pub type SiftFlushCallback =
    extern "C" fn(context: *mut c_void, ticket: u64, status: SiftStatus, flush: *const SiftFlush);

/// Ask for what is queued for one account to be sent, once — FR-34's runtime panel (#262).
///
/// **Returns at once.** The flush runs on the layer's worker, holding the session only across
/// the queue work and never across its round trip (D-122), and its answer arrives through
/// `callback` on the shell's main loop, exactly once for the ticket written to `ticket`. The
/// flush a person never asked for — the wheel's, once a minute — runs on the same worker (#49);
/// this is the panel's deliberate one.
///
/// Two asks for one account before its flush begins are one flush, and both are answered with
/// it. One asked once a flush of that account is already out is answered by another, so what
/// was queued after the first began is sent too.
///
/// A label no account has is answered as failed, on the worker, as a sync's is. `Failed` from
/// this call itself means the label is not UTF-8 or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `label` must point to `label_len` bytes of UTF-8;
/// `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_flush(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    callback: SiftFlushCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let context = context as usize;
            layer(app)?.request_flush(borrowed(label, label_len)?, move |ticket, answer| {
                let context = context as *mut c_void;
                match answer {
                    FlushAnswer::Flushed(flushed) => {
                        let flush = SiftFlush::of(&flushed);
                        callback(context, ticket, SiftStatus::Ok, &raw const flush);
                    }
                    FlushAnswer::Busy => {
                        callback(context, ticket, SiftStatus::Busy, core::ptr::null());
                    }
                    FlushAnswer::Failed => {
                        callback(context, ticket, SiftStatus::Failed, core::ptr::null());
                    }
                }
            })
        })
    }
}

/// FR-15 — reverse the last reversible gesture.
///
/// **Not an action.** `undo.last-gesture` is in D-98's register and has no intent behind it, so
/// invoking it through [`sift_invoke_action`] returns success and does nothing — which is what
/// the undo toast was wired to. The reversal is a gesture of its own shape: it acts over
/// D-85's undo group rather than over a message, so a bulk operation reverses as the one
/// gesture FR-17 promises.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_undo_last(app: *mut SiftApp, out: *mut SiftGesture) -> SiftStatus {
    unsafe { guard_out(out, || Ok(SiftGesture::of(layer(app)?.undo_last()?))) }
}

impl SiftFlush {
    fn of(f: &sift_layer::Flushed) -> Self {
        Self {
            authorized: u8::from(f.authorized),
            held: f.held,
            issued: f.issued,
            applied: f.applied,
            refused: f.refused,
            deferred: f.deferred,
            reconciling: f.reconciling,
            quarantined: f.quarantined,
            queued: f.queued,
            failed: u8::from(f.failed),
        }
    }
}
