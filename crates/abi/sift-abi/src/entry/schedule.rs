use super::*;

/// Whether an action is available right now.
///
/// D-98 makes an unavailable action **absent rather than disabled**, so this is what decides
/// whether a shell draws the menu item at all. A greyed item tells a user the action exists
/// and they cannot have it; an absent one tells them nothing, which is the trade D-98 takes
/// deliberately and records the cost of.
///
/// # Safety
/// `app` and `out` must be valid; `id` must point to `id_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_action_available(
    app: *mut SiftApp,
    id: *const u8,
    id_len: usize,
    out: *mut u8,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let name = borrowed(id, id_len)?;
            action::by_id(name).ok_or(())?;
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            Ok(u8::from(session.action_available(name)))
        })
    }
}

/// D-99's selection, set from the shell, in a folder's list rather than a search's.
///
/// Keyed on **identity**, never on index: a row that moves under a selection is the same
/// message, and a selection that followed the index would silently retarget the gesture.
///
/// # Safety
/// `app` must be valid; `ids` must point to `count` identifiers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_select(
    app: *mut SiftApp,
    ids: *const SiftId,
    count: usize,
) -> SiftStatus {
    unsafe { select(app, ids, count, false) }
}

/// [`sift_select`] for rows picked in a list of **search results** — FR-17 (#294).
///
/// Whether a selection was made over search results is the shell's fact, since only the shell
/// knows what its list is showing; it travels with the selection so permanent delete is
/// absent over several hits, whatever the accounts declare. [`sift_select_every_hit`] selects
/// all of a query's hits rather than the rows picked.
///
/// # Safety
/// As [`sift_select`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_select_hits(
    app: *mut SiftApp,
    ids: *const SiftId,
    count: usize,
) -> SiftStatus {
    unsafe { select(app, ids, count, true) }
}

/// The selection, and whether it was made over search results.
///
/// # Safety
/// As [`sift_select`].
unsafe fn select(
    app: *mut SiftApp,
    ids: *const SiftId,
    count: usize,
    from_search: bool,
) -> SiftStatus {
    guard(|| {
        if ids.is_null() && count > 0 {
            return Err(());
        }
        // SAFETY: the caller's obligation.
        let selected = if count == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(ids, count) }
        };
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        let app = session.app_mut();
        app.selection = selected
            .iter()
            .map(|id| sift_foundation::identity::LocalId::from_u128(id.to_u128()))
            .collect();
        app.selection_from_search = from_search;
        Ok(())
    })
}

/// [`sift_reader_attention`]: the whole document finished loading in the body view.
pub const SIFT_ATTENTION_RENDERED: u32 = 0;
/// [`sift_reader_attention`]: the reader moved to another message, or closed.
pub const SIFT_ATTENTION_LEFT: u32 = 1;
/// [`sift_reader_attention`]: the reader's window resigned key.
pub const SIFT_ATTENTION_UNFOCUSED: u32 = 2;
/// [`sift_reader_attention`]: the reader's window became key.
pub const SIFT_ATTENTION_FOCUSED: u32 = 3;

/// What a reader reports about the message in front of it — D-52's mark-read dwell (#261).
///
/// `state` is one of the `SIFT_ATTENTION_` constants. The dwell starts only once the body view
/// has reported the **whole** document loaded (`RENDERED`) in a focused window; `UNFOCUSED`
/// pauses it, `FOCUSED` resumes the remainder, and `LEFT` cancels it. When it runs out the
/// message gets FR-13's mark-read intent. **The shell owns no timer for this**: the layer arms
/// a one-shot on its own wheel and brings the platform timer forward to meet it.
///
/// A reader that never reports `RENDERED` — a failed or a superseded load — never marks
/// anything read, and that is the point.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_reader_attention(
    app: *mut SiftApp,
    message: SiftId,
    state: u32,
) -> SiftStatus {
    use sift_app::attention::Signal;
    guard(|| {
        let signal = match state {
            SIFT_ATTENTION_RENDERED => Signal::Rendered,
            SIFT_ATTENTION_LEFT => Signal::Left,
            SIFT_ATTENTION_UNFOCUSED => Signal::Unfocused,
            SIFT_ATTENTION_FOCUSED => Signal::Focused,
            _ => return Err(()),
        };
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let seen = {
            let mut session = layer.session.lock().map_err(|_| ())?;
            let message = sift_foundation::identity::LocalId::from_u128(message.to_u128());
            session.app_mut().reader_attention(message, signal);
            // D-38 (#334): a rendered message has been looked at, so its correction mark goes.
            matches!(signal, Signal::Rendered) && session.app_mut().corrected_seen(message)
        };
        // After the session is let go of: the timer reads the wheel through it.
        if matches!(signal, Signal::Rendered | Signal::Focused) {
            crate::layer::hasten_timer(layer);
        }
        // The row that lost its mark is redrawn on the next hop, not at the next sync.
        if seen {
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
        }
        Ok(())
    })
}

/// Tell the layer whether a window exists.
///
/// FR-25 makes closing a window and quitting different acts, so "a window exists" is a fact
/// the shell owns and the layer is told — every `Window`-scoped action in the register turns
/// on it, and a layer that assumed one would offer a menu to nobody.
///
/// **It returns at once.** The filter engine a window needs is built on the layer's worker, and
/// until it is ready every remote fetch is refused; a document drawn meanwhile that was refused
/// something for that alone arrives with `verifying` set.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_window_present(app: *mut SiftApp, present: u8) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let engine = {
            let mut session = layer.session.lock().map_err(|_| ())?;
            // Through the method rather than the field: the last window closing is when
            // NFR-42's filter engine is released, and one opening is when it is built.
            let app = session.app_mut();
            app.set_window_present(present != 0);
            app.start_filter_build()
        };
        if engine {
            super::worker::ask_filter_build(layer);
        }
        Ok(())
    })
}

pub(super) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Observe a window of the message list — D-18.
///
/// The shell declares the window it is looking at and the layer maintains it across change.
/// Every outstanding request carries a cancellation handle, and **cancellation is
/// synchronous**: when [`sift_cancel_observation`] returns, no further callback for that
/// observation will arrive, on any thread, ever.
///
/// The handle written to `out` is the observation's **identity**, which is what
/// [`sift_cancel_observation`] takes. It is not a generation and the two are not
/// interchangeable.
///
/// `folder` narrows an account's list to one of its folders, as [`sift_folders`] listed it,
/// and zero is the whole account (#196). A folder under the unified anchor is an error: its
/// identity means something only within one account.
///
/// **A new observation's window starts empty**, and every delivery is a change against the
/// window last delivered — so the first fills it, and a scope that holds nothing delivers
/// nothing at all. A shell that re-observes to show another account or folder starts its list
/// from empty rather than keeping the rows of the observation it cancelled (#249).
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_observe_messages(
    app: *mut SiftApp,
    anchor: SiftId,
    folder: i64,
    count: u32,
    callback: SiftRowsCallback,
    context: *mut c_void,
    out: *mut SiftObservation,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            // SAFETY: the caller's obligation.
            let Some(layer) = layer(app) else {
                return Err(());
            };
            // An observation is **anchored, not an integer range**: a shell holding a range
            // would have to recompute it on every notification, which is the polling D-18
            // rejected wearing different clothes.
            //
            // A zero anchor is the unified inbox — D-4 — rather than an account nobody has.
            let account = if anchor == SiftId::from_u128(0) {
                None
            } else {
                Some(sift_foundation::identity::AccountId::from_u128(
                    anchor.to_u128(),
                ))
            };
            let folder = folder_scope(anchor, folder)?;
            let id = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session.observe(Watching::Messages {
                    account,
                    folder,
                    limit: count,
                })
            };
            layer.sinks.lock().map_err(|_| ())?.insert(
                id.0,
                Sink {
                    callback,
                    context: context as usize,
                },
            );
            // The first delivery fills a list the shell has never drawn.
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
            Ok(SiftObservation(id.0))
        })
    }
}

/// Cancel an observation, by its identity.
///
/// Advances that observation's generation, which is what makes a delivery already posted to
/// the main loop discardable on arrival. Cancellation rendezvous with **worker-side work only** — waiting
/// for posted deliveries would be waiting on the caller's own loop, and that deadlocks
/// deterministically rather than occasionally.
///
/// A shell must not call this from a place that cannot afford to wait briefly.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_observation(
    app: *mut SiftApp,
    observation: SiftObservation,
) -> SiftStatus {
    guard(|| {
        // An identity, not a generation. Cancelling by generation would cancel every
        // observation sharing it, which with one live generation means all of them.
        if !observation.is_valid() {
            return Err(());
        }
        // SAFETY: the caller's obligation.
        let Some(layer) = (unsafe { layer(app) }) else {
            return Err(());
        };
        // The sink goes first. After this returns no callback for this observation can be
        // reached, which is D-48's synchronous-cancellation guarantee — a delivery already
        // posted to the shell's loop finds nothing to call and is discarded on arrival
        // rather than being something this call had to wait for.
        layer.sinks.lock().map_err(|_| ())?.remove(&observation.0);
        let live = layer
            .session
            .lock()
            .map_err(|_| ())?
            .cancel(sift_session::ObservationId(observation.0));
        if live { Ok(()) } else { Err(()) }
    })
}

/// Run a scheduled delivery. **The shell calls this, on its main loop, and nowhere else.**
///
/// This is the far side of D-48's hop: the layer asked the shell to arrange for a ticket to
/// be run on its loop, and this is what running it means. Every observer callback the shell
/// receives is invoked from inside this call, which is what makes "delivered on the shell's
/// own main loop" true rather than hoped for.
///
/// A ticket that was already run, or that belonged to a layer since torn down, resolves to
/// nothing. That is not a defect to report: a window closing between the post and the turn
/// of the loop is ordinary, and the guarantee cancellation makes is precisely that the
/// delivery finds nothing to call.
///
/// # Safety
/// Called from the shell's main loop, with a ticket the layer issued.
#[unsafe(no_mangle)]
pub extern "C" fn sift_run_scheduled(ticket: u64) {
    // A panic here is on the shell's own loop, so it must not unwind into it.
    let _ = crate::barrier::guard(|| {
        let Some(task) = crate::layer::take(ticket) else {
            return Ok(());
        };
        match task {
            crate::layer::Task::Deliver { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: the pointer was live when the ticket was posted, and `sift_shutdown`
                // abandons every outstanding ticket before it frees the layer — so a ticket
                // that resolves at all names a layer that still exists.
                let layer = unsafe { &*(layer as *const Layer) };
                deliver(layer);
                Ok(())
            }
            crate::layer::Task::Tick { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above — a ticket that resolves names a layer shutdown has not
                // yet freed, because shutdown abandons every outstanding ticket first.
                let layer = unsafe { &*(layer as *const Layer) };
                crate::layer::timer_ran(layer, ticket);
                run_tick(layer);
                Ok(())
            }
            crate::layer::Task::Searched { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above.
                let layer = unsafe { &*(layer as *const Layer) };
                // A server search lends adapters too, and this is its hop.
                announce_returned(layer);
                deliver_search(layer);
                Ok(())
            }
            crate::layer::Task::Answered { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above.
                let layer = unsafe { &*(layer as *const Layer) };
                // A body request borrows adapters too, and this is its hop.
                announce_returned(layer);
                deliver_bodies(layer);
                Ok(())
            }
            crate::layer::Task::Flushed { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above.
                let layer = unsafe { &*(layer as *const Layer) };
                // A flush lends its adapter, settles intents and may have been refused: the
                // list and the returned account first, then the answer that reports on them.
                deliver(layer);
                deliver_flushes(layer);
                Ok(())
            }
            crate::layer::Task::SignedIn { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above.
                let layer = unsafe { &*(layer as *const Layer) };
                // An account added is a condition to announce before the answer that says so.
                deliver(layer);
                deliver_sign_in(layer);
                Ok(())
            }
            crate::layer::Task::Accounted { layer } => {
                if layer == 0 {
                    return Ok(());
                }
                // SAFETY: as above.
                let layer = unsafe { &*(layer as *const Layer) };
                // An account added, removed or opened is a list and a condition to deliver
                // before the answer that says so.
                deliver(layer);
                deliver_accounts(layer);
                Ok(())
            }
        }
    });
}
