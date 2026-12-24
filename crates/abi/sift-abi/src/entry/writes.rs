use super::*;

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
    guard(|| {
        // SAFETY: the caller's obligation.
        let name = unsafe { borrowed(label, label_len)? };
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session
            .app_mut()
            .set_writes_enabled(name, enabled != 0)
            .map_err(|_| ())
    })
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
            let name = borrowed(label, label_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            let issued = {
                let mut flushes = layer.flushes.lock().map_err(|_| ())?;
                flushes.next += 1;
                let issued = flushes.next;
                flushes.waiting.insert(
                    issued,
                    (
                        name.clone(),
                        crate::layer::FlushSink {
                            callback,
                            context: context as usize,
                        },
                    ),
                );
                issued
            };
            if layer.dispatch(crate::layer::Job::Flush(name)) {
                Ok(issued)
            } else {
                // Nothing will run it, which happens only once the layer is shutting down.
                if let Ok(mut flushes) = layer.flushes.lock() {
                    flushes.waiting.remove(&issued);
                }
                Err(())
            }
        })
    }
}

/// FR-34's flush, on the worker: send, answer the tickets that were waiting, and hop.
///
/// **Through the refusing hold**: another job with the account's adapter out — which a pool
/// of one cannot produce today, and a wider one could — ends this one as busy rather than
/// queueing a second conversation behind the first (D-122), and the shell is told when the
/// account is back. Otherwise the session is held only across the queue work; a body request
/// waiting for the account is served between the round trip and the settle, as a sync serves
/// one.
pub(super) fn flush_now(layer: &Layer, name: &str) {
    let answering: Vec<(u64, crate::layer::FlushSink)> = {
        let Ok(mut flushes) = layer.flushes.lock() else {
            return;
        };
        let tickets: Vec<u64> = flushes
            .waiting
            .iter()
            .filter(|(_, (n, _))| n == name)
            .map(|(t, _)| *t)
            .collect();
        tickets
            .into_iter()
            .filter_map(|t| flushes.waiting.remove(&t).map(|(_, sink)| (t, sink)))
            .collect()
    };
    // Every ticket for this account was answered by a flush already run: nothing asked for
    // this one, and it sends nothing.
    if answering.is_empty() {
        return;
    }
    let mut held = crate::layer::Held::refusing_lent(layer, name);
    let flushed = sift_app::App::flush_held(&mut held, name);
    let answer = match flushed {
        Ok(mut flushed) => {
            // D-38 — announced on the hop like the wheel's, so a refusal the panel's flush met
            // reaches the shell the same way whichever flush sent it.
            super::worker::hold_notices(layer, core::mem::take(&mut flushed.notices));
            let report = &flushed.report;
            let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
            crate::layer::FlushAnswer::Flushed(SiftFlush {
                authorized: u8::from(flushed.authorized),
                held: count(flushed.held),
                issued: count(report.issued),
                applied: count(report.applied),
                refused: count(report.refused),
                deferred: count(report.deferred),
                reconciling: count(report.reconciling),
                quarantined: count(report.quarantined),
                queued: count(flushed.queued),
                failed: u8::from(flushed.error.is_some()),
            })
        }
        Err(_) if held.busy => crate::layer::FlushAnswer::Busy,
        Err(_) => crate::layer::FlushAnswer::Failed,
    };
    if let Ok(mut flushes) = layer.flushes.lock() {
        for (ticket, sink) in answering {
            flushes.done.push((ticket, sink, answer));
        }
    }
    // A ticket asked for while this flush was out is answered by another, which sends what was
    // queued after this one began.
    let again = layer
        .flushes
        .lock()
        .is_ok_and(|f| f.waiting.values().any(|(n, _)| n == name));
    if again {
        let _ = layer.dispatch(crate::layer::Job::Flush(name.to_owned()));
    }
    // The list is an observation, and a settled intent removes the overlay row that was
    // hiding a message — so the hop delivers before it answers.
    serve_waiting(layer);
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::Flushed {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Hand every finished flush to the panel that asked — on the shell's loop, every lock let go
/// of first, for the reason [`deliver`] gives.
pub(super) fn deliver_flushes(layer: &Layer) {
    let done = match layer.flushes.lock() {
        Ok(mut flushes) => core::mem::take(&mut flushes.done),
        Err(_) => return,
    };
    for (ticket, sink, answer) in done {
        let context = sink.context as *mut c_void;
        match answer {
            crate::layer::FlushAnswer::Flushed(flush) => {
                (sink.callback)(context, ticket, SiftStatus::Ok, &raw const flush);
            }
            crate::layer::FlushAnswer::Busy => {
                (sink.callback)(context, ticket, SiftStatus::Busy, core::ptr::null());
            }
            crate::layer::FlushAnswer::Failed => {
                (sink.callback)(context, ticket, SiftStatus::Failed, core::ptr::null());
            }
        }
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
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let gesture = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session.undo_last(now_millis()).map_err(|_| ())?
            };
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
            Ok(SiftGesture {
                mutated: u8::from(gesture.mutates),
                enqueued: u32::try_from(gesture.enqueued.len()).unwrap_or(u32::MAX),
                skipped: u32::try_from(gesture.skipped.len()).unwrap_or(u32::MAX),
                optimistic: u8::from(gesture.optimistic),
            })
        })
    }
}
