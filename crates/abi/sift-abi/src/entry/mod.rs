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
use crate::layer::{Layer, OpenDocument, SiftInit, Sink, Task};
use crate::repr::{Generation, SiftId, SiftObservation, SiftRows, SiftStatus, SiftStr};
use core::ffi::c_void;
use sift_presentation::action;
use sift_session::{Session, Watching};

/// An opaque handle to the running layer.
///
/// The shell holds it and passes it back. It never dereferences it — which is what lets the
/// layer change shape without changing the boundary.
#[derive(Debug)]
#[repr(C)]
pub struct SiftApp {
    _private: [u8; 0],
}

/// Borrow the layer behind a handle the shell gave back.
///
/// # Safety
/// `app` must be a pointer this crate handed out from `sift_initialize` and has not since
/// torn down.
unsafe fn layer<'a>(app: *mut SiftApp) -> Option<&'a Layer> {
    if app.is_null() {
        return None;
    }
    // SAFETY: the caller's obligation, stated on every entry point that takes one.
    Some(unsafe { &*app.cast::<Layer>() })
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
    /// reader has rendered the message (`SIFT_ATTENTION_RENDERED`) or a gesture acts on it
    /// again. A flag rather than words:
    /// the shell marks the row in its own terms, by a means reduced motion does not suppress
    /// (D-56).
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
            // The container is the shell's to name and is not optional. A layer that fell
            // back to a path of its own would be wrong under the sandbox and under Flatpak,
            // and would give the harness no way to ask for a scratch root.
            let root = init.container_root.as_str().ok_or(())?;
            if root.is_empty() {
                return Err(());
            }
            let mut app = sift_app::App::new();
            // D-36, D-71 and D-109 in one place, and deliberately *here* rather than in the
            // shell that reported the facts. The shell says which clients it was configured
            // with and which schemes its bundle claims; which scheme each client requires is
            // the derivation in `sift-foundation`, and whether it is among them is arithmetic.
            // A shell has nothing left to assert, which is what stops the previous failure —
            // a hardcoded `true` beside a bundle that registered no such scheme — recurring.
            let oauth_clients = init.oauth_clients.as_str().unwrap_or("").to_owned();
            let registered_schemes: Vec<String> = init
                .registered_schemes
                .as_str()
                .unwrap_or("")
                .lines()
                .map(|claimed| claimed.trim().to_owned())
                .filter(|claimed| !claimed.is_empty())
                .collect();
            app.configure_oauth_clients(&oauth_clients);
            app.registered_schemes.clone_from(&registered_schemes);
            // The tests run without a credential store, which on a machine with one would
            // prompt. `SIFT_EPHEMERAL` is what they set, and what `mise run measure-footprint`
            // sets on the shell it launches, for the same reason; a shell never sets it itself.
            //
            // **It ignores the root it was given rather than sharing it.** An ephemeral
            // session writing into the real container collides with what is already there —
            // an identity that is taken, a file that is sealed under a key this session does
            // not have — and the collision surfaces as an account that silently fails to be
            // added and a first-run screen where a mailbox should be. Which is how it was
            // found.
            //
            // **Opened here rather than by the open**, because it waits on nothing: a temporary
            // directory, no registry and no credential store. **Owned by the `App`, and removed
            // with it** — #137. The `App` deletes it when [`sift_shutdown`] frees the layer.
            let ephemeral = std::env::var_os("SIFT_EPHEMERAL").is_some();
            if ephemeral {
                app.open_scratch("sift-ephemeral").map_err(|_| ())?;
                // Q-12's measurement at scale: the accounts `sift-corpus --unattended` wrote,
                // sealed under keys drawn from its seed, so no credential store is asked. Read
                // only in a scratch session, which holds nobody's mail. A corpus named and not
                // opened refuses the launch: measured without it, the figure would be a
                // different state's under this one's name.
                if let Some(dir) = std::env::var_os("SIFT_SCALE_CORPUS") {
                    attach_scale_corpus(&mut app, std::path::Path::new(&dir))?;
                }
                // NFR-55's log. **Never a refused launch:** a log Sift cannot write is a
                // missing diagnostic, not a missing application.
                let _ = app.open_diagnostic_log(init.core_dumps_disabled != 0);
            }
            let launch = crate::layer::Launch {
                root: root.to_owned(),
                oauth_clients,
                registered_schemes,
                core_dumps_disabled: init.core_dumps_disabled != 0,
                ephemeral,
            };

            // **Shared, not boxed** — #49. The worker can be inside a provider round trip
            // when the shell quits, and D-70 forbids waiting for it, so the layer cannot be
            // freed out from under it at shutdown. The shell's handle is one reference and a
            // running job holds another; whichever is dropped last frees it.
            let layer = std::sync::Arc::new(Layer {
                session: std::sync::Mutex::new(Session::new(app)),
                refused: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                host: callbacks,
                schedule: init.schedule,
                schedule_context: init.schedule_context as usize,
                arm_timer: init.arm_timer,
                timer_pending: std::sync::atomic::AtomicBool::new(false),
                timer_posted: std::sync::Mutex::new(None),
                sinks: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                documents: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                bodies: std::sync::Mutex::new(crate::layer::BodySinks::default()),
                plans: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                next_plan: std::sync::Mutex::new(1),
                flows: std::sync::Mutex::new(crate::layer::Flow::default()),
                queue_rows: std::sync::Mutex::new(Vec::new()),
                memory_rows: std::sync::Mutex::new(Vec::new()),
                cache_rows: std::sync::Mutex::new(Vec::new()),
                stage_rows: std::sync::Mutex::new(Vec::new()),
                setting_rows: std::sync::Mutex::new(Vec::new()),
                setting_values: std::sync::Mutex::new(Vec::new()),
                account_rows: std::sync::Mutex::new(Vec::new()),
                account_names: std::sync::Mutex::new(Vec::new()),
                folder_rows: std::sync::Mutex::new(Vec::new()),
                folder_names: std::sync::Mutex::new(Vec::new()),
                tag_rows: std::sync::Mutex::new(Vec::new()),
                tag_names: std::sync::Mutex::new(Vec::new()),
                tag_tree_rows: std::sync::Mutex::new(Vec::new()),
                tag_tree: std::sync::Mutex::new(Vec::new()),
                saved_rows: std::sync::Mutex::new(Vec::new()),
                saved_text: std::sync::Mutex::new(Vec::new()),
                query_operators: std::sync::Mutex::new((Vec::new(), Vec::new())),
                query_check: std::sync::Mutex::new(Vec::new()),
                provider_rows: std::sync::Mutex::new(Vec::new()),
                account_setting_value: std::sync::Mutex::new(String::new()),
                same_mailbox: std::sync::Mutex::new(String::new()),
                conditions: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                statuses: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                new_mail: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                notices: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                looked_up: std::sync::Mutex::new(None),
                thread: std::sync::Mutex::new(crate::layer::ThreadRows::default()),
                search: std::sync::Mutex::new(crate::layer::SearchResult::default()),
                search_generation: std::sync::atomic::AtomicU64::new(0),
                server_search: std::sync::Mutex::new(crate::layer::ServerSearch::default()),
                sign_in: std::sync::Mutex::new(crate::layer::SignIn::default()),
                flushes: std::sync::Mutex::new(crate::layer::Flushes::default()),
                accounts: std::sync::Mutex::new(crate::layer::AccountRequests::default()),
                launch: std::sync::Mutex::new(Some(launch)),
                worker: std::sync::OnceLock::new(),
                account_worker: std::sync::OnceLock::new(),
                live: std::sync::Mutex::new(true),
                #[cfg(test)]
                dropped_last: std::sync::Arc::new(()),
            });
            // The worker holds the layer **weakly**. A strong reference would be a cycle —
            // the layer owns the worker — and the layer would never be freed; a job upgrades
            // it for as long as it runs and no longer.
            let weak = std::sync::Arc::downgrade(&layer);
            let worker = sift_runtime::worker::Worker::spawn("sift-worker", move |job| {
                if let Some(layer) = weak.upgrade() {
                    run_job(&layer, job);
                }
            })
            // A layer that cannot start its worker has nowhere to sync, and the fallback
            // would be the main loop this exists to keep the network off. D-71's rule for the
            // scheduler's wheel is the same shape: refuse rather than degrade into the thing
            // the constraint forbids.
            .map_err(|_| ())?;
            let _ = layer.worker.set(worker);
            // The account work's own lane (#271), held weakly for the same reason.
            let weak = std::sync::Arc::downgrade(&layer);
            let account_worker = sift_runtime::worker::Worker::spawn("sift-accounts", move |job| {
                if let Some(layer) = weak.upgrade() {
                    run_job(&layer, job);
                }
            })
            .map_err(|_| ())?;
            let _ = layer.account_worker.set(account_worker);
            let layer = std::sync::Arc::into_raw(layer).cast_mut();

            // **Arm the wheel before handing the layer back.** Everything periodic in the
            // specification — the aligned poll, the queue flush — was armed by nobody, so
            // mail arrived only when a person did something. The first timer is posted here
            // because this is the first moment there is both a wheel to read and a shell to
            // ask; any later point is a policy about when residency begins, and residency
            // begins at initialization.
            //
            // SAFETY: `layer` was just created here and nothing else holds it yet. Already
            // inside this entry point's own `unsafe` block, so no second one.
            let armed = &*layer;
            {
                if let Ok(mut session) = armed.session.lock() {
                    session.app_mut().arm_periodic();
                }
            }
            crate::layer::ensure_timer(armed);
            // D-48 rule 2 makes the thread that initializes the boundary the shell's loop, and
            // #262's guard holds it to that: a provider round trip asked for on this thread
            // fails a debug build.
            sift_foundation::shell_loop::enter();
            Ok(layer.cast::<SiftApp>())
        })
    }
}

/// Open the corpus `sift-corpus --unattended` wrote under `dir` as `app`'s first accounts.
fn attach_scale_corpus(app: &mut sift_app::App, dir: &std::path::Path) -> Result<(), ()> {
    sift_corpus::attach(app, dir, &sift_corpus::Scratch::measured()).map_err(|_| ())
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
        let layer = unsafe { std::sync::Arc::from_raw(app.cast::<Layer>().cast_const()) };
        // The worker first: after this it reaches the shell no more and takes no more work.
        // A job already running is **abandoned, not joined** — D-70 awaits no provider call —
        // and finishes on its own time holding its own reference, so the layer outlives it.
        layer.retire();
        // Every ticket the shell never ran, reclaimed rather than waited for. D-70's
        // teardown is bounded and flushes nothing.
        crate::layer::abandon_all(&layer);
        // The shell's reference. Where no job is running this frees the layer here; where one
        // is, the job's own reference does, when it returns.
        drop(layer);
        sift_foundation::shell_loop::leave();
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
            let name = borrowed(id, id_len)?;
            // An identifier the register does not know is an identified failure rather than a
            // panic: a shell built against a newer register is a version skew D-2 removed as
            // a category, but the boundary still answers honestly rather than aborting.
            action::by_id(name).ok_or(())?;
            let parameter = if parameter.is_null() {
                None
            } else {
                Some(borrowed(parameter, parameter_len)?)
            };
            let layer = layer(app).ok_or(())?;

            let gesture = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session
                    .invoke(name, parameter, confirmed != 0, now_millis())
                    .map_err(|_| ())?
            };

            // Anything that could have changed a window is followed by a delivery, posted
            // rather than run: running it here would hand the shell a callback from inside
            // the call that caused it, which is the reentrancy D-48 forbids.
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
    pub enqueued: u32,
    /// Messages whose account is gone. The rest of a bulk gesture is still the user's, so
    /// these are skipped rather than fatal.
    pub skipped: u32,
    /// Whether the overlay hides it before any round trip — NFR-7's 16 ms.
    pub optimistic: u8,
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
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            let record = session.undoable().ok_or(())?;
            let now = now_millis();
            Ok(SiftUndoable {
                messages: u32::try_from(record.messages).unwrap_or(u32::MAX),
                timed: u8::from(record.timed),
                remaining_millis: if record.timed {
                    record.remaining_millis(now)
                } else {
                    0
                },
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

#[cfg(test)]
mod tests;
