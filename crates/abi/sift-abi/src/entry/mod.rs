//! The C entry points — D-17's boundary.
//!
//! > "If the ABI surface grows past what one file can hold, that is the signal this was the
//! > wrong shape."
//!
//! The one file that surface is held in is the generated header D-60 commits, which is where
//! its growth shows in review. The source behind it is split one concern to a module, under
//! D-128's limit on a file's length.
//!
//! Every function here follows D-66 exactly: a status return, results through
//! caller-owned out-parameters, UTF-8 pointer-and-length strings, contiguous fixed-layout row
//! arrays borrowed for the callback, and **no unwind crossing the boundary**.
//!
//! # What the shells are not given
//!
//! **No path to the store, the index, or a provider adapter.** This is a command and
//! view-model protocol rather than a database-access one: shells send intents and requests
//! and receive prepared view models. Message bodies cross **post-sanitization only** — a raw
//! provider payload never reaches a shell, because parsing, sanitizing, blocking and
//! transforming all happen below this line.
//!
//! **Resource loads do not cross here at all.** They arrive at the engine's scheme handler
//! and the resource broker answers them directly; no shell is in that path.
//!
//! This boundary is **not a trust boundary**. Both sides ship in one binary, which is why
//! D-66 can make an unknown discriminant a build failure rather than a runtime case.

use crate::barrier::{guard, guard_out};
use crate::host::SiftHostCallbacks;
use crate::layer::{CHost, Handle, SearchResult, SiftInit};
use crate::repr::{Generation, SiftId, SiftObservation, SiftRows, SiftStatus, SiftStr};
use core::ffi::c_void;
use sift_layer::model::LocalId;
use sift_layer::{Failed, Layer};

/// An opaque handle to the running layer.
///
/// The shell holds it and passes it back. It never dereferences it — which is what lets the
/// layer change shape without changing the boundary.
#[derive(Debug)]
#[repr(C)]
pub struct SiftApp {
    _private: [u8; 0],
}

/// What the shell's pointer points at: the layer, and the rows it was last lent.
///
/// # Safety
/// `app` must be null or a pointer from [`sift_initialize`] not yet passed to
/// [`sift_shutdown`].
unsafe fn handle<'a>(app: *mut SiftApp) -> Result<&'a Handle, Failed> {
    if app.is_null() {
        return Err(Failed);
    }
    // SAFETY: the caller's obligation, stated on every entry point that takes one.
    Ok(unsafe { &*app.cast::<Handle>() })
}

/// The layer behind the shell's pointer.
///
/// # Safety
/// As [`handle`].
unsafe fn layer<'a>(app: *mut SiftApp) -> Result<&'a Layer, Failed> {
    // SAFETY: the caller's obligation.
    unsafe { handle(app) }.map(|handle| &*handle.layer)
}

/// A folder as the boundary spells one, where zero is all of them (#196).
fn folder_of(folder: i64) -> Option<i64> {
    (folder != 0).then_some(folder)
}

/// The messages a shell named, by identity.
///
/// # Safety
/// `ids` must point to `count` identifiers, or `count` be zero.
unsafe fn messages(ids: *const SiftId, count: usize) -> Result<Vec<LocalId>, Failed> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ids.is_null() {
        return Err(Failed);
    }
    // SAFETY: the caller's obligation.
    let ids = unsafe { core::slice::from_raw_parts(ids, count) };
    Ok(ids.iter().map(|id| id.message()).collect())
}

/// A message row, as the list receives it.
///
/// **Fixed layout, and the text fields are pointers into layer-owned storage valid for the
/// duration of the delivery.** A shell that needs a value beyond the callback copies it.
///
/// D-66 excluded the alternative arithmetically: FR-6's ten fields against NFR-6's
/// 10,000-row fling is a hundred thousand boundary crossings per fling, versus one delivery.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftMessageRow<'a> {
    /// D-78's local identity. Stable for as long as the message exists in that account, and
    /// therefore usable as a key for selection, undo rendering and notification
    /// click-through.
    pub id: SiftId,
    pub account: SiftId,
    /// Server-assigned received time — what D-55 orders on.
    pub received_millis: u64,
    /// The sender's `Date` header. **Displayed only.**
    pub origination_millis: u64,
    /// Normalized under NFR-54 before it got here. Validity is established once, where
    /// normalization happens, and is **not re-checked by the shell**.
    pub sender: SiftStr<'a>,
    pub subject: SiftStr<'a>,
    pub snippet: SiftStr<'a>,
    pub unread: u8,
    pub flagged: u8,
    pub has_attachments: u8,
    /// Marked rather than joined — D-4.
    pub duplicate_across_accounts: u8,
    /// D-38's correction (#334): the provider refused one of Sift's own writes to this
    /// message, and the refusal put the row back where the server has it. Non-zero until the
    /// reader has rendered the message (`SIFT_ATTENTION_RENDERED`) or a gesture changes it
    /// again; one that finds it already as asked leaves the mark (#476). A flag rather than
    /// words: the shell marks the row in its own terms, by a means reduced motion does not
    /// suppress (D-56).
    pub corrected: u8,
    pub thread_count: u32,
}

/// Delivered on the shell's main loop, non-reentrantly.
///
/// The shell's rule inside one of these is D-48's: **receive, record, return; act on the next
/// turn of the loop.**
///
/// It carries **both** identifiers, and they answer different questions. The observation says
/// which registration this delivery belongs to, so a shell holding several can route it. The
/// generation says whether it is still wanted, so a delivery posted before a cancellation is
/// discarded on arrival rather than waited for at the cancel — which is the deadlock D-48
/// names.
pub type SiftRowsCallback = extern "C" fn(
    context: *mut c_void,
    observation: SiftObservation,
    generation: Generation,
    rows: SiftRows<'_, SiftMessageRow<'_>>,
);

/// Initialize the layer.
///
/// The shell supplies its host callbacks **once**, here — D-67's set is process-scoped and
/// is unregistered only at shutdown, because a host callback has no observation and therefore
/// no generation to discard by.
///
/// **It opens nothing** (#271). Opening the container reads every account's key from the
/// credential store and opens every account's files, and a launch that did that here made the
/// shell's loop wait for it before anything was drawn. The layer is handed back at once over
/// an application with no accounts; the shell draws its starting state and asks for the open
/// with [`sift_request_open`], whose answer says the accounts are there — or that the launch
/// is refused. Until that answer, a shell calls nothing that changes the application: what it
/// calls reads one with no accounts, and the open replaces it.
///
/// # Safety
/// `out` must be a valid writable pointer to a `*mut SiftApp`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_initialize(
    callbacks: SiftHostCallbacks,
    init: SiftInit,
    out: *mut *mut SiftApp,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = Layer::start(
                Box::new(CHost::new(callbacks, &init)),
                sift_layer::Init {
                    container_root: init.container_root.as_str().ok_or(Failed)?.to_owned(),
                    oauth_clients: init.oauth_clients.as_str().unwrap_or("").to_owned(),
                    registered_schemes: init.registered_schemes.as_str().unwrap_or("").to_owned(),
                    core_dumps_disabled: init.core_dumps_disabled != 0,
                    // `SIFT_EPHEMERAL` in the environment is how this boundary's tests ask.
                    ephemeral: false,
                },
            )?;
            Ok(Box::into_raw(Box::new(Handle::new(layer))).cast::<SiftApp>())
        })
    }
}

/// Tear the layer down.
///
/// D-70's teardown is bounded and **flushes nothing**; this is the entry point that starts
/// it, and it must not block on D-48's cancellation.
///
/// # Safety
/// `app` must have come from [`sift_initialize`] and must not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_shutdown(app: *mut SiftApp) -> SiftStatus {
    guard(|| {
        if app.is_null() {
            // Tearing down nothing is not a failure. A shell that lost its handle during a
            // failed launch still has to be able to quit.
            return Ok(());
        }
        // SAFETY: the caller's obligation — the pointer came from `sift_initialize` and is
        // not used again.
        let handle = unsafe { Box::from_raw(app.cast::<Handle>()) };
        handle.layer.shut_down();
        // The shell's reference to the layer goes with the handle. Where no job is running
        // this frees the layer here; where one is, the job's own reference does, when it
        // returns — D-70 awaits no provider call.
        drop(handle);
        Ok(())
    })
}

/// Invoke an action by its stable identifier — D-98.
///
/// **This is how a shell mutates anything.** The action set is an ABI surface, the palette
/// is a filtered view of the same register, and the test harness invokes through this exact
/// entry point rather than a test-only door.
///
/// # Safety
/// `app` must be valid; `id` must point to `id_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_invoke_action(
    app: *mut SiftApp,
    id: *const u8,
    id_len: usize,
    parameter: *const u8,
    parameter_len: usize,
    confirmed: u8,
    out: *mut SiftGesture,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let parameter = if parameter.is_null() {
                None
            } else {
                Some(borrowed(parameter, parameter_len)?)
            };
            let done = layer(app)?.invoke(borrowed(id, id_len)?, parameter, confirmed != 0)?;
            Ok(SiftGesture::of(done))
        })
    }
}

/// What one gesture did, as the shell needs to know it.
///
/// The undo affordance keys on `enqueued`: a gesture that enqueued nothing has nothing to take
/// back, and offering undo for it would be a control that does nothing.
#[derive(Debug)]
#[repr(C)]
pub struct SiftGesture {
    /// Zero for a navigation or a surface. **Not a failure** — reporting a navigation as
    /// "0 enqueued" would read as one.
    pub mutated: u8,
    /// How many messages' changes were recorded. **Zero with nothing skipped is not a failure**:
    /// every message was already as asked (FR-15), and the gesture before can still be undone.
    pub enqueued: u32,
    /// Messages that were to be changed and were left as they were: their account is gone or has
    /// no such folder, or its journal refused its share of the gesture, which it takes whole or
    /// not at all (#469). The rest of a bulk gesture is still the user's, so these are skipped
    /// rather than fatal, and a shell says how many. An undo takes back exactly what was
    /// enqueued.
    pub skipped: u32,
    /// Whether the overlay hides it before any round trip — NFR-7's 16 ms.
    pub optimistic: u8,
    /// Whether it was only begun, because it is over more than L-60 messages (D-156). **Not a
    /// failure and not a result**: `enqueued` and `skipped` are zero, and
    /// `SiftHostCallbacks::gesture_progressed` says how far it gets and how it ends.
    pub running: u8,
    /// How many messages it is over. What is neither enqueued nor skipped was already as asked.
    pub total: u32,
}

impl SiftGesture {
    fn of(done: sift_layer::Done) -> Self {
        Self {
            mutated: u8::from(done.mutated),
            enqueued: done.enqueued,
            skipped: done.skipped,
            optimistic: u8::from(done.optimistic),
            running: u8::from(done.running),
            total: done.total,
        }
    }
}

/// What could be undone right now.
///
/// D-86 puts this record **in the layer**, and this is why it can be: a window shell is
/// destroyed when its window closes, in a product that runs with no window at all, so a
/// countdown owned by a view dies with the view. The always-on surface reads the same record
/// through the same entry point.
///
/// `timed` distinguishes FR-15's countdown from ordinary reversibility. Every intent but
/// permanent delete stays reversible for as long as the message exists; only intents that
/// remove the message from view get a *window*, because those are the ones where the user has
/// nothing left to click. A countdown on every message the reader marks read would make the
/// mechanism worthless by making it constant.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_undoable(app: *mut SiftApp, out: *mut SiftUndoable) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let record = layer(app)?.undoable()?;
            Ok(SiftUndoable {
                messages: record.messages,
                timed: u8::from(record.timed),
                remaining_millis: record.remaining_millis,
                intent: SiftStr::new(record.intent),
                junk_reporting: SiftJunkReporting::of(record.junk_reporting),
            })
        })
    }
}

/// The gesture that undo would reverse.
#[derive(Debug)]
#[repr(C)]
pub struct SiftUndoable<'a> {
    pub messages: u32,
    /// Whether FR-15's countdown applies. Where this is zero the gesture is still reversible
    /// through the ordinary interface — there is simply no toast.
    pub timed: u8,
    /// What is left of L-22. Zero once the countdown has run out, which does not mean the
    /// gesture became irreversible.
    pub remaining_millis: u64,
    /// What was done, for the affordance's own words. A `'static` name from the register,
    /// so unlike every other borrowed string here it outlives any document.
    pub intent: SiftStr<'a>,
    /// D-40's value over the selection the gesture acted on, so a junk report is worded as a
    /// report or as a move by what its accounts declared then, not by the selection now (#313).
    pub junk_reporting: SiftJunkReporting,
}

// The rest of the boundary, one concern to a module (D-128), declared in the order its items
// had when the boundary was one file. **The order is the header's:** cbindgen emits the C
// header in the order it parses, so reordering these reorders `sift.h` and fails D-60's
// drift check. Each module is declared beside its re-export so formatting cannot sort them.
mod accounts;
pub use accounts::*;
mod writes;
pub use writes::*;
mod sign_in;
pub use sign_in::*;
mod search;
pub use search::*;
mod settings;
pub use settings::*;
mod schedule;
pub use schedule::*;
mod worker;
pub use worker::*;
mod document;
pub use document::*;
mod reading;
pub use reading::*;
mod open_document;
pub use open_document::*;
mod resource;
pub use resource::*;
mod image_proxy;
pub use image_proxy::*;
mod actions;
pub use actions::*;
mod tags;
pub use tags::*;
mod junk;
pub use junk::*;
mod saved;
pub use saved::*;
mod caches;
pub use caches::*;
mod set_aside;
pub use set_aside::*;
mod gesture;
pub use gesture::*;

#[cfg(test)]
mod tests;
