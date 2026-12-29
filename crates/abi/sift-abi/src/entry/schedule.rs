use super::*;

use sift_layer::model::{MessageRow, ObservationId, Signal};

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
            Ok(u8::from(
                layer(app)?.action_available(borrowed(id, id_len)?)?,
            ))
        })
    }
}

/// D-99's selection, set from the shell, in a folder's list rather than a search's.
///
/// Keyed on **identity**, never on index: a row that moves under a selection is the same
/// message, and a selection that followed the index would silently retarget the gesture.
///
/// **A shell calls this whenever what it draws as selected changes, a redraw included.** A
/// toolkit's own reload may drop the selection without saying so, and a gesture would then act on
/// messages nobody can see are selected (#486).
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
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.select(messages(ids, count)?, from_search) })
}

/// Fetch the bodies of the messages either side of the one being read, before anybody opens one
/// — D-73 (#492).
///
/// Given in the order a person is likeliest to move to them, the row below first; no more than
/// L-62 are taken. **Each call replaces the last**, and a count of zero empties the set: a shell
/// calls this whenever the message it is showing, or the row beside it, changes.
///
/// It returns at once and nothing is answered. A reader's request comes first, the rules of
/// D-73's other prefetch hold, and no message is opened or marked read by it.
///
/// # Safety
/// As [`sift_select`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_fetch_ahead(
    app: *mut SiftApp,
    ids: *const SiftId,
    count: usize,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.fetch_ahead(&messages(ids, count)?) })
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
    guard(|| {
        let signal = match state {
            SIFT_ATTENTION_RENDERED => Signal::Rendered,
            SIFT_ATTENTION_LEFT => Signal::Left,
            SIFT_ATTENTION_UNFOCUSED => Signal::Unfocused,
            SIFT_ATTENTION_FOCUSED => Signal::Focused,
            _ => return Err(Failed),
        };
        // SAFETY: the caller's obligation.
        unsafe { layer(app) }?.reader_attention(message.message(), signal)
    })
}

/// Tell the layer whether a window exists.
///
/// FR-25 makes closing a window and quitting different acts, so "a window exists" is a fact
/// the shell owns and the layer is told — every `Window`-scoped action in the register turns
/// on it, and a layer that assumed one would offer a menu to nobody. Told there is none, the
/// layer has nothing selected, because the list that drew the selection is gone (D-99).
///
/// **It returns at once.** The filter engine a window needs is built on the layer's worker, and
/// until it is ready every remote fetch is refused; a document drawn meanwhile that was refused
/// something for that alone arrives with `verifying` set.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_window_present(app: *mut SiftApp, present: u8) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app) }?.set_window_present(present != 0))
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
/// **The rows are read off the shell's loop, and arrive some turns after this returns**
/// (D-152). The first delivery is the whole window, and is made even where the scope holds
/// nothing, so a shell that re-observes to show another account or folder knows when to stop
/// drawing the rows of the observation it cancelled (#249). Every one after it is made only
/// where something changed.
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
            // A zero anchor is the unified inbox — D-4 — rather than an account nobody has.
            let id = layer(app)?.observe_messages(
                anchor.anchor(),
                folder_of(folder),
                count,
                rows_to(callback, context),
            )?;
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
            return Err(Failed);
        }
        // SAFETY: the caller's obligation.
        unsafe { layer(app) }?.cancel_observation(ObservationId(observation.0))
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
    let _ = guard(|| {
        sift_layer::run_scheduled(ticket);
        Ok(())
    });
}

/// The shell's callback, as an observation's deliveries are made to it.
pub(super) fn rows_to(
    callback: SiftRowsCallback,
    context: *mut c_void,
) -> impl Fn(ObservationId, sift_layer::model::Generation, &[MessageRow]) + Send + Sync + 'static {
    let context = context as usize;
    move |observation, generation, window| {
        let rows: Vec<SiftMessageRow<'_>> = window.iter().map(row_of).collect();
        callback(
            context as *mut c_void,
            SiftObservation(observation.0),
            Generation(generation.0),
            SiftRows::new(&rows),
        );
    }
}
