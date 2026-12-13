//! The C entry points — D-17's boundary, in the one file D-17 says it must fit in.
//!
//! > "If the ABI surface grows past what one file can hold, that is the signal this was the
//! > wrong shape."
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
            // prompt. `SIFT_EPHEMERAL` is what they set; a shell never does.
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
                stage_rows: std::sync::Mutex::new(Vec::new()),
                setting_rows: std::sync::Mutex::new(Vec::new()),
                setting_values: std::sync::Mutex::new(Vec::new()),
                account_rows: std::sync::Mutex::new(Vec::new()),
                account_names: std::sync::Mutex::new(Vec::new()),
                folder_rows: std::sync::Mutex::new(Vec::new()),
                folder_names: std::sync::Mutex::new(Vec::new()),
                query_operators: std::sync::Mutex::new((Vec::new(), Vec::new())),
                query_check: std::sync::Mutex::new(Vec::new()),
                provider_rows: std::sync::Mutex::new(Vec::new()),
                account_setting_value: std::sync::Mutex::new(String::new()),
                same_mailbox: std::sync::Mutex::new(String::new()),
                conditions: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                statuses: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                new_mail: std::sync::Mutex::new(std::collections::BTreeMap::new()),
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
}

/// How many accounts this installation has — including the ones a previous run added.
///
/// **A shell asks rather than counting what it has seen.** The macOS shell kept a counter that
/// began at zero every launch, so every launch took the account-less branch and offered to add
/// an account the user had already added: the container had the mail, sealed, with its queue
/// rebuilt from its journal, and the first-run screen was drawn over it.
///
/// Zero is the genuine account-less state, and it is what makes the add-account flow the right
/// thing to show rather than an empty inbox.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_count(app: *mut SiftApp) -> u32 {
    unsafe {
        let Some(layer) = layer(app) else { return 0 };
        let Ok(session) = layer.session.lock() else {
            return 0;
        };
        u32::try_from(session.app().accounts().count()).unwrap_or(u32::MAX)
    }
}

/// One account, as a shell needs to see it.
///
/// **The label is the handle.** Every account-taking entry point across this boundary names an
/// account by the label it was added under, and until this existed nothing said what those
/// labels were — so a shell could add an account and then never reach it again, and the
/// runtime panel had to ask the user to type one. D-89 makes the identity Sift's own; the
/// label is what a person calls it and what the container recorded.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAccount<'a> {
    /// D-89's Sift-assigned identity — the anchor a message-list observation takes.
    pub id: SiftId,
    /// What the account was added as, and what every other entry point takes.
    pub name: SiftStr<'a>,
    /// What the container recorded so a later run knows how to reconnect it. **Not something
    /// to branch on**: the provider model plans against declared capabilities, and this is a
    /// name for a reconnection route rather than a provider a shell may reason about.
    pub kind: SiftStr<'a>,
    /// D-49's single condition for this account.
    pub condition: SiftCondition,
    /// Whether Sift may change this mailbox. An account is added watching and nothing else,
    /// and this is the flag that says so.
    pub writes_enabled: u8,
    /// Intents recorded and held because writes are not authorized. Zero once they are.
    pub held: u32,
    /// Every intent not yet settled with the provider, held or not — what
    /// [`sift_request_forget_account`] would discard.
    ///
    /// FR-4's confirmation states it **before** removal: D-32 notes a queued mutation is the
    /// one thing a resync cannot restore, so removing an account with triage still pending is
    /// the one removal that loses something the provider does not also hold.
    pub queued: u32,
    /// Why the server is unreachable, where the condition is [`SiftCondition::SERVER_UNREACHABLE`]
    /// — one of the `SIFT_UNREACHABLE_*` values; [`SIFT_UNREACHABLE_NONE`] otherwise (#250).
    pub unreachable: u32,
    /// Whether a job has the account's adapter out right now — a sync or a flush talking to
    /// its server (D-122).
    pub syncing: u8,
    /// Whether the network path was last reported as no path at all. The network's, not the
    /// account's (D-49), so every row carries the same value; it is here so a shell draws one
    /// status per account from one read.
    pub network_offline: u8,
    /// When the account last synced successfully, in seconds since the Unix epoch by the wall
    /// clock — zero where it has not since launch.
    pub last_synced: i64,
    /// Why the server refused the account, where the condition is
    /// [`SiftCondition::ACCESS_REFUSED`] — one of the `SIFT_REFUSED_*` values;
    /// [`SIFT_REFUSED_NONE`] otherwise.
    pub refused: u32,
}

/// The account's server is not unreachable.
pub const SIFT_UNREACHABLE_NONE: u32 = 0;
/// The server's host name did not resolve — a mistyped address, or a name only a VPN or
/// another network resolves.
pub const SIFT_UNREACHABLE_NAME_UNRESOLVED: u32 = 1;
/// The name resolved and no address it named accepted a connection: refused, or timed out.
pub const SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED: u32 = 2;
/// A connection was made and closed, reset or timed out before the server answered.
pub const SIFT_UNREACHABLE_NO_ANSWER: u32 = 3;

/// The account's server has not refused it.
pub const SIFT_REFUSED_NONE: u32 = 0;
/// The provider's API is turned off for the application Sift signs in as — the application's
/// switch, not the person's.
pub const SIFT_REFUSED_SERVICE_DISABLED: u32 = 1;
/// Refused for another stated reason, such as a policy on the account.
pub const SIFT_REFUSED_OTHER: u32 = 2;

/// The wire value of an account's *access refused* reason. A grant that does not cover mail
/// is *needs authentication* rather than this, and carries none.
const fn refused_wire(why: Option<sift_app::AccessRefusal>) -> u32 {
    match why {
        None | Some(sift_app::AccessRefusal::NotGranted) => SIFT_REFUSED_NONE,
        Some(sift_app::AccessRefusal::ServiceDisabled) => SIFT_REFUSED_SERVICE_DISABLED,
        Some(sift_app::AccessRefusal::Other) => SIFT_REFUSED_OTHER,
    }
}

/// The wire value of an account's *server unreachable* reason.
const fn unreachable_wire(why: Option<sift_app::OutOfReach>) -> u32 {
    match why {
        None => SIFT_UNREACHABLE_NONE,
        Some(sift_app::OutOfReach::NameUnresolved) => SIFT_UNREACHABLE_NAME_UNRESOLVED,
        Some(sift_app::OutOfReach::NoAddressAnswered) => SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED,
        Some(sift_app::OutOfReach::NoAnswer) => SIFT_UNREACHABLE_NO_ANSWER,
    }
}

/// When an account last synced, as a row carries it: Unix seconds, or zero.
fn synced_secs(account: &sift_app::OpenAccount) -> i64 {
    account
        .last_synced
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Every account the container holds.
///
/// The rows are borrowed for the duration of the call, like every other row array here, and
/// the text behind them lives in the layer until the next call replaces it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_accounts(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftAccount<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut session = layer.session.lock().map_err(|_| ())?;

            let names: Vec<String> = session
                .app()
                .accounts()
                .map(|(name, _)| name.clone())
                .collect();
            // One pass, and the condition first, because computing it needs the application
            // mutably and a borrow of the account cannot be alive across that call.
            let mut gathered: Vec<Gathered> = Vec::with_capacity(names.len());
            for name in &names {
                let condition = session
                    .app_mut()
                    .condition_of(name)
                    .map_or(SiftCondition::HEALTHY, SiftCondition::of);
                let app = session.app();
                let held = u32::try_from(app.held(name)).unwrap_or(u32::MAX);
                let offline = app.network_offline();
                let Some((_, account)) = app.accounts().find(|(n, _)| *n == name) else {
                    continue;
                };
                gathered.push(Gathered {
                    unreachable: unreachable_wire(account.server_unreachable),
                    refused: refused_wire(account.access_refused),
                    syncing: account.lent,
                    offline,
                    last_synced: synced_secs(account),
                    id: account.id.as_u128(),
                    name: name.clone(),
                    kind: account.kind.clone(),
                    writes_enabled: account.writes_enabled,
                    held,
                    queued: u32::try_from(account.queue.len()).unwrap_or(u32::MAX),
                    condition,
                });
            }
            drop(session);

            // The names and the kinds, in one vector the layer owns, because a `repr(C)` row
            // cannot own a `String` and the temporaries above die at the end of this call.
            //
            // **Pairs rather than two runs in one vector.** The kind of row *i* lived at
            // `names.len() + i` and was read at `gathered.len() + i`; the two agree only while
            // no account is skipped above, and a skip would have been silent — every index
            // stays in bounds, so each row would have been handed a name and a kind belonging
            // to different accounts. A pair cannot be indexed apart.
            let mut stored = layer.account_names.lock().map_err(|_| ())?;
            *stored = gathered
                .iter()
                .map(|g| (g.name.clone(), g.kind.clone()))
                .collect();
            let mut table = layer.account_rows.lock().map_err(|_| ())?;
            *table = gathered
                .iter()
                .zip(stored.iter())
                .map(|(g, (name, kind))| SiftAccount {
                    id: SiftId::from_u128(g.id),
                    name: SiftStr::new(extend(name)),
                    kind: SiftStr::new(extend(kind)),
                    condition: g.condition,
                    writes_enabled: u8::from(g.writes_enabled),
                    held: g.held,
                    queued: g.queued,
                    unreachable: g.unreachable,
                    syncing: u8::from(g.syncing),
                    network_offline: u8::from(g.offline),
                    last_synced: g.last_synced,
                    refused: g.refused,
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// One folder of one account, as a shell lists it — #196.
///
/// **Sync discovered these and nothing listed them back**, so no shell could draw a folder,
/// offer one as a move's destination, step between them, or narrow a search to one. The
/// identity is D-83's local one: it is what `message.move-to-folder` takes as its parameter,
/// what [`sift_observe_messages`] and [`sift_search`] take as their `folder`, and it means
/// something only within the account it was listed for.
#[derive(Debug)]
#[repr(C)]
pub struct SiftFolder<'a> {
    /// D-83's local identity. Never zero, so zero can mean *no folder* wherever one is taken.
    pub id: i64,
    /// What the provider calls it, normalized under NFR-54 when it was discovered.
    pub name: SiftStr<'a>,
    /// FR-5's semantic role — `Inbox`, `Archive`, `Sent`, `Trash`, `Spam` or `Drafts` — or
    /// empty where the provider declared none. **A shell chooses an icon by this, never by the
    /// name**: an inbox called `Posteingang` is still the inbox.
    pub role: SiftStr<'a>,
    /// Whether FR-43's watched set includes it — whether Sift holds its mail to list. A move
    /// may go to any folder; a list is worth drawing only for a watched one.
    pub watched: u8,
}

/// Every folder of one account that the provider still enumerates — #196.
///
/// Folders with a role come first, in a fixed order, then the rest by name; a retired folder
/// (D-83) is not listed, because it is not somewhere a message can go. The rows are borrowed
/// like every other row array here, and the text behind them lives in the layer until the next
/// call replaces it. An account this installation does not hold is an error.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_folders(
    app: *mut SiftApp,
    account: SiftId,
    out: *mut SiftRows<'static, SiftFolder<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let folders = {
                let session = layer.session.lock().map_err(|_| ())?;
                let (_, open) = session
                    .app()
                    .accounts()
                    .find(|(_, a)| a.id.as_u128() == account.to_u128())
                    .ok_or(())?;
                sift_app::folder::folders(open).map_err(|_| ())?
            };
            let mut stored = layer.folder_names.lock().map_err(|_| ())?;
            *stored = folders
                .iter()
                .map(|f| (f.name.clone(), f.role.clone().unwrap_or_default()))
                .collect();
            let mut table = layer.folder_rows.lock().map_err(|_| ())?;
            *table = folders
                .iter()
                .zip(stored.iter())
                .map(|(f, (name, role))| SiftFolder {
                    id: f.id,
                    name: SiftStr::new(extend(name)),
                    role: SiftStr::new(extend(role)),
                    watched: u8::from(f.watched),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// The folder scope a search or an observation was handed: zero is none, and a folder means
/// nothing without the account it belongs to.
fn folder_scope(account: SiftId, folder: i64) -> Result<Option<i64>, ()> {
    match folder {
        0 => Ok(None),
        _ if account == SiftId::from_u128(0) => Err(()),
        folder => Ok(Some(folder)),
    }
}

/// One account's facts, read while the session is held and used after it is released.
struct Gathered {
    id: u128,
    name: String,
    kind: String,
    writes_enabled: bool,
    held: u32,
    queued: u32,
    condition: SiftCondition,
    unreachable: u32,
    refused: u32,
    syncing: bool,
    offline: bool,
    last_synced: i64,
}

/// The answer to account work a shell asked for — [`sift_request_open`],
/// [`sift_request_authorization`], [`sift_request_forget_account`] and
/// [`sift_request_set_password`] — delivered on the shell's main loop (D-48), exactly once for
/// the ticket the call wrote (#271).
///
/// `status` is [`SiftStatus::Ok`] where the work was done, and otherwise
/// [`SiftStatus::Failed`] or [`SiftStatus::Panicked`]. `account` is the account the work
/// added or removed, and zero where it names none. D-48's rule holds inside: receive, record,
/// return.
pub type SiftAnswerCallback =
    extern "C" fn(context: *mut c_void, ticket: u64, status: SiftStatus, account: SiftId);

/// Queue one piece of account work for the worker, and hand back its ticket.
fn ask_worker(
    layer: &Layer,
    request: crate::layer::AccountRequest,
    callback: SiftAnswerCallback,
    context: *mut c_void,
) -> Result<u64, ()> {
    let issued = {
        let mut accounts = layer.accounts.lock().map_err(|_| ())?;
        accounts.next += 1;
        let issued = accounts.next;
        accounts.waiting.push_back((
            issued,
            request,
            crate::layer::AnswerSink {
                callback,
                context: context as usize,
            },
        ));
        issued
    };
    if layer.dispatch(crate::layer::Job::Accounts) {
        Ok(issued)
    } else {
        // Nothing will run it, which happens only once the layer is shutting down.
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.waiting.retain(|(t, _, _)| *t != issued);
        }
        Err(())
    }
}

/// Open the container the launch named, and everything the last run left in it — on the
/// layer's worker (#271).
///
/// **Returns at once.** The accounts are read from the registry, each one's key from the
/// credential store, and each one's files opened sealed with its queue rebuilt from its journal
/// — none of it on the shell's loop, which draws its starting state meanwhile. The answer
/// arrives through `callback` once, on the shell's main loop: `Ok` once the accounts are there
/// to list and the wheel is armed for them, `Failed` for a **refused launch**.
///
/// A refused launch rather than a degraded one, as it always was: an empty application over a
/// container that is there would look like the person's mail had gone, and a scratch root
/// beside it would quietly start a second installation. D-71's rule is the same shape — a
/// security guarantee that is absent refuses.
///
/// Asked once per layer. `Failed` from this call itself means it was already asked, or the
/// layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_open(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            {
                let mut accounts = layer.accounts.lock().map_err(|_| ())?;
                if accounts.open_asked {
                    return Err(());
                }
                accounts.open_asked = true;
            }
            ask_worker(layer, crate::layer::AccountRequest::Open, callback, context)
        })
    }
}

/// FR-4 — remove an account, by D-89's identity: its files, its credentials, its per-account
/// settings, and everything in this process that still names it — on the layer's worker
/// (#271).
///
/// **By identity rather than by label**, unlike every other account-taking entry point here.
/// A confirmation is on screen for as long as the person reading it likes, and a label can come
/// to mean a different account in the meantime — a re-authentication that adds the same
/// mailbox again is exactly that. The one call that cannot be undone takes the one handle that
/// cannot be reused.
///
/// **Returns at once**, and the answer arrives through `callback` on the shell's main loop.
/// Erasing reaches the credential store and the disk, so none of it is made on the loop.
///
/// # The teardown, in order
///
/// A job already running for this account is not waited for: a sync or a flush holds the
/// session only across its store steps (D-122), so its next one finds no account with this
/// identity, writes nothing, and drops the adapter it was lent. The first held step closes the
/// account, re-arms the wheel without it, cancels the observations anchored on it and forgets
/// what this boundary remembered about it — the last condition told, new mail not yet
/// announced — so no callback names it again. Then, with the session let go of, its
/// credentials and files are erased; then its registry rows go, in one transaction.
///
/// **This is the confirmed call.** It removes; asking is the shell's, through D-98's
/// `app.remove-account`, and the confirmation states what is lost from [`SiftAccount`]'s
/// `queued` before this is reached.
///
/// # Revocation
///
/// Where it is possible and safe, the account's grant is then revoked at the provider — on the
/// worker, after the erasure, and never in its way. The answer does not wait for it and does
/// not report on it: the account is gone whether or not the provider answers.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_forget_account(
    app: *mut SiftApp,
    account: SiftId,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::Forget(account.to_u128()),
                callback,
                context,
            )
        })
    }
}

/// FR-4's removal, on the worker: three steps, and the session let go of for the middle one.
fn forget_now(layer: &Layer, wanted: u128) -> Result<u128, ()> {
    let (forgetting, cancelled) = {
        let mut session = layer.session.lock().map_err(|_| ())?;
        let name = session
            .app()
            .accounts()
            .find(|(_, a)| a.id.as_u128() == wanted)
            .map(|(name, _)| name.clone())
            .ok_or(())?;
        session.begin_forget(&name).map_err(|_| ())?
    };
    {
        let mut sinks = layer.sinks.lock().map_err(|_| ())?;
        for observation in &cancelled {
            sinks.remove(&observation.0);
        }
    }
    // Forgotten rather than left to go stale. A condition remembered for an identity that
    // no longer exists is harmless until a comparison reads it; new mail held for one is an
    // announcement that would open nothing.
    layer.conditions.lock().map_err(|_| ())?.remove(&wanted);
    layer.new_mail.lock().map_err(|_| ())?.remove(&wanted);
    // The wheel is armed through the shell, so only while it is here.
    layer.while_live(|| rearm_accounts(layer));

    // With the session let go of: the credential store and the disk.
    let revocation = forgetting.erase().map_err(|_| ())?;

    let forgotten = {
        let mut session = layer.session.lock().map_err(|_| ())?;
        session
            .app_mut()
            .finish_forget(forgetting, revocation)
            .map_err(|_| ())?
    };
    if let Some(revocation) = forgotten.revocation {
        // `false` is a layer shutting down, and a revocation nobody sends is a grant the
        // person can still revoke from the provider's own console.
        let _ = layer.dispatch(crate::layer::Job::Revoke(revocation));
    }
    Ok(wanted)
}

/// The account work the shell asked for, on the worker, in the order asked — each answered
/// through the hop as it is done, so a slow one does not hold back the answer to the one
/// before it.
fn accounts_now(layer: &Layer) {
    loop {
        let Some((ticket, request, sink)) = layer
            .accounts
            .lock()
            .ok()
            .and_then(|mut accounts| accounts.waiting.pop_front())
        else {
            return;
        };
        let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match request {
            crate::layer::AccountRequest::Open => open_now(layer).map(|()| 0),
            crate::layer::AccountRequest::Authorize {
                callback,
                display_name,
                kind,
                client_id,
            } => authorize_now(layer, &callback, &display_name, kind, &client_id),
            crate::layer::AccountRequest::Forget(account) => forget_now(layer, account),
            crate::layer::AccountRequest::SetPassword { label, password } => {
                sift_app::App::set_password_held(
                    &mut crate::layer::Held::new(layer),
                    &label,
                    &password,
                )
                .map(|()| 0)
                .map_err(|_| ())
            }
        }));
        let (status, account) = match answered {
            Ok(Ok(account)) => (SiftStatus::Ok, account),
            Ok(Err(())) => (SiftStatus::Failed, 0),
            Err(_) => (SiftStatus::Panicked, 0),
        };
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.done.push((ticket, sink, status, account));
        }
        layer.while_live(|| {
            crate::layer::post(
                layer,
                Task::Accounted {
                    layer: core::ptr::from_ref(layer) as usize,
                },
            );
        });
    }
}

/// The launch's open, on the worker (#271): the container opened into an application of its
/// own, with the session let go of, then put in place of the one the layer started with.
fn open_now(layer: &Layer) -> Result<(), ()> {
    let launch = layer.launch.lock().map_err(|_| ())?.take().ok_or(())?;
    if !launch.ephemeral {
        let mut app = sift_app::App::new();
        app.configure_oauth_clients(&launch.oauth_clients);
        app.registered_schemes = launch.registered_schemes;
        // The container, and everything the last run left in it: the accounts, sealed under
        // their own keys, with each queue rebuilt from its journal.
        app.open_container(std::path::Path::new(&launch.root))
            .map_err(|_| ())?;
        // NFR-55's log, under `<root>/Diagnostics` beside D-35's crash report, with the launch
        // and the core-dump readback the shell measured. **Never a refused launch:** a log
        // Sift cannot write is a missing diagnostic, not a missing application.
        let _ = app.open_diagnostic_log(launch.core_dumps_disabled);
        let mut session = layer.session.lock().map_err(|_| ())?;
        *session.app_mut() = app;
    }
    // The wheel learns the accounts the container held. Through the shell, so only while it is
    // here.
    layer.while_live(|| rearm_accounts(layer));
    Ok(())
}

/// Hand every finished piece of account work to whoever asked — on the shell's loop, every
/// lock let go of first, for the reason [`deliver`] gives.
fn deliver_accounts(layer: &Layer) {
    let done = match layer.accounts.lock() {
        Ok(mut accounts) => core::mem::take(&mut accounts.done),
        Err(_) => return,
    };
    for (ticket, sink, status, account) in done {
        (sink.callback)(
            sink.context as *mut c_void,
            ticket,
            status,
            SiftId::from_u128(account),
        );
    }
}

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
fn flush_now(layer: &Layer, name: &str) {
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
        Ok(flushed) => {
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
fn deliver_flushes(layer: &Layer) {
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

/// The URI scheme this client's authorization callback comes back on — D-36 and D-109.
///
/// # Why a shell asks rather than derives
///
/// It is one rule, and it is not the obvious one: a provider that lets an application name its
/// own redirect gets Sift's scheme, and one that does not — Google's iOS/macOS client type is
/// the case that forced this — accepts exactly one, the client identifier reversed. D-17 exists
/// to stop two shells growing two answers to a question like that, so the derivation stays in
/// `sift-foundation` and this is how a shell reaches it.
///
/// It is derived from the client this installation was configured with **for `kind`**, which
/// the layer was given at initialization — so a shell that asks this and a flow that declares
/// a redirect cannot answer differently. Two kinds can require two different schemes.
///
/// A shell needs it to tell the platform which scheme a callback will arrive on. It is empty
/// where no client is configured for the kind, and a shell must not begin an authorization in
/// that case.
///
/// The string lives in the layer until the next call that asks for one.
///
/// # Safety
/// `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_callback_scheme(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let kind = borrowed(kind, kind_len)?;
            let layer = layer(app).ok_or(())?;
            let client_id = {
                let session = layer.session.lock().map_err(|_| ())?;
                session
                    .app()
                    .oauth_client(kind)
                    .map(str::to_owned)
                    .unwrap_or_default()
            };
            let mut flows = layer.flows.lock().map_err(|_| ())?;
            flows.scheme = if client_id.is_empty() {
                String::new()
            } else {
                sift_foundation::identifiers::callback_scheme_for(&client_id)
            };
            Ok(SiftStr::new(extend(&flows.scheme)))
        })
    }
}

/// One choice in the add-account surface.
///
/// **A shell renders it and hands the kind back; it never reads either.** `kind` is the
/// register's opaque string and `display_key` is a state identifier the shell translates —
/// D-56 and D-68 keep Sift's own prose, a provider's display name included, out of every layer
/// below the shell. So no shell names a provider in logic: it looks up a label by key and
/// passes the kind to [`sift_begin_authorization`].
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftProvider<'a> {
    pub kind: SiftStr<'a>,
    pub display_key: SiftStr<'a>,
    /// D-71 — whether this bundle claims the scheme this kind's client returns on. A choice
    /// that cannot receive its callback is still listed, so the shell can say *why* it cannot
    /// begin; beginning it is refused either way.
    pub scheme_registered: u8,
    /// FR-1 — whether this kind is added by server address, user name and password through
    /// [`sift_add_password_account`] rather than by a browser sign-in. Such a kind has no
    /// callback, so `scheme_registered` is zero for it and means nothing.
    pub takes_password: u8,
}

/// Every provider this installation can add an account of, in the register's order: the
/// browser sign-ins first, then the kinds added by password.
///
/// A browser kind with no client configured is **absent**, not offered and broken — the rule
/// the capability model applies to every other affordance. A kind added by password has no
/// client to be missing, so it is always listed.
///
/// The rows are borrowed until the next call; the text they point at is the register's and
/// lives for the process.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_providers(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftProvider<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let rows: Vec<SiftProvider<'static>> = {
                let session = layer.session.lock().map_err(|_| ())?;
                let app = session.app();
                sift_app::authorize::offered(|kind| app.oauth_client(kind).is_some())
                    .map(|d| SiftProvider {
                        kind: SiftStr::new(d.kind.as_str()),
                        display_key: SiftStr::new(d.display_key),
                        scheme_registered: u8::from(
                            app.oauth_client(d.kind.as_str())
                                .is_some_and(|client| app.scheme_is_registered(client)),
                        ),
                        takes_password: 0,
                    })
                    .chain(sift_app::authorize::password_kinds().map(|d| SiftProvider {
                        kind: SiftStr::new(d.kind.as_str()),
                        display_key: SiftStr::new(d.display_key),
                        scheme_registered: 0,
                        takes_password: 1,
                    }))
                    .collect()
            };
            let mut table = layer.provider_rows.lock().map_err(|_| ())?;
            *table = rows;
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// D-36 — begin an authorization, and hand back the address to open in a browser.
///
/// **The scheme registration is checked before the user goes anywhere.** Discovering it
/// afterwards means they have already granted consent and returned to nothing, and the
/// resulting page is a browser error rather than anything Sift can explain.
///
/// The address is held by the layer until the flow completes or another begins, because the
/// verifier behind it is: PKCE binds the exchange to the process that started it, and a shell
/// holding the state would be a shell that could be asked to complete a flow it did not begin.
///
/// `kind` is one a [`sift_providers`] row handed out. The client is the one this installation
/// was configured with for it, stated at initialization. It is not a parameter because it
/// was one: a shell repeating it at every call is a shell that can disagree with the bundle it
/// is running out of. A kind this build does not have, or has no client for, is refused.
///
/// # Safety
/// `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_begin_authorization(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let kind = borrowed(kind, kind_len)?;
            let kind = sift_app::authorize::kind(kind).ok_or(())?;
            let layer = layer(app).ok_or(())?;
            let (client_id, url) = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let app = session.app_mut();
                let client_id = app.oauth_client(kind.as_str()).ok_or(())?.to_owned();
                let registered = app.scheme_is_registered(&client_id);
                let url = sift_app::authorize::begin(
                    &mut app.broker,
                    kind,
                    &client_id,
                    registered,
                    now_millis(),
                )
                .map_err(|_| ())?;
                (client_id, url)
            };
            let mut flows = layer.flows.lock().map_err(|_| ())?;
            flows.kind = Some(kind);
            flows.client_id = client_id;
            flows.url = url;
            Ok(SiftStr::new(extend(&flows.url)))
        })
    }
}

/// Finish an authorization from the address the system handed back, and add the account —
/// on the layer's worker (#271).
///
/// The callback arrives through the registered URI scheme — **not a socket**, because NFR-24
/// admits none for any purpose. It is also one of only two local attack surfaces Sift has, so
/// a callback whose state matches no flow in progress is answered as failed and nothing else:
/// D-88's state parameter is doing real work here rather than being ceremony.
///
/// **Returns at once.** The code is redeemed at the token endpoint, the pair stored in the
/// credential store and the mailbox's address asked for with the session let go of; only the
/// account's creation is held. The answer arrives through `callback` on the shell's main loop,
/// with the account added. `Failed` from this call itself means a string is not UTF-8, no
/// browser sign-in was begun, or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; both strings must point to their lengths in UTF-8;
/// `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_authorization(
    app: *mut SiftApp,
    callback_url: *const u8,
    callback_url_len: usize,
    display_name: *const u8,
    display_name_len: usize,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let url = borrowed(callback_url, callback_url_len)?.to_owned();
            let display_name = borrowed(display_name, display_name_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            // The kind and client the flow was **begun** with. The broker matches the callback
            // to its flow by state; these say which provider's token endpoint that flow's code
            // is redeemed at, and which kind the account is recorded as.
            let (kind, client_id) = {
                let flows = layer.flows.lock().map_err(|_| ())?;
                let kind = flows.kind.ok_or(())?;
                if flows.client_id.is_empty() {
                    return Err(());
                }
                (kind, flows.client_id.clone())
            };
            ask_worker(
                layer,
                crate::layer::AccountRequest::Authorize {
                    callback: url,
                    display_name,
                    kind,
                    client_id,
                },
                callback,
                context,
            )
        })
    }
}

/// A browser sign-in's completion, on the worker.
fn authorize_now(
    layer: &Layer,
    callback: &str,
    display_name: &str,
    kind: sift_app::authorize::ProviderKind,
    client_id: &str,
) -> Result<u128, ()> {
    // One call, so the token pair is stored under the identity the account is recorded under.
    // Held for its two store steps, and let go of across the exchange (#271).
    let id = sift_app::App::complete_authorization_held(
        &mut crate::layer::Held::new(layer),
        display_name,
        kind,
        client_id,
        callback,
        now_millis(),
    )
    .map_err(|_| ())?;
    // The flow is spent. A verifier that outlived its exchange would be one a second callback
    // could be replayed against.
    if let Ok(mut flows) = layer.flows.lock() {
        flows.kind = None;
        flows.client_id.clear();
        flows.url.clear();
    }
    // A real account is the one that most needs polling, and it is added here rather than
    // through the replayed path — so without this the first account a person ever connects
    // would be the one the wheel never learned about.
    layer.while_live(|| rearm_accounts(layer));
    Ok(id.as_u128())
}

/// FR-1 — add an account of a kind reached at a server the person names, as a user name with a
/// password, **once the server has accepted them** (#248).
///
/// `kind` is one a [`sift_providers`] row handed out with `takes_password` set. The server
/// address is what the person typed: an HTTPS address with a host and at most a port, which
/// the layer normalises — a plain `http` address is refused.
///
/// **Two answers.** The return is about what was typed: `Ok` means it was usable and the
/// server is being asked; `Failed` means the kind is not added by password, the address, user
/// name or password is unusable, or the label is taken — nothing is sent and nothing is
/// stored. The server's answer arrives later through `callback`, on the shell's main loop
/// (D-48), with one of the `SIFT_SIGN_IN_*` outcomes: the main loop never waits on the
/// network for it.
///
/// **On the worker, the server is asked first** — its session discovered as this user, with
/// the application released (D-122) — and only once it has accepted the sign-in is the
/// account created and the password written to the credential store (D-88, NFR-23). A sign-in
/// the server did not accept adds nothing and stores nothing. The account starts read-only
/// (D-110); ask for its first sync with [`sift_sync_account`] once the answer says it was
/// added.
///
/// One sign-in at a time: a newer call, or [`sift_cancel_sign_in`], supersedes one still being
/// checked, and a superseded sign-in neither answers nor adds its account.
///
/// # Safety
/// `app` must be valid; every string must point to its length in UTF-8. `context` must stay
/// valid until the answer arrives or [`sift_cancel_sign_in`] returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_add_password_account(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    server: *const u8,
    server_len: usize,
    username: *const u8,
    username_len: usize,
    password: *const u8,
    password_len: usize,
    display_name: *const u8,
    display_name_len: usize,
    callback: SiftSignInCallback,
    context: *mut c_void,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation, for every string here.
        let (kind, server, username, password, display_name) = unsafe {
            (
                sift_app::authorize::kind(borrowed(kind, kind_len)?).ok_or(())?,
                borrowed(server, server_len)?,
                borrowed(username, username_len)?,
                borrowed(password, password_len)?,
                borrowed(display_name, display_name_len)?,
            )
        };
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        // Read and refused under the session, which is store work and no round trip.
        let sign_in = {
            let session = layer.session.lock().map_err(|_| ())?;
            session
                .app()
                .prepare_password_account(display_name, kind, server, username, password)
                .map_err(|_| ())?
        };
        {
            let mut pending = layer.sign_in.lock().map_err(|_| ())?;
            pending.generation += 1;
            let generation = pending.generation;
            pending.request = Some((generation, sign_in));
            pending.sink = Some(crate::layer::SignInSink {
                generation,
                callback,
                context: context as usize,
            });
            pending.done = None;
        }
        if layer.dispatch(crate::layer::Job::SignIn) {
            Ok(())
        } else {
            Err(())
        }
    })
}

/// Stop waiting for a password sign-in — the add window closed, or the person went back.
///
/// After this returns no answer is delivered, so a shell may free the context it handed
/// [`sift_add_password_account`]; and a sign-in whose server has not yet answered **adds no
/// account** when it does. A sign-in already added before this call stays added — the
/// account list says so. Synchronous for the reason [`sift_cancel_search`] is.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_sign_in(app: *mut SiftApp) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut pending = layer.sign_in.lock().map_err(|_| ())?;
        pending.generation += 1;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    })
}

/// The answer to [`sift_add_password_account`], delivered on the shell's main loop.
///
/// `outcome` is one of the `SIFT_SIGN_IN_*` values. `account` is the account added, zero
/// unless the outcome is [`SIFT_SIGN_IN_ADDED`]. `address` is the mailbox address the server
/// stated — empty where it stated none, which is not a failure. Valid for the callback only
/// (D-66). D-48's rule holds inside: receive, record, return.
pub type SiftSignInCallback =
    extern "C" fn(context: *mut c_void, outcome: u32, account: SiftId, address: SiftStr<'_>);

/// The server accepted the sign-in, and the account was added.
pub const SIFT_SIGN_IN_ADDED: u32 = 0;
/// The server's host name did not resolve — a typing mistake, or a name only a VPN or another
/// network resolves.
pub const SIFT_SIGN_IN_NAME_UNRESOLVED: u32 = 1;
/// The name resolved and no connection could be made, or it ended before an answer.
pub const SIFT_SIGN_IN_UNREACHABLE: u32 = 2;
/// The server's certificate is not trusted by the platform (D-30).
pub const SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED: u32 = 3;
/// Something answered, but not as a mail server of the kind chosen.
pub const SIFT_SIGN_IN_NOT_A_SERVER: u32 = 4;
/// The server refused the user name and password.
pub const SIFT_SIGN_IN_PASSWORD_REFUSED: u32 = 5;
/// The server answered with trouble of its own, or asked for time.
pub const SIFT_SIGN_IN_SERVER_TROUBLE: u32 = 6;
/// The server accepted the sign-in, and the account or its password could not be stored.
pub const SIFT_SIGN_IN_NOT_STORED: u32 = 7;
/// Anything else.
pub const SIFT_SIGN_IN_FAILED: u32 = 8;

/// The wire value of a failed check.
const fn sign_in_outcome(check: sift_app::signin::ServerCheck) -> u32 {
    use sift_app::signin::ServerCheck;
    match check {
        ServerCheck::NameUnresolved => SIFT_SIGN_IN_NAME_UNRESOLVED,
        ServerCheck::Unreachable => SIFT_SIGN_IN_UNREACHABLE,
        ServerCheck::CertificateUntrusted => SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED,
        ServerCheck::NotAServer => SIFT_SIGN_IN_NOT_A_SERVER,
        ServerCheck::PasswordRefused => SIFT_SIGN_IN_PASSWORD_REFUSED,
        ServerCheck::ServerTrouble => SIFT_SIGN_IN_SERVER_TROUBLE,
        ServerCheck::Other => SIFT_SIGN_IN_FAILED,
    }
}

/// FR-2 for an account added by password — enter a new one, for an account whose password its
/// server refused, or that was changed there — on the layer's worker (#271).
///
/// It replaces the stored password and ends *needs authentication*. **Returns at once**: the
/// write to the credential store is made with the session let go of, and the answer arrives
/// through `callback` on the shell's main loop. Nothing is sent to the server: the next sync,
/// on the worker, is what learns whether it accepts the password. The answer is `Failed`
/// where there is no such account, it does not sign in with a password, the password is
/// empty, or the credential store refused. `Failed` from this call itself means a string is
/// not UTF-8 or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `label` and `password` must point to their lengths in
/// UTF-8; `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_set_password(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    password: *const u8,
    password_len: usize,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let label = borrowed(label, label_len)?.to_owned();
            let password = borrowed(password, password_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::SetPassword { label, password },
                callback,
                context,
            )
        })
    }
}

/// D-89 — the label of another account that appears to be the same mailbox as this one, or
/// empty where none does.
///
/// Asked by a shell at the end of a sign-in, so it can say *this mailbox appears to be already
/// configured* and let the person keep both or remove the other. **A warning, never a
/// refusal**: the account has already been added, and an address match is corroboration
/// rather than proof (D-44). Where several match, the first by label is named — the warning
/// is that one exists, and removing it raises FR-4's own confirmation.
///
/// The text lives in the layer until the next call replaces it.
///
/// # Safety
/// `app` and `out` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_same_mailbox(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let name = borrowed(label, label_len)?;
            let layer = layer(app).ok_or(())?;
            let other = {
                let session = layer.session.lock().map_err(|_| ())?;
                let app = session.app();
                if !app.accounts().any(|(n, _)| n == name) {
                    return Err(());
                }
                app.same_mailbox(name)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            };
            let mut held = layer.same_mailbox.lock().map_err(|_| ())?;
            *held = other;
            Ok(SiftStr::new(extend(&held)))
        })
    }
}

/// FR-19, FR-20 and FR-21 — search, with the interpretation the user is shown.
///
/// `account` narrows it to one account, and zero is every account — the same anchor
/// [`sift_observe_messages`] takes, so a window that is looking at one mailbox can search the
/// one it is looking at. FR-20's *narrow to this account* is a scope rather than a query term:
/// spelling it as an operator would mean parsing, translating and explaining a word for
/// something the shell already knows.
///
/// `folder` narrows it further, to one of that account's folders as [`sift_folders`] listed
/// it, and zero is all of them (#196). A folder with no account, or one the account does not
/// have, is an error rather than an empty result.
///
/// **The interpretation crosses the boundary as a result, not as a debug aid.** A query that
/// found nothing and one that was misread look identical from the results alone, and
/// `form:alice` is a plausible typo for `from:alice`. So is the caveat list: empty results and
/// unsearched fields also look identical, and a person who searches `has:attachment`, gets
/// nothing, and concludes they have no attachments has been misled by a filter that was never
/// evaluated.
///
/// **It takes the session, and waits for no provider to take it** (#262): a server half
/// running on the worker ([`sift_search_server`]) holds the session only across its store
/// steps and lets go of it for every round trip (D-122), so this call waits for a store read
/// at most.
///
/// # Safety
/// `app` and `out` must be valid; the strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    limit: u32,
    out: *mut SiftSearch<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let query = borrowed(query, query_len)?;
            let folder = folder_scope(account, folder)?;
            let layer = layer(app).ok_or(())?;
            let report = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                // The same anchor a message-list observation takes, and zero means the same
                // thing: D-4's unified stream rather than an account nobody has. FR-20's
                // narrowing is a scope rather than a query term — an operator would have to be
                // parsed, spelled and translated, and the account is a fact the shell already
                // holds.
                let named = if account == SiftId::from_u128(0) {
                    None
                } else {
                    session
                        .app()
                        .accounts()
                        .find(|(_, a)| a.id.as_u128() == account.to_u128())
                        .map(|(name, _)| name.clone())
                };
                session
                    .app_mut()
                    .search_in(query, named.as_deref(), folder, limit)
                    .map_err(|_| ())?
            };

            // A fresher local half supersedes any server half still in flight: its answer was
            // to an older query, and delivering it would replace these rows with that one's.
            layer
                .search_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

            let mut held = layer.search.lock().map_err(|_| ())?;
            held.fill(report);
            // SAFETY: the rows borrow from `held`, which the layer owns and replaces only on
            // the next search — the call that also tells the shell to stop reading the
            // previous one.
            Ok(extend_search(held.view()))
        })
    }
}

/// FR-21 — the server half of a search, run on the layer's worker (#49, D-19).
///
/// Takes what [`sift_search`] took, the folder scope included, and **returns at once**: the
/// provider is asked on the worker, never on the shell's loop, so this call itself never waits
/// for a server. A shell calls this after drawing the local half, when that half's
/// `delegable_accounts` is non-zero. The answer — the local and server results merged under
/// D-79, each row labelled by `sources` — arrives through `callback` on the shell's main loop
/// by D-48's hop, with the `generation` written to `out_generation` here.
///
/// **A newer search supersedes this one's delivery.** The next [`sift_search`], the next call
/// here, and [`sift_cancel_search`] each make this answer stale, and a stale answer is never
/// delivered — so a provider that answers an older query after a person typed another never
/// replaces the fresher local rows. The work itself is not interrupted once begun; a request
/// superseded before the worker reached it is never sent at all.
///
/// **Nothing on the shell's loop waits for it** (#182, #262). The worker holds the session
/// only for the plan, the store reads, the ingest of what was found and the merge, and lets go
/// of it for the provider's search request and every envelope fetch (D-122), so the next
/// keystroke's [`sift_search`], a selection or a gesture waits for a store step at most — never
/// for a slow server. Each held step finds its account again by identity, so an account removed
/// while its request was out contributes nothing and its half is reported skipped; and a query
/// changed meanwhile makes this answer stale, which is never delivered.
///
/// The callback's status is [`SiftStatus::Ok`] with the merged result, or an error with an
/// empty one where the store refused — the local rows the shell already shows stand. A
/// provider that fails or is held back by the tier is not an error: the result says so in its
/// caveats. Everything it borrows is valid for the callback only (D-66).
///
/// # Safety
/// `app` and `out_generation` must be valid; the query must point to its length in UTF-8.
/// `context` must stay valid until the delivery arrives or [`sift_cancel_search`] returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search_server(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    limit: u32,
    callback: SiftSearchCallback,
    context: *mut c_void,
    out_generation: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(out_generation, || {
            let query = borrowed(query, query_len)?;
            folder_scope(account, folder)?;
            let layer = layer(app).ok_or(())?;
            let generation = layer
                .search_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            {
                let mut pending = layer.server_search.lock().map_err(|_| ())?;
                pending.request = Some(crate::layer::SearchRequest {
                    generation,
                    query: query.to_owned(),
                    account: account.to_u128(),
                    folder,
                    limit,
                });
                pending.sink = Some(crate::layer::SearchSink {
                    generation,
                    callback,
                    context: context as usize,
                });
            }
            if layer.dispatch(crate::layer::Job::Search) {
                Ok(generation)
            } else {
                Err(())
            }
        })
    }
}

/// Stop waiting for the server half — FR-21.
///
/// After this returns, no answer to any request made before it is delivered, so a shell may
/// free the context it handed [`sift_search_server`]. Called when a search is cleared and when
/// the view that asked goes away. Synchronous for the reason [`sift_cancel_observation`] is:
/// a delivery computed before the cancel finds nothing to call.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_search(app: *mut SiftApp) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        layer
            .search_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut pending = layer.server_search.lock().map_err(|_| ())?;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    })
}

/// The server half's answer, delivered on the shell's main loop.
///
/// `generation` is the one [`sift_search_server`] handed back; a shell that asked again since
/// will not receive this one, but it may compare anyway. `status` is [`SiftStatus::Ok`] with
/// the merged result, or an error with an empty one. D-48's rule holds inside: receive,
/// record, return.
pub type SiftSearchCallback = extern "C" fn(
    context: *mut c_void,
    generation: u64,
    status: SiftStatus,
    result: SiftSearch<'_>,
);

/// Sift's own store.
pub const SIFT_SOURCE_LOCAL: u32 = 0;
/// The provider's search found it and Sift's own index did not — usually a word in a body
/// nobody has opened. Only [`sift_search_server`]'s answer carries it; the label exists
/// because a merge that does not distinguish the two is the mistake FR-21 is about.
pub const SIFT_SOURCE_SERVER: u32 = 1;

impl crate::layer::SearchResult {
    /// Take one report, replacing whatever was held — both halves of a search are held in this
    /// one shape, so a shell draws either with one code path.
    fn fill(&mut self, report: sift_app::search::Report) {
        self.interpretation = report.interpretation.join("; ");
        self.caveats = report.caveats.join("\n");
        self.delegable = u32::try_from(report.delegable_accounts).unwrap_or(u32::MAX);
        self.failed = u32::try_from(report.failed_accounts).unwrap_or(u32::MAX);
        self.sources = report
            .hits
            .iter()
            .map(|h| match h.source {
                sift_app::search::Source::Local => SIFT_SOURCE_LOCAL,
                sift_app::search::Source::Server => SIFT_SOURCE_SERVER,
            })
            .collect();
        // The records point into the rows, so the old records go before the rows they borrow.
        self.rows.clear();
        self.owned = report.hits.into_iter().map(|h| h.row).collect();
        // SAFETY: the records borrow from `self.owned`, which is replaced only by the next
        // `fill` — and that clears these first.
        self.rows = self
            .owned
            .iter()
            .map(|r| unsafe { extend_row(row_of(r)) })
            .collect();
    }

    /// What is held, as the boundary carries it.
    fn view(&self) -> SiftSearch<'_> {
        SiftSearch {
            rows: SiftRows::new(&self.rows),
            interpretation: SiftStr::new(&self.interpretation),
            caveats: SiftStr::new(&self.caveats),
            delegable_accounts: self.delegable,
            sources: SiftRows::new(&self.sources),
            failed_accounts: self.failed,
        }
    }
}

/// A held search, handed out with the layer's lifetime.
///
/// # Safety
/// The view must borrow from storage the layer replaces only on a call that tells the shell
/// to stop reading it.
const unsafe fn extend_search(s: SiftSearch<'_>) -> SiftSearch<'static> {
    // SAFETY: the caller's obligation. The lifetime is the only thing that changes.
    unsafe { core::mem::transmute::<SiftSearch<'_>, SiftSearch<'static>>(s) }
}

/// What a search found, and what it understood.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSearch<'a> {
    /// The same fixed-layout row the list uses, so a shell draws results with the code it
    /// already has.
    pub rows: SiftRows<'a, SiftMessageRow<'a>>,
    /// How each term was read, joined by `; `. Shown to the user, not logged.
    pub interpretation: SiftStr<'a>,
    /// What this build could not answer about this query, one per line. Empty is the good
    /// case and means exactly that.
    pub caveats: SiftStr<'a>,
    /// How many accounts could have been asked to search server-side, and were not. Non-zero
    /// is the shell's cue to call [`sift_search_server`]; always zero in that call's answer.
    pub delegable_accounts: u32,
    /// Where each row came from — [`SIFT_SOURCE_LOCAL`] or [`SIFT_SOURCE_SERVER`] — in step
    /// with `rows`. Beside them rather than in them, so a result row stays byte-identical to a
    /// list row and a shell draws both with one code path.
    pub sources: SiftRows<'a, u32>,
    /// How many accounts' servers were asked and did not answer. Always zero from
    /// [`sift_search`]. Non-zero is the shell's cue to offer asking again: the caveats say
    /// which, and why, and this says that asking again is worth offering.
    pub failed_accounts: u32,
}

/// An operator whose value is any text — a name, an address, a word.
pub const SIFT_QUERY_VALUES_TEXT: u32 = 0;
/// An operator whose value is one of the words in its `choices`, and nothing else.
pub const SIFT_QUERY_VALUES_ONE_OF: u32 = 1;
/// An operator whose value is a date, written `YYYY-MM-DD`.
pub const SIFT_QUERY_VALUES_DATE: u32 = 2;
/// An operator whose value is a folder: its role (`inbox`) or its name, quoted where it has
/// spaces — the names [`sift_folders`] lists.
pub const SIFT_QUERY_VALUES_FOLDER: u32 = 3;

/// One operator name FR-20's grammar accepts.
///
/// These are words of the query language, not of prose: the same in every locale, and what
/// the parser itself matches against, so a shell that completes from them cannot offer one the
/// search would read as text. Describing an operator to a person is the shell's job (D-56).
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueryOperator<'a> {
    /// The name, without its colon.
    pub name: SiftStr<'a>,
    /// What its value is drawn from — one of the `SIFT_QUERY_VALUES_*` constants.
    pub values: u32,
    /// For [`SIFT_QUERY_VALUES_ONE_OF`], every accepted value, one per line; empty otherwise.
    pub choices: SiftStr<'a>,
    /// Non-zero for the name to offer. An alias (`sender` for `from`) is accepted where typed
    /// and not worth offering beside the name it duplicates.
    pub canonical: u8,
}

/// A word, searched for everywhere.
pub const SIFT_TOKEN_TEXT: u32 = 0;
/// A quoted phrase.
pub const SIFT_TOKEN_PHRASE: u32 = 1;
/// An operator and a value it accepts.
pub const SIFT_TOKEN_OPERATOR: u32 = 2;
/// An operator with nothing after its colon — a query still being typed, searched as the word.
pub const SIFT_TOKEN_NEEDS_VALUE: u32 = 3;
/// `name:value` where `name` is no operator: searched as text.
pub const SIFT_TOKEN_UNKNOWN_OPERATOR: u32 = 4;
/// An operator with a value it does not accept (`is:flagged`, `before:yesterday`): searched
/// as text.
pub const SIFT_TOKEN_UNACCEPTED_VALUE: u32 = 5;
/// An opening quote with no closing one: the words after it are searched as words.
pub const SIFT_TOKEN_UNCLOSED_QUOTE: u32 = 6;

/// One token of a query, and how the search will read it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueryToken<'a> {
    /// Byte offset of the token in the UTF-8 query the shell passed.
    pub start: usize,
    /// Its length in bytes.
    pub len: usize,
    /// One of the `SIFT_TOKEN_*` constants.
    pub reading: u32,
    /// For an unknown operator, the operator name it is probably a typo of; for an unaccepted
    /// value, the accepted value it is probably a typo of; empty where nothing is close. A word
    /// of the grammar, so a shell may show it as it is.
    pub suggestion: SiftStr<'a>,
}

/// FR-20's vocabulary — every operator name the search accepts, canonical names first.
///
/// Does not take the session, so it never waits on a sync or a server search. The rows are
/// borrowed like every other row array here, and live in the layer until the next call.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_query_operators(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftQueryOperator<'static>>,
) -> SiftStatus {
    use sift_app::search::{OPERATORS, Values};
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut held = layer.query_operators.lock().map_err(|_| ())?;
            let (rows, choices) = &mut *held;
            rows.clear();
            *choices = OPERATORS
                .iter()
                .map(|o| match o.field.values() {
                    Values::OneOf(words) => words.join("\n"),
                    _ => String::new(),
                })
                .collect();
            *rows = OPERATORS
                .iter()
                .zip(choices.iter())
                .map(|(o, words)| SiftQueryOperator {
                    name: SiftStr::new(o.name),
                    values: match o.field.values() {
                        Values::Text => SIFT_QUERY_VALUES_TEXT,
                        Values::OneOf(_) => SIFT_QUERY_VALUES_ONE_OF,
                        Values::Date => SIFT_QUERY_VALUES_DATE,
                        Values::Folder => SIFT_QUERY_VALUES_FOLDER,
                    },
                    // SAFETY: the text lives in `choices`, beside these records, and both are
                    // replaced only by the next call.
                    choices: SiftStr::new(extend(words)),
                    canonical: u8::from(o.canonical),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(rows)))
        })
    }
}

/// FR-20 — how each token of a query will be read, before it is run.
///
/// [`sift_search`] never rejects a query: a term it does not understand is searched as text,
/// which is right for the results and wrong for the person typing, because `form:alice` read
/// as a word looks exactly like a search that found nothing. This is the other half, cheap
/// enough for every keystroke — it parses and nothing else, and does not take the session, so
/// it never waits on a sync or a server search.
///
/// The rows are borrowed like every other row array here and live in the layer until the next
/// call. The offsets are into the bytes passed.
///
/// # Safety
/// `app` and `out` must be valid; the query must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_check_query(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    out: *mut SiftRows<'static, SiftQueryToken<'static>>,
) -> SiftStatus {
    use sift_app::search::Reading;
    unsafe {
        guard_out(out, || {
            let query = borrowed(query, query_len)?;
            let layer = layer(app).ok_or(())?;
            let mut held = layer.query_check.lock().map_err(|_| ())?;
            *held = sift_app::search::check(query)
                .into_iter()
                .map(|t| SiftQueryToken {
                    start: t.start,
                    len: t.len,
                    reading: match t.reading {
                        Reading::Text => SIFT_TOKEN_TEXT,
                        Reading::Phrase => SIFT_TOKEN_PHRASE,
                        Reading::Operator => SIFT_TOKEN_OPERATOR,
                        Reading::NeedsValue => SIFT_TOKEN_NEEDS_VALUE,
                        Reading::UnknownOperator => SIFT_TOKEN_UNKNOWN_OPERATOR,
                        Reading::UnacceptedValue => SIFT_TOKEN_UNACCEPTED_VALUE,
                        Reading::UnclosedQuote => SIFT_TOKEN_UNCLOSED_QUOTE,
                    },
                    suggestion: t.suggestion.map_or_else(SiftStr::null, SiftStr::new),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&held)))
        })
    }
}

/// D-14's report: what the platform's path monitor observed, as the shell read it.
///
/// **Facts, not a tier.** The shell reports what its monitor says and the layer resolves the
/// tier, so the six rows of D-58's table are decided once for both shells rather than twice.
/// An ordinal the layer does not know is refused, never read as a permissive default.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftNetworkConditions<'a> {
    /// One of the `SIFT_REACH_*` values.
    pub reachability: u32,
    /// One of the `SIFT_LINK_*` values.
    pub link: u32,
    /// One of the `SIFT_METERED_*` values. Unknown is the answer wherever the platform did not
    /// resolve one — D-14 forbids guessing *not metered*.
    pub metered: u32,
    /// The platform's own low-data or constrained mode.
    pub constrained: u8,
    /// A stable identity for this network, for FR-35's override; empty where the platform
    /// offers none.
    pub network_identity: SiftStr<'a>,
}

/// A usable path.
pub const SIFT_REACH_ONLINE: u32 = 0;
/// A path that carries packets but not to the provider — D-96.
pub const SIFT_REACH_PORTAL: u32 = 1;
/// A path that is up but restricted — one that needs a connection brought up first, say.
pub const SIFT_REACH_LIMITED: u32 = 2;
/// No path at all.
pub const SIFT_REACH_OFFLINE: u32 = 3;

pub const SIFT_LINK_WIRED: u32 = 0;
pub const SIFT_LINK_WIFI: u32 = 1;
pub const SIFT_LINK_CELLULAR: u32 = 2;
pub const SIFT_LINK_TETHERED: u32 = 3;
pub const SIFT_LINK_VPN: u32 = 4;
/// A report, not a failure: D-14's *when nothing resolves, report unknown*.
pub const SIFT_LINK_UNKNOWN: u32 = 5;

pub const SIFT_METERED_YES: u32 = 0;
pub const SIFT_METERED_NO: u32 = 1;
pub const SIFT_METERED_UNKNOWN: u32 = 2;

/// D-58's tiers, as [`sift_network_tier`] reports them.
pub const SIFT_TIER_UNRESTRICTED: u32 = 0;
pub const SIFT_TIER_CONSERVATIVE: u32 = 1;
pub const SIFT_TIER_MINIMAL: u32 = 2;
pub const SIFT_TIER_OFFLINE_PORTAL: u32 = 3;
pub const SIFT_TIER_OFFLINE_NO_PATH: u32 = 4;
pub const SIFT_TIER_PAUSED: u32 = 5;

impl SiftNetworkConditions<'_> {
    /// The application's reading of the report, or nothing where an ordinal is unknown.
    ///
    /// # Safety
    /// The identity must point to its length in UTF-8.
    unsafe fn conditions(&self) -> Option<sift_net::condition::Conditions> {
        use sift_net::condition::{LinkClass, Metered, Reachability};
        // SAFETY: the caller's obligation.
        let identity = unsafe { self.network_identity.as_str() };
        Some(sift_net::condition::Conditions {
            reachability: match self.reachability {
                SIFT_REACH_ONLINE => Reachability::Online,
                SIFT_REACH_PORTAL => Reachability::CaptivePortal,
                SIFT_REACH_LIMITED => Reachability::Limited,
                SIFT_REACH_OFFLINE => Reachability::Offline,
                _ => return None,
            },
            link: match self.link {
                SIFT_LINK_WIRED => LinkClass::Wired,
                SIFT_LINK_WIFI => LinkClass::Wifi,
                SIFT_LINK_CELLULAR => LinkClass::Cellular,
                SIFT_LINK_TETHERED => LinkClass::Tethered,
                SIFT_LINK_VPN => LinkClass::Vpn,
                SIFT_LINK_UNKNOWN => LinkClass::Unknown,
                _ => return None,
            },
            metered: match self.metered {
                SIFT_METERED_YES => Metered::Yes,
                SIFT_METERED_NO => Metered::No,
                SIFT_METERED_UNKNOWN => Metered::Unknown,
                _ => return None,
            },
            constrained: self.constrained != 0,
            network_identity: identity.filter(|id| !id.is_empty()).map(str::to_owned),
        })
    }
}

const fn network_tier_ordinal(tier: sift_net::tier::Tier) -> u32 {
    use sift_net::tier::Tier;
    match tier {
        Tier::Unrestricted => SIFT_TIER_UNRESTRICTED,
        Tier::Conservative => SIFT_TIER_CONSERVATIVE,
        Tier::Minimal => SIFT_TIER_MINIMAL,
        Tier::OfflinePortal => SIFT_TIER_OFFLINE_PORTAL,
        Tier::OfflineNoPath => SIFT_TIER_OFFLINE_NO_PATH,
        Tier::Paused => SIFT_TIER_PAUSED,
    }
}

/// Record what the platform's path monitor observed — D-14, NFR-30.
///
/// **The only way the network reaches the application.** Until a shell calls this the layer
/// plans against Conservative, NFR-30's rule for an unknown metered state; after it, against
/// the tier D-58's table resolves from the report — or, where the report carries a network
/// identity the user gave a tier, against that ([`sift_set_network_override`], FR-35). A shell
/// calls it once at launch with the
/// monitor's first answer and again on every change. Pause is not read from here: D-95 makes
/// it per account, and each account's own pause is consulted where it applies. Nor is FR-36's
/// cap: it is per account too (`PausedByDataCap` is an account condition), its default is no
/// cap, and nothing yet evaluates one, so the installation's tier is resolved as never over it.
///
/// **It takes the session**, so a report made while the worker runs a server search
/// ([`sift_search_server`]) waits on the shell's loop until that round trip ends.
///
/// What changes with it: FR-21's server half is skipped, with a caveat, wherever the tier
/// forbids it — with no path, behind a portal — instead of being attempted and failing; and
/// the resource broker follows the same tier.
///
/// # Safety
/// `app` must be valid; the identity must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_network_conditions(
    app: *mut SiftApp,
    conditions: SiftNetworkConditions<'_>,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let observed = (unsafe { conditions.conditions() }).ok_or(())?;
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session.app_mut().observe_network(observed);
        Ok(())
    })
}

/// [`sift_network_override`]'s answer where the user has given this network no tier, and
/// [`sift_set_network_override`]'s argument for handing it back to detection.
pub const SIFT_OVERRIDE_NONE: u32 = 100;
/// [`sift_network_override`]'s answer where the network last reported has no identity, so no
/// answer could be remembered for it — a shell offers no override there.
pub const SIFT_OVERRIDE_UNAVAILABLE: u32 = 101;

/// FR-35 — give the network last reported a tier of the user's choosing, which wins over
/// detection there every time (NFR-35), or hand it back to detection.
///
/// `tier` is [`SIFT_TIER_UNRESTRICTED`], [`SIFT_TIER_CONSERVATIVE`], [`SIFT_TIER_MINIMAL`] or
/// [`SIFT_OVERRIDE_NONE`]. The override corrects detection's guess about cost, never
/// reachability: with no path or behind a portal the tier stays offline, and pause is the
/// account's (D-95). **Persisted by network identity before it is applied**, so it is planned
/// against at once and again whenever that network returns, across restarts.
///
/// Fails, and changes nothing, for any other ordinal, where the network has no identity, or
/// where the registry refused the answer.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_network_override(app: *mut SiftApp, tier: u32) -> SiftStatus {
    use sift_net::tier::Tier;
    guard(|| {
        let tier = match tier {
            SIFT_TIER_UNRESTRICTED => Some(Tier::Unrestricted),
            SIFT_TIER_CONSERVATIVE => Some(Tier::Conservative),
            SIFT_TIER_MINIMAL => Some(Tier::Minimal),
            SIFT_OVERRIDE_NONE => None,
            _ => return Err(()),
        };
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session.app_mut().set_network_override(tier).map_err(|_| ())
    })
}

/// FR-35's override for the network last reported: one of the `SIFT_TIER_*` values it can
/// hold, [`SIFT_OVERRIDE_NONE`] where detection decides, or [`SIFT_OVERRIDE_UNAVAILABLE`]
/// where the network has no identity to key one on.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_network_override(app: *mut SiftApp, out: *mut u32) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            let app = session.app();
            Ok(if !app.network_identified() {
                SIFT_OVERRIDE_UNAVAILABLE
            } else {
                app.network_override()
                    .map_or(SIFT_OVERRIDE_NONE, network_tier_ordinal)
            })
        })
    }
}

/// The tier the application is planning against — one of the `SIFT_TIER_*` values.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_network_tier(app: *mut SiftApp, out: *mut u32) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            Ok(network_tier_ordinal(session.app().network_tier()))
        })
    }
}

/// D-101's settings: every one, with its scope, its default and what it currently holds.
///
/// **Enumerated across the boundary rather than known by each shell.** The surface is written
/// twice, in Swift and in GTK, and a default chosen independently by two shells is two
/// products — the ones that matter most being the ones that look least like decisions: the
/// dark transform is off, the debug surfaces are off, and there is no data cap.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_settings(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftSetting<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            let held: Vec<(&'static sift_app::settings::Setting, String)> =
                sift_app::settings::SETTINGS
                    .iter()
                    .map(|s| {
                        let value = session
                            .app()
                            .setting(s.key)
                            .unwrap_or_else(|_| s.default.clone());
                        (s, value.as_text())
                    })
                    .collect();
            drop(session);

            let mut table = layer.setting_rows.lock().map_err(|_| ())?;
            let mut values = layer.setting_values.lock().map_err(|_| ())?;
            *values = held.iter().map(|(_, v)| v.clone()).collect();
            *table = held
                .iter()
                .zip(values.iter())
                .map(|((s, _), value)| SiftSetting {
                    key: SiftStr::new(s.key),
                    owner: SiftStr::new(s.owner),
                    default: SiftStr::new(match &s.default {
                        sift_app::settings::Value::Flag(true) => "true",
                        sift_app::settings::Value::Flag(false) => "false",
                        _ => "",
                    }),
                    value: SiftStr::new(extend(value)),
                    kind: match s.default {
                        sift_app::settings::Value::Flag(_) => SIFT_SETTING_FLAG,
                        sift_app::settings::Value::Number(_) => SIFT_SETTING_NUMBER,
                        sift_app::settings::Value::Text(_) => SIFT_SETTING_TEXT,
                    },
                    account_scoped: u8::from(s.scope == sift_app::settings::Scope::Account),
                    security_state: u8::from(s.is_security_state),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// Record a setting.
///
/// # Safety
/// `app` must be valid; both strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_setting(
    app: *mut SiftApp,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let (key, value) = unsafe { (borrowed(key, key_len)?, borrowed(value, value_len)?) };
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session.app_mut().set_setting(key, value).map_err(|_| ())
    })
}

/// Record an account setting — D-101's other table.
///
/// **Separate from [`sift_set_setting`] because the scope split is the storage split.** An
/// account setting goes with the account when it is removed and an installation setting does
/// not, and a single entry point taking a key would have to guess which table a key belongs to
/// from the key itself — which is exactly the ambiguity the two tables exist to remove.
///
/// The two security-state rows are refused here as they are there: the per-sender lists are
/// records of decisions the user made in context, shown and revoked where the decision was
/// made rather than bulk-edited in a screen away from any message.
///
/// # Safety
/// `app` must be valid; every string must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_account_setting(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let (name, key, value) = unsafe {
            (
                borrowed(label, label_len)?,
                borrowed(key, key_len)?,
                borrowed(value, value_len)?,
            )
        };
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session
            .app_mut()
            .set_account_setting(name, key, value)
            .map_err(|_| ())
    })
}

/// What an account setting currently holds.
///
/// The text lives in the layer until the next call replaces it, like every other borrowed
/// string here.
///
/// # Safety
/// `app` and `out` must be valid; both strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_setting(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    key: *const u8,
    key_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let (name, key) = (borrowed(label, label_len)?, borrowed(key, key_len)?);
            let layer = layer(app).ok_or(())?;
            let text = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.app().account_setting(name, key).map_err(|_| ())?
            };
            let mut held = layer.account_setting_value.lock().map_err(|_| ())?;
            *held = text.as_text();
            Ok(SiftStr::new(extend(&held)))
        })
    }
}

/// A boolean.
pub const SIFT_SETTING_FLAG: u32 = 0;
/// A count, a byte budget, or a duration in milliseconds. The unit is the setting's.
pub const SIFT_SETTING_NUMBER: u32 = 1;
pub const SIFT_SETTING_TEXT: u32 = 2;

/// One setting, as D-101 enumerates it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSetting<'a> {
    /// Stable, and never renumbered.
    pub key: SiftStr<'a>,
    /// Which requirement or decision owns it, so a settings screen can say *why* a thing is
    /// there and a reviewer can find the argument rather than the value.
    pub owner: SiftStr<'a>,
    /// The shipped default, for flags. Empty for the other kinds, whose defaults are numbers
    /// and lists a screen shows differently anyway.
    pub default: SiftStr<'a>,
    /// What it currently holds.
    pub value: SiftStr<'a>,
    pub kind: u32,
    /// Whether it goes with the account under FR-4, rather than surviving every removal.
    pub account_scoped: u8,
    /// **Security state rather than a preference.** A record of decisions the user made in
    /// context. A shell shows these and revokes from them; it does not offer bulk editing of
    /// them in a screen away from any message.
    pub security_state: u8,
}

/// FR-34's queue: what is durably enqueued, per account, by state.
///
/// **This is the surface a person uses to check that nothing was sent.** An account that is
/// watched but not written to accumulates intents here, and being able to look at them — and
/// see that every one is `Pending` — is what makes the read-only posture something a user can
/// verify rather than something they are told.
///
/// The rows borrow from the layer and are replaced by the next call.
///
/// # Safety
/// `app` and `out` must be valid; `account` must point to `account_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_queue(
    app: *mut SiftApp,
    account: *const u8,
    account_len: usize,
    out: *mut SiftRows<'static, SiftQueued<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let name = borrowed(account, account_len)?;
            let layer = layer(app).ok_or(())?;
            let held: Vec<(SiftId, &'static str, &'static str, u32, u64)> = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let account = session.app_mut().account(name).map_err(|_| ())?;
                account
                    .queue
                    .entries()
                    .iter()
                    .map(|e| {
                        (
                            SiftId::from_u128(e.message.as_u128()),
                            e.intent.name(),
                            e.state.name(),
                            e.attempts,
                            e.sequence,
                        )
                    })
                    .collect()
            };
            let mut table = layer.queue_rows.lock().map_err(|_| ())?;
            *table = held
                .into_iter()
                .map(|(message, intent, state, attempts, sequence)| SiftQueued {
                    message,
                    // Both are `'static` names from the register rather than borrowed text,
                    // so unlike every other row here these outlive the table they sit in.
                    intent: SiftStr::new(intent),
                    state: SiftStr::new(state),
                    attempts,
                    sequence,
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// One durably enqueued intent, as FR-34 shows it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueued<'a> {
    pub message: SiftId,
    /// FR-13's closed set, by name.
    pub intent: SiftStr<'a>,
    /// D-85's six states. `Pending` for everything on an account that is watched and not
    /// written to — which is the whole point of being able to read this.
    pub state: SiftStr<'a>,
    pub attempts: u32,
    /// Intents against one message apply strictly in this order. Always, including through
    /// batching, retry and a restart.
    pub sequence: u64,
}

/// FR-34's per-subsystem live bytes, and the residual nothing claimed.
///
/// The residual is reported rather than distributed. D-24's attribution is a tagging
/// allocator, and a number that added up perfectly would mean the tagging was being papered
/// over — an unattributed remainder is what an honest measurement of it looks like.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_memory(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftSubsystemBytes<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut table = layer.memory_rows.lock().map_err(|_| ())?;
            *table = sift_subsystem::Subsystem::ALL
                .iter()
                .map(|s| SiftSubsystemBytes {
                    name: SiftStr::new(s.name()),
                    // Signed on the way across, because it is signed underneath: a subsystem
                    // that frees in one task what another allocated reads negative, and
                    // clamping it to zero would hide the one number that says the tagging is
                    // wrong.
                    live_bytes: sift_alloc::live_bytes(*s),
                })
                .collect();
            table.push(SiftSubsystemBytes {
                name: SiftStr::new("attributed"),
                live_bytes: sift_alloc::total_attributed(),
            });
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// D-35's per-subsystem counters, as text, for a fatal-signal handler to copy into its report.
///
/// Writes `name live_bytes` lines into `out` — every subsystem in FR-34's order, then the
/// attributed total — and returns how many bytes it wrote. A line that does not fit whole is
/// left out with everything after it. A null `out` writes nothing and returns zero.
///
/// **The one entry point a signal handler may call.** It takes no `SiftApp`, because the
/// counters are the allocator's and outlive the layer, and a handler cannot know whether the
/// layer it would name is mid-teardown. It allocates nothing, takes no lock, touches no
/// thread-local and has no reachable panic, so it is safe to call from a handler on any thread
/// at any moment — including one that interrupted the allocator itself, where a torn reading
/// is the worst it can return.
///
/// # Safety
/// `out` must be null or valid for `capacity` bytes of writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_crash_counters(out: *mut u8, capacity: usize) -> usize {
    if out.is_null() {
        return 0;
    }
    // SAFETY: the caller's obligation — `out` is valid for `capacity` bytes of writes.
    let buffer = unsafe { core::slice::from_raw_parts_mut(out, capacity) };
    sift_alloc::write_counters(buffer)
}

/// One subsystem's live bytes.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSubsystemBytes<'a> {
    pub name: SiftStr<'a>,
    /// **Signed.** A subsystem that frees in one task what another allocated reads negative,
    /// and clamping that to zero would hide the one number that says the tagging is wrong.
    pub live_bytes: i64,
}

/// FR-33's debug view: which stages ran, over a document already open.
///
/// Available in release builds behind a preference, per FR-33 — the gating is the shell's,
/// because the preference is the shell's.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_stages(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftRows<'static, SiftStr<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let name = borrowed(token, token_len)?;
            let layer = layer(app).ok_or(())?;
            let open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get(name).ok_or(())?;
            let mut table = layer.stage_rows.lock().map_err(|_| ())?;
            *table = held
                .document
                .stages
                .iter()
                .map(|s| SiftStr::new(extend(s)))
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// D-49's annunciator: the one condition worth drawing, across every account.
///
/// **One badge, not a list.** `AccountCondition`'s ordering is the precedence, so this is a
/// `min` over what applies — and `Healthy` renders nothing at all, because a badge that is
/// always present is a badge nobody reads.
///
/// This is a poll rather than a push on purpose. The push exists too: D-67's
/// `account_condition_changed` host callback is what wakes a shell with no window, because
/// `NeedsAuthentication` is the one condition that MUST reach the user with nothing on screen.
/// A shell that had only the callback could not draw the badge when a window opens.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_annunciator(
    app: *mut SiftApp,
    out: *mut SiftAnnunciator,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut session = layer.session.lock().map_err(|_| ())?;
            let (condition, accounts) = session.app_mut().annunciator();
            Ok(SiftAnnunciator {
                condition: SiftCondition::of(condition),
                accounts: u32::try_from(accounts).unwrap_or(u32::MAX),
                asks_something_of_the_user: u8::from(condition.asks_something_of_the_user()),
                reaches_the_user_without_a_window: u8::from(
                    condition.reaches_the_user_without_a_window(),
                ),
            })
        })
    }
}

/// D-49's ten conditions, in precedence order. Lower is worse.
///
/// A `#[repr(transparent)]` newtype with constants rather than a C enum, because cbindgen
/// emits an enum as both a tagged type and a typedef and Swift then sees the name twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftCondition(pub u32);

impl SiftCondition {
    /// FR-2. **The one condition that must reach the user with no window open.**
    pub const NEEDS_AUTHENTICATION: Self = Self(0);
    /// Also what a full disk produces: mutations stop rather than being applied optimistically
    /// to a store Sift cannot write.
    pub const STORAGE_UNAVAILABLE: Self = Self(1);
    /// FR-22. Never resumes on its own, which is why it is not the same as the next one.
    pub const PAUSED_BY_USER: Self = Self(2);
    /// FR-36. Resumes when the accounting period rolls over.
    pub const PAUSED_BY_DATA_CAP: Self = Self(3);
    /// The account's server could not be reached on L-37 consecutive syncs while the network
    /// was up (#250). [`SiftAccount::unreachable`] says how.
    pub const SERVER_UNREACHABLE: Self = Self(4);
    /// The account's server answered and refused it access for a reason that holds for the
    /// whole account. [`SiftAccount::refused`] says which.
    pub const ACCESS_REFUSED: Self = Self(5);
    /// **Progress, not a fault.** The user action is nothing, and presenting it as a fault
    /// would be dishonest.
    pub const RECOVERING: Self = Self(6);
    /// NFR-29. A capability went away, or resynchronization has no efficient path.
    pub const DEGRADED: Self = Self(7);
    /// A quarantined intent, or triage held on an account that is watched but not written to.
    pub const ATTENTION: Self = Self(8);
    /// Draws nothing.
    pub const HEALTHY: Self = Self(9);

    const fn of(condition: sift_foundation::condition::AccountCondition) -> Self {
        use sift_foundation::condition::AccountCondition as C;
        match condition {
            C::NeedsAuthentication => Self::NEEDS_AUTHENTICATION,
            C::StorageUnavailable => Self::STORAGE_UNAVAILABLE,
            C::PausedByUser => Self::PAUSED_BY_USER,
            C::PausedByDataCap => Self::PAUSED_BY_DATA_CAP,
            C::ServerUnreachable => Self::SERVER_UNREACHABLE,
            C::AccessRefused => Self::ACCESS_REFUSED,
            C::Recovering => Self::RECOVERING,
            C::Degraded => Self::DEGRADED,
            C::Attention => Self::ATTENTION,
            C::Healthy => Self::HEALTHY,
        }
    }
}

/// What the badge draws.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAnnunciator {
    pub condition: SiftCondition,
    /// How many accounts are in it. One account in trouble and five is a different sentence.
    pub accounts: u32,
    /// Whether the user has something to do. `RECOVERING` is the interesting zero.
    pub asks_something_of_the_user: u8,
    pub reaches_the_user_without_a_window: u8,
}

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

/// D-99's selection, set from the shell.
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
        session.app_mut().selection = selected
            .iter()
            .map(|id| sift_foundation::identity::LocalId::from_u128(id.to_u128()))
            .collect();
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
        {
            let mut session = layer.session.lock().map_err(|_| ())?;
            session.app_mut().reader_attention(
                sift_foundation::identity::LocalId::from_u128(message.to_u128()),
                signal,
            );
        }
        // After the session is let go of: the timer reads the wheel through it.
        if matches!(signal, Signal::Rendered | Signal::Focused) {
            crate::layer::hasten_timer(layer);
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
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_window_present(app: *mut SiftApp, present: u8) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        // Through the method rather than the field: a window opening is when NFR-42's filter
        // engine is loaded, and the last one closing is when it is released.
        session.app_mut().set_window_present(present != 0);
        Ok(())
    })
}

fn now_millis() -> u64 {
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

/// FR-21's server half, on the worker: ask, then hop the answer to the shell's loop.
///
/// **Held a step at a time** — D-122. [`sift_app::App::search_with_server_held`] lends each
/// account's adapter for its conversation and takes the session only for the plan, the store
/// reads, the ingest and the merge, so a gesture on the shell's loop made during a server
/// search waits for a store step rather than for the provider. An account whose adapter is
/// already out — a flush the shell's loop started — is refused as busy, as D-122 refuses a
/// second job, and the report says its half was skipped.
///
/// A request superseded before this reached it is not sent: nothing leaves the process for a
/// query nobody is looking at any more.
fn search_now(layer: &Layer) {
    use std::sync::atomic::Ordering;
    let Some(request) = layer
        .server_search
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    if layer.search_generation.load(Ordering::SeqCst) != request.generation {
        return;
    }
    let mut held = crate::layer::Held::new(layer);
    let named = if request.account == 0 {
        Some(None)
    } else {
        sift_app::Locked::with(&mut held, |app| {
            app.accounts()
                .find(|(_, a)| a.id.as_u128() == request.account)
                .map(|(name, _)| Some(name.clone()))
        })
        .flatten()
    };
    // `Held` notifies a waiter after every step, which is where an adapter comes back.
    let report = named.and_then(|named| {
        sift_app::App::search_with_server_held(
            &mut held,
            &request.query,
            named.as_deref(),
            (request.folder != 0).then_some(request.folder),
            request.limit,
        )
        .ok()
    });
    if let Ok(mut pending) = layer.server_search.lock() {
        pending.done = Some((request.generation, report));
    }
    serve_waiting(layer);
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::Searched {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// FR-1's sign-in, on the worker: ask the server, add the account it accepted, and hop the
/// answer to the shell's loop (#248).
///
/// **The round trip is made with the application released** — D-122 — so a gesture on the
/// shell's loop meanwhile waits for nothing. The add that follows is store work, taken under
/// the session and under the sign-in's own lock, so a cancellation either comes first and
/// nothing is added, or comes after and finds the account already there.
fn sign_in_now(layer: &Layer) {
    let Some((generation, sign_in)) = layer
        .sign_in
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    let answer = match sign_in.check() {
        Err(check) => crate::layer::SignInAnswer {
            outcome: sign_in_outcome(check),
            ..crate::layer::SignInAnswer::default()
        },
        Ok(checked) => {
            let address = checked.address().unwrap_or_default().to_owned();
            let added = {
                let Ok(pending) = layer.sign_in.lock() else {
                    return;
                };
                // Superseded or cancelled while the server was asked: the person has moved
                // on, so nothing is added and nothing is stored.
                if pending.generation != generation {
                    return;
                }
                layer.session.lock().ok().and_then(|mut session| {
                    session.app_mut().add_checked_password_account(checked).ok()
                })
            };
            match added {
                Some(id) => {
                    // A real account is the one that most needs polling (see the sign-in by
                    // browser). The wheel is armed through the shell, so only while it is here.
                    layer.while_live(|| rearm_accounts(layer));
                    crate::layer::SignInAnswer {
                        outcome: SIFT_SIGN_IN_ADDED,
                        account: id.as_u128(),
                        address,
                    }
                }
                None => crate::layer::SignInAnswer {
                    outcome: SIFT_SIGN_IN_NOT_STORED,
                    ..crate::layer::SignInAnswer::default()
                },
            }
        }
    };
    if let Ok(mut pending) = layer.sign_in.lock() {
        if pending.generation != generation {
            return;
        }
        pending.done = Some((generation, answer));
    }
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::SignedIn {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Hand a sign-in's answer to the shell that asked, if it is still the current one. Taken
/// whole and the lock released before the callback, for the reason [`deliver`] gives.
fn deliver_sign_in(layer: &Layer) {
    let (answer, sink) = {
        let Ok(mut pending) = layer.sign_in.lock() else {
            return;
        };
        let Some((generation, answer)) = pending.done.take() else {
            return;
        };
        let Some(sink) = pending.sink.filter(|s| s.generation == generation) else {
            return;
        };
        pending.sink = None;
        (answer, sink)
    };
    (sink.callback)(
        sink.context as *mut c_void,
        answer.outcome,
        SiftId::from_u128(answer.account),
        SiftStr::new(&answer.address),
    );
}

/// Hand the server half's answer to the shell that asked, if it is still the current search.
///
/// Taken whole and every lock released before the callback, for the reason [`deliver`] gives:
/// a shell may call back into the layer on the next turn of its loop, and a search callback
/// that redraws the list can reach [`sift_search`] synchronously.
fn deliver_search(layer: &Layer) {
    use std::sync::atomic::Ordering;
    let (generation, report, sink) = {
        let Ok(mut pending) = layer.server_search.lock() else {
            return;
        };
        let Some((generation, report)) = pending.done.take() else {
            return;
        };
        let Some(sink) = pending.sink.filter(|s| s.generation == generation) else {
            return;
        };
        (generation, report, sink)
    };
    // Superseded between the worker's answer and this turn of the loop.
    if layer.search_generation.load(Ordering::SeqCst) != generation {
        return;
    }
    // Owned here and lent for the callback only — D-66. The layer holds nothing of it after.
    let mut held = crate::layer::SearchResult::default();
    let status = match report {
        Some(report) => {
            held.fill(report);
            SiftStatus::Ok
        }
        None => SiftStatus::Failed,
    };
    (sink.callback)(sink.context as *mut c_void, generation, status, held.view());
}

/// Re-arm the wheel after the set of accounts changed, and make sure a timer exists.
///
/// **Every path that adds or removes an account calls this.** The wheel arms one deadline per
/// account, so a set that changed without re-arming leaves an account nothing polls — which
/// is invisible, because the other accounts keep firing and the wheel looks alive.
fn rearm_accounts(layer: &Layer) {
    if let Ok(mut session) = layer.session.lock() {
        session.app_mut().arm_periodic();
    }
    crate::layer::ensure_timer(layer);
}

/// A wheel fire, on the shell's loop: hand the work to the worker and return — #49.
///
/// **The fire does no work here.** Every sync and flush reaches a provider, and this runs on
/// the main loop by D-48's contract; doing the work inside it was a network round trip that
/// happened on its own, once a minute, on the thread that draws — so a slow or unreachable
/// provider froze the UI at a moment nobody touched anything. It does not even take the
/// session lock, because the worker may be holding it for a store step of work a person
/// started.
///
/// The timer stays claimed until the worker re-arms it, so nothing else arms a second one in
/// between — see [`fire`].
fn run_tick(layer: &Layer) {
    if !layer.dispatch(crate::layer::Job::Fire) {
        // Nothing will run it, which happens only once the layer is shutting down. Released
        // so that the claim is not left standing with no timer behind it.
        layer
            .timer_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Work the worker was handed.
fn run_job(layer: &Layer, job: crate::layer::Job) {
    use sift_subsystem::Subsystem;
    match job {
        // D-24: a job's allocations are the subsystem's that owns the work, the same tags the
        // soak harness gives a fire and a sync.
        crate::layer::Job::Fire => sift_alloc::tagged(Subsystem::Scheduler, || fire(layer)),
        crate::layer::Job::Sync(name) => {
            sift_alloc::tagged(Subsystem::Sync, || sync_now(layer, &name));
        }
        // D-24 names the full-text index *and its query machinery* as one subsystem, and the
        // server half is that machinery reaching further.
        crate::layer::Job::Search => {
            sift_alloc::tagged(Subsystem::Index, || search_now(layer));
        }
        // A sign-in is an adapter's conversation, as a revocation is.
        crate::layer::Job::SignIn => {
            sift_alloc::tagged(Subsystem::Adapters, || sign_in_now(layer));
        }
        // A body is the pipeline's work once it is here, and the adapter's until then; the
        // adapter's conversation is what this job exists for.
        crate::layer::Job::Bodies => {
            sift_alloc::tagged(Subsystem::Adapters, || serve_bodies(layer));
        }
        // The queue flush the panel asked for is the wheel's flush, asked for now.
        crate::layer::Job::Flush(name) => {
            sift_alloc::tagged(Subsystem::Mutations, || flush_now(layer, &name));
        }
        // Opening the container, completing a sign-in, a removal and a new password are the
        // credential store's and the store's work, and a sign-in's adapter's conversation.
        crate::layer::Job::Accounts => {
            sift_alloc::tagged(Subsystem::Adapters, || accounts_now(layer));
        }
        // **Not under the session, and not reported.** It touches nothing the session holds —
        // the account is already gone — so taking the lock would only make a gesture wait on
        // a provider for no reason. The outcome has nowhere to go: the call that asked
        // returned long ago, and there is no account left to put a condition on. A refusal
        // leaves a grant the person can revoke from the provider's own console; retrying it
        // would be a network habit on behalf of something that no longer exists.
        crate::layer::Job::Revoke(revocation) => {
            sift_alloc::tagged(Subsystem::Adapters, || {
                let _ = revocation.send();
            });
        }
    }
}

/// One wheel fire, on the worker: do the work that came due, hop the completion to the
/// shell's loop, and arm the next timer.
///
/// **The session lock is never held across a provider round trip** — D-122. The cheap half —
/// what is due, the governor, the re-arm — runs under one hold; each account's work takes the
/// lock for each of its store steps and lets go of it for every round trip between them. A
/// gesture on the main loop then waits for a store write, not for a provider.
///
/// **The re-arm is unconditional and last.** A fire that did its work and did not re-arm is a
/// process that syncs once and then never again — and because nothing else arms the timer,
/// there would be no second signal to recover from. It re-arms even where the work failed,
/// for the same reason: an account that could not be reached this minute is exactly the one
/// that must be tried next minute.
fn fire(layer: &Layer) {
    // **Re-armed on every exit, including the ones that did no work.** Nothing else arms the
    // timer once the process is running, so an early return that skipped the re-arm would end
    // periodic work for the life of the layer.
    //
    // Be precise about which exits that covers, because the obvious one is not the interesting
    // one. A poisoned session lock is *not* recoverable here — `ensure_timer` reads the same
    // lock and bails on the same condition — and it is not a case worth special-handling
    // either: every other entry point already fails on a poisoned session, so that layer is
    // dead rather than quietly un-scheduled. What this guard genuinely covers is a panic in
    // one account's work, which the worker catches: the layer is healthy afterwards, and a
    // plain early return would have left it healthy and never scheduled again.
    struct Rearm<'a>(&'a Layer);
    impl Drop for Rearm<'_> {
        fn drop(&mut self) {
            // Cleared only now: the claim was held through the work so that nothing else
            // armed a second timer while this fire was still running, and the fire this
            // belongs to is over.
            self.0
                .timer_pending
                .store(false, std::sync::atomic::Ordering::SeqCst);
            // The shell is called from here, so only while it is still there to call.
            self.0.while_live(|| crate::layer::ensure_timer(self.0));
        }
    }
    let _rearm = Rearm(layer);

    let due = {
        let Ok(mut session) = layer.session.lock() else {
            return;
        };
        session.app_mut().begin_fire()
    };
    // The rest of the report is dropped: FR-34's panel reads the queue and the conditions
    // directly, and a fire that reported into nothing would be a second source of truth. A
    // wheel fire cannot deepen a tier — it re-ticks the governor against the last level the
    // platform reported, and the tier already satisfies that — so there is no L3 to issue from
    // here either.
    let mut report = sift_app::TickReport::default();
    for item in &due {
        sift_app::App::perform_held(&mut crate::layer::Held::new(layer), item, &mut report);
    }
    // **FR-23's new mail is the one part that is kept**, because it is the one part nothing
    // can recompute: "delivered and unread at that moment" is a fact about this fire. Held for
    // the hop below, which is where D-48 lets a host callback be called.
    hold_new_mail(layer, report.new_mail);
    // **Only the completion hops.** The delivery is computed and handed over on the shell's
    // loop, which is where D-48 requires every callback to arrive — never from here.
    complete(layer);
}

/// One account's sync, on the worker, then the completion hopped to the shell's loop.
fn sync_now(layer: &Layer, name: &str) {
    // A failure is not reported from here, because there is no call left to report it to: the
    // shell returned long ago. What it changed about the account reaches the shell as a D-49
    // condition on the delivery that follows, as a wheel fire's does. The session is taken per
    // store step and released for every round trip — D-122.
    let _ = sift_app::App::sync_held(&mut crate::layer::Held::new(layer), name, 20);
    complete(layer);
}

/// Post a delivery from the worker, if the shell is still there to receive it.
fn complete(layer: &Layer) {
    // A body request whose account this job had out, and did not serve, is served next.
    serve_waiting(layer);
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::Deliver {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Tell the shell about a condition that has changed since it was last told.
///
/// **D-67's callbacks, finally invoked.** The set was registered at initialization and stored
/// whole, and nothing on this side ever called one — so FR-2's requirement that
/// re-authentication reach the user *with no window open* could not be met by any shell,
/// because the only thing that could have woken one never fired.
///
/// Called from the main-loop hop, which is where D-48 requires every callback to arrive. The
/// session lock is released before any of them, because a shell is permitted to call back into
/// the layer on the next turn of its loop and holding it here would make that a deadlock
/// waiting for a schedule.
fn announce_conditions(layer: &Layer) {
    let Ok(mut session) = layer.session.lock() else {
        return;
    };
    let names: Vec<String> = session
        .app()
        .accounts()
        .map(|(name, _)| name.clone())
        .collect();
    let mut now = Vec::with_capacity(names.len());
    for name in &names {
        let Ok(condition) = session.app_mut().condition_of(name) else {
            continue;
        };
        let Some((_, account)) = session.app().accounts().find(|(n, _)| *n == name) else {
            continue;
        };
        // By the minute, which is the most a status line says of it — *synced 3 min ago* — so
        // two syncs in one minute restate nothing.
        let status = (
            synced_secs(account) / 60,
            unreachable_wire(account.server_unreachable),
            refused_wire(account.access_refused),
        );
        now.push((account.id.as_u128(), condition, status));
    }

    let Ok(mut last) = layer.conditions.lock() else {
        return;
    };
    let Ok(mut statuses) = layer.statuses.lock() else {
        return;
    };
    let mut changed = Vec::new();
    // #250 — the status beside an unchanged condition: told, never logged as a transition.
    let mut restated = Vec::new();
    for (id, condition, status) in now {
        let previous = last.insert(id, condition);
        let said = statuses.insert(id, status);
        if previous != Some(condition) {
            changed.push((id, previous, condition));
        } else if said.is_some_and(|said| said != status) {
            restated.push((id, condition));
        }
    }
    drop(statuses);
    drop(last);
    // NFR-55 — each D-49 transition, by the condition's own identifier and the account's local
    // one, written while the session is still held and before any callback can reenter it.
    for (id, previous, condition) in &changed {
        session
            .app_mut()
            .diagnose_condition(*id, *previous, *condition);
    }
    drop(session);

    for (id, _, condition) in changed {
        let condition = SiftCondition::of(condition).0;
        let account = SiftId::from_u128(id);
        (layer.host.account_condition_changed)(layer.host.context, account, condition);
        // FR-2 is the one that must arrive with nothing on screen, so it gets its own
        // callback rather than being inferred from the condition by a shell that may have no
        // window to infer it in.
        if condition == SiftCondition::NEEDS_AUTHENTICATION.0 {
            (layer.host.reauthentication_needed)(layer.host.context, account);
        }
    }
    for (id, condition) in restated {
        (layer.host.account_condition_changed)(
            layer.host.context,
            SiftId::from_u128(id),
            SiftCondition::of(condition).0,
        );
    }
}

/// Keep a fire's new mail until the next main-loop hop announces it — FR-23.
///
/// Merged per account rather than appended, so that two fires landing before one hop are one
/// announcement, and so that what is held is bounded by the number of accounts however long
/// the main loop is away.
fn hold_new_mail(layer: &Layer, arrived: Vec<sift_app::NewMail>) {
    if arrived.is_empty() {
        return;
    }
    let Ok(mut held) = layer.new_mail.lock() else {
        return;
    };
    for new in arrived {
        match held.entry(new.account.as_u128()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(new);
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let kept = slot.get_mut();
                kept.delivered = kept.delivered.saturating_add(new.delivered);
                let received = |m: &Option<sift_app::rows::MessageRow>| {
                    m.as_ref().map(|r| (r.received_millis, r.id.as_u128()))
                };
                if received(&new.newest) > received(&kept.newest) {
                    kept.newest = new.newest;
                }
            }
        }
    }
}

/// Tell the shell about the new mail the wheel brought in since it was last told — FR-23.
///
/// Taken whole and the lock released before any call, for the reason [`announce_conditions`]
/// gives: a shell may call back into the layer from its handler.
fn announce_new_mail(layer: &Layer) {
    let arrived = {
        let Ok(mut held) = layer.new_mail.lock() else {
            return;
        };
        core::mem::take(&mut *held)
    };
    for new in arrived.into_values() {
        let row = new.newest.as_ref().map(row_of);
        let rows: &[SiftMessageRow<'_>] = row.as_slice();
        (layer.host.new_mail)(
            layer.host.context,
            SiftId::from_u128(new.account.as_u128()),
            u32::try_from(new.delivered).unwrap_or(u32::MAX),
            SiftRows::new(rows),
        );
    }
}

/// Tell the shell which accounts a refused call may now be asked again for — D-122.
///
/// Run on the main-loop hop a job posts once it has given its adapters back, so an account
/// refused as busy is announced on the first hop that finds it home. One still out stays
/// remembered for a later hop; one removed meanwhile is forgotten, since there is nothing to
/// ask again. Called with no lock held, because a shell may call back on its next turn.
fn announce_returned(layer: &Layer) {
    let back: Vec<u128> = {
        // Nothing refused is the common case, and costs no hold of the session.
        if layer.refused.lock().map_or(true, |r| r.is_empty()) {
            return;
        }
        // The session first, then the refusals: the order a refusal itself takes them in.
        let Ok(session) = layer.session.lock() else {
            return;
        };
        let Ok(mut refused) = layer.refused.lock() else {
            return;
        };
        let app = session.app();
        let mut back = Vec::new();
        refused.retain(|name, id| match app.accounts().find(|(n, _)| *n == name) {
            Some((_, open)) if open.lent => true,
            Some(_) => {
                back.push(*id);
                false
            }
            None => false,
        });
        back
    };
    for id in back {
        (layer.host.account_returned)(layer.host.context, SiftId::from_u128(id));
    }
}

/// Compute what changed and hand each batch to the observation that asked for it.
fn deliver(layer: &Layer) {
    announce_conditions(layer);
    announce_new_mail(layer);
    announce_returned(layer);
    let Ok(mut session) = layer.session.lock() else {
        return;
    };
    let Ok(deliveries) = session.poll() else {
        // A store that could not be read is a delivery that did not happen, not a window
        // that was emptied. The registration keeps the window it had and the next signal
        // tries again — a list that blanked itself on a locked database would be worse.
        return;
    };
    drop(session);

    // **Resolved under the lock, called outside it.** A shell is inside its own main loop when
    // one of these runs, and D-48 lets it call back into the layer on the next turn — but the
    // list it draws can also reach `observe` or `cancel` synchronously from a selection change,
    // and both take this mutex. Holding it across the callback makes that a self-deadlock one
    // call away, in a shell that has just grown several new selection-driven paths.
    let targets: Vec<(usize, Sink)> = {
        let Ok(sinks) = layer.sinks.lock() else {
            return;
        };
        deliveries
            .iter()
            .enumerate()
            // A sink removed by cancellation is the guarantee doing its job: the delivery was
            // computed before the cancel and finds nothing to call.
            .filter_map(|(i, d)| sinks.get(&d.observation.0).map(|sink| (i, *sink)))
            .collect()
    };
    for (index, sink) in targets {
        let d = &deliveries[index];
        // **The window, not the rows entering it.** A shell given only the arrivals has no way
        // to express a removal, so it appends — and a sync that drops a message leaves the row
        // on screen pointing at something the store no longer holds. D-18's change vocabulary
        // is the specified answer and `SiftChange` is written and tested; nothing carries it
        // across this boundary yet, and until something does, the whole window is the honest
        // delivery.
        let rows: Vec<SiftMessageRow<'_>> = d.window.iter().map(row_of).collect();
        (sink.callback)(
            sink.context as *mut c_void,
            SiftObservation(d.observation.0),
            Generation(d.generation.0),
            SiftRows::new(&rows),
        );
    }
}

/// One application row, as the boundary carries it.
///
/// Every string points into the row it came from and is valid for the delivery only, which
/// is D-66's rule: a shell that needs a value beyond the callback copies it.
/// # Safety
/// The row must borrow from layer-owned storage freed only by the call that tells the shell
/// to stop reading it.
const unsafe fn extend_row(r: SiftMessageRow<'_>) -> SiftMessageRow<'static> {
    // SAFETY: the caller's obligation. The lifetime is the only thing that changes.
    unsafe { core::mem::transmute::<SiftMessageRow<'_>, SiftMessageRow<'static>>(r) }
}

fn row_of(r: &sift_app::rows::MessageRow) -> SiftMessageRow<'_> {
    SiftMessageRow {
        id: SiftId::from_u128(r.id.as_u128()),
        account: SiftId::from_u128(r.account.as_u128()),
        received_millis: r.received_millis,
        origination_millis: r.origination_millis,
        sender: SiftStr::new(&r.sender),
        subject: SiftStr::new(&r.subject),
        snippet: SiftStr::new(&r.snippet),
        unread: u8::from(r.unread),
        flagged: u8::from(r.flagged),
        has_attachments: u8::from(r.has_attachments),
        duplicate_across_accounts: 0,
        thread_count: r.thread_count,
    }
}

/// Add an account backed by D-65's recorded corpus rather than by a socket.
///
/// **This is the fixture path, and it is deliberately part of the boundary rather than a
/// test-only door.** D-98 says the shell test harness invokes through the same entry points a
/// shell does; a second door would mean the thing under test is not the thing that ships.
/// What it adds is a real adapter over recorded exchanges — no network, no credential, no
/// account belonging to anybody — which is what lets a shell be driven, and looked at, before
/// a real mailbox is ever connected.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_add_replayed_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    out: *mut SiftId,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            if label.is_null() {
                return Err(());
            }
            // SAFETY: the caller's obligation — already inside this entry point's own
            // `unsafe` block, so no second one.
            let bytes = core::slice::from_raw_parts(label, label_len);
            let name = core::str::from_utf8(bytes).map_err(|_| ())?;
            let Some(layer) = layer(app) else {
                return Err(());
            };
            let id = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session
                    .app_mut()
                    .add_replayed_account(name)
                    .map_err(|_| ())?
            };
            rearm_accounts(layer);
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
            Ok(SiftId::from_u128(id.as_u128()))
        })
    }
}

/// Discover an account's folders and walk its delta.
///
/// Folders first, because a delta needs somewhere to put what it finds and D-83 assigns local
/// identity on discovery rather than on first use.
///
/// **It returns at once; the walk runs on the layer's worker** — D-19, #49. What it found
/// arrives the way every delivery does, through D-48's hop, so a shell sees the same thing it
/// saw when this blocked, without its loop stopping for a provider in the meantime.
///
/// `Ok` means the sync is queued, not that it succeeded — and not that the label names an
/// account, which is only known where the sync runs. A failure is not returned from here.
/// What it changed about the account — that it needs authentication, say — reaches the shell
/// as a D-49 condition on the delivery that follows, the way the wheel's own failures do; a
/// transient one is tried again by the next fire. Asking again while a sync for the same
/// account is still queued asks once.
///
/// It does not take the session lock, so it does not wait on a sync already running.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_sync_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
) -> SiftStatus {
    guard(|| {
        if label.is_null() {
            return Err(());
        }
        // SAFETY: the caller's obligation.
        let bytes = unsafe { core::slice::from_raw_parts(label, label_len) };
        let name = core::str::from_utf8(bytes).map_err(|_| ())?;
        // SAFETY: the caller's obligation.
        let Some(layer) = (unsafe { layer(app) }) else {
            return Err(());
        };
        if layer.dispatch(crate::layer::Job::Sync(name.to_owned())) {
            Ok(())
        } else {
            Err(())
        }
    })
}

/// A rendered message body, as the reader receives it.
///
/// The strings point into layer-owned storage that lives until the document is closed, which
/// is longer than a delivery: the body view holds the HTML while it renders, and resolves
/// resources against the token afterwards.
#[derive(Debug)]
#[repr(C)]
pub struct SiftDocument<'a> {
    /// **Post-sanitization.** A raw provider payload never reaches a shell.
    pub html: SiftStr<'a>,
    /// D-28's per-document capability token. Every address in `html` is under it.
    pub token: SiftStr<'a>,
    /// Every position in the document that would fetch something, refused or not.
    ///
    /// Beside the refusal count rather than inferred from it: "three images, all three
    /// withheld" and "three images, one withheld" are different sentences, and only the pair
    /// distinguishes them.
    pub fetching_positions: u32,
    /// How many were refused. For the reader's **native** chrome — a count drawn inside the
    /// document is one a sender can counterfeit, and so is a control drawn inside it.
    pub blocked: u32,
    /// How many navigation targets the body carries.
    pub links: u32,
    /// Whether "always load from this sender" has anything to key a durable allowance on.
    /// Where this is zero the control is **absent** rather than disabled: an allowance keyed
    /// on nothing applies to everyone, which is the opposite of what the control says.
    pub may_always_allow: u8,
    /// Whether FR-42's destination exists. Read it with [`sift_document_unsubscribe`].
    pub has_unsubscribe: u8,
    /// Nonzero where the body opened from the cache before its sender's FR-28 verdict was
    /// stored, so it was drawn under a null origin and the verdict is being read behind it
    /// (#269). Ask what it changes with [`sift_request_verdict`].
    pub verifying: u8,
    /// D-39's *message is encrypted and unreadable* state: [`SIFT_SEALED_NONE`],
    /// [`SIFT_SEALED_ENCRYPTED`] or [`SIFT_SEALED_SIGNED`].
    ///
    /// Anything but none means `html` holds nothing of the message, and the reader shows the
    /// state in its place, in its own words (D-56). The raw source and the attachment list
    /// are read by message rather than through this document — [`sift_request_source`] and
    /// [`sift_request_attachments`] — so both still work.
    pub sealed: u32,
    /// The state's parameter: [`SIFT_SCHEME_SMIME`] or [`SIFT_SCHEME_OPENPGP`], and
    /// [`SIFT_SCHEME_UNKNOWN`] where nothing is sealed.
    pub scheme: u32,
}

/// The message's content is readable, and `html` is its body.
pub const SIFT_SEALED_NONE: u32 = 0;
/// The content is encrypted to a key Sift does not hold.
pub const SIFT_SEALED_ENCRYPTED: u32 = 1;
/// The content sits inside an opaque S/MIME signature Sift does not unwrap. **Not
/// encrypted**, and a shell that says it is misdescribes the message.
pub const SIFT_SEALED_SIGNED: u32 = 2;
/// No scheme is known.
pub const SIFT_SCHEME_UNKNOWN: u32 = 0;
/// S/MIME.
pub const SIFT_SCHEME_SMIME: u32 = 1;
/// OpenPGP.
pub const SIFT_SCHEME_OPENPGP: u32 = 2;

/// D-39's state and its scheme, as the two words [`SiftDocument`] carries.
const fn sealed_words(sealed: Option<sift_app::document::Sealed>) -> (u32, u32) {
    use sift_app::document::{Scheme, Wrapper};
    match sealed {
        None => (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN),
        Some(s) => (
            match s.wrapper {
                Wrapper::Encrypted => SIFT_SEALED_ENCRYPTED,
                Wrapper::OpaqueSigned => SIFT_SEALED_SIGNED,
            },
            match s.scheme {
                Scheme::Smime => SIFT_SCHEME_SMIME,
                Scheme::OpenPgp => SIFT_SCHEME_OPENPGP,
            },
        ),
    }
}

/// One refused fetching position, and the rule that refused it.
///
/// The strings borrow from the open document and die with it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftWithheld<'a> {
    /// Where it appeared, so the disclosure says *what* was lost rather than only how much.
    pub element: SiftStr<'a>,
    pub attribute: SiftStr<'a>,
    /// The address, decoded and bidi-stripped. Safe to render in native chrome.
    pub displayed: SiftStr<'a>,
    /// Why. Where no filter list is loaded this says so, rather than naming a rule that did
    /// not run — a user who believes a rule matched believes in a protection that is absent.
    pub rule: SiftStr<'a>,
}

impl SiftWithheld<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    unsafe fn of(w: &sift_app::document::Withheld) -> Self {
        unsafe {
            Self {
                element: SiftStr::new(extend(&w.element)),
                attribute: SiftStr::new(extend(&w.attribute)),
                displayed: SiftStr::new(extend(&w.displayed)),
                rule: SiftStr::new(extend(&w.rule)),
            }
        }
    }
}

/// One navigation target, as FR-30 requires it be shown.
#[derive(Debug)]
#[repr(C)]
pub struct SiftLink<'a> {
    /// Punycode-decoded and bidi-**stripped** — the opposite of what NFR-54 does to a display
    /// name, because a URL's component order carries meaning and prose's does not.
    pub displayed: SiftStr<'a>,
    /// What will actually be opened.
    pub target: SiftStr<'a>,
    /// The wrapper this was recovered from, or null where there was none. Never followed to
    /// find out where it goes — following it *is* the tracking event.
    pub wrapper: SiftStr<'a>,
    /// A `mailto:`, shown and reported as needing a mail handler rather than omitted.
    pub needs_a_mail_handler: u8,
}

impl SiftLink<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    unsafe fn of(l: &sift_app::document::Link) -> Self {
        unsafe {
            Self {
                displayed: SiftStr::new(extend(&l.displayed)),
                target: SiftStr::new(extend(&l.target)),
                wrapper: l
                    .wrapper
                    .as_deref()
                    .map_or_else(SiftStr::null, |w| SiftStr::new(extend(w))),
                needs_a_mail_handler: u8::from(l.needs_a_mail_handler),
            }
        }
    }
}

/// One attachment, as FR-10 lists it. Nothing here has been downloaded.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAttachment<'a> {
    /// The identifier a save takes. Opaque above the adapter.
    pub part: SiftStr<'a>,
    /// What the sender declared. Advisory, and one of three sources.
    pub media_type: SiftStr<'a>,
    /// The sender's name, normalized for chrome under NFR-54.
    pub display_name: SiftStr<'a>,
    /// The name a save would derive under NFR-53. Shown beside the sender's where they
    /// differ, because a name that changed silently is one the user did not agree to.
    pub file_name: SiftStr<'a>,
    /// What the provider says it costs. Advisory: L-13 bounds what is transferred.
    pub declared_size: u64,
    /// [`SIFT_WARN_DECLARED`], [`SIFT_WARN_EXTENSION`] and [`SIFT_WARN_DISAGREES`], or-ed.
    /// Non-zero means FR-10's explicit warning is required before opening.
    pub warning: u32,
}

/// The declared media type is an executable one.
pub const SIFT_WARN_DECLARED: u32 = 1;
/// The name ends in an extension the platform will execute. **This is the source that decides
/// what actually happens**, and the one a type check never sees.
pub const SIFT_WARN_EXTENSION: u32 = 2;
/// The sources disagree, which FR-10 makes suspicious in its own right: a sender who labels
/// an executable as a document has said something about their intent.
pub const SIFT_WARN_DISAGREES: u32 = 4;

const fn warning_bits(w: sift_app::attachment::Warning) -> u32 {
    (if w.declared { SIFT_WARN_DECLARED } else { 0 })
        | (if w.extension { SIFT_WARN_EXTENSION } else { 0 })
        | (if w.disagrees { SIFT_WARN_DISAGREES } else { 0 })
}

impl SiftAttachment<'static> {
    /// # Safety
    /// The borrowed listing must outlive every use of the result.
    unsafe fn of(a: &sift_app::attachment::Attachment) -> Self {
        unsafe {
            Self {
                part: SiftStr::new(extend(&a.part)),
                media_type: SiftStr::new(extend(&a.media_type)),
                display_name: SiftStr::new(extend(a.display_name.as_str())),
                file_name: SiftStr::new(extend(&a.file_name)),
                declared_size: a.declared_size,
                warning: warning_bits(a.warning),
            }
        }
    }
}

/// One message's list row, by identity alone — FR-23's activation.
///
/// **What makes a message addressable from a cold start.** A notification carries identifiers
/// and nothing else across a relaunch, and a reader needs the row a list would have handed it:
/// subject and sender to title the window, attachments to show. With no window there is no
/// list to find it in, so the shell asks here.
///
/// The row is read through D-51's overlay like the list's, so a message put away since the
/// notification was posted — or removed by the server — is `Failed`, and the shell opens
/// Sift rather than a reader over something the list no longer shows. The strings are held by
/// the layer until the next call.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_message_row(
    app: *mut SiftApp,
    message: SiftId,
    out: *mut SiftMessageRow<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
            let row = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.app().message_row(id).map_err(|_| ())?.ok_or(())?
            };
            let mut held = layer.looked_up.lock().map_err(|_| ())?;
            let row = held.insert(row);
            // SAFETY: the row borrows from `looked_up`, which only the next call to this
            // function replaces — the lifetime the documentation above gives the shell.
            Ok(extend_row(row_of(row)))
        })
    }
}

/// The thread a message belongs to, oldest first — D-54's native rows (#199).
///
/// What a shell draws beneath a row it expands: every message of that row's thread, the row
/// itself among them, read through D-51's overlay like the list. Each record is a list row,
/// so a shell draws a member with the code that draws the list. A message that is its own
/// thread lists itself; one no account holds lists nothing. At most `limit` rows are read.
///
/// The rows and their text are held by the layer until the next call replaces them. Whether a
/// thread is shown open is the shell's own state: nothing here records it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_thread_rows(
    app: *mut SiftApp,
    message: SiftId,
    limit: u32,
    out: *mut SiftRows<'static, SiftMessageRow<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
            let rows = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.app().thread_rows(id, limit).map_err(|_| ())?
            };
            let mut held = layer.thread.lock().map_err(|_| ())?;
            // The records point into the rows, so the old records go before the rows they
            // borrow.
            held.rows.clear();
            held.owned = rows;
            // SAFETY: the records borrow from `held.owned`, which only the next call to this
            // function replaces — and that clears these first.
            held.rows = held.owned.iter().map(|r| extend_row(row_of(r))).collect();
            Ok(SiftRows::new(extend_rows(&held.rows)))
        })
    }
}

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

/// What a sender's FR-28 verdict, read after its body was drawn, changes for the reader (#269).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftReconsidered {
    /// Nonzero where "always load from this sender" now has an attested sender to key on. The
    /// document on screen is judged by the verdict from now on, so the bar's button acts on it
    /// without the body being opened again.
    pub may_always_allow: u8,
    /// Nonzero where the verdict permits content the document on screen was drawn withholding
    /// — the one case to open the body again, because only a new document can load what the
    /// body view was already refused. Zero means the body stays as it is.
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
/// Answered at once where the verdict is stored already.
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
fn request(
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
fn deliver_bodies(layer: &Layer) {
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
    let positions = u32::try_from(document.fetching_positions).unwrap_or(u32::MAX);
    let links = u32::try_from(document.links.len()).unwrap_or(u32::MAX);
    let may_always_allow = u8::from(document.may_always_allow);
    let has_unsubscribe = u8::from(document.unsubscribe.is_some());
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
            links,
            may_always_allow,
            has_unsubscribe,
            verifying,
            sealed,
            scheme,
        }
    })
}

/// Serve every body request waiting for a provider, on the worker — #258. Each answer is hopped
/// to the shell's loop as it is made, by the hold itself.
fn serve_bodies(layer: &Layer) {
    sift_app::App::serve_bodies_held(&mut crate::layer::Held::new(layer), None);
}

/// After a job that lent adapters: anything still waiting for one of them is served now.
fn serve_waiting(layer: &Layer) {
    let waiting = layer
        .session
        .lock()
        .is_ok_and(|session| session.app().bodies_pending());
    if waiting {
        let _ = layer.dispatch(crate::layer::Job::Bodies);
    }
}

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
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            let open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get(name).ok_or(())?;
            Ok(SiftRows::new(extend_rows(&held.withheld)))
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
    unsafe {
        guard(|| {
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            // Which message the token names, resolved before the session is locked, because
            // the consent is a decision about the message and not about this render of it.
            let message = {
                let open = layer.documents.lock().map_err(|_| ())?;
                open.get(name).ok_or(())?.message
            };
            let mut session = layer.session.lock().map_err(|_| ())?;
            let app = session.app_mut();
            if durable == 0 {
                // Both: the record that survives the re-render, and the live document, so
                // that a shell which does not re-render still sees the effect.
                app.allow_remote_content_once(message);
                return app.resources.allow_once(name).then_some(()).ok_or(());
            }
            // **Refusing is refusing.** `allow_once` used to run either way, so a call the
            // boundary answered `Failed` still left the open document fetch-permitted — a
            // refusal that granted the thing it refused. The allowance is written to the
            // account's store before it is granted, so one that cannot outlive the process
            // is refused rather than granted for this run only (#219).
            app.allow_sender_durably(message, name).map_err(|_| ())
        })
    }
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
            let layer = layer(app).ok_or(())?;
            let level = match pressure {
                0 => sift_governor::Pressure::Normal,
                1 => sift_governor::Pressure::Warning,
                // Including every value the enumeration does not name. A platform that grows a
                // level Sift does not know is telling it about *more* pressure, not less.
                _ => sift_governor::Pressure::Critical,
            };
            let (transition, tier) = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let app = session.app_mut();
                let transition = app.memory_pressure(level);
                // **Arm the wheel here, or a held tier has no clock.** The governor's
                // hysteresis is advanced by wheel fires, and on an installation with no
                // accounts nothing else ever arms one — so pressure would raise the tier and
                // it would stay raised for the life of the process, every window destroyed
                // and nothing to bring it back. This is the only path that can put the
                // application into a tier, so it is the path that has to give it a clock.
                app.arm_periodic();
                (transition, app.tier())
            };
            crate::layer::ensure_timer(layer);

            // Outside the session lock, because it calls into the shell and a shell destroying
            // its windows will call back — which is the self-deadlock the sink lock had.
            if let Some(transition) = transition
                && transition.to == sift_governor::Tier::L3
            {
                // L3 destroys every window and every window shell's view hierarchy, and leaves
                // the application shell that owns the always-on surface. Removing that too
                // would make a resident process the user can only kill.
                (layer.host.destroy_every_window)(layer.host.context);
            }
            Ok(tier_ordinal(tier))
        })
    }
}

/// The tier as a number the boundary can carry. Ordinal rather than a bitfield: the tiers are
/// ordered, and the ordering is what the hysteresis releases one step at a time.
const fn tier_ordinal(tier: sift_governor::Tier) -> u32 {
    match tier {
        sift_governor::Tier::L0 => 0,
        sift_governor::Tier::L1 => 1,
        sift_governor::Tier::L2 => 2,
        sift_governor::Tier::L3 => 3,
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
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            let open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get(name).ok_or(())?;
            Ok(SiftRows::new(extend_rows(&held.links)))
        })
    }
}

/// FR-42: the unsubscribe destination, where the message declares one.
///
/// Fails where there is none, which the shell already knows from `has_unsubscribe` — the two
/// agree by construction because both read the same field.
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
    out: *mut SiftLink<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            let open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get(name).ok_or(())?;
            let link = held.document.unsubscribe.as_ref().ok_or(())?;
            Ok(SiftLink::of(link))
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
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            let open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get(name).ok_or(())?;
            // SAFETY: the text lives in `held.document`, which only `sift_close_document`
            // removes — the call that also tells the shell to stop reading it.
            Ok(SiftStr::new(extend(&held.document.text)))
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
            let layer = layer(app).ok_or(())?;
            let part = borrowed(part, part_len)?;
            let directory = borrowed(directory, directory_len)?;
            let plan = {
                let session = layer.session.lock().map_err(|_| ())?;
                session
                    .app()
                    .plan_opened_attachment_save(
                        sift_foundation::identity::LocalId::from_u128(message.to_u128()),
                        part,
                        std::path::Path::new(directory),
                    )
                    .map_err(|_| ())?
            };
            let handle = {
                let mut next = layer.next_plan.lock().map_err(|_| ())?;
                let handle = *next;
                *next += 1;
                handle
            };
            let renamed = u8::from(plan.renamed);
            let declared_size = plan.declared_size;
            let mut plans = layer.plans.lock().map_err(|_| ())?;
            let held = plans.entry(handle).or_insert(plan);
            // The path is not valid UTF-8 on every platform; a path that cannot be shown is a
            // path that cannot be written under a requirement to show it first.
            let shown = held.final_path.to_str().ok_or(())?;
            Ok(SiftSavePlan {
                plan: handle,
                final_path: SiftStr::new(extend(shown)),
                renamed,
                declared_size,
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
            let layer = layer(app).ok_or(())?;
            let plan = layer
                .plans
                .lock()
                .map_err(|_| ())?
                .remove(&plan)
                .ok_or(())?;
            request(
                layer,
                crate::layer::Reply::Save(callback),
                context,
                |app, ticket| app.request_save(ticket, plan),
            )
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
        if token.is_null() {
            return Err(());
        }
        // SAFETY: the caller's obligation.
        let bytes = unsafe { core::slice::from_raw_parts(token, token_len) };
        let name = core::str::from_utf8(bytes).map_err(|_| ())?;
        // SAFETY: the caller's obligation.
        let Some(layer) = (unsafe { layer(app) }) else {
            return Err(());
        };
        let remaining = {
            let mut documents = layer.documents.lock().map_err(|_| ())?;
            documents.remove(name);
            documents.len()
        };
        // **Only when the last one goes.** A reader that closed its message and left the menu
        // offering to reply to it would be offering a gesture over nothing — but the reader
        // opens the next document *before* revoking the previous token, under D-90, so
        // clearing on every close would clear the message that had just been opened.
        if remaining == 0 {
            layer.session.lock().map_err(|_| ())?.app_mut().open_message = None;
        }
        let revoked = layer
            .session
            .lock()
            .map_err(|_| ())?
            .app_mut()
            .close_document(name);
        if revoked { Ok(()) } else { Err(()) }
    })
}

/// What the broker said about one resource load.
///
/// Three answers, kept apart. "Sift refused this" and "this did not arrive" are different
/// facts, and FR-12 insists such pairs stay distinct — a reader that showed one as the other
/// would tell a person their mail was being censored, or that it was fine when it was not.
/// A transparent newtype rather than a C enum, deliberately.
///
/// cbindgen emits an enum as *both* a tagged `enum` and a `typedef`, and a Swift importer sees
/// two things with one name — which is ambiguous at the use site and cannot be disambiguated
/// without naming the module. A transparent wrapper with associated constants emits one
/// typedef and a set of `#define`s, which is unambiguous in every consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftResourceAnswer(pub u32);

impl SiftResourceAnswer {
    /// The bytes are available.
    pub const BYTES: Self = Self(0);
    /// Deterministically refused, with a reason the reader can render.
    pub const BLOCKED: Self = Self(1);
    /// Could not be produced — a revoked token, a missing blob, a fabricated address.
    ///
    /// **Distinct from blocked, and the distinction is load-bearing.** "Sift refused this" and
    /// "this did not arrive" are different facts, and a fabricated or stale address resolving
    /// here is a defect being caught rather than a resource being refused.
    pub const UNAVAILABLE: Self = Self(2);
}

/// Resolve one address under the internal scheme.
///
/// **This is the body view's only channel out**, and it is a decision function rather than an
/// interception: N-1 leaves the view no network capability at all, so there is nothing to
/// intercept. A fabricated or stale address resolves to `Unavailable` rather than to nothing,
/// because a defect being caught and a resource being refused are different facts.
///
/// # Safety
/// `app` and `out` must be valid; `url` must point to `url_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resolve_resource(
    app: *mut SiftApp,
    url: *const u8,
    url_len: usize,
    out: *mut SiftResourceAnswer,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            if url.is_null() {
                return Err(());
            }
            let bytes = core::slice::from_raw_parts(url, url_len);
            let address = core::str::from_utf8(bytes).map_err(|_| ())?;
            let Some(layer) = layer(app) else {
                return Err(());
            };
            let answer = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session.app_mut().resolve_resource(address, None)
            };
            Ok(answer_code(&answer))
        })
    }
}

fn answer_code(answer: &sift_broker::broker::Answer) -> SiftResourceAnswer {
    match answer {
        sift_broker::broker::Answer::Bytes { .. } => SiftResourceAnswer::BYTES,
        sift_broker::broker::Answer::Blocked(_) => SiftResourceAnswer::BLOCKED,
        sift_broker::broker::Answer::Unavailable(_) => SiftResourceAnswer::UNAVAILABLE,
    }
}

/// An allowed resource on its way to the body view. Opaque to a shell.
///
/// Owns everything the fetch needs and **nothing of the layer's**: no session, no pointer back
/// to the application. So a stream can be read on any thread, outlives nothing it depends on,
/// and is untouched by a shutdown that happens while it is being read — the layer's part ended
/// when the broker granted it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftResourceStream {
    _private: [u8; 0],
}

/// Where one stream is. Behind [`SiftResourceStream`].
enum Fetching {
    /// Decided and granted; nothing is on the wire yet.
    Granted(sift_broker::broker::Grant),
    /// Validated, with bytes to hand out.
    Open(Box<sift_app::document::ResourceStream>),
    /// Ended, one way or the other. Every later call fails.
    Finished,
}

/// Answer one address under the internal scheme and, where the answer is the bytes, hand back
/// a stream to read them from.
///
/// **Fast, and safe on the engine's own thread**: this is the decision and the grant, taken
/// under the session and nothing more. The fetch is [`sift_resource_begin`]'s, which the shell
/// calls off that thread — D-91's rule that the engine's delivery thread never waits on the
/// network.
///
/// `*out_stream` is set for `BYTES` and only then, and the shell owns it until it passes it to
/// [`sift_resource_close`]. For `BLOCKED` and `UNAVAILABLE` it is null.
///
/// # Safety
/// `app`, `out_answer` and `out_stream` must be valid; `url` must point to `url_len` bytes of
/// UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_open(
    app: *mut SiftApp,
    url: *const u8,
    url_len: usize,
    out_answer: *mut SiftResourceAnswer,
    out_stream: *mut *mut SiftResourceStream,
) -> SiftStatus {
    unsafe {
        if out_answer.is_null() || out_stream.is_null() {
            return SiftStatus::Failed;
        }
        let mut stream = core::ptr::null_mut();
        let status = guard_out(out_answer, || {
            let address = borrowed(url, url_len)?;
            let layer = layer(app).ok_or(())?;
            let granted = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session.app_mut().grant_resource(address)
            };
            Ok(match granted {
                Ok(grant) => {
                    stream = Box::into_raw(Box::new(Fetching::Granted(grant)))
                        .cast::<SiftResourceStream>();
                    SiftResourceAnswer::BYTES
                }
                Err(refused) => answer_code(&refused),
            })
        });
        *out_stream = if status == SiftStatus::Ok {
            stream
        } else {
            core::ptr::null_mut()
        };
        status
    }
}

/// Fetch and validate a granted resource, and say what it is.
///
/// **Blocking** — the slot wait, the connection, and D-29's header validation all happen here,
/// bounded by the load's deadline — so a shell calls it off the engine's thread. On success
/// `*out_mime` is the media type **the bytes** establish, never the one the server claimed,
/// and is static. On failure the resource was blocked or did not arrive, and the stream is
/// finished: a shell answers the engine with a failure, and closes it.
///
/// # Safety
/// `stream` must have come from [`sift_resource_open`] and not been closed, and no other call
/// may be using it; `out_mime` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_begin(
    stream: *mut SiftResourceStream,
    out_mime: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out_mime, || {
            // #262: blocking by contract, so never on the shell's loop. Inside the guard, so
            // a debug build's panic is a status rather than an unwind across the boundary.
            sift_foundation::shell_loop::assert_off("sift_resource_begin");
            let fetching = fetching(stream)?;
            let Fetching::Granted(grant) = core::mem::replace(fetching, Fetching::Finished) else {
                return Err(());
            };
            let open = sift_app::document::fetch_resource(grant).map_err(|_| ())?;
            let mime = open.format().mime();
            *fetching = Fetching::Open(Box::new(open));
            Ok(SiftStr::new(mime))
        })
    }
}

/// Read the next bytes of a begun stream into `buf`. `*out_len` is zero at the end.
///
/// **Blocking**, like [`sift_resource_begin`]. A failure means the load ended without its
/// bytes — the document was revoked, the deadline passed, a bound was crossed by what arrived,
/// or the body ended early — and the bytes already handed over are to be discarded rather
/// than drawn: a truncated image shown as though it were whole is a lie told to the reader.
///
/// # Safety
/// As [`sift_resource_begin`]; `buf` must point to `buf_len` writable bytes and `out_len` must
/// be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_read(
    stream: *mut SiftResourceStream,
    buf: *mut u8,
    buf_len: usize,
    out_len: *mut usize,
) -> SiftStatus {
    unsafe {
        guard_out(out_len, || {
            // #262: as `sift_resource_begin`.
            sift_foundation::shell_loop::assert_off("sift_resource_read");
            if buf.is_null() || buf_len == 0 {
                return Err(());
            }
            let fetching = fetching(stream)?;
            let Fetching::Open(open) = fetching else {
                return Err(());
            };
            // SAFETY: the caller's obligation.
            let buf = core::slice::from_raw_parts_mut(buf, buf_len);
            match open.read(buf) {
                Ok(n) => {
                    if n == 0 {
                        // Ended: the connection and the slot go now, not at close.
                        *fetching = Fetching::Finished;
                    }
                    Ok(n)
                }
                Err(_) => {
                    *fetching = Fetching::Finished;
                    Err(())
                }
            }
        })
    }
}

/// Release a stream, whatever state it is in. Closing null is not a failure.
///
/// This is what gives back the document's slot and drops the connection, so a shell closes
/// every stream it was handed — including one whose load it abandoned because the engine
/// stopped asking for it.
///
/// # Safety
/// `stream` must be null or have come from [`sift_resource_open`] and not been closed, and no
/// other call may be using it. It must not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_close(stream: *mut SiftResourceStream) -> SiftStatus {
    guard(|| {
        if !stream.is_null() {
            // SAFETY: the caller's obligation — this pointer came from `Box::into_raw` in
            // `sift_resource_open` and is released exactly once, here.
            drop(unsafe { Box::from_raw(stream.cast::<Fetching>()) });
        }
        Ok(())
    })
}

/// How many resource loads per document the broker lets run at once — L-29.
///
/// A shell that dispatches more than this onto its own threads has them wait inside
/// [`sift_resource_begin`] for a slot. That is correct and bounded, but a thread parked there
/// is a thread; a shell that queues its own work to this width parks none.
#[unsafe(no_mangle)]
pub extern "C" fn sift_resource_concurrency() -> u32 {
    u32::try_from(sift_foundation::limits::L29_DOC_CONCURRENCY).unwrap_or(u32::MAX)
}

/// The state behind a stream handle.
///
/// # Safety
/// `stream` must be a live handle from [`sift_resource_open`] that no other call is using.
unsafe fn fetching<'a>(stream: *mut SiftResourceStream) -> Result<&'a mut Fetching, ()> {
    if stream.is_null() {
        return Err(());
    }
    // SAFETY: the caller's obligation.
    Ok(unsafe { &mut *stream.cast::<Fetching>() })
}

/// Borrow layer-owned text for as long as the document that owns it is open.
///
/// # Safety
/// The caller must not let the returned reference outlive the entry in `Layer::documents`
/// that owns it — which is what `sift_close_document` is for.
/// Borrow a caller's string, which is a pointer and a length and never NUL-terminated.
///
/// # Safety
/// `p` must point to `len` bytes, or be null.
unsafe fn borrowed<'a>(p: *const u8, len: usize) -> Result<&'a str, ()> {
    if p.is_null() {
        return Err(());
    }
    // SAFETY: the caller's obligation.
    let bytes = unsafe { core::slice::from_raw_parts(p, len) };
    core::str::from_utf8(bytes).map_err(|_| ())
}

/// # Safety
/// The rows must live in layer-owned storage freed only by the call that tells the shell to
/// stop reading them.
unsafe fn extend_rows<T>(rows: &[T]) -> &'static [T] {
    // SAFETY: the caller's obligation.
    unsafe { &*(std::ptr::from_ref::<[T]>(rows)) }
}

unsafe fn extend(s: &str) -> &'static str {
    // SAFETY: the string lives in the layer's document table and is removed only by
    // `sift_close_document`, which is also what tells the shell to stop using it.
    unsafe { &*(std::ptr::from_ref::<str>(s)) }
}

/// How many actions the register holds.
///
/// Exposed so a shell can assert at build time that it handles every one — D-66 makes an
/// unknown discriminant a **build failure, not a runtime case**, and there is deliberately
/// no runtime fallback for one.
#[unsafe(no_mangle)]
pub extern "C" fn sift_action_count() -> u32 {
    u32::try_from(action::ACTIONS.len()).unwrap_or(u32::MAX)
}

/// The identifier of the *n*th action.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_action_id(index: u32, out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            action::ACTIONS
                .get(index as usize)
                .map(|a| SiftStr::new(a.id))
                .ok_or(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn noop(_: *mut c_void) {}
    extern "C" fn noop_account(_: *mut c_void, _: SiftId) {}
    extern "C" fn noop_notification(_: *mut c_void, _: SiftId, _: SiftId) {}
    extern "C" fn noop_condition(_: *mut c_void, _: SiftId, _: u32) {}
    extern "C" fn noop_url(_: *mut c_void, _: SiftStr<'_>) {}
    extern "C" fn noop_new_mail(
        _: *mut c_void,
        _: SiftId,
        _: u32,
        _: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
    }
    extern "C" fn noop_rows(
        _: *mut c_void,
        _: SiftObservation,
        _: Generation,
        _: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
    }

    fn callbacks() -> SiftHostCallbacks {
        SiftHostCallbacks {
            context: core::ptr::null_mut(),
            destroy_every_window: noop,
            reauthentication_needed: noop_account,
            bundle_replaced: noop,
            notification_activated: noop_notification,
            account_condition_changed: noop_condition,
            authorization_callback: noop_url,
            new_mail: noop_new_mail,
            account_returned: noop_account,
        }
    }

    /// A schedule that runs the ticket immediately.
    ///
    /// **Only a test may do this.** A shell that ran a delivery inline would hand a callback
    /// back from inside the call that caused it, which is the reentrancy D-48 forbids. A test
    /// has no loop to post to, and running it inline is what makes the delivery observable.
    extern "C" fn run_inline(_: *mut c_void, run: crate::layer::SiftRun, ticket: u64) {
        run(ticket);
    }

    /// Wait for the layer's worker to finish what it was handed.
    ///
    /// A sync returns before it runs now — #49 — so a test that reads what a sync brought in
    /// has to wait for it, the way a shell waits for the delivery rather than for the call.
    /// Bounded, so a worker that never finishes fails the test instead of hanging it.
    fn settle(app: *mut SiftApp) {
        let layer = unsafe { layer(app) }.expect("a live layer");
        // The account lane first: a removal it finishes hands a revocation to the other.
        for worker in [&layer.account_worker, &layer.worker, &layer.account_worker] {
            let worker = worker.get().expect("a worker");
            assert!(
                worker.wait_idle(std::time::Duration::from_secs(30)),
                "the worker did not finish its work"
            );
        }
    }

    /// What one piece of account work was answered with (#271).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct AccountAnswer {
        ticket: u64,
        status: SiftStatus,
        account: u128,
    }

    #[derive(Default)]
    struct AccountAnswers(std::sync::Mutex<Vec<AccountAnswer>>);

    extern "C" fn heard_answer(context: *mut c_void, ticket: u64, status: SiftStatus, id: SiftId) {
        // SAFETY: the context is a test's leaked `AccountAnswers`.
        let answers = unsafe { &*context.cast::<AccountAnswers>() };
        answers.0.lock().expect("answers").push(AccountAnswer {
            ticket,
            status,
            account: id.to_u128(),
        });
    }

    impl AccountAnswers {
        fn context(&'static self) -> *mut c_void {
            core::ptr::from_ref(self).cast_mut().cast()
        }

        fn take(&self, ticket: u64) -> Option<AccountAnswer> {
            let mut heard = self.0.lock().expect("answers");
            let at = heard.iter().position(|a| a.ticket == ticket)?;
            Some(heard.remove(at))
        }

        /// Wait for the answer to `ticket`, without waiting for the other lane — which may be
        /// held inside a round trip on purpose. Bounded, so a lost answer fails the test.
        fn wait(&self, ticket: u64) -> AccountAnswer {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(answered) = self.take(ticket) {
                    return answered;
                }
                assert!(
                    std::time::Instant::now() < until,
                    "ticket {ticket} was never answered"
                );
                std::thread::yield_now();
            }
        }
    }

    /// Ask for an account's removal, and the ticket it will be answered under.
    fn ask_forget(app: *mut SiftApp, account: u128, answers: &'static AccountAnswers) -> u64 {
        let mut ticket = 0;
        assert_eq!(
            unsafe {
                sift_request_forget_account(
                    app,
                    SiftId::from_u128(account),
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            },
            SiftStatus::Ok
        );
        assert_ne!(ticket, 0);
        ticket
    }

    /// Remove an account and wait for the answer — what a confirmation that blocks nothing
    /// comes to, once the hop has run.
    fn forget(app: *mut SiftApp, account: u128) -> SiftStatus {
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let ticket = ask_forget(app, account, answers);
        answers.wait(ticket).status
    }

    /// Sync one account and wait for it, as the tests that read its mail need.
    fn sync_and_settle(app: *mut SiftApp, name: &str) {
        assert_eq!(
            unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
            SiftStatus::Ok
        );
        settle(app);
    }

    /// A timer arming that never fires, which is what the tests want: the wheel is driven
    /// deterministically by `sift-app`'s own tests, and a real deadline here would make every
    /// ABI test wait a minute or race one.
    extern "C" fn never_fires(_: *mut c_void, _: crate::layer::SiftRun, _: u64, _: u64, _: u64) {}

    /// Counts arm requests, so a test can assert the layer asked for a timer at all.
    static TIMERS_ARMED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The delay of the last arm request, in milliseconds.
    static LAST_DELAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The leeway of the last arm request, in milliseconds.
    static LAST_LEEWAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    extern "C" fn record_arm(
        _: *mut c_void,
        _: crate::layer::SiftRun,
        _: u64,
        delay: u64,
        leeway: u64,
    ) {
        use std::sync::atomic::Ordering;
        TIMERS_ARMED.fetch_add(1, Ordering::SeqCst);
        LAST_DELAY.store(delay, Ordering::SeqCst);
        LAST_LEEWAY.store(leeway, Ordering::SeqCst);
    }

    /// Counts L3's window destruction. **One counter per test**, because the tests run in
    /// parallel and a shared one makes each of them fail depending on the other's timing —
    /// which reads as a defect in the code under test and is not one.
    static DESTROYED_BY_CRITICAL: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static DESTROYED_BY_UNKNOWN: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    extern "C" fn count_destroy_critical(_: *mut c_void) {
        DESTROYED_BY_CRITICAL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    extern "C" fn count_destroy_unknown(_: *mut c_void) {
        DESTROYED_BY_UNKNOWN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// A schedule that drops the ticket on the floor, as a shell whose window closed does.
    extern "C" fn drop_it(_: *mut c_void, _: crate::layer::SiftRun, _: u64) {}

    /// The container root every test hands [`sift_initialize`].
    ///
    /// **Never created, and never read.** Every test runs ephemeral, and an ephemeral session
    /// ignores the root it is given and makes a scratch directory of its own, which the `App`
    /// owns and removes. This used to create a real directory for each call — one nothing
    /// used and nothing removed, which is half of #137. It only has to be non-empty, because
    /// an empty root is refused.
    fn ignored_root() -> &'static str {
        "/nonexistent/sift-abi-ignored-container"
    }

    /// The tests drive the boundary without a credential store: opening a real container
    /// would reach the login keychain and prompt. A shell never sets this.
    fn ephemeral() {
        // SAFETY: single-threaded at this point in every test, and the value is only ever set.
        unsafe { std::env::set_var("SIFT_EPHEMERAL", "1") };
    }

    /// A temporary directory removed when dropped, on success and on panic alike — #137.
    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Scratch {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    fn scratch() -> Scratch {
        // A clock is **not** a unique identifier. `as_nanos` reports at whatever resolution the
        // platform has, and two of these tests running in parallel on the same machine can and
        // do read the same value — which gives two layers one container, two accounts one set
        // of files, and a failure that appears about once in five runs. The counter is what
        // makes it unique; the clock is only there to keep the names readable.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("sift-abi-{}-{unique}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).expect("scratch");
        Scratch(d)
    }

    fn start(schedule: crate::layer::SiftSchedule, root: &'static str) -> *mut SiftApp {
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(root),
            schedule,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        let status = unsafe { sift_initialize(callbacks(), init, &raw mut app) };
        assert_eq!(status, SiftStatus::Ok);
        assert!(!app.is_null(), "initialization handed back no layer");
        app
    }

    /// Invoke by identifier, with no parameter and no confirmation — what a menu item does.
    fn do_action(app: *mut SiftApp, id: &str) -> SiftStatus {
        let mut gesture = SiftGesture {
            mutated: 0,
            enqueued: 0,
            skipped: 0,
            optimistic: 0,
        };
        unsafe {
            sift_invoke_action(
                app,
                id.as_ptr(),
                id.len(),
                core::ptr::null(),
                0,
                0,
                &raw mut gesture,
            )
        }
    }

    /// Every kind the register offers, as the opaque strings a shell is handed. Read from the
    /// register rather than spelled, because D-12 keeps the names out of this layer — its
    /// tests included.
    fn kinds() -> Vec<&'static str> {
        sift_app::authorize::offered(|_| true)
            .map(|d| d.kind.as_str())
            .collect()
    }

    /// A layer configured the way a bundle configures one: its clients, one `kind=client` per
    /// line, and the schemes that bundle claims.
    fn start_configured(clients: &str, schemes: &str) -> *mut SiftApp {
        ephemeral();
        let clients: &'static str = Box::leak(clients.to_owned().into_boxed_str());
        let schemes: &'static str = Box::leak(schemes.to_owned().into_boxed_str());
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: drop_it,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(clients),
            registered_schemes: SiftStr::new(schemes),
            core_dumps_disabled: 1,
        };
        let status = unsafe { sift_initialize(callbacks(), init, &raw mut app) };
        assert_eq!(status, SiftStatus::Ok);
        app
    }

    fn scheme_of(app: *mut SiftApp, kind: &str) -> String {
        let mut out = SiftStr::new("");
        assert_eq!(
            unsafe { sift_callback_scheme(app, kind.as_ptr(), kind.len(), &raw mut out) },
            SiftStatus::Ok
        );
        // SAFETY: the layer holds the string until the next call that asks for one, and this
        // test makes no such call before reading it.
        unsafe { out.as_str() }
            .expect("the scheme is UTF-8")
            .to_owned()
    }

    fn begin(app: *mut SiftApp, kind: &str) -> Result<String, SiftStatus> {
        let mut url = SiftStr::new("");
        let status =
            unsafe { sift_begin_authorization(app, kind.as_ptr(), kind.len(), &raw mut url) };
        if status != SiftStatus::Ok {
            return Err(status);
        }
        // SAFETY: the layer holds the URL until the flow ends or another begins.
        Ok(unsafe { url.as_str() }
            .expect("the URL is UTF-8")
            .to_owned())
    }

    /// The browser sign-in choices, as `(kind, display_key, scheme_registered)`.
    fn providers(app: *mut SiftApp) -> Vec<(String, String, bool)> {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_providers(app, &raw mut out) }, SiftStatus::Ok);
        // SAFETY: the rows are held by the layer until the next call.
        unsafe { out.as_slice() }
            .iter()
            .filter(|row| row.takes_password == 0)
            .map(|row| {
                (
                    unsafe { row.kind.as_str() }.expect("utf-8").to_owned(),
                    unsafe { row.display_key.as_str() }
                        .expect("utf-8")
                        .to_owned(),
                    row.scheme_registered != 0,
                )
            })
            .collect()
    }

    const DERIVED_CLIENT: &str = "123456-abcdef.apps.googleusercontent.com";
    const DERIVED_SCHEME: &str = "com.googleusercontent.apps.123456-abcdef";
    const OWN_CLIENT: &str = "a-client-that-names-its-own-redirect";

    #[test]
    fn the_callback_scheme_a_shell_is_given_is_the_one_the_flow_declares() {
        // D-17: one derivation. A shell that computed this itself would be a second answer to
        // the question of which scheme a provider accepts, and the two would drift the first
        // time a provider changed its mind — silently, because the symptom is a browser page
        // the user reaches *after* granting consent.
        let kind = kinds()[0];
        for client in [DERIVED_CLIENT, OWN_CLIENT] {
            let app = start_configured(&format!("{kind}={client}"), "");
            let scheme = scheme_of(app, kind);
            assert_eq!(
                scheme,
                sift_foundation::identifiers::callback_scheme_for(client)
            );
            // And it is the prefix of the redirect the authorization URL actually carries, so
            // a shell registering this scheme registers the address the provider will use.
            assert!(
                sift_app::authorize::redirect_uri(client).starts_with(&format!("{scheme}:")),
                "{scheme} is not what the redirect is built from"
            );
            assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
        }
    }

    #[test]
    fn a_bundle_that_does_not_claim_the_scheme_cannot_begin_an_authorization() {
        // **This is the bug.** The shell used to pass a hardcoded `true` here, so a bundle
        // shipped without the derived scheme still opened a browser, and the user granted
        // consent and came back to a page saying no application would open the address.
        let kind = kinds()[0];
        let app = start_configured(&format!("{kind}={DERIVED_CLIENT}"), "net.justinchung.sift");
        assert_eq!(
            begin(app, kind),
            Err(SiftStatus::Failed),
            "an authorization began against a scheme the bundle does not claim"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn the_same_bundle_claiming_the_derived_scheme_may_begin_one() {
        // The other half, so the refusal above is the check working rather than the flow
        // being broken for some unrelated reason.
        let kind = kinds()[0];
        let app = start_configured(
            &format!("{kind}={DERIVED_CLIENT}"),
            &format!("net.justinchung.sift\n{DERIVED_SCHEME}"),
        );
        let url = begin(app, kind).expect("it begins");
        assert!(
            url.contains("code_challenge") && !url.contains("client_secret"),
            "{url}"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn a_build_with_no_client_configured_refuses_rather_than_asking_for_nothing() {
        // A build with no client runs against the recorded corpus and says so. Beginning an
        // authorization with an empty client identifier would produce an authorization URL a
        // provider rejects, which is a worse way to say the same thing.
        let app = start_configured("", "net.justinchung.sift");
        assert!(
            providers(app).is_empty(),
            "a kind with no client was offered"
        );
        for kind in kinds() {
            assert_eq!(scheme_of(app, kind), "");
            assert_eq!(begin(app, kind), Err(SiftStatus::Failed));
        }
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn two_kinds_with_two_clients_resolve_independently() {
        // #57's acceptance, at the boundary: each kind begins against its own client, its own
        // authorization endpoint and its own callback scheme, and neither borrows the other's.
        let all = kinds();
        assert!(all.len() >= 2, "this needs two kinds: {all:?}");
        let (a, b) = (all[0], all[1]);
        let app = start_configured(
            &format!("{a}={DERIVED_CLIENT}\n{b}={OWN_CLIENT}\nnot-a-kind=ignored"),
            &format!("net.justinchung.sift\n{DERIVED_SCHEME}"),
        );

        let offered = providers(app);
        let offered_kinds: Vec<&str> = offered.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(
            offered_kinds,
            vec![a, b],
            "the register's order, and nothing else"
        );
        assert!(offered.iter().all(|(_, _, registered)| *registered));
        assert_ne!(offered[0].1, offered[1].1, "one display key per kind");

        assert_eq!(scheme_of(app, a), DERIVED_SCHEME);
        assert_eq!(scheme_of(app, b), "net.justinchung.sift");

        let url_a = begin(app, a).expect("the first kind begins");
        let url_b = begin(app, b).expect("the second kind begins");
        let host = |url: &str| url.split('/').nth(2).unwrap_or_default().to_owned();
        assert_ne!(host(&url_a), host(&url_b), "{url_a}\n{url_b}");
        assert!(
            url_a.contains(&format!("client_id={DERIVED_CLIENT}")),
            "{url_a}"
        );
        assert!(
            url_b.contains(&format!("client_id={OWN_CLIENT}")),
            "{url_b}"
        );
        assert!(!url_b.contains(DERIVED_CLIENT), "{url_b}");
        // Each redirect is the one its own client requires.
        assert!(url_a.contains(DERIVED_SCHEME), "{url_a}");
        assert!(!url_b.contains(DERIVED_SCHEME), "{url_b}");

        // The flow remembers the kind it was begun for, which is what the callback is
        // completed against.
        // SAFETY: `app` is live until the shutdown below.
        let kind = unsafe { layer(app) }
            .expect("live")
            .flows
            .lock()
            .expect("unpoisoned")
            .kind
            .map(|k| k.as_str());
        assert_eq!(kind, Some(b));
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn a_kind_the_shell_invented_does_not_begin() {
        let a = kinds()[0];
        let app = start_configured(&format!("{a}={OWN_CLIENT}"), "net.justinchung.sift");
        assert_eq!(begin(app, "not-a-kind"), Err(SiftStatus::Failed));
        assert_eq!(begin(app, ""), Err(SiftStatus::Failed));
        // A registered kind with no client is refused as well, not begun with another's.
        let b = kinds()[1];
        assert_eq!(begin(app, b), Err(SiftStatus::Failed));
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn a_choice_whose_scheme_is_not_claimed_is_listed_and_says_so() {
        let a = kinds()[0];
        let app = start_configured(&format!("{a}={DERIVED_CLIENT}"), "net.justinchung.sift");
        assert_eq!(
            providers(app)
                .iter()
                .map(|(k, _, r)| (k.as_str(), *r))
                .collect::<Vec<_>>(),
            vec![(a, false)]
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// The choices added by password, as `(kind, display_key, scheme_registered)`.
    fn password_providers(app: *mut SiftApp) -> Vec<(String, String, bool)> {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_providers(app, &raw mut out) }, SiftStatus::Ok);
        // SAFETY: the rows are held by the layer until the next call.
        unsafe { out.as_slice() }
            .iter()
            .filter(|row| row.takes_password != 0)
            .map(|row| {
                (
                    unsafe { row.kind.as_str() }.expect("utf-8").to_owned(),
                    unsafe { row.display_key.as_str() }
                        .expect("utf-8")
                        .to_owned(),
                    row.scheme_registered != 0,
                )
            })
            .collect()
    }

    /// Sign-in answers, copied out of the callback the way a shell copies them.
    type SignIns = std::sync::Mutex<Vec<(u32, u128, String)>>;

    extern "C" fn record_sign_in(
        context: *mut c_void,
        outcome: u32,
        account: SiftId,
        address: SiftStr<'_>,
    ) {
        // SAFETY: every test hands a leaked `SignIns` as the context.
        let answers = unsafe { &*(context as *const SignIns) };
        answers
            .lock()
            .expect("answers")
            .push((outcome, account.to_u128(), text(address)));
    }

    /// Begin a password sign-in, answering into `answers`.
    fn begin_password_account(
        app: *mut SiftApp,
        kind: &str,
        server: &str,
        username: &str,
        password: &str,
        label: &str,
        answers: &'static SignIns,
    ) -> SiftStatus {
        unsafe {
            sift_add_password_account(
                app,
                kind.as_ptr(),
                kind.len(),
                server.as_ptr(),
                server.len(),
                username.as_ptr(),
                username.len(),
                password.as_ptr(),
                password.len(),
                label.as_ptr(),
                label.len(),
                record_sign_in,
                core::ptr::from_ref(answers).cast_mut().cast(),
            )
        }
    }

    /// Sign in, wait for the worker, and return the one answer — or the refusal of what was
    /// typed, where nothing was asked.
    fn add_password_account(
        app: *mut SiftApp,
        kind: &str,
        server: &str,
        username: &str,
        password: &str,
        label: &str,
    ) -> Result<(u32, u128, String), SiftStatus> {
        let answers: &'static SignIns = Box::leak(Box::default());
        let status = begin_password_account(app, kind, server, username, password, label, answers);
        if status != SiftStatus::Ok {
            return Err(status);
        }
        settle(app);
        let mut answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1, "{answers:?}");
        Ok(answers.remove(0))
    }

    /// Put `connect` behind every server sign-in, where a test cannot reach a server.
    fn connect_servers_with(app: *mut SiftApp, connect: sift_app::signin::ServerConnect) {
        unsafe { layer(app) }
            .expect("a live layer")
            .session
            .lock()
            .expect("session")
            .app_mut()
            .connect_servers_with(connect);
    }

    /// A server that answers its session: the register's recorded one.
    fn replayed_servers(app: *mut SiftApp) {
        connect_servers_with(
            app,
            std::sync::Arc::new(|descriptor, _, _, _| Ok(descriptor.replayed())),
        );
    }

    #[test]
    fn a_kind_added_by_password_is_offered_with_no_client_and_no_callback() {
        // FR-1: such a kind needs no OAuth client to be offered, so a build with none still
        // lists it — after the browser sign-ins, in the register's order.
        let app = start_configured("", "net.justinchung.sift");
        let offered = password_providers(app);
        let expected: Vec<&str> = sift_app::authorize::password_kinds()
            .map(|d| d.kind.as_str())
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(
            offered
                .iter()
                .map(|(k, _, _)| k.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert!(offered.iter().all(|(_, _, registered)| !registered));
        // It is not a browser sign-in, and one is not begun for it.
        for kind in &expected {
            assert_eq!(begin(app, kind), Err(SiftStatus::Failed));
        }
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn an_account_added_by_password_is_listed_read_only_and_takes_a_new_password() {
        let app = start(run_inline, ignored_root());
        replayed_servers(app);
        let kind = password_providers(app)[0].0.clone();

        // HTTPS only, and a browser kind or an invented one is not added this way. Refused at
        // once, with nothing asked and no answer to come.
        for (kind, server) in [
            (kind.as_str(), "http://mail.example.com"),
            (kind.as_str(), ""),
            ("not-a-kind", "mail.example.com"),
        ] {
            assert_eq!(
                add_password_account(app, kind, server, "someone", "a-password", "home"),
                Err(SiftStatus::Failed),
                "{kind} {server}"
            );
        }
        if let Some(browser) = kinds().first() {
            assert_eq!(
                add_password_account(app, browser, "mail.example.com", "u", "p", "home"),
                Err(SiftStatus::Failed)
            );
        }
        assert!(
            accounts(app).is_empty(),
            "a refused sign-in added an account"
        );

        let (outcome, id, address) = add_password_account(
            app,
            &kind,
            "mail.example.com",
            "someone",
            "a-password",
            "home",
        )
        .expect("asked");
        assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
        assert_ne!(id, 0);
        assert_eq!(address, "", "the recorded session states no address");
        let listed = accounts(app);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, "home");
        assert_eq!(listed[0].1, kind);
        assert!(!listed[0].2, "D-110: it starts read-only");

        // The label is taken now, so a second sign-in under it is refused before asking.
        assert_eq!(
            add_password_account(app, &kind, "mail.example.com", "u", "p", "home"),
            Err(SiftStatus::Failed)
        );

        // #271: asked, not made — the write to the credential store is the worker's, and the
        // answer arrives through the callback.
        let password = "another-password";
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let set = |label: &str| {
            let mut ticket = 0;
            assert_eq!(
                unsafe {
                    sift_request_set_password(
                        app,
                        label.as_ptr(),
                        label.len(),
                        password.as_ptr(),
                        password.len(),
                        heard_answer,
                        answers.context(),
                        &raw mut ticket,
                    )
                },
                SiftStatus::Ok,
                "the call itself refused {label}"
            );
            answers.wait(ticket).status
        };
        assert_eq!(set("home"), SiftStatus::Ok);
        assert_eq!(set("nobody"), SiftStatus::Failed);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A server whose every exchange fails as `reason` — classified as a throttle with
    /// [`THROTTLED_FOR`]'s delay where the reason is one, and as transient otherwise.
    struct Failing(sift_provider::adapter::Reason);

    /// The delay [`Failing`] asks for when it throttles.
    const THROTTLED_FOR: u64 = 1_500;

    #[derive(Debug)]
    struct Fault;

    impl core::fmt::Display for Fault {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("fault")
        }
    }

    impl sift_provider::adapter::Adapter for Failing {
        type Error = Fault;
        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            static TABLE: std::sync::OnceLock<sift_provider::capability::Capabilities> =
                std::sync::OnceLock::new();
            TABLE.get_or_init(|| {
                sift_app::authorize::password_kinds()
                    .next()
                    .expect("a password kind")
                    .replayed()
                    .capabilities()
                    .clone()
            })
        }
        fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Fault> {
            Err(Fault)
        }
        fn delta(
            &self,
            _: &sift_provider::adapter::RemoteFolderId,
            _: Option<&sift_provider::adapter::Cursor>,
        ) -> Result<sift_provider::adapter::Delta, Fault> {
            Err(Fault)
        }
        fn fetch_envelopes(
            &self,
            _: &[sift_provider::adapter::RemoteMessageId],
        ) -> Result<Vec<sift_provider::adapter::Envelope>, Fault> {
            Err(Fault)
        }
        fn structure(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Fault> {
            Err(Fault)
        }
        fn fetch_part(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
            _: &str,
        ) -> Result<Vec<u8>, Fault> {
            Err(Fault)
        }
        fn fetch_source(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Option<Vec<u8>>, Fault> {
            Err(Fault)
        }
        fn apply(
            &self,
            _: &[sift_provider::adapter::WireMutation],
        ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Fault> {
            Err(Fault)
        }
        fn watch(&self, _: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Fault> {
            Err(Fault)
        }
        fn search(
            &self,
            _: &[sift_provider::adapter::SearchTerm],
            _: usize,
        ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Fault> {
            Err(Fault)
        }
        fn classify(&self, _: &Fault) -> sift_provider::adapter::Failure {
            if self.0 == sift_provider::adapter::Reason::Throttled {
                sift_provider::adapter::Failure::Throttled {
                    retry_after_millis: THROTTLED_FOR,
                }
            } else {
                sift_provider::adapter::Failure::Transient
            }
        }
        fn reason(&self, _: &Fault) -> sift_provider::adapter::Reason {
            self.0
        }
        fn mailbox_address(&self) -> Result<Option<String>, Fault> {
            Err(Fault)
        }
    }

    /// #248: every way a server can fail a sign-in comes back through the callback as the
    /// outcome the add window words, the account is not added, and no password is stored —
    /// there is no account to store it under.
    #[test]
    fn a_sign_in_the_server_does_not_accept_answers_why_and_adds_nothing() {
        use sift_provider::adapter::Reason;
        let app = start(run_inline, ignored_root());
        let kind = password_providers(app)[0].0.clone();
        for (reason, outcome) in [
            (Reason::NameUnresolved, SIFT_SIGN_IN_NAME_UNRESOLVED),
            (Reason::Unreachable, SIFT_SIGN_IN_UNREACHABLE),
            (Reason::NoAnswer, SIFT_SIGN_IN_UNREACHABLE),
            (
                Reason::CertificateUntrusted,
                SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED,
            ),
            (Reason::Status(404), SIFT_SIGN_IN_NOT_A_SERVER),
            (Reason::Malformed, SIFT_SIGN_IN_NOT_A_SERVER),
            (Reason::CredentialRejected, SIFT_SIGN_IN_PASSWORD_REFUSED),
            (Reason::Status(502), SIFT_SIGN_IN_SERVER_TROUBLE),
            (Reason::Unstated, SIFT_SIGN_IN_FAILED),
        ] {
            connect_servers_with(
                app,
                std::sync::Arc::new(move |_, _, _, _| Ok(Box::new(Failing(reason)))),
            );
            let answer = add_password_account(
                app,
                &kind,
                "mail.example.com",
                "someone",
                "a-password",
                "home",
            )
            .expect("what was typed is usable");
            assert_eq!(answer, (outcome, 0, String::new()), "{reason:?}");
            assert!(accounts(app).is_empty(), "{reason:?}: an account was added");
        }
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A sign-in cancelled while its server is being asked neither answers nor adds — the
    /// person closed the window that asked.
    #[test]
    fn a_cancelled_sign_in_neither_answers_nor_adds() {
        let app = start(run_inline, ignored_root());
        let kind = password_providers(app)[0].0.clone();
        // The server answers only once the test says so, so the cancel lands while it is
        // being asked.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        connect_servers_with(
            app,
            std::sync::Arc::new(move |descriptor, _, _, _| {
                let _ = wait.lock().expect("wait").recv();
                Ok(descriptor.replayed())
            }),
        );
        let answers: &'static SignIns = Box::leak(Box::default());
        let status = begin_password_account(
            app,
            &kind,
            "mail.example.com",
            "someone",
            "a-password",
            "home",
            answers,
        );
        assert_eq!(status, SiftStatus::Ok);
        assert_eq!(unsafe { sift_cancel_sign_in(app) }, SiftStatus::Ok);
        go.send(()).expect("the worker is asking");
        settle(app);

        assert!(
            answers.lock().expect("answers").is_empty(),
            "a cancelled sign-in answered"
        );
        assert!(
            accounts(app).is_empty(),
            "a cancelled sign-in added its account"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    fn accounts(app: *mut SiftApp) -> Vec<(String, String, bool)> {
        let mut out = SiftRows::new(&[]);
        assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
        // SAFETY: the rows are held by the layer until the next call.
        unsafe { out.as_slice() }
            .iter()
            .map(|row| {
                (
                    unsafe { row.name.as_str() }.expect("utf-8").to_owned(),
                    unsafe { row.kind.as_str() }.expect("utf-8").to_owned(),
                    row.writes_enabled != 0,
                )
            })
            .collect()
    }

    #[test]
    fn initialization_returns_a_status_rather_than_a_sentinel() {
        // No entry point encodes failure in its return value's domain.
        let app = start(drop_it, ignored_root());
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn a_layer_with_no_container_refuses_rather_than_choosing_one() {
        // The container is the shell's to name. A layer that fell back to a path of its own
        // would be wrong under the sandbox and under Flatpak, and would put a user's mail
        // somewhere nobody chose.
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(""),
            schedule: drop_it,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks(), init, &raw mut app) },
            SiftStatus::Failed
        );
        assert!(app.is_null(), "a refused initialization wrote a handle");
    }

    /// A selection-scoped action with nothing selected is **not available**, and invoking it
    /// is an identified failure.
    ///
    /// This test used to assert `Ok`, and it passed for the wrong reason: the entry point
    /// validated the identifier and did nothing at all. An action that never runs is
    /// unfalsifiably "accepted".
    #[test]
    fn a_selection_action_with_nothing_selected_is_refused_rather_than_accepted() {
        let app = start(drop_it, ignored_root());
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Failed);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The gesture, end to end across the boundary: select, archive, and see it durably
    /// enqueued and applied optimistically before any round trip.
    #[test]
    fn invoking_an_action_enqueues_a_gesture_and_hides_the_row_before_any_round_trip() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );

        let mut available = 0u8;
        let id = "message.archive";
        assert_eq!(
            unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
            SiftStatus::Ok
        );
        assert_eq!(available, 1, "a selected message with a provider behind it");

        let mut gesture = SiftGesture {
            mutated: 0,
            enqueued: 0,
            skipped: 0,
            optimistic: 0,
        };
        assert_eq!(
            unsafe {
                sift_invoke_action(
                    app,
                    id.as_ptr(),
                    id.len(),
                    core::ptr::null(),
                    0,
                    0,
                    &raw mut gesture,
                )
            },
            SiftStatus::Ok
        );
        assert_eq!(gesture.mutated, 1);
        assert_eq!(gesture.enqueued, 1);
        assert_eq!(gesture.skipped, 0);
        assert_eq!(gesture.optimistic, 1, "NFR-7: reflected before any network");

        // D-51: everything the user sees reads *through* the overlay, so the archived row is
        // absent from the projection rather than marked in it.
        let mut ends = Ends {
            oldest_at: u64::MAX,
            oldest: 0,
            newest_at: 0,
            newest: 0,
        };
        let mut observation = SiftObservation::NONE;
        let _ = unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                0,
                50,
                keep_ends,
                (&raw mut ends).cast::<c_void>(),
                &raw mut observation,
            )
        };
        assert_ne!(
            ends.oldest,
            message.to_u128(),
            "the archived message is still the oldest row visible"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-14's single exception, on the boundary. Permanent deletion is confirmed **before**
    /// it is issued rather than undone after, because there is nothing to undo once it has
    /// happened — so an unconfirmed invocation must fail rather than enqueue.
    #[test]
    fn permanent_deletion_is_refused_without_confirmation() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let _ = unsafe { sift_select(app, &raw const message, 1) };
        // The replayed provider declares it cannot permanently delete at all, which is the
        // stronger of the two refusals and the one that fires first. Either way the gesture
        // does not reach the queue, which is the property.
        assert_eq!(
            do_action(app, "message.permanently-delete"),
            SiftStatus::Failed
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// A `Window`-scoped action is unavailable until the shell says a window exists. FR-25
    /// makes closing a window and quitting different acts, so this is a fact the shell owns.
    #[test]
    fn a_window_scoped_action_waits_for_the_shell_to_say_there_is_a_window() {
        let app = start(drop_it, ignored_root());
        let id = "navigate.unified-inbox";
        let mut available = 1u8;
        let _ = unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) };
        assert_eq!(available, 0, "no window has been declared");

        assert_eq!(unsafe { sift_set_window_present(app, 1) }, SiftStatus::Ok);
        let _ = unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) };
        assert_eq!(available, 1);
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn an_action_invoked_without_a_layer_is_a_failure_rather_than_a_crash() {
        let id = "message.archive";
        assert_eq!(do_action(core::ptr::null_mut(), id), SiftStatus::Failed);
    }

    #[test]
    fn shutting_down_reclaims_a_delivery_the_shell_never_ran() {
        // D-70's teardown is bounded and waits for nothing. A shell whose window closed
        // between the post and the turn of its loop leaves a ticket behind, and NFR-12
        // finds a leak of those in fourteen days.
        let app = start(drop_it, ignored_root());
        let mut observation = SiftObservation::NONE;
        let status = unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                0,
                50,
                noop_rows,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        };
        assert_eq!(status, SiftStatus::Ok);
        assert!(observation.is_valid());
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn cancelling_an_observation_the_layer_does_not_have_is_a_failure() {
        let app = start(drop_it, ignored_root());
        assert_eq!(
            unsafe { sift_cancel_observation(app, SiftObservation(9_999)) },
            SiftStatus::Failed
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn a_delivery_reaches_the_shells_callback_and_carries_its_observation() {
        // The whole boundary, end to end: register, let the hop run, and see the callback
        // arrive with the handle that identifies which observation it belongs to.
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEEN: AtomicU64 = AtomicU64::new(0);

        extern "C" fn record(
            _: *mut c_void,
            observation: SiftObservation,
            _: Generation,
            _: SiftRows<'_, SiftMessageRow<'_>>,
        ) {
            SEEN.store(observation.0, Ordering::SeqCst);
        }

        SEEN.store(0, Ordering::SeqCst);
        let app = start(run_inline, ignored_root());
        let mut observation = SiftObservation::NONE;
        let _ = unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                0,
                50,
                record,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        };
        // With no accounts there is nothing to deliver, so the callback must NOT have fired:
        // a delivery is a change, and an empty application has none.
        assert_eq!(
            SEEN.load(Ordering::SeqCst),
            0,
            "an empty application delivered a batch"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn an_action_the_register_does_not_know_is_an_identified_failure() {
        // Not a panic, and not a silent success. A shell built against a newer register is a
        // version skew D-2 removed as a category, but the boundary still answers honestly.
        let id = "message.compose";
        let status = do_action(core::ptr::null_mut(), id);
        assert_eq!(status, SiftStatus::Failed);
    }

    #[test]
    fn invalid_utf8_on_the_boundary_fails_rather_than_panicking() {
        let bytes = [0xFFu8, 0xFE];
        let mut gesture = SiftGesture {
            mutated: 0,
            enqueued: 0,
            skipped: 0,
            optimistic: 0,
        };
        let status = unsafe {
            sift_invoke_action(
                core::ptr::null_mut(),
                bytes.as_ptr(),
                2,
                core::ptr::null(),
                0,
                0,
                &raw mut gesture,
            )
        };
        assert_eq!(status, SiftStatus::Failed);
    }

    #[test]
    fn a_null_string_is_a_failure_rather_than_a_dereference() {
        let mut gesture = SiftGesture {
            mutated: 0,
            enqueued: 0,
            skipped: 0,
            optimistic: 0,
        };
        let status = unsafe {
            sift_invoke_action(
                core::ptr::null_mut(),
                core::ptr::null(),
                0,
                core::ptr::null(),
                0,
                0,
                &raw mut gesture,
            )
        };
        assert_eq!(status, SiftStatus::Failed);
    }

    #[test]
    fn every_action_is_reachable_across_the_boundary_by_index() {
        // What lets a shell assert at build time that it handles every one.
        let count = sift_action_count();
        assert_eq!(count as usize, action::ACTIONS.len());
        for i in 0..count {
            let mut out = SiftStr::null();
            assert_eq!(unsafe { sift_action_id(i, &raw mut out) }, SiftStatus::Ok);
            assert!(!out.is_null(), "action {i} has no identifier");
        }
    }

    #[test]
    fn an_index_past_the_end_fails_rather_than_reading_past_it() {
        let mut out = SiftStr::null();
        assert_eq!(
            unsafe { sift_action_id(u32::MAX, &raw mut out) },
            SiftStatus::Failed
        );
    }

    #[test]
    fn a_row_is_a_fixed_layout_record() {
        // The alternative was excluded arithmetically: FR-6's ten fields against NFR-6's
        // 10,000-row fling is a hundred thousand crossings per fling versus one delivery.
        assert!(size_of::<SiftMessageRow<'_>>() >= 16 * 2);
        let _: SiftRowsCallback = noop_rows;
    }

    #[test]
    fn observation_and_cancellation_round_trip() {
        let app = start(drop_it, ignored_root());
        let mut observation = SiftObservation::NONE;
        let status = unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                0,
                50,
                noop_rows,
                core::ptr::null_mut(),
                &raw mut observation,
            )
        };
        assert_eq!(status, SiftStatus::Ok);
        assert!(
            observation.is_valid(),
            "a registration that succeeded handed back no handle to cancel it with"
        );
        assert_eq!(
            unsafe { sift_cancel_observation(app, observation) },
            SiftStatus::Ok
        );
        // Cancelling the same observation twice is a failure, not a second success: the
        // shell's handle is stale and it has to be told rather than reassured.
        assert_eq!(
            unsafe { sift_cancel_observation(app, observation) },
            SiftStatus::Failed
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn cancelling_nothing_is_a_failure_rather_than_a_silent_success() {
        // A shell that lost track of a handle and passed NONE must be told, not quietly
        // told nothing happened — the observation it meant to cancel is still delivering.
        assert_eq!(
            unsafe { sift_cancel_observation(core::ptr::null_mut(), SiftObservation::NONE) },
            SiftStatus::Failed
        );
    }

    // -----------------------------------------------------------------------------------
    // The reader's chrome, across the boundary a shell actually calls.
    //
    // The AppKit code that draws these is not testable here; what *is* testable is that the
    // boundary hands it the right answers, which is where a mistake would be silent. The
    // replayed corpus carries a deliberately hostile message — a click wrapper, a homograph
    // host, a `mailto:` unsubscribe, and an attachment declared `application/pdf`, named with
    // U+202E so it renders `invoice.pdf`, carrying a PE header.
    // -----------------------------------------------------------------------------------

    /// Where [`keep_ends`] accumulates. Travels as the callback's context.
    struct Ends {
        oldest_at: u64,
        oldest: u128,
        newest_at: u64,
        newest: u128,
    }

    extern "C" fn keep_ends(
        context: *mut c_void,
        _: SiftObservation,
        _: Generation,
        rows: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
        // SAFETY: the context is a live `Ends` for the duration of the call that posted
        // this delivery, and the rows are live for the duration of the callback.
        let ends = unsafe { &mut *context.cast::<Ends>() };
        for row in unsafe { rows.as_slice() } {
            if row.received_millis < ends.oldest_at {
                ends.oldest_at = row.received_millis;
                ends.oldest = u128::from_be_bytes(row.id.bytes);
            }
            if row.received_millis >= ends.newest_at {
                ends.newest_at = row.received_millis;
                ends.newest = u128::from_be_bytes(row.id.bytes);
            }
        }
    }

    /// Add the replayed account, sync it, and hand back the hostile message's identity.
    ///
    /// The layer must have been started with [`run_inline`], because the delivery this reads
    /// arrives through D-48's hop and a schedule that drops the ticket delivers nothing.
    fn hostile_message(app: *mut SiftApp) -> SiftId {
        SiftId::from_u128(synced_ends(app).oldest)
    }

    /// As [`hostile_message`], but the newest message: an ordinary one, whose body carries
    /// the corpus's between-the-thresholds colour pair.
    fn ordinary_message(app: *mut SiftApp) -> SiftId {
        SiftId::from_u128(synced_ends(app).newest)
    }

    fn synced_ends(app: *mut SiftApp) -> Ends {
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
        assert_ne!(
            ends.oldest_at,
            u64::MAX,
            "the observation delivered no rows"
        );
        let _ = unsafe { sift_cancel_observation(app, observation) };
        ends
    }

    fn open(app: *mut SiftApp, message: SiftId) -> SiftDocument<'static> {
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
    struct Answer {
        ticket: u64,
        status: SiftStatus,
        retry_after: u64,
        /// The document's strings live in the layer until it is closed, so the record itself
        /// is kept rather than copied.
        document: Option<SiftDocument<'static>>,
        source: Option<String>,
        /// Media type, file name, display name and warning bits — the strings copied, because
        /// the rows are the callback's alone.
        attachments: Vec<(String, String, String, u32)>,
        /// What a save wrote: its byte count and its warning bits.
        saved: Option<(u64, u32)>,
        /// What a verdict changes: *always allow*, and whether to open the body again.
        reconsidered: Option<(u8, u8)>,
    }

    /// The answers one test's requests were given — the callbacks' context, per test.
    #[derive(Default)]
    struct Heard(std::sync::Mutex<Vec<Answer>>);

    impl Heard {
        fn context(&'static self) -> *mut c_void {
            core::ptr::from_ref(self).cast_mut().cast()
        }

        fn push(context: *mut c_void, answer: Answer) {
            // SAFETY: the context is a test's leaked `Heard`, which outlives the layer.
            let heard = unsafe { &*context.cast::<Self>() };
            heard.0.lock().expect("heard").push(answer);
        }

        /// The answer to `ticket`, once the worker has done what it was handed — bounded, so a
        /// request nobody answers fails the test rather than hanging it.
        fn answer(&self, app: *mut SiftApp, ticket: u64) -> Answer {
            settle(app);
            self.take(ticket)
                .unwrap_or_else(|| panic!("ticket {ticket} was never answered"))
        }

        fn take(&self, ticket: u64) -> Option<Answer> {
            let mut heard = self.0.lock().expect("heard");
            let at = heard.iter().position(|a| a.ticket == ticket)?;
            Some(heard.remove(at))
        }

        fn count(&self) -> usize {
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

    extern "C" fn heard_verdict(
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
            (r.may_always_allow, r.permits_more)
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
        assert_eq!(answer.reconsidered, Some((0, 0)));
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

    fn ask_save(app: *mut SiftApp, plan: u64, heard: &'static Heard) -> (SiftStatus, u64) {
        let mut ticket = 0;
        let status = unsafe {
            sift_request_attachment_save(app, plan, heard_save, heard.context(), &raw mut ticket)
        };
        (status, ticket)
    }

    /// Run `work` on a thread that is not the shell's loop — where a job runs — and wait for
    /// it. A test drives a job's steps by hand, and #262's guard fails any provider round
    /// trip made on the thread that initialized the layer.
    fn as_a_job<R: Send>(work: impl FnOnce() -> R + Send) -> R {
        std::thread::scope(|scope| scope.spawn(work).join().expect("the job's thread"))
    }

    /// What one flush was answered with.
    #[derive(Debug, Clone, Copy)]
    struct FlushHeard {
        ticket: u64,
        status: SiftStatus,
        flush: Option<SiftFlush>,
    }

    #[derive(Default)]
    struct Flushes(std::sync::Mutex<Vec<FlushHeard>>);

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

    fn ask_flush(app: *mut SiftApp, name: &str, flushes: &'static Flushes) -> u64 {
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
        fn take(&self, ticket: u64) -> Option<FlushHeard> {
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

    fn ask_document(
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

    fn ask_source(app: *mut SiftApp, message: SiftId, heard: &'static Heard) -> u64 {
        let mut ticket = 0;
        assert_eq!(
            unsafe {
                sift_request_source(app, message, heard_source, heard.context(), &raw mut ticket)
            },
            SiftStatus::Ok
        );
        ticket
    }

    fn ask_attachments(app: *mut SiftApp, message: SiftId, heard: &'static Heard) -> u64 {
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

        let light = text(open_as(app, message, 0, 0).html);
        let light_raised = text(open_as(app, message, 0, 1).html);
        let ordinary = text(open_as(app, message, 1, 0).html);
        let raised = text(open_as(app, message, 1, 1).html);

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

    fn text(s: SiftStr<'_>) -> String {
        // SAFETY: every call site reads a value whose document or listing is still open,
        // which is the liveness half the accessor cannot check for itself.
        unsafe { s.as_str() }.unwrap_or_default().to_owned()
    }

    #[test]
    fn a_documents_counts_distinguish_all_withheld_from_some_withheld() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);

        assert!(
            document.fetching_positions > 0,
            "there is something to refuse"
        );
        assert_eq!(
            document.fetching_positions, document.blocked,
            "with no window open no filter engine is held, and an absent authority denies every one"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn the_withheld_disclosure_names_the_shed_rather_than_a_rule_that_never_ran() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);
        let token = text(document.token);

        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_document_withheld(app, token.as_ptr(), token.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        assert_eq!(rows.len(), document.blocked as usize);

        // SAFETY: the document is open.
        let row = &unsafe { rows.as_slice() }[0];
        assert_eq!(text(row.element), "img");
        assert_eq!(text(row.attribute), "src");
        assert!(text(row.displayed).contains("beacon.tracker.test"));
        assert!(
            text(row.rule).contains("no filter list is loaded"),
            "a user who believes a rule matched believes in a protection that is absent"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The control is **absent** rather than disabled. An allowance keyed on nothing applies
    /// to every sender, which is the opposite of what the button says it does.
    #[test]
    fn the_durable_allowance_is_not_offered_when_there_is_nothing_to_key_it_on() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        assert_eq!(open(app, message).may_always_allow, 0);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-8's *load once*, on the boundary.
    ///
    /// The bar's two buttons were assigned to nothing in the macOS shell — `onLoadOnce` and
    /// `onAlwaysAllow` were declared and never set — and there was no entry point to assign
    /// them to: the broker could allow an origin and nothing across the boundary could ask it
    /// to.
    ///
    /// **What this asserts is the crossing, not the semantics.** A document's `blocked` count
    /// once came from the filter engine's verdicts and never consulted the allowance state, so
    /// a test written against it passed whether `once` meant once, forever, or nothing — which
    /// is exactly what an earlier version of this test did. That `once` is scoped to one
    /// document, that a durable allowance carries to the next one, and that a spoof inherits
    /// neither, are asserted in `sift-broker`, at the layer that decides them.
    #[test]
    fn the_consent_call_crosses_for_a_live_document() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);
        let token = text(document.token);

        assert_eq!(
            unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 0) },
            SiftStatus::Ok,
            "the open document could not be allowed to load"
        );
        // Idempotent: the button can be pressed twice, and the second press must not fail.
        assert_eq!(
            unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 0) },
            SiftStatus::Ok
        );

        let _ = unsafe { sift_shutdown(app) };
    }

    /// A durable allowance keyed on nothing would apply to every sender, so it must refuse
    /// rather than key on a placeholder. The interface is told this before the button is
    /// drawn — `may_always_allow` — and this is the boundary refusing anyway, because a shell
    /// that offered it regardless must not be able to make it happen.
    #[test]
    fn a_durable_allowance_is_refused_where_nothing_authenticated_the_sender() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);
        assert_eq!(document.may_always_allow, 0, "the fixture changed");
        let token = text(document.token);

        assert_eq!(
            unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 1) },
            SiftStatus::Failed,
            "an allowance was keyed on a sender nothing authenticated"
        );

        let _ = unsafe { sift_shutdown(app) };
    }

    /// A token the layer never minted, or one already revoked, is a failure rather than a
    /// silent success — the shell would otherwise report that content was allowed and show a
    /// document that still blocks it.
    /// A fabricated address is answered — unavailable, with no stream — rather than failing
    /// the call or handing out something to read.
    #[test]
    fn a_fabricated_address_opens_no_stream() {
        let app = start(run_inline, ignored_root());
        let url = "sift-resource://deadbeef/0";
        let mut answer = SiftResourceAnswer::BYTES;
        let mut stream = core::ptr::dangling_mut::<SiftResourceStream>();
        assert_eq!(
            unsafe {
                sift_resource_open(
                    app,
                    url.as_ptr(),
                    url.len(),
                    &raw mut answer,
                    &raw mut stream,
                )
            },
            SiftStatus::Ok
        );
        assert_eq!(answer, SiftResourceAnswer::UNAVAILABLE);
        assert!(stream.is_null(), "a refused load was handed a stream");
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn a_stream_call_without_a_stream_fails_rather_than_dereferencing() {
        let mut mime = SiftStr::new("");
        let mut len = 0usize;
        let mut buf = [0u8; 4];
        unsafe {
            assert_eq!(
                sift_resource_begin(core::ptr::null_mut(), &raw mut mime),
                SiftStatus::Failed
            );
            assert_eq!(
                sift_resource_read(
                    core::ptr::null_mut(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len
                ),
                SiftStatus::Failed
            );
            assert_eq!(sift_resource_close(core::ptr::null_mut()), SiftStatus::Ok);
            let url = "x";
            let mut answer = SiftResourceAnswer::BYTES;
            assert_eq!(
                sift_resource_open(
                    core::ptr::null_mut(),
                    url.as_ptr(),
                    url.len(),
                    &raw mut answer,
                    core::ptr::null_mut()
                ),
                SiftStatus::Failed
            );
        }
    }

    /// D-91: navigation cancels a load and answers it. A grant whose document was revoked
    /// before the fetch began fails at `begin` — before anything reaches the network — and
    /// every later read fails too, rather than reading from a load that was never made.
    #[test]
    fn a_stream_whose_document_went_fails_before_it_fetches() {
        use sift_block::origin::{Authentication, Infrastructure, Origin};
        let mut broker = sift_broker::broker::Broker::new();
        let token = broker.open_document(
            Origin::derive(&Authentication {
                signing_domain: Some("sender.test".to_owned()),
                ..Authentication::default()
            }),
            vec![sift_broker::broker::Position {
                url: "https://cdn.sender.test/x.png".to_owned(),
                declared_length: None,
                declared_width: Some(600),
                declared_height: Some(400),
                declared_pixels: None,
                style: None,
                alt: Some("an image".to_owned()),
                in_zero_height_container: false,
                request_type: "image".to_owned(),
            }],
        );
        assert!(broker.allow_once(token.as_str()));
        let grant = broker
            .grant(
                &sift_broker::broker::Request {
                    url: sift_broker::token::Address {
                        token: token.clone(),
                        position: 0,
                    }
                    .to_url(),
                    transferred_length: None,
                },
                &sift_block::engine::Authority::Loaded(Box::new(
                    sift_block::engine::Blocker::from_rules(&[]),
                )),
                &Infrastructure::default(),
            )
            .expect("allowed");
        assert!(broker.revoke(&token));

        let stream = Box::into_raw(Box::new(Fetching::Granted(grant))).cast::<SiftResourceStream>();
        let mut mime = SiftStr::new("");
        let mut len = 0usize;
        let mut buf = [0u8; 4];
        unsafe {
            assert_eq!(
                sift_resource_begin(stream, &raw mut mime),
                SiftStatus::Failed
            );
            assert_eq!(
                sift_resource_read(stream, buf.as_mut_ptr(), buf.len(), &raw mut len),
                SiftStatus::Failed
            );
            assert_eq!(sift_resource_close(stream), SiftStatus::Ok);
        }
    }

    #[test]
    fn the_concurrency_a_shell_is_told_is_the_registered_bound() {
        assert_eq!(
            u64::from(sift_resource_concurrency()),
            sift_foundation::limits::L29_DOC_CONCURRENCY
        );
    }

    #[test]
    fn allowing_an_unknown_token_fails() {
        let app = start(run_inline, ignored_root());
        let bogus = "not-a-token";
        assert_eq!(
            unsafe { sift_allow_remote_content(app, bogus.as_ptr(), bogus.len(), 0) },
            SiftStatus::Failed
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// D-93, on the boundary. The governor was a complete tier machine with hysteresis that
    /// **no crate depended on**, so the operating system's pressure signal had nowhere to
    /// arrive and L3 destroyed nothing, ever.
    #[test]
    fn critical_pressure_reaches_l3_and_destroys_every_window() {
        use std::sync::atomic::Ordering;
        ephemeral();
        DESTROYED_BY_CRITICAL.store(0, Ordering::SeqCst);

        let mut app: *mut SiftApp = core::ptr::null_mut();
        let mut callbacks = callbacks();
        callbacks.destroy_every_window = count_destroy_critical;
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );

        let mut tier = 0u32;
        assert_eq!(
            unsafe { sift_memory_pressure(app, 0, &raw mut tier) },
            SiftStatus::Ok
        );
        assert_eq!(tier, 0, "normal pressure moved off L0");
        assert_eq!(
            DESTROYED_BY_CRITICAL.load(Ordering::SeqCst),
            0,
            "windows were destroyed with no pressure at all"
        );

        assert_eq!(
            unsafe { sift_memory_pressure(app, 2, &raw mut tier) },
            SiftStatus::Ok
        );
        assert_eq!(tier, 3, "critical pressure did not reach L3");
        assert_eq!(
            DESTROYED_BY_CRITICAL.load(Ordering::SeqCst),
            1,
            "L3 did not destroy every window, which is the whole of what L3 is"
        );

        let _ = unsafe { sift_shutdown(app) };
    }

    /// A level the enumeration does not name is *more* pressure, not less. A platform that
    /// grows one must not be able to make Sift do nothing by naming it.
    #[test]
    fn an_unrecognised_pressure_level_is_treated_as_critical() {
        use std::sync::atomic::Ordering;
        ephemeral();
        DESTROYED_BY_UNKNOWN.store(0, Ordering::SeqCst);

        let mut app: *mut SiftApp = core::ptr::null_mut();
        let mut callbacks = callbacks();
        callbacks.destroy_every_window = count_destroy_unknown;
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );

        let mut tier = 0u32;
        let _ = unsafe { sift_memory_pressure(app, 99, &raw mut tier) };
        assert_eq!(tier, 3);
        assert_eq!(DESTROYED_BY_UNKNOWN.load(Ordering::SeqCst), 1);

        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn a_link_crosses_with_its_wrapper_and_its_real_destination() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);
        let token = text(document.token);

        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_document_links(app, token.as_ptr(), token.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        assert_eq!(rows.len(), document.links as usize);
        // SAFETY: the document is open.
        let links = unsafe { rows.as_slice() };

        let wrapped = links
            .iter()
            .find(|l| !l.wrapper.is_null())
            .expect("the wrapped link");
        assert_eq!(text(wrapped.target), "https://example.test/offer");
        assert!(text(wrapped.wrapper).contains("click.tracker.test"));

        // The falsifier: a wrapper carrying nothing recoverable stays unresolved. A Sift that
        // resolved wrappers by *fetching* them would resolve this one too.
        let opaque = links
            .iter()
            .find(|l| text(l.target).contains("/x/9f2c41"))
            .expect("the opaque wrapper");
        assert!(
            opaque.wrapper.is_null(),
            "it claims to have unwrapped nothing"
        );

        // A punycode label is marked rather than rendered: a user cannot compare two strings
        // they are only shown one of.
        let homograph = links
            .iter()
            .find(|l| text(l.target).contains("xn--"))
            .expect("the homograph host");
        assert!(text(homograph.displayed).contains("[80ak6aa92e]"));
        let _ = unsafe { sift_shutdown(app) };
    }

    /// D-39's state crosses as an identifier and its scheme, never as words (D-56), and an
    /// opaque signature is never reported as encryption.
    #[test]
    fn a_sealed_message_crosses_as_its_state_and_scheme() {
        use sift_app::document::{Scheme, Sealed, Wrapper};
        let words = |scheme, wrapper| sealed_words(Some(Sealed { scheme, wrapper }));
        assert_eq!(sealed_words(None), (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN));
        assert_eq!(
            words(Scheme::Smime, Wrapper::Encrypted),
            (SIFT_SEALED_ENCRYPTED, SIFT_SCHEME_SMIME)
        );
        assert_eq!(
            words(Scheme::Smime, Wrapper::OpaqueSigned),
            (SIFT_SEALED_SIGNED, SIFT_SCHEME_SMIME)
        );
        assert_eq!(
            words(Scheme::OpenPgp, Wrapper::Encrypted),
            (SIFT_SEALED_ENCRYPTED, SIFT_SCHEME_OPENPGP)
        );
    }

    /// FR-42. Shown, reported as needing a mail handler, and never sent — nothing on this
    /// boundary can be made to issue the request.
    #[test]
    fn the_unsubscribe_destination_crosses_and_says_it_needs_a_mail_handler() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let document = open(app, message);
        assert_eq!(document.has_unsubscribe, 1);
        // A readable message says so, rather than leaving the field as the caller set it.
        assert_eq!(
            (document.sealed, document.scheme),
            (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN)
        );
        let token = text(document.token);

        let mut link = SiftLink {
            displayed: SiftStr::null(),
            target: SiftStr::null(),
            wrapper: SiftStr::null(),
            needs_a_mail_handler: 0,
        };
        assert_eq!(
            unsafe { sift_document_unsubscribe(app, token.as_ptr(), token.len(), &raw mut link) },
            SiftStatus::Ok
        );
        assert!(text(link.target).starts_with("mailto:"));
        assert_eq!(link.needs_a_mail_handler, 1);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The rows borrow from the document, and closing it is what tells the shell to stop
    /// reading them. A read after the close must fail rather than hand back a dangling slice.
    #[test]
    fn closing_a_document_takes_its_rows_with_it() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let token = text(open(app, message).token);

        assert_eq!(
            unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
            SiftStatus::Ok
        );
        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_document_withheld(app, token.as_ptr(), token.len(), &raw mut rows) },
            SiftStatus::Failed
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-10's three sources, and the one a type check never sees. The declared type is
    /// `application/pdf`, the name renders `invoice.pdf`, and the extension the platform acts
    /// on is `.exe`.
    #[test]
    fn an_attachment_crosses_with_the_warning_a_type_check_would_have_missed() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);

        let heard: &'static Heard = Box::leak(Box::default());
        let ticket = ask_attachments(app, message, heard);
        let listed = heard.answer(app, ticket);
        assert_eq!(listed.status, SiftStatus::Ok);
        assert_eq!(listed.attachments.len(), 1);
        let (media_type, file_name, display_name, warning) = &listed.attachments[0];

        assert_eq!(media_type, "application/pdf");
        assert_eq!(file_name, "invoicefdp.exe");
        assert!(
            !file_name.contains('\u{202E}'),
            "the override is gone from the name a save would use"
        );
        assert!(
            display_name.contains('\u{202E}'),
            "and is *kept* in the display name, which NFR-54 isolates rather than strips"
        );
        assert_ne!(warning & SIFT_WARN_EXTENSION, 0);
        assert_ne!(warning & SIFT_WARN_DISAGREES, 0);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// Plan a save of `part` of `message` into `directory`, as the bar does once the person
    /// chose one.
    fn plan_save(
        app: *mut SiftApp,
        message: SiftId,
        part: &str,
        directory: &str,
    ) -> (SiftStatus, SiftSavePlan<'static>) {
        let mut plan = SiftSavePlan {
            plan: 0,
            final_path: SiftStr::null(),
            renamed: 0,
            declared_size: 0,
        };
        let status = unsafe {
            sift_plan_attachment_save(
                app,
                message,
                part.as_ptr(),
                part.len(),
                directory.as_ptr(),
                directory.len(),
                &raw mut plan,
            )
        };
        (status, plan)
    }

    /// NFR-53: the exact final path is resolved and shown **before** the write, and the write
    /// takes the plan rather than a path — so what is written is what was shown.
    ///
    /// #262: the plan is read from the open document's structure and asks no provider, and
    /// the write is **asked, not made** — the call returns a ticket, the fetch and the write
    /// happen on the worker (a round trip on this thread, the shell's loop, would fail the
    /// guard), and the answer arrives through the callback.
    #[test]
    fn planning_a_save_writes_nothing_and_naming_the_plan_is_what_writes() {
        let directory = scratch();
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let part = "2";
        let path = directory.to_str().expect("utf-8");

        // Nothing open, so no structure in hand, and no provider is asked for one.
        assert_eq!(plan_save(app, message, part, path).0, SiftStatus::Failed);

        let _document = open(app, message);
        let (status, plan) = plan_save(app, message, part, path);
        assert_eq!(status, SiftStatus::Ok);
        let shown = text(plan.final_path);
        assert!(shown.ends_with("invoicefdp.exe"), "{shown}");
        assert_eq!(plan.renamed, 1, "the name was derived, and it says so");
        assert_eq!(
            std::fs::read_dir(&*directory).expect("readable").count(),
            0,
            "planning wrote a file"
        );

        let heard: &'static Heard = Box::leak(Box::default());
        let (status, ticket) = ask_save(app, plan.plan, heard);
        assert_eq!(status, SiftStatus::Ok);
        let saved = heard.answer(app, ticket);
        assert_eq!(saved.status, SiftStatus::Ok);
        let (written, warning) = saved.saved.expect("an outcome with Ok");
        assert_eq!(
            std::fs::read(std::path::Path::new(&shown))
                .expect("written")
                .get(..2),
            Some(b"MZ".as_slice()),
            "written to exactly the path that was shown"
        );
        assert!(written > 0);
        // The content is the fourth source, and it only exists once the bytes are here.
        assert_ne!(warning & SIFT_WARN_DECLARED, 0);

        // The plan is consumed: one plan writes one file, so a repeat cannot overwrite it.
        assert_eq!(ask_save(app, plan.plan, heard).0, SiftStatus::Failed);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-34's queue, across the boundary — and the sentence a person opens the runtime panel
    /// to read: everything is `Pending`, so nothing has been sent.
    #[test]
    fn the_queue_shows_a_watched_accounts_triage_as_recorded_and_unsent() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let _ = unsafe { sift_select(app, &raw const message, 1) };
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

        let name = "mail";
        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_queue(app, name.as_ptr(), name.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        assert_eq!(rows.len(), 1);
        // SAFETY: the table is held by the layer until the next call.
        let row = &unsafe { rows.as_slice() }[0];
        assert_eq!(text(row.intent), "archive");
        assert_eq!(
            text(row.state),
            "Pending",
            "an account that is only watched must show nothing as issued"
        );
        assert_eq!(row.message, message);
        let _ = unsafe { sift_shutdown(app) };
    }

    /// D-24's attribution is a tagging allocator, so the numbers do not add up to the process
    /// total — and reporting them as though they did would paper over exactly the gap the
    /// tagging exists to measure.
    #[test]
    fn memory_is_reported_per_subsystem_and_the_total_is_reported_beside_it() {
        let app = start(drop_it, ignored_root());
        let mut rows = SiftRows::empty();
        assert_eq!(unsafe { sift_memory(app, &raw mut rows) }, SiftStatus::Ok);
        // SAFETY: the table is held by the layer.
        let listed = unsafe { rows.as_slice() };
        assert_eq!(listed.len(), sift_subsystem::Subsystem::ALL.len() + 1);
        assert_eq!(text(listed[listed.len() - 1].name), "attributed");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-9 and D-126: the raw view crosses as the message's own source, verbatim — the
    /// script and the tracking address included, because it is inert text a shell draws
    /// natively — with no document open, and a refusal empties what the layer held.
    #[test]
    fn the_raw_source_crosses_as_the_messages_own_text_by_message() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);

        let heard: &'static Heard = Box::leak(Box::default());
        let ticket = ask_source(app, message, heard);
        let answered = heard.answer(app, ticket);
        assert_eq!(answered.status, SiftStatus::Ok);
        let read = answered.source.expect("a source");
        assert!(read.contains("Message-ID: <"), "{read:?}");
        assert!(
            read.contains("<script>"),
            "the source is verbatim: {read:?}"
        );
        assert!(read.contains("https://tracker.test/"), "{read:?}");

        // A message nobody holds is refused, and with no source.
        let ticket = ask_source(app, SiftId::from_u128(7), heard);
        let refused = heard.answer(app, ticket);
        assert_eq!(refused.status, SiftStatus::Failed);
        assert!(refused.source.is_none(), "a refusal carried a source");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-9: the plain-text view crosses as the sanitized tree's text — the words a reader
    /// sees, and none of the markup, script or addresses the sender wrote around them — and
    /// goes with the document when it closes.
    #[test]
    fn the_plain_text_view_crosses_as_the_sanitized_text_of_an_open_document() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let token = text(open(app, message).token);

        let mut plain = SiftStr::null();
        assert_eq!(
            unsafe { sift_document_text(app, token.as_ptr(), token.len(), &raw mut plain) },
            SiftStatus::Ok
        );
        let read = text(plain);
        assert!(!read.trim().is_empty(), "the view is empty: {read:?}");
        assert!(read.contains("Your statement is ready."), "{read:?}");
        // Inert: the markup is gone, not escaped, so there is nothing for a view to parse.
        for markup in ["<", "href", "http", "script"] {
            assert!(!read.contains(markup), "`{markup}` survived into {read:?}");
        }

        assert_eq!(
            unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
            SiftStatus::Ok
        );
        assert_ne!(
            unsafe { sift_document_text(app, token.as_ptr(), token.len(), &raw mut plain) },
            SiftStatus::Ok,
            "a closed document's text must not be readable"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-33 item 1: which stages ran, for a message that is open.
    #[test]
    fn the_debug_view_can_read_which_stages_ran_over_an_open_document() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let token = text(open(app, message).token);

        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_document_stages(app, token.as_ptr(), token.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        // SAFETY: the document is open.
        let stages: Vec<String> = unsafe { rows.as_slice() }
            .iter()
            .map(|s| text(*s))
            .collect();
        assert!(stages.contains(&"sanitize".to_owned()), "{stages:?}");
        assert!(stages.contains(&"filter".to_owned()), "{stages:?}");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-20's operators, executed, with the two things a shell must show beside the results.
    #[test]
    fn a_search_carries_how_it_was_read_and_what_it_could_not_answer() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);

        let query = "from:someone has:attachment";
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
        };
        assert_eq!(
            unsafe {
                sift_search(
                    app,
                    query.as_ptr(),
                    query.len(),
                    SiftId::from_u128(0),
                    0,
                    50,
                    &raw mut found,
                )
            },
            SiftStatus::Ok
        );

        let read = text(found.interpretation);
        assert!(read.contains("from: someone"), "{read}");
        assert!(read.contains("with an attachment"), "{read}");

        // The caveat is the point. Without it, "no results" and "that filter was never
        // evaluated" are the same sentence to a user.
        let caveats = text(found.caveats);
        assert!(
            caveats.contains("has:attachment"),
            "an unevaluated filter said nothing about itself: {caveats:?}"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// A typo that looks like an operator is read as text, and **says so**. `form:alice` is a
    /// plausible mistake for `from:alice`, and the two produce very different result sets.
    #[test]
    fn an_operator_this_build_does_not_know_is_read_as_text_and_reported_as_such() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let query = "form:alice";
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
        };
        let _ = unsafe {
            sift_search(
                app,
                query.as_ptr(),
                query.len(),
                SiftId::from_u128(0),
                0,
                50,
                &raw mut found,
            )
        };
        let read = text(found.interpretation);
        assert!(read.contains("read as text, not as an operator"), "{read}");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-21's count. This call is the local half and asks no provider; the count is how many
    /// accounts the server half would ask, so a shell knows there is a second half to run
    /// rather than inferring it from the absence of server results.
    #[test]
    fn a_search_says_how_many_providers_its_server_half_would_ask() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let query = "receipt";
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
        };
        let _ = unsafe {
            sift_search(
                app,
                query.as_ptr(),
                query.len(),
                SiftId::from_u128(0),
                0,
                50,
                &raw mut found,
            )
        };
        assert_eq!(
            found.delegable_accounts, 1,
            "the replayed account's provider searches text, and was not counted"
        );
        assert!(!found.rows.is_empty(), "the local search found nothing");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// One server-half delivery, copied out of the callback the way a shell copies it.
    #[derive(Debug)]
    struct Answered {
        generation: u64,
        status: SiftStatus,
        sources: Vec<u32>,
        rows: usize,
        caveats: String,
        delegable: u32,
        failed: u32,
    }

    type Answers = std::sync::Mutex<Vec<Answered>>;

    extern "C" fn record_answer(
        context: *mut c_void,
        generation: u64,
        status: SiftStatus,
        result: SiftSearch<'_>,
    ) {
        // SAFETY: every test hands a leaked `Answers` as the context.
        let answers = unsafe { &*(context as *const Answers) };
        answers.lock().expect("answers").push(Answered {
            generation,
            status,
            // SAFETY: valid for the callback, which is where it is read.
            sources: unsafe { result.sources.as_slice() }.to_vec(),
            rows: result.rows.len(),
            caveats: text(result.caveats),
            delegable: result.delegable_accounts,
            failed: result.failed_accounts,
        });
    }

    fn ask_server(app: *mut SiftApp, query: &str, answers: &'static Answers) -> u64 {
        ask_server_in(app, query, SiftId::from_u128(0), answers)
    }

    fn ask_server_in(
        app: *mut SiftApp,
        query: &str,
        account: SiftId,
        answers: &'static Answers,
    ) -> u64 {
        let mut generation = 0;
        assert_eq!(
            unsafe {
                sift_search_server(
                    app,
                    query.as_ptr(),
                    query.len(),
                    account,
                    0,
                    20,
                    record_answer,
                    core::ptr::from_ref(answers).cast_mut().cast(),
                    &raw mut generation,
                )
            },
            SiftStatus::Ok
        );
        generation
    }

    /// FR-21 through the boundary: a word only in a body nobody opened is found by the
    /// provider, on the worker, and the row says so.
    #[test]
    fn the_server_half_runs_on_the_worker_and_labels_what_only_the_provider_found() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let answers: &'static Answers = Box::leak(Box::default());

        let generation = ask_server(app, "quokka", answers);
        settle(app);

        let answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1, "{answers:?}");
        let answer = &answers[0];
        assert_eq!(answer.generation, generation);
        assert_eq!(answer.status, SiftStatus::Ok);
        assert_eq!(answer.sources.len(), answer.rows, "sources out of step");
        assert!(
            answer.sources.contains(&SIFT_SOURCE_SERVER),
            "nothing was labelled as the server's: {answer:?}"
        );
        assert_eq!(answer.delegable, 0, "the second half asked to be run again");
        assert_eq!(
            answer.failed, 0,
            "a server that answered was counted as failing"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// A provider with no answer is counted, so a shell can offer to ask again without
    /// reading the caveat's sentence for it.
    #[test]
    fn a_server_that_did_not_answer_is_counted_for_the_shell_to_offer_again() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let answers: &'static Answers = Box::leak(Box::default());

        let _ = ask_server(app, "receipt", answers);
        settle(app);

        let answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(answers[0].status, SiftStatus::Ok, "{answers:?}");
        assert_eq!(answers[0].failed, 1, "{answers:?}");
        assert!(
            answers[0].caveats.contains("did not complete"),
            "{answers:?}"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// FR-20's vocabulary crosses as the grammar's own words, and every one the shell is
    /// offered is one the search reads as an operator.
    #[test]
    fn the_vocabulary_is_the_grammar_and_offers_only_what_parses() {
        let app = start(run_inline, ignored_root());
        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_query_operators(app, &raw mut rows) },
            SiftStatus::Ok
        );
        let listed: Vec<(String, u32, String, u8)> = unsafe { rows.as_slice() }
            .iter()
            .map(|o| (text(o.name), o.values, text(o.choices), o.canonical))
            .collect();
        let find = |name: &str| listed.iter().find(|o| o.0 == name).cloned().unwrap();
        assert_eq!(find("from").1, SIFT_QUERY_VALUES_TEXT);
        assert_eq!(
            find("is"),
            (
                "is".into(),
                SIFT_QUERY_VALUES_ONE_OF,
                "unread\nread".into(),
                1
            )
        );
        assert_eq!(find("has").2, "attachment");
        assert_eq!(find("in").1, SIFT_QUERY_VALUES_FOLDER);
        assert_eq!(find("before").1, SIFT_QUERY_VALUES_DATE);
        assert_eq!(find("sender").3, 0, "an alias was offered as a name");

        for (name, values, choices, _) in &listed {
            let samples: Vec<String> = match *values {
                SIFT_QUERY_VALUES_ONE_OF => choices.lines().map(str::to_owned).collect(),
                SIFT_QUERY_VALUES_DATE => vec!["2026-01-01".into()],
                _ => vec!["x".into()],
            };
            for value in samples {
                let query = format!("{name}:{value}");
                let mut read = SiftRows::empty();
                assert_eq!(
                    unsafe { sift_check_query(app, query.as_ptr(), query.len(), &raw mut read) },
                    SiftStatus::Ok
                );
                let read = unsafe { read.as_slice() };
                assert_eq!(read.len(), 1, "{query}");
                assert_eq!(read[0].reading, SIFT_TOKEN_OPERATOR, "{query}");
            }
        }
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The check says where each token is and how it will be read, so a typo can be named
    /// beside the field before anything is run.
    #[test]
    fn a_checked_query_names_its_typos_where_they_are() {
        let app = start(run_inline, ignored_root());
        let query = "form:alice is:flagged invoice";
        let mut rows = SiftRows::empty();
        assert_eq!(
            unsafe { sift_check_query(app, query.as_ptr(), query.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        let read: Vec<(&str, u32, String)> = unsafe { rows.as_slice() }
            .iter()
            .map(|t| {
                (
                    &query[t.start..t.start + t.len],
                    t.reading,
                    text(t.suggestion),
                )
            })
            .collect();
        assert_eq!(
            read,
            vec![
                ("form:alice", SIFT_TOKEN_UNKNOWN_OPERATOR, "from".to_owned()),
                ("is:flagged", SIFT_TOKEN_UNACCEPTED_VALUE, String::new()),
                ("invoice", SIFT_TOKEN_TEXT, String::new()),
            ]
        );

        // Not UTF-8 is refused rather than guessed at.
        let bad = [0xFF_u8, 0xFE];
        assert_ne!(
            unsafe { sift_check_query(app, bad.as_ptr(), bad.len(), &raw mut rows) },
            SiftStatus::Ok
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// Typing: a newer search makes an older server answer stale, and a stale answer is never
    /// delivered — it would replace fresher rows with an older query's.
    #[test]
    fn a_newer_search_supersedes_an_older_server_answer() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let answers: &'static Answers = Box::leak(Box::default());
        let layer = unsafe { layer(app) }.expect("a live layer");

        // The worker cannot finish while the session is held, so both requests are made
        // before either answer exists, whichever of them the worker has already taken.
        let held = layer.session.lock().expect("session");
        let first = ask_server(app, "quokka", answers);
        let second = ask_server(app, "quokka", answers);
        drop(held);
        settle(app);

        let got: Vec<u64> = answers
            .lock()
            .expect("answers")
            .iter()
            .map(|a| a.generation)
            .collect();
        assert!(!got.contains(&first), "a superseded answer was delivered");
        assert_eq!(got, vec![second]);

        // And a cancellation leaves nothing to deliver at all.
        answers.lock().expect("answers").clear();
        let held = layer.session.lock().expect("session");
        let _ = ask_server(app, "quokka", answers);
        assert_eq!(unsafe { sift_cancel_search(app) }, SiftStatus::Ok);
        drop(held);
        settle(app);
        assert!(answers.lock().expect("answers").is_empty());
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The hops a layer posted to the shell's loop, held until the test runs them — a main
    /// loop the test turns by hand, so the worker's answer can exist before it is delivered.
    type Posted = std::sync::Mutex<Vec<(crate::layer::SiftRun, u64)>>;

    extern "C" fn hold_post(context: *mut c_void, run: crate::layer::SiftRun, ticket: u64) {
        // SAFETY: the context is the test's own leaked `Posted`, which outlives the layer.
        let posted = unsafe { &*context.cast::<Posted>() };
        posted.lock().expect("posted").push((run, ticket));
    }

    /// Turn the hand-driven loop once: run every hop posted so far, on this thread.
    fn run_posted(posted: &Posted) {
        let due = std::mem::take(&mut *posted.lock().expect("posted"));
        for (run, ticket) in due {
            run(ticket);
        }
    }

    fn start_holding(posted: &'static Posted) -> *mut SiftApp {
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: hold_post,
            schedule_context: core::ptr::from_ref(posted).cast_mut().cast(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks(), init, &raw mut app) },
            SiftStatus::Ok
        );
        app
    }

    /// Typing after the server half was asked: the next keystroke's local search makes the
    /// server's answer stale even once the worker has it, so it never replaces those rows.
    #[test]
    fn a_local_search_after_the_server_half_drops_its_answer() {
        let posted: &'static Posted = Box::leak(Box::default());
        let app = start_holding(posted);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        sync_and_settle(app, name);
        run_posted(posted);
        let answers: &'static Answers = Box::leak(Box::default());

        // The control: with nothing typed in between, the answer is delivered.
        let delivered = ask_server(app, "quokka", answers);
        settle(app);
        run_posted(posted);
        let got: Vec<u64> = answers
            .lock()
            .expect("answers")
            .iter()
            .map(|a| a.generation)
            .collect();
        assert_eq!(got, vec![delivered]);
        answers.lock().expect("answers").clear();

        // The worker has answered and the hop is waiting on the loop when the local search
        // is made; the loop turns only after it.
        let _ = ask_server(app, "quokka", answers);
        settle(app);
        let query = "quokka";
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
        };
        assert_eq!(
            unsafe {
                sift_search(
                    app,
                    query.as_ptr(),
                    query.len(),
                    SiftId::from_u128(0),
                    0,
                    20,
                    &raw mut found,
                )
            },
            SiftStatus::Ok
        );
        run_posted(posted);
        assert!(
            answers.lock().expect("answers").is_empty(),
            "a server answer replaced a fresher local search"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// The failure delivery: a server half scoped to an account that no longer exists
    /// answers `Failed` with an empty result, so the shell keeps the local rows it shows.
    #[test]
    fn a_server_half_for_an_account_that_is_gone_answers_failed_and_empty() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let answers: &'static Answers = Box::leak(Box::default());

        let generation = ask_server_in(app, "quokka", SiftId::from_u128(0xdead_beef), answers);
        settle(app);

        let answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1, "{answers:?}");
        let answer = &answers[0];
        assert_eq!(answer.generation, generation);
        assert_eq!(answer.status, SiftStatus::Failed);
        assert_eq!(answer.rows, 0, "a failed answer carried rows");
        assert!(answer.sources.is_empty(), "a failed answer carried sources");
        let _ = unsafe { sift_shutdown(app) };
    }

    fn report_network(app: *mut SiftApp, reachability: u32, link: u32, metered: u32) -> SiftStatus {
        unsafe {
            sift_set_network_conditions(
                app,
                SiftNetworkConditions {
                    reachability,
                    link,
                    metered,
                    constrained: 0,
                    network_identity: SiftStr::new(""),
                },
            )
        }
    }

    fn tier(app: *mut SiftApp) -> u32 {
        let mut tier = u32::MAX;
        assert_eq!(
            unsafe { sift_network_tier(app, &raw mut tier) },
            SiftStatus::Ok
        );
        tier
    }

    /// D-14 reaches the application: until a shell reports, NFR-30's Conservative; after, the
    /// tier D-58's table resolves — and with no path the server half is skipped with a caveat
    /// rather than attempted.
    #[test]
    fn the_reported_network_decides_the_tier_and_offline_skips_the_server_half() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);

        assert_eq!(
            report_network(app, SIFT_REACH_ONLINE, SIFT_LINK_WIRED, SIFT_METERED_NO),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
        // An ordinal the layer does not know is refused, and the tier stands.
        assert_eq!(
            report_network(app, 99, SIFT_LINK_WIRED, SIFT_METERED_NO),
            SiftStatus::Failed
        );
        assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);

        assert_eq!(
            report_network(
                app,
                SIFT_REACH_OFFLINE,
                SIFT_LINK_UNKNOWN,
                SIFT_METERED_UNKNOWN
            ),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_OFFLINE_NO_PATH);

        let query = "quokka";
        let mut found = SiftSearch {
            rows: SiftRows::empty(),
            interpretation: SiftStr::null(),
            caveats: SiftStr::null(),
            delegable_accounts: 0,
            sources: SiftRows::empty(),
            failed_accounts: 0,
        };
        assert_eq!(
            unsafe {
                sift_search(
                    app,
                    query.as_ptr(),
                    query.len(),
                    SiftId::from_u128(0),
                    0,
                    20,
                    &raw mut found,
                )
            },
            SiftStatus::Ok
        );
        assert_eq!(
            found.delegable_accounts, 0,
            "the shell was sent to ask offline"
        );
        let caveats = text(found.caveats);
        assert!(
            caveats.contains("was not searched on its server")
                && caveats.contains("no network connection"),
            "{caveats}"
        );

        // Asked anyway, the server half says the same and finds nothing new.
        let answers: &'static Answers = Box::leak(Box::default());
        let _ = ask_server(app, query, answers);
        settle(app);
        let answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1);
        assert!(!answers[0].sources.contains(&SIFT_SOURCE_SERVER));
        assert!(answers[0].caveats.contains("no network connection"));
        let _ = unsafe { sift_shutdown(app) };
    }

    fn report_identified(app: *mut SiftApp, reachability: u32, identity: &str) -> SiftStatus {
        unsafe {
            sift_set_network_conditions(
                app,
                SiftNetworkConditions {
                    reachability,
                    link: SIFT_LINK_WIFI,
                    metered: SIFT_METERED_UNKNOWN,
                    constrained: 0,
                    network_identity: SiftStr::new(identity),
                },
            )
        }
    }

    fn held_override(app: *mut SiftApp) -> u32 {
        let mut held = u32::MAX;
        assert_eq!(
            unsafe { sift_network_override(app, &raw mut held) },
            SiftStatus::Ok
        );
        held
    }

    /// FR-35 across the boundary: an identified network takes the user's tier over
    /// detection, another network does not, an unidentified one offers none, and no override
    /// lifts a missing path.
    #[test]
    fn a_networks_override_crosses_the_boundary_and_wins_only_where_it_should() {
        let app = start(run_inline, ignored_root());
        assert_eq!(
            held_override(app),
            SIFT_OVERRIDE_UNAVAILABLE,
            "nothing reported yet"
        );

        assert_eq!(
            report_identified(app, SIFT_REACH_ONLINE, ""),
            SiftStatus::Ok
        );
        assert_eq!(held_override(app), SIFT_OVERRIDE_UNAVAILABLE);
        assert_eq!(
            unsafe { sift_set_network_override(app, SIFT_TIER_UNRESTRICTED) },
            SiftStatus::Failed,
            "an answer was taken for a network nothing can recognise again"
        );

        assert_eq!(
            report_identified(app, SIFT_REACH_ONLINE, "home"),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);
        assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);
        for refused in [SIFT_TIER_PAUSED, SIFT_TIER_OFFLINE_NO_PATH, 99] {
            assert_eq!(
                unsafe { sift_set_network_override(app, refused) },
                SiftStatus::Failed,
                "{refused}"
            );
        }
        assert_eq!(
            unsafe { sift_set_network_override(app, SIFT_TIER_UNRESTRICTED) },
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
        assert_eq!(held_override(app), SIFT_TIER_UNRESTRICTED);

        assert_eq!(
            report_identified(app, SIFT_REACH_ONLINE, "café"),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE, "another network took it");
        assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);

        // NFR-38: the path is gone, whatever was said about the network.
        assert_eq!(
            report_identified(app, SIFT_REACH_OFFLINE, "home"),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_OFFLINE_NO_PATH);

        assert_eq!(
            report_identified(app, SIFT_REACH_ONLINE, "home"),
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
        assert_eq!(
            unsafe { sift_set_network_override(app, SIFT_OVERRIDE_NONE) },
            SiftStatus::Ok
        );
        assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);
        assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);
        let _ = unsafe { sift_shutdown(app) };
    }

    #[test]
    fn the_account_list_names_what_a_shell_must_name_to_reach_it() {
        let app = start(drop_it, ignored_root());
        let name = "mail";
        let mut id = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
            SiftStatus::Ok
        );

        let mut rows = SiftRows::<SiftAccount<'static>>::empty();
        assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
        let listed = unsafe { rows.as_slice() };
        assert_eq!(
            listed.len(),
            1,
            "one account was added and one should be listed"
        );

        let row = &listed[0];
        assert_eq!(unsafe { row.name.as_str() }, Some(name));
        assert_eq!(
            row.id.bytes, id.bytes,
            "the listed identity must be the one adding it handed back, or an observation \
             anchored on it would watch a different account"
        );
        assert_eq!(
            row.writes_enabled, 0,
            "an account is added watching and nothing else"
        );
        assert_eq!(row.held, 0, "nothing has been queued yet");

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn an_accounts_folders_cross_the_boundary_and_scope_what_takes_one() {
        // #196: sync discovered folders and nothing listed them back, so no shell could move
        // to one, step between them, or narrow a search to one.
        let app = start(drop_it, ignored_root());
        let name = "mail";
        let mut id = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
            SiftStatus::Ok
        );
        {
            let layer = unsafe { layer(app) }.expect("a layer");
            let mut session = layer.session.lock().expect("the session");
            let store = &session.app_mut().account(name).expect("open").store.store;
            for (folder, remote, role, display, retired) in [
                (1, "INBOX", Some("Inbox"), "Inbox", 0),
                (2, "Projects", None, "Projects", 0),
                (3, "Old", None, "Old", 1),
            ] {
                store
                    .execute(
                        "INSERT INTO folder (id, remote_id, special_use, display_name, watched,
                                             retired)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        (folder, remote, role, display, folder == 1, retired),
                    )
                    .expect("folder");
            }
        }

        let mut rows = SiftRows::<SiftFolder<'static>>::empty();
        assert_eq!(
            unsafe { sift_folders(app, id, &raw mut rows) },
            SiftStatus::Ok
        );
        let listed: Vec<(i64, String, String, u8)> = unsafe { rows.as_slice() }
            .iter()
            .map(|f| {
                (
                    f.id,
                    unsafe { f.name.as_str() }.unwrap_or_default().to_owned(),
                    unsafe { f.role.as_str() }.unwrap_or_default().to_owned(),
                    f.watched,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (1, "Inbox".to_owned(), "Inbox".to_owned(), 1),
                (2, "Projects".to_owned(), String::new(), 0),
            ],
            "the retired folder is listed, or a role or the watched flag did not cross"
        );

        // An account nobody added has no folders to list.
        let mut none = SiftRows::<SiftFolder<'static>>::empty();
        assert_ne!(
            unsafe { sift_folders(app, SiftId::from_u128(7), &raw mut none) },
            SiftStatus::Ok
        );

        // A folder scope needs the account it belongs to, and must be one of its folders.
        let query = "anything";
        let search = |account: SiftId, folder: i64| {
            let mut found = SiftSearch {
                rows: SiftRows::empty(),
                interpretation: SiftStr::null(),
                caveats: SiftStr::null(),
                delegable_accounts: 0,
                sources: SiftRows::empty(),
                failed_accounts: 0,
            };
            unsafe {
                sift_search(
                    app,
                    query.as_ptr(),
                    query.len(),
                    account,
                    folder,
                    20,
                    &raw mut found,
                )
            }
        };
        assert_eq!(search(id, 2), SiftStatus::Ok);
        assert_ne!(search(SiftId::from_u128(0), 2), SiftStatus::Ok);
        assert_ne!(
            search(id, 3),
            SiftStatus::Ok,
            "a retired folder is no scope"
        );
        let mut observation = SiftObservation::NONE;
        assert_ne!(
            unsafe {
                sift_observe_messages(
                    app,
                    SiftId::from_u128(0),
                    2,
                    50,
                    noop_rows,
                    core::ptr::null_mut(),
                    &raw mut observation,
                )
            },
            SiftStatus::Ok,
            "a folder under the unified anchor means nothing"
        );
        assert_eq!(
            unsafe {
                sift_observe_messages(
                    app,
                    id,
                    2,
                    50,
                    noop_rows,
                    core::ptr::null_mut(),
                    &raw mut observation,
                )
            },
            SiftStatus::Ok
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn a_sign_in_to_a_mailbox_already_configured_names_the_other_account() {
        let app = start(drop_it, ignored_root());
        let same = |label: &str| {
            let mut out = SiftStr::new("");
            let status =
                unsafe { sift_same_mailbox(app, label.as_ptr(), label.len(), &raw mut out) };
            (
                status,
                unsafe { out.as_str() }.unwrap_or_default().to_owned(),
            )
        };
        // Two sign-ins over the recorded corpus, whose profile names one mailbox — the path
        // `sift_request_authorization` takes once the token exchange is done. On a job's
        // thread, because adding one asks its provider for the mailbox's address.
        let layer = unsafe { layer(app) }.expect("a layer");
        as_a_job(|| {
            let mut session = layer.session.lock().expect("the session");
            // The kind the corpus is recorded from: the register's first.
            let kind = sift_app::authorize::offered(|_| true)
                .next()
                .expect("a kind")
                .kind;
            for name in ["work", "work again"] {
                session
                    .app_mut()
                    .add_provider_account(name, kind, sift_app::authorize::replayed())
                    .expect("added");
            }
        });
        assert_eq!(same("work again"), (SiftStatus::Ok, "work".to_owned()));

        // The recorded corpus added as itself is not a sign-in, and says nothing.
        let name = "fixtures";
        let mut id = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
            SiftStatus::Ok
        );
        assert_eq!(same("fixtures"), (SiftStatus::Ok, String::new()));
        assert_ne!(same("nobody").0, SiftStatus::Ok, "no such account");
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn an_account_that_was_never_added_is_not_listed() {
        let app = start(drop_it, ignored_root());
        let mut rows = SiftRows::<SiftAccount<'static>>::empty();
        assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
        assert_eq!(
            unsafe { rows.as_slice() }.len(),
            0,
            "the account-less state is what makes the add-account flow the right first screen"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// Every account the layer lists, copied out of the borrowed rows.
    fn listed(app: *mut SiftApp) -> Vec<(String, u128, u32, u32)> {
        let mut rows = SiftRows::<SiftAccount<'static>>::empty();
        assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
        unsafe { rows.as_slice() }
            .iter()
            .map(|r| {
                (
                    unsafe { r.name.as_str() }.unwrap_or_default().to_owned(),
                    r.id.to_u128(),
                    r.held,
                    r.queued,
                )
            })
            .collect()
    }

    fn annunciator(app: *mut SiftApp) -> SiftAnnunciator {
        let mut out = SiftAnnunciator {
            condition: SiftCondition::HEALTHY,
            accounts: 0,
            asks_something_of_the_user: 0,
            reaches_the_user_without_a_window: 0,
        };
        assert_eq!(
            unsafe { sift_annunciator(app, &raw mut out) },
            SiftStatus::Ok
        );
        out
    }

    /// FR-4's acceptance, driven through the boundary a shell uses: after removal there is no
    /// file naming the account, no sidebar row, no annunciator contribution, no live
    /// observation, and nothing a later sync can bring back.
    ///
    /// The credential half is proved against a store a test can read, in `sift-app`'s container
    /// tests; this layer runs without one, because reaching the login keychain would prompt.
    #[test]
    fn a_removed_account_is_gone_from_every_surface_and_from_the_disk() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let other = "other";
        let mut kept = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, other.as_ptr(), other.len(), &raw mut kept) },
            SiftStatus::Ok
        );

        // Triage that has not reached the provider: what the confirmation must state first.
        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
        let before = listed(app);
        let (_, mail, held, queued) = before
            .iter()
            .find(|(name, ..)| name == "mail")
            .cloned()
            .expect("the account is listed");
        assert_eq!(
            (held, queued),
            (1, 1),
            "the pending gesture is not reported"
        );
        assert_ne!(
            annunciator(app).condition,
            SiftCondition::HEALTHY,
            "a watched account holding triage draws a condition"
        );

        let mut observation = SiftObservation::NONE;
        assert_eq!(
            unsafe {
                sift_observe_messages(
                    app,
                    SiftId::from_u128(mail),
                    0,
                    50,
                    noop_rows,
                    core::ptr::null_mut(),
                    &raw mut observation,
                )
            },
            SiftStatus::Ok
        );

        let root = {
            let layer = unsafe { layer(app) }.expect("a live layer");
            let session = layer.session.lock().expect("session");
            session.app().root.clone().expect("a scratch root")
        };
        let naming = || -> Vec<String> {
            let stem = format!("{}", sift_foundation::identity::AccountId::from_u128(mail));
            std::fs::read_dir(&root)
                .expect("readable")
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.starts_with(&stem))
                .collect()
        };
        assert!(!naming().is_empty(), "the account wrote nothing to remove");

        assert_eq!(forget(app, mail), SiftStatus::Ok);
        settle(app);

        assert!(naming().is_empty(), "files survived: {:?}", naming());
        let after = listed(app);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].0, other, "the other account went with it");
        assert_eq!(unsafe { sift_account_count(app) }, 1);
        assert_eq!(
            annunciator(app).condition,
            SiftCondition::HEALTHY,
            "a removed account still contributes to the annunciator"
        );
        assert_eq!(
            unsafe { sift_cancel_observation(app, observation) },
            SiftStatus::Failed,
            "an observation anchored on the removed account is still live"
        );

        // A sync asked for by the old label afterwards — a queued one, say — finds nothing to
        // sync and brings nothing back.
        sync_and_settle(app, "mail");
        assert_eq!(unsafe { sift_account_count(app) }, 1);
        assert!(
            naming().is_empty(),
            "a later sync recreated the account's files"
        );

        // The identity is spent. A second removal is a refusal rather than an erasure of
        // something else.
        assert_eq!(forget(app, mail), SiftStatus::Failed);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A flush against the recorded corpus, before and after the posture is changed.
    ///
    /// The corpus is a real adapter over recorded exchanges, so this drives the same path a
    /// real mailbox does — including the one step an account that is only watched skips.
    #[test]
    fn a_watched_account_issues_nothing_and_says_how_much_it_is_holding() {
        let app = start(run_inline, ignored_root());
        let name = "mail";
        let message = hostile_message(app);

        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

        // #262: asked, not made — the flush runs on the worker and is answered on the hop.
        let flushes: &'static Flushes = Box::leak(Box::default());
        let ticket = ask_flush(app, name, flushes);
        settle(app);
        let answered = flushes.take(ticket).expect("the flush was answered");
        assert_eq!(answered.status, SiftStatus::Ok);
        let flushed = answered
            .flush
            .expect("an answer with Ok carries its counts");
        assert_eq!(
            flushed.authorized, 0,
            "an account is added watching, so the one step that cannot be taken back is the \
             one step it does not take"
        );
        assert_eq!(
            flushed.issued, 0,
            "nothing may leave an unauthorized account"
        );
        assert_eq!(
            flushed.held, 1,
            "the intent is durably recorded and held, and the count is what makes that \
             checkable rather than something a user is told"
        );

        assert_eq!(
            unsafe { sift_set_writes_enabled(app, name.as_ptr(), name.len(), 1) },
            SiftStatus::Ok
        );
        let mut rows = SiftRows::<SiftAccount<'static>>::empty();
        assert_eq!(unsafe { sift_accounts(app, &raw mut rows) }, SiftStatus::Ok);
        assert_eq!(
            unsafe { rows.as_slice() }[0].writes_enabled,
            1,
            "the posture the list reports is the one that was just set"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn undo_reverses_the_gesture_the_register_could_only_report() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

        let mut undoable = SiftUndoable {
            messages: 0,
            timed: 0,
            remaining_millis: 0,
            intent: SiftStr::new(""),
        };
        assert_eq!(
            unsafe { sift_undoable(app, &raw mut undoable) },
            SiftStatus::Ok
        );
        assert_eq!(
            undoable.messages, 1,
            "an archive over one message is reversible"
        );

        let mut gesture = SiftGesture {
            mutated: 0,
            enqueued: 0,
            skipped: 0,
            optimistic: 0,
        };
        assert_eq!(
            unsafe { sift_undo_last(app, &raw mut gesture) },
            SiftStatus::Ok
        );
        assert_eq!(
            gesture.enqueued, 1,
            "the reversal is its own gesture with its own intent — invoking the register \
             entry returned success and enqueued nothing"
        );

        // Nothing to undo is an identified failure rather than a zero row: the affordance
        // is absent, and `SiftUndoable` has no way to say "none" that a shell could not
        // mistake for a gesture over no messages.
        assert_eq!(
            unsafe { sift_undoable(app, &raw mut undoable) },
            SiftStatus::Failed,
            "the record is spent once it has been used"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// D-98's `OpenMessage` scope, which nothing ever satisfied.
    ///
    /// The field behind it was initialized to `None` and assigned nowhere, so every action
    /// scoped to an open message was absent from every menu and every palette for the life of
    /// the process — and the register's reconciliation could not see it, because both sides
    /// agreed the identifiers existed. Only availability disagreed, with nobody.
    #[test]
    fn opening_a_message_is_what_makes_the_open_message_scope_true() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);

        let mut available: u8 = 1;
        let id = "read.toggle-dark-transform";
        assert_eq!(
            unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
            SiftStatus::Ok
        );
        assert_eq!(
            available, 0,
            "nothing is open yet, so an action over an open message must be absent"
        );

        let document = open(app, message);
        let token = unsafe { document.token.as_str() }
            .expect("a token")
            .to_owned();

        assert_eq!(
            unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
            SiftStatus::Ok
        );
        assert_eq!(
            available, 1,
            "a message is open, so the actions over one are reachable"
        );

        assert_eq!(
            unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
            SiftStatus::Ok
        );
        assert_eq!(
            unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
            SiftStatus::Ok
        );
        assert_eq!(
            available, 0,
            "a reader that closed its message must not go on offering gestures over it"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// D-67's callbacks were registered and never invoked.
    ///
    /// The set was stored whole at initialization behind an `allow(dead_code)`, and nothing on
    /// the layer's side ever called one — so FR-2's requirement that re-authentication reach
    /// the user *with no window open* could not be met by any shell, because the only thing
    /// that could have woken one never fired.
    #[test]
    fn a_condition_that_changes_reaches_the_shell_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEEN: AtomicU32 = AtomicU32::new(0);
        static CONDITION: AtomicU32 = AtomicU32::new(u32::MAX);

        extern "C" fn note(_: *mut c_void, _: SiftId, condition: u32) {
            SEEN.fetch_add(1, Ordering::Relaxed);
            CONDITION.store(condition, Ordering::Relaxed);
        }

        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let mut callbacks = callbacks();
        callbacks.account_condition_changed = note;
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );

        let message = hostile_message(app);
        assert!(
            SEEN.load(Ordering::Relaxed) > 0,
            "an account that appeared is a condition the shell has never been told"
        );
        assert_eq!(
            CONDITION.load(Ordering::Relaxed),
            SiftCondition::HEALTHY.0,
            "a freshly synced account with nothing queued is healthy"
        );

        // Triage on an account that is only being watched is a change, and it is the one a
        // person sees first: the queue grows, nothing leaves, and that is the state they
        // chose — which they have to be able to see they chose.
        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
        assert_eq!(
            CONDITION.load(Ordering::Relaxed),
            SiftCondition::ATTENTION.0,
            "the condition the shell was told is not the one that is now true"
        );

        // An unchanged condition is not re-announced as a transition. A callback that fires on
        // every delivery with the same answer is a wakeup NFR-11 counts and a badge that redraws
        // for nothing — the one exception is the status beside it (#250): a sync that ends in a
        // new minute restates the same condition once, so *synced N min ago* stays true.
        let before = SEEN.load(Ordering::Relaxed);
        let name = "mail";
        sync_and_settle(app, name);
        assert!(
            SEEN.load(Ordering::Relaxed) <= before + 1,
            "the same condition was announced more than once for one sync"
        );
        assert_eq!(
            CONDITION.load(Ordering::Relaxed),
            SiftCondition::ATTENTION.0,
            "a restatement carried another condition"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #250 — an account whose server is out of reach says so in its row, with the reason, and
    /// the shell is told; a later minute of syncing restates the status without a transition.
    #[test]
    fn an_unreachable_server_reaches_the_row_and_the_shell_with_its_reason() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CONDITION: AtomicU32 = AtomicU32::new(u32::MAX);
        extern "C" fn note(_: *mut c_void, _: SiftId, condition: u32) {
            CONDITION.store(condition, Ordering::Relaxed);
        }
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let mut callbacks = callbacks();
        callbacks.account_condition_changed = note;
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );
        let _ = hostile_message(app);
        let row = |app: *mut SiftApp| {
            let mut out = SiftRows::new(&[]);
            assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
            let row = &unsafe { out.as_slice() }[0];
            (
                row.condition,
                row.unreachable,
                row.last_synced,
                row.network_offline,
            )
        };
        let (condition, unreachable, synced, offline) = row(app);
        assert_eq!(condition, SiftCondition::HEALTHY);
        assert_eq!(unreachable, SIFT_UNREACHABLE_NONE);
        assert!(synced > 0, "a synced account says when");
        assert_eq!(offline, 0, "no path was reported as down");

        let layer = unsafe { layer(app) }.expect("a live layer");
        layer
            .session
            .lock()
            .expect("session")
            .app_mut()
            .account("mail")
            .expect("open")
            .server_unreachable = Some(sift_app::OutOfReach::NameUnresolved);
        let (condition, unreachable, _, _) = row(app);
        assert_eq!(condition, SiftCondition::SERVER_UNREACHABLE);
        assert_eq!(unreachable, SIFT_UNREACHABLE_NAME_UNRESOLVED);
        announce_conditions(layer);
        assert_eq!(
            CONDITION.load(Ordering::Relaxed),
            SiftCondition::SERVER_UNREACHABLE.0,
            "the shell was not told"
        );

        // A server that answers clears *unreachable*; one that answers with an account-level
        // refusal is *access refused*, and the row says why.
        {
            let mut session = layer.session.lock().expect("session");
            let account = session.app_mut().account("mail").expect("open");
            account.server_unreachable = None;
            account.access_refused = Some(sift_app::AccessRefusal::ServiceDisabled);
        }
        assert_eq!(row(app).0, SiftCondition::ACCESS_REFUSED);
        let refused = |app: *mut SiftApp| {
            let mut out = SiftRows::new(&[]);
            assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
            let rows = unsafe { out.as_slice() };
            rows[0].refused
        };
        assert_eq!(refused(app), SIFT_REFUSED_SERVICE_DISABLED);
        announce_conditions(layer);
        assert_eq!(
            CONDITION.load(Ordering::Relaxed),
            SiftCondition::ACCESS_REFUSED.0,
            "the shell was not told"
        );
        // A grant that does not cover mail is a sign-in, and carries no refusal reason.
        layer
            .session
            .lock()
            .expect("session")
            .app_mut()
            .account("mail")
            .expect("open")
            .access_refused = Some(sift_app::AccessRefusal::NotGranted);
        assert_eq!(row(app).0, SiftCondition::NEEDS_AUTHENTICATION);
        assert_eq!(refused(app), SIFT_REFUSED_NONE);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// What one `new_mail` call carried, copied out inside the call as D-66 requires.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Announced {
        account: u128,
        delivered: u32,
        newest: Option<(u128, String)>,
    }

    extern "C" fn record_new_mail(
        context: *mut c_void,
        account: SiftId,
        delivered: u32,
        newest: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
        // SAFETY: the context is the `Mutex` the test leaked for exactly this.
        let seen = unsafe { &*context.cast::<std::sync::Mutex<Vec<Announced>>>() };
        let row = unsafe { newest.as_slice() }.first().map(|r| {
            (
                r.id.to_u128(),
                unsafe { r.subject.as_str() }.unwrap_or("").to_owned(),
            )
        });
        seen.lock().expect("seen").push(Announced {
            account: account.to_u128(),
            delivered,
            newest: row,
        });
    }

    /// FR-23, #53 — the seventh host callback, and the merge that keeps what it is owed
    /// bounded.
    ///
    /// The wheel's own timing is `sift-app`'s to test with a hand-moved clock; what is tested
    /// here is the boundary's half — that a fire's new mail is held for the hop, merged per
    /// account, announced once with the newest row, and then forgotten.
    #[test]
    fn new_mail_is_held_merged_per_account_and_announced_once() {
        ephemeral();
        let seen: &'static std::sync::Mutex<Vec<Announced>> =
            Box::leak(Box::new(std::sync::Mutex::new(Vec::new())));
        let mut callbacks = callbacks();
        callbacks.context = core::ptr::from_ref(seen).cast_mut().cast::<c_void>();
        callbacks.new_mail = record_new_mail;
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );
        let message = hostile_message(app);
        assert!(
            seen.lock().expect("seen").is_empty(),
            "a sync a person asked for is not the wheel, and a backfill is not new mail"
        );

        let layer = unsafe { layer(app) }.expect("a live layer");
        let (older, newer) = {
            let session = layer.session.lock().expect("session");
            let mut rows = sift_app::list_messages(session.app().accounts().next().expect("one").1)
                .expect("list")
                .into_iter()
                .map(|(id, _)| session.app().message_row(id).expect("read").expect("row"))
                .collect::<Vec<_>>();
            rows.sort_by_key(|r| r.received_millis);
            (rows[0].clone(), rows[rows.len() - 1].clone())
        };
        assert!(newer.received_millis > older.received_millis);
        let account = newer.account;

        // Two fires before one hop, the newer arrival reported first: one announcement, the
        // counts summed, and the newest row whichever order they came in.
        hold_new_mail(
            layer,
            vec![sift_app::NewMail {
                account,
                delivered: 2,
                newest: Some(newer.clone()),
            }],
        );
        hold_new_mail(
            layer,
            vec![sift_app::NewMail {
                account,
                delivered: 1,
                newest: Some(older),
            }],
        );
        assert_eq!(
            layer.new_mail.lock().expect("held").len(),
            1,
            "two fires for one account were held as two announcements"
        );
        deliver(layer);
        let announced = core::mem::take(&mut *seen.lock().expect("seen"));
        assert_eq!(
            announced,
            vec![Announced {
                account: account.as_u128(),
                delivered: 3,
                newest: Some((newer.id.as_u128(), newer.subject.clone())),
            }]
        );

        // Announced is forgotten: the next hop has nothing to say.
        deliver(layer);
        assert!(
            seen.lock().expect("seen").is_empty(),
            "the same new mail was announced twice"
        );

        // And the row it named is the row activation finds, by identity alone.
        let placeholder: &'static sift_app::rows::MessageRow = Box::leak(Box::new(newer.clone()));
        let mut row = row_of(placeholder);
        assert_eq!(
            unsafe { sift_message_row(app, SiftId::from_u128(newer.id.as_u128()), &raw mut row) },
            SiftStatus::Ok
        );
        assert_eq!(row.id.to_u128(), newer.id.as_u128());
        assert_eq!(
            unsafe { row.subject.as_str() },
            Some(newer.subject.as_str())
        );
        assert_eq!(
            unsafe { sift_message_row(app, message, &raw mut row) },
            SiftStatus::Ok,
            "a message the list holds could not be found by identity"
        );
        assert_eq!(
            unsafe { sift_message_row(app, SiftId::from_u128(u128::MAX), &raw mut row) },
            SiftStatus::Failed,
            "a message nobody holds was found"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// D-54's native rows across the boundary (#199): a thread lists oldest first from any
    /// member, and the two thread gestures appear exactly when the selection is one.
    #[test]
    fn a_thread_crosses_as_rows_and_its_gestures_follow_the_selection() {
        let app = start(run_inline, ignored_root());
        let ends = synced_ends(app);
        let (older, newer) = (
            SiftId::from_u128(ends.oldest),
            SiftId::from_u128(ends.newest),
        );
        let thread = |message: SiftId| -> Vec<u128> {
            let mut out = SiftRows::empty();
            assert_eq!(
                unsafe { sift_thread_rows(app, message, 50, &raw mut out) },
                SiftStatus::Ok
            );
            unsafe { out.as_slice() }
                .iter()
                .map(|r| r.id.to_u128())
                .collect()
        };
        let offered = |id: &str| -> u8 {
            let mut available = 0u8;
            assert_eq!(
                unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
                SiftStatus::Ok
            );
            available
        };

        // The corpus holds one conversation of two — its oldest message and a reply — and
        // its newest message alone. The conversation lists oldest first from either member.
        let members = thread(older);
        assert_eq!(members.len(), 2, "the corpus's conversation");
        assert_eq!(members[0], older.to_u128(), "oldest first");
        assert_eq!(thread(SiftId::from_u128(members[1])), members);
        assert_eq!(
            thread(newer),
            [newer.to_u128()],
            "a thread of one lists itself"
        );

        // The two gestures follow the selection: offered over the conversation, absent over a
        // message that is its own thread.
        assert_eq!(
            unsafe { sift_select(app, &raw const older, 1) },
            SiftStatus::Ok
        );
        assert_eq!(offered("read.expand-thread"), 1, "a thread was not offered");
        assert_eq!(offered("read.collapse-thread"), 1);
        assert_eq!(
            unsafe { sift_select(app, &raw const newer, 1) },
            SiftStatus::Ok
        );
        assert_eq!(
            offered("read.expand-thread"),
            0,
            "a thread of one was offered"
        );
        assert_eq!(offered("read.collapse-thread"), 0);

        // A message nobody holds lists nothing, and is not an error.
        assert!(thread(SiftId::from_u128(u128::MAX)).is_empty());

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn shutdown_does_not_unwind() {
        assert_eq!(
            unsafe { sift_shutdown(core::ptr::null_mut()) },
            SiftStatus::Ok
        );
    }

    /// D-25, on the boundary. The wheel was a crate nothing reached: no timer was armed at
    /// initialization, so the aligned poll never happened and mail arrived only when
    /// somebody clicked. This asserts the layer asks a shell for a timer at all, and that it
    /// hands over the leeway that makes coalescing possible.
    #[test]
    fn initialization_arms_a_coalescing_timer() {
        use std::sync::atomic::Ordering;
        ephemeral();
        TIMERS_ARMED.store(0, Ordering::SeqCst);

        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: drop_it,
            schedule_context: core::ptr::null_mut(),
            arm_timer: record_arm,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks(), init, &raw mut app) },
            SiftStatus::Ok
        );

        // An installation with no accounts has nothing to poll, so nothing is armed — a
        // resident process with no work must take no wakeups. Adding one arms the wheel.
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );

        assert!(
            TIMERS_ARMED.load(Ordering::SeqCst) > 0,
            "no timer was ever armed, so nothing periodic can happen"
        );
        assert_eq!(
            LAST_LEEWAY.load(Ordering::SeqCst),
            u64::try_from(sift_foundation::limits::L31_WHEEL_SLACK.as_millis()).unwrap(),
            "the leeway is the coalescing hint; without it D-25 buys nothing"
        );
        // The aligned instant is at most L-30 away, and the wheel fires at the *end* of the
        // bucket containing it — so the bound is the interval plus the slack. Asserting the
        // interval alone fails whenever the wall clock sits just past a minute boundary,
        // which is a phantom CI failure roughly one run in twenty-five.
        let delay = LAST_DELAY.load(Ordering::SeqCst);
        let bound = u64::try_from(
            (sift_foundation::limits::L30_SYNC_POLL + sift_foundation::limits::L31_WHEEL_SLACK)
                .as_millis(),
        )
        .unwrap();
        assert!(
            delay <= bound,
            "the first fire is {delay}ms away, past the aligned interval plus its slack"
        );

        let _ = unsafe { sift_shutdown(app) };
    }

    /// What a shell was asked to do, counted through the context it supplied — per test,
    /// because the tests run in parallel and a static would make them one test with a race.
    #[derive(Default)]
    struct Asked {
        posts: std::sync::atomic::AtomicU64,
        timers: std::sync::Mutex<Vec<u64>>,
    }

    extern "C" fn count_post(context: *mut c_void, _: crate::layer::SiftRun, _: u64) {
        // SAFETY: the context is the test's own `Asked`, which outlives the layer.
        let asked = unsafe { &*context.cast::<Asked>() };
        asked
            .posts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    extern "C" fn keep_timer(
        context: *mut c_void,
        _: crate::layer::SiftRun,
        ticket: u64,
        _: u64,
        _: u64,
    ) {
        // SAFETY: as above.
        let asked = unsafe { &*context.cast::<Asked>() };
        asked.timers.lock().expect("timers").push(ticket);
    }

    /// A layer whose shell posts nothing and keeps every timer ticket it is handed, so a
    /// test can fire the wheel itself.
    fn start_asking(asked: &'static Asked) -> *mut SiftApp {
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: count_post,
            schedule_context: core::ptr::from_ref(asked).cast_mut().cast(),
            arm_timer: keep_timer,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks(), init, &raw mut app) },
            SiftStatus::Ok
        );
        app
    }

    /// Run `call` on another thread and say whether it returned within a second.
    ///
    /// The calls this is used on are ones that used to wait on the session lock, and the test
    /// holds that lock: a call that still waits on it never returns, and a test that simply
    /// made the call would hang rather than fail.
    fn returns_promptly(call: impl FnOnce() + Send + 'static) -> bool {
        let (done, returned) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            call();
            let _ = done.send(());
        });
        returned
            .recv_timeout(std::time::Duration::from_secs(1))
            .is_ok()
    }

    /// #261 — a rendered message's dwell brings the platform timer forward to meet it, rather
    /// than waiting for the next poll, and leaves one live timer rather than adding a second.
    #[test]
    fn a_rendered_message_brings_the_timer_forward_to_its_dwell() {
        let asked: &'static Asked = Box::leak(Box::default());
        let app = start_asking(asked);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        let layer = unsafe { layer(app) }.expect("a live layer");
        let message = SiftId::from_u128(0x261);
        {
            let mut session = layer.session.lock().expect("session");
            let open = session.app_mut().account(name).expect("the account");
            open.store
                .store
                .execute(
                    "INSERT OR REPLACE INTO folder (id, remote_id, special_use, display_name,
                                                    watched)
                     VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                    (),
                )
                .expect("folder");
            sift_app::insert_message(
                open,
                sift_foundation::identity::LocalId::from_u128(message.to_u128()),
                "unread",
                1_000,
            )
            .expect("insert");
        }
        let before = asked.timers.lock().expect("timers").clone();
        assert_eq!(before.len(), 1, "adding an account armed one timer");

        assert_eq!(
            unsafe { sift_reader_attention(app, message, SIFT_ATTENTION_RENDERED) },
            SiftStatus::Ok
        );
        let (ticket, due) = layer
            .timer_posted
            .lock()
            .expect("posted")
            .expect("a timer is outstanding");
        assert!(
            due <= std::time::Instant::now()
                + sift_foundation::limits::L21_READ_DWELL
                + sift_foundation::limits::L31_WHEEL_SLACK,
            "the outstanding timer is later than the dwell, so it waits for the next poll"
        );
        let after = asked.timers.lock().expect("timers").clone();
        if after.len() > 1 {
            assert_eq!(after.last(), Some(&ticket));
            assert!(
                crate::layer::take(before[0]).is_none(),
                "the later timer was left live beside the earlier one"
            );
        }
        assert_eq!(
            unsafe { sift_reader_attention(app, message, 9) },
            SiftStatus::Failed,
            "a state the boundary does not define was accepted"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #49 — neither a sync a person asked for nor a wheel fire waits on the session.
    ///
    /// Holding the session lock here stands in for work that holds it — which since D-122 is a
    /// store step rather than a provider round trip. Before #49 both calls
    /// did the work inline, on the shell's loop, and would wait behind it — which is the
    /// freeze nobody touched anything to cause.
    #[test]
    fn a_sync_and_a_wheel_fire_return_without_waiting_for_the_work() {
        let asked: &'static Asked = Box::leak(Box::default());
        let app = start_asking(asked);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        let fired = asked
            .timers
            .lock()
            .expect("timers")
            .first()
            .copied()
            .expect("adding an account armed no timer");

        let layer = unsafe { layer(app) }.expect("a live layer");
        let held = layer.session.lock().expect("session");

        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let app = handle as *mut SiftApp;
                let status = unsafe { sift_sync_account(app, name.as_ptr(), name.len()) };
                assert_eq!(status, SiftStatus::Ok);
            }),
            "a sync waited for the session, so it ran on the caller's thread"
        );
        assert!(
            returns_promptly(move || sift_run_scheduled(fired)),
            "a wheel fire waited for the session, so its work ran on the shell's loop"
        );
        assert!(
            layer.worker.get().expect("a worker").running(),
            "the work is not running anywhere, so the calls above returned by dropping it"
        );

        // The provider answers.
        drop(held);
        settle(app);
        {
            let session = layer.session.lock().expect("session");
            let (_, open) = session
                .app()
                .accounts()
                .find(|(n, _)| *n == name)
                .expect("the account");
            assert!(
                !sift_app::list_messages(open).expect("list").is_empty(),
                "the sync that returned early never happened"
            );
        }
        assert!(
            asked.posts.load(std::sync::atomic::Ordering::SeqCst) > 0,
            "the work finished and its completion never hopped to the shell's loop"
        );
        assert_eq!(
            asked.timers.lock().expect("timers").len(),
            2,
            "the fire's work finished and nothing re-armed, so periodic work has ended"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A weak handle on the layer behind `app`, to watch who holds it without keeping it.
    fn watch(app: *mut SiftApp) -> std::sync::Weak<Layer> {
        // SAFETY: `app` came from `sift_initialize` and is live; the reference taken here is
        // handed straight back, so the count is unchanged.
        let strong = unsafe { std::sync::Arc::from_raw(app.cast::<Layer>().cast_const()) };
        let weak = std::sync::Arc::downgrade(&strong);
        let _ = std::sync::Arc::into_raw(strong);
        weak
    }

    /// Wait until a job on the worker holds its own reference to the layer.
    ///
    /// **The reference, not `running()`.** The worker reports a job running before the job
    /// upgrades its weak handle, so a shutdown in that gap would free the layer while the test
    /// still holds a lock inside it. Two strong references — the shell's and the job's — is the
    /// moment the layer is guaranteed to outlive a quit.
    fn job_holds(weak: &std::sync::Weak<Layer>) {
        let started = std::time::Instant::now();
        while weak.strong_count() < 2 {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the job never started"
            );
            std::thread::yield_now();
        }
    }

    /// Wait until the layer is gone, which after a quit means the job holding it returned.
    fn freed(weak: &std::sync::Weak<Layer>) {
        let started = std::time::Instant::now();
        while weak.strong_count() > 0 {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the layer outlived the job that was holding it, so a quit leaks it"
            );
            std::thread::yield_now();
        }
    }

    /// #49, decision 11 — the timer claim stays held through the worker's fire, so nothing
    /// arms a second timer while the fire's work is still running.
    ///
    /// An account added mid-fire claims the timer through `ensure_timer`. Were the claim
    /// released when the timer fired, on the main loop, that call would find it free and arm
    /// a second timer beside the one the fire re-arms — two wakeups a minute, for good, since
    /// each fire re-arms its own successor. Held, the call returns at the claim without even
    /// taking the session lock the fire is waiting on.
    #[test]
    fn the_timer_stays_claimed_while_a_fire_is_still_working() {
        let asked: &'static Asked = Box::leak(Box::default());
        let app = start_asking(asked);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        let fired = asked
            .timers
            .lock()
            .expect("timers")
            .first()
            .copied()
            .expect("adding an account armed no timer");
        let weak = watch(app);

        // The fire's work is stuck behind a provider that has not answered.
        let layer = unsafe { layer(app) }.expect("a live layer");
        let held = layer.session.lock().expect("session");
        sift_run_scheduled(fired);
        job_holds(&weak);

        assert!(
            layer
                .timer_pending
                .load(std::sync::atomic::Ordering::SeqCst),
            "the claim was released before the fire's work ran, so a second timer can be armed"
        );
        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
                crate::layer::ensure_timer(live);
            }),
            "a mid-fire claim went past the timer claim and waited on the fire's session"
        );
        assert_eq!(
            asked.timers.lock().expect("timers").len(),
            1,
            "a timer was armed while a fire was still running"
        );

        drop(held);
        settle(app);
        assert_eq!(
            asked.timers.lock().expect("timers").len(),
            2,
            "the fire's own re-arm is the one timer that follows it"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #49 under D-70 — a wheel fire still running when the shell quits neither posts its
    /// completion nor re-arms a timer into the shell that is gone.
    ///
    /// The `Rearm` guard runs when the fire finishes, which here is after the quit. Its
    /// `ensure_timer` would find the claim free — the guard itself just released it — and the
    /// account still due, and would arm a timer through a context the shell may have freed.
    /// `while_live` is the only thing between the two.
    #[test]
    fn a_fire_that_outlives_the_quit_arms_no_timer() {
        let asked: &'static Asked = Box::leak(Box::default());
        let app = start_asking(asked);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        let fired = asked
            .timers
            .lock()
            .expect("timers")
            .first()
            .copied()
            .expect("adding an account armed no timer");
        let weak = watch(app);

        let layer = unsafe { layer(app) }.expect("a live layer");
        let held = layer.session.lock().expect("session");
        sift_run_scheduled(fired);
        job_holds(&weak);
        let posts = asked.posts.load(std::sync::atomic::Ordering::SeqCst);

        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let status = unsafe { sift_shutdown(handle as *mut SiftApp) };
                assert_eq!(status, SiftStatus::Ok);
            }),
            "shutdown waited for a fire in flight, which D-70 forbids"
        );

        // The provider answers after the quit, and the fire runs to its end — re-arm included.
        drop(held);
        freed(&weak);
        assert_eq!(
            asked.timers.lock().expect("timers").len(),
            1,
            "a fire that finished after shutdown armed a timer in a shell that is gone"
        );
        assert_eq!(
            asked.posts.load(std::sync::atomic::Ordering::SeqCst),
            posts,
            "a fire that finished after shutdown posted to a shell that is gone"
        );
    }

    /// The accounts `account_returned` named, in order, for the test that reads them.
    type Returned = std::sync::Mutex<Vec<u128>>;

    extern "C" fn record_returned(context: *mut c_void, account: SiftId) {
        // SAFETY: the context is the test's own `Returned`, which is leaked and outlives the
        // layer.
        let returned = unsafe { &*context.cast::<Returned>() };
        returned.lock().expect("returned").push(account.to_u128());
    }

    /// #233, D-122 — while a job has an account's adapter out, no call the shell makes on its
    /// loop waits for it.
    ///
    /// #258, #262 — a body, a source, an attachment list and a save asked for meanwhile are
    /// **queued behind the job rather than refused**: each request returns at once, nothing
    /// borrows the account out from under the job, and the job answers all four between two of
    /// its steps through the adapter it already has, while it still has it. The panel's flush
    /// returns at once too; on the worker it finds the account lent and is answered busy rather
    /// than queued behind the job's conversation, and once the adapter is back the hop that
    /// follows names the account through `account_returned`, once, and asking again succeeds.
    #[test]
    fn no_call_on_the_shells_loop_waits_for_an_account_that_is_lent() {
        ephemeral();
        let returned: &'static Returned = Box::leak(Box::default());
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let host = SiftHostCallbacks {
            context: core::ptr::from_ref(returned).cast_mut().cast(),
            account_returned: record_returned,
            ..callbacks()
        };
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(host, init, &raw mut app) },
            SiftStatus::Ok
        );
        let ends = synced_ends(app);
        let message = SiftId::from_u128(ends.newest);
        // The corpus's oldest message is the one whose attachment was recorded.
        let attached = SiftId::from_u128(ends.oldest);
        let directory = scratch();
        let name = "mail";
        let layer = unsafe { layer(app) }.expect("a live layer");
        let identity = {
            let session = layer.session.lock().expect("session");
            let (_, open) = session
                .app()
                .accounts()
                .find(|(n, _)| *n == name)
                .expect("the account");
            open.id
        };
        let account = identity.as_u128();

        // What a job's first held step leaves behind while it talks to the provider — for a
        // sync, its whole turn.
        let adapter = {
            let mut session = layer.session.lock().expect("session");
            let open = session.app_mut().account(name).expect("open");
            open.lent = true;
            open.adapter.take().expect("an adapter")
        };
        // A plan resolved before the job began, so the save below has one to consume.
        let plan = 4_000_000_001_u64;
        let path = directory.join("saved-during-a-sync.pdf");
        layer.plans.lock().expect("plans").insert(
            plan,
            sift_app::attachment::SavePlan {
                message: sift_foundation::identity::LocalId::from_u128(attached.to_u128()),
                part: "2".to_owned(),
                media_type: "application/pdf".to_owned(),
                file_name: "saved-during-a-sync.pdf".to_owned(),
                final_path: path.clone(),
                renamed: false,
                declared_size: 1,
            },
        );

        let handle = app as usize;

        // #258, #262: the four requests return at once and are queued, not refused.
        let heard: &'static Heard = Box::leak(Box::default());
        let tickets = {
            let (asked, asking) = std::sync::mpsc::channel();
            // As an address: an answer holds borrowed strings, so `Heard` is not `Sync`, and it
            // is only touched under its own lock.
            let at = core::ptr::from_ref(heard) as usize;
            std::thread::spawn(move || {
                let app = handle as *mut SiftApp;
                // SAFETY: leaked above, so it outlives the thread.
                let heard: &'static Heard = unsafe { &*(at as *const Heard) };
                let _ = asked.send([
                    ask_document(app, message, 0, 0, heard),
                    ask_source(app, message, heard),
                    ask_attachments(app, message, heard),
                    ask_save(app, plan, heard).1,
                ]);
            });
            asking
                .recv_timeout(std::time::Duration::from_secs(1))
                .expect("a body request waited for the account that is lent")
        };
        settle(app);
        assert_eq!(
            heard.count(),
            0,
            "a request for a lent account was answered without the job that has it"
        );
        {
            let session = layer.session.lock().expect("session");
            let open = session
                .app()
                .accounts()
                .find(|(n, _)| *n == name)
                .expect("open")
                .1;
            assert!(
                open.lent && open.adapter.is_none(),
                "the job's account was borrowed"
            );
            assert!(session.app().bodies_pending());
        }
        assert!(!path.exists(), "the save wrote before the job reached it");
        // Between two of the job's held steps, the job serves them through its own adapter —
        // on the job's thread, as a job does.
        let (served, adapter) = as_a_job(move || {
            let served = sift_app::App::serve_bodies_held(
                &mut crate::layer::Held::new(layer),
                Some((identity, adapter.as_ref())),
            );
            (served, adapter)
        });
        assert_eq!(served, 4);
        for ticket in tickets {
            assert_eq!(
                heard.take(ticket).expect("answered by the job").status,
                SiftStatus::Ok,
                "ticket {ticket} was not answered"
            );
        }
        assert!(path.exists(), "the save the job served wrote nothing");
        {
            let session = layer.session.lock().expect("session");
            let open = session
                .app()
                .accounts()
                .find(|(n, _)| *n == name)
                .expect("open")
                .1;
            assert!(
                open.lent,
                "serving the queue gave the job's adapter back early"
            );
        }

        // The panel's flush is asked for and returns at once; the worker finds the account
        // lent and answers busy rather than waiting for the job.
        let flushes: &'static Flushes = Box::leak(Box::default());
        let (asked, asking) = std::sync::mpsc::channel();
        let at = core::ptr::from_ref(flushes) as usize;
        std::thread::spawn(move || {
            // SAFETY: leaked above, so it outlives the thread.
            let flushes: &'static Flushes = unsafe { &*(at as *const Flushes) };
            let _ = asked.send(ask_flush(handle as *mut SiftApp, "mail", flushes));
        });
        let ticket = asking
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("asking for a flush waited for the account that is lent");
        settle(app);
        assert_eq!(
            flushes.take(ticket).expect("the flush was answered").status,
            SiftStatus::Busy,
            "a flush of a lent account was not answered busy"
        );
        assert!(
            returns_promptly(move || {
                let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
                drop(live.session.lock().expect("session"));
            }),
            "a gesture that needs no provider waited behind the adapter that is out"
        );

        // A hop while the job still has the account says nothing.
        deliver(layer);
        assert!(
            returned.lock().expect("returned").is_empty(),
            "the shell was told to ask again while the account was still lent"
        );

        // The job's last held step gives the adapter back, and the hop after it says so, once.
        sift_app::Locked::with(&mut crate::layer::Held::new(layer), |app| {
            let open = app.account(name).expect("open");
            open.adapter = Some(adapter);
            open.lent = false;
        })
        .expect("the session");
        deliver(layer);
        deliver(layer);
        assert_eq!(
            *returned.lock().expect("returned"),
            vec![account],
            "the account that came back was not named exactly once"
        );

        // And asking again is answered.
        let document = open(app, message);
        assert!(!unsafe { document.html.as_str() }.expect("html").is_empty());

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A layer that answers on its worker inline, with one synced message whose account is
    /// lent — what a job's first held step leaves behind — and the job's adapter, its account
    /// and the layer.
    fn lent_message() -> (*mut SiftApp, SiftId, sift_app::Live, AccountIdentity) {
        let app = start(run_inline, ignored_root());
        let message = ordinary_message(app);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account("mail").expect("open");
        open.lent = true;
        let adapter = open.adapter.take().expect("an adapter");
        let identity = open.id;
        drop(session);
        (app, message, adapter, identity)
    }

    type AccountIdentity = sift_foundation::identity::AccountId;

    /// #258 — the reader moved on while its body was fetched. The answer to the older request
    /// is not handed over: the reader is answered with a failure it discards, the document that
    /// was rendered for it is revoked rather than left live with nobody holding its token, and
    /// the newer request is answered with its own message.
    #[test]
    fn an_answer_the_reader_has_moved_on_from_is_dropped_and_its_document_revoked() {
        let (app, message, adapter, identity) = lent_message();
        let layer = unsafe { layer(app) }.expect("a live layer");
        let heard: &'static Heard = Box::leak(Box::default());

        // Asked for, and served by the job holding the account — but not yet handed over: the
        // answer waits in the application for the hop, as it does between the worker and the
        // shell's loop.
        let older = ask_document(app, message, 0, 0, heard);
        let adapter = as_a_job(move || {
            let mut session = layer.session.lock().expect("session");
            assert_eq!(
                sift_app::App::serve_bodies_held(
                    session.app_mut(),
                    Some((identity, adapter.as_ref()))
                ),
                1
            );
            adapter
        });
        {
            let mut session = layer.session.lock().expect("session");
            assert_eq!(session.app().resources.live_documents(), 1);
            // The fetch kept the body; forgotten here so the newer request waits for the job as
            // the older did, rather than being answered from the cache at once.
            session
                .app_mut()
                .account("mail")
                .expect("open")
                .store
                .store
                .execute("DELETE FROM body_cache", [])
                .expect("forgotten");
        }
        assert_eq!(heard.count(), 0);

        // The selection moves: the same reader asks for a body again before the hop runs.
        let newer = ask_document(app, message, 1, 0, heard);
        let stale = heard
            .take(older)
            .expect("the older request is still answered once");
        assert_eq!(stale.status, SiftStatus::Failed);
        assert!(stale.document.is_none(), "a stale document was handed over");
        assert!(
            layer.documents.lock().expect("documents").is_empty(),
            "a stale document was kept for a reader that never saw it"
        );
        {
            let session = layer.session.lock().expect("session");
            assert_eq!(
                session.app().resources.live_documents(),
                0,
                "a stale document's token was left live"
            );
            assert_eq!(session.app().open_message, None);
        }

        // The newer one is answered with its own document.
        as_a_job(move || {
            sift_app::App::serve_bodies_held(
                &mut crate::layer::Held::new(layer),
                Some((identity, adapter.as_ref())),
            );
        });
        let fresh = heard.take(newer).expect("the newer request was answered");
        assert_eq!(fresh.status, SiftStatus::Ok);
        assert!(fresh.document.is_some());
        assert_eq!(layer.documents.lock().expect("documents").len(), 1);

        // And a request still waiting when a newer one supersedes it is answered at once.
        let waiting = ask_source(app, message, heard);
        let replacing = ask_source(app, message, heard);
        assert_eq!(
            heard.take(waiting).expect("superseded and answered").status,
            SiftStatus::Failed
        );
        assert!(
            heard.take(replacing).is_none(),
            "the newer one is still waiting"
        );

        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #258 — a provider that asks Sift to wait is said to be asking, with the delay it asked
    /// for, rather than collapsing into "could not be displayed"; the account is not left lent;
    /// and asking again once it answers opens the body.
    #[test]
    fn a_throttled_body_is_its_own_answer_with_the_delay_the_provider_asked_for() {
        let app = start(run_inline, ignored_root());
        let message = ordinary_message(app);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let real = {
            let mut session = layer.session.lock().expect("session");
            let open = session.app_mut().account("mail").expect("open");
            open.adapter
                .replace(Box::new(Failing(sift_provider::adapter::Reason::Throttled)))
        };
        let heard: &'static Heard = Box::leak(Box::default());
        for (ticket, kind) in [
            (ask_document(app, message, 0, 0, heard), "body"),
            (ask_source(app, message, heard), "source"),
        ] {
            let answer = heard.answer(app, ticket);
            assert_eq!(
                answer.status,
                SiftStatus::Throttled,
                "the {kind} was not throttled"
            );
            assert_eq!(answer.retry_after, THROTTLED_FOR);
            assert!(answer.document.is_none() && answer.source.is_none());
        }
        {
            let session = layer.session.lock().expect("session");
            let open = session
                .app()
                .accounts()
                .find(|(n, _)| *n == "mail")
                .expect("open")
                .1;
            assert!(
                !open.lent && open.adapter.is_some(),
                "a throttle left the account lent"
            );
        }

        // The provider answers again, and the retry the reader makes is served.
        layer
            .session
            .lock()
            .expect("session")
            .app_mut()
            .account("mail")
            .expect("open")
            .adapter = real;
        let ticket = ask_document(app, message, 0, 0, heard);
        assert_eq!(heard.answer(app, ticket).status, SiftStatus::Ok);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #49 under D-70 — quitting does not wait for a sync in flight, and the sync that
    /// outlives the quit neither reaches the shell nor leaks the layer.
    #[test]
    fn shutdown_abandons_a_running_sync_rather_than_waiting_for_it() {
        let asked: &'static Asked = Box::leak(Box::default());
        let app = start_asking(asked);
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );

        let weak = watch(app);

        let layer = unsafe { layer(app) }.expect("a live layer");
        let held = layer.session.lock().expect("session");
        assert_eq!(
            unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
            SiftStatus::Ok
        );
        job_holds(&weak);
        let before = asked.posts.load(std::sync::atomic::Ordering::SeqCst);

        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let status = unsafe { sift_shutdown(handle as *mut SiftApp) };
                assert_eq!(status, SiftStatus::Ok);
            }),
            "shutdown waited for a sync in flight, which D-70 forbids"
        );

        // The provider answers after the quit. The running job still holds the layer, so the
        // lock this test holds is still a lock on something that exists.
        drop(held);
        freed(&weak);
        assert_eq!(
            asked.posts.load(std::sync::atomic::Ordering::SeqCst),
            before,
            "a sync that finished after shutdown reached the shell, whose context may be gone"
        );
    }

    #[test]
    fn initialization_opens_the_log_and_a_condition_change_is_written_to_it() {
        // NFR-55's log was complete and nothing opened it. Initialization opens it with the
        // launch and the shell's core-dump readback, and the condition the boundary announces
        // is written beside it by its own identifier.
        let app = start(drop_it, ignored_root());
        let layer = unsafe { layer(app) }.expect("a live layer");
        let name = "Work Mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        deliver(layer);
        let text = {
            let session = layer.session.lock().expect("session");
            let log = session.app().diagnostic_log().expect("the log is open");
            std::fs::read_to_string(log.directory().join("diagnostic.log")).expect("read")
        };
        assert!(
            text.lines()
                .any(|l| l.ends_with(" runtime launch core_dumps=disabled")),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                " presentation condition account={:032x} from=none to=",
                account.to_u128()
            )),
            "{text}"
        );
        assert!(!text.contains("Work"), "{text}");
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    #[test]
    fn the_crash_counters_are_written_whole_into_the_buffer_a_handler_supplies() {
        let mut buffer = [0u8; 4096];
        let n = unsafe { sift_crash_counters(buffer.as_mut_ptr(), buffer.len()) };
        let text = core::str::from_utf8(&buffer[..n]).expect("text");
        assert_eq!(
            text.lines().count(),
            sift_subsystem::Subsystem::COUNT + 1,
            "{text}"
        );
        assert!(
            text.ends_with('\n') && text.contains("\nattributed "),
            "{text}"
        );
        assert_eq!(unsafe { sift_crash_counters(core::ptr::null_mut(), 64) }, 0);
        let mut small = [0u8; 8];
        let n = unsafe { sift_crash_counters(small.as_mut_ptr(), small.len()) };
        assert!(n == 0 || small[n - 1] == b'\n');
    }

    /// Every delivery's rows, by identity, in the order they arrived. Travels as the callback's
    /// context, so tests running in parallel do not share it.
    extern "C" fn collect_windows(
        context: *mut c_void,
        _: SiftObservation,
        _: Generation,
        rows: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
        // SAFETY: the context is a live `Vec` for the duration of the call that ran the hop,
        // and the rows are live for the duration of the callback.
        let windows = unsafe { &mut *context.cast::<Vec<Vec<u128>>>() };
        windows.push(
            unsafe { rows.as_slice() }
                .iter()
                .map(|r| r.id.to_u128())
                .collect(),
        );
    }

    #[test]
    fn re_observing_for_a_sidebar_row_delivers_that_scope_and_an_empty_one_delivers_nothing() {
        // #249: the sidebar shows another mailbox by cancelling the list's observation and
        // registering one anchored on the account or folder clicked. What arrives has to be
        // that scope's rows and no other's — and a scope holding nothing must deliver nothing,
        // because that is the contract the shell relies on to start a new list from empty
        // rather than leave the last mailbox on screen.
        let app = start(run_inline, ignored_root());
        let name = "mail";
        let mut account = SiftId::from_u128(0);
        assert_eq!(
            unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
            SiftStatus::Ok
        );
        sync_and_settle(app, name);

        // Folders by role, as a shell picks its icons — never by name or by number.
        let mut listed = SiftRows::<SiftFolder<'static>>::empty();
        assert_eq!(
            unsafe { sift_folders(app, account, &raw mut listed) },
            SiftStatus::Ok
        );
        let folder = |role: &str| {
            unsafe { listed.as_slice() }
                .iter()
                .find(|f| unsafe { f.role.as_str() } == Some(role))
                .map(|f| f.id)
                .unwrap_or_else(|| panic!("the replayed account lists no {role} folder"))
        };
        let (inbox, sent, trash) = (folder("Inbox"), folder("Sent"), folder("Trash"));

        // The newest message, recorded in Sent instead of the Inbox, so the two folders and
        // the account are three different lists.
        let moved: Vec<u8> = {
            let layer = unsafe { layer(app) }.expect("a layer");
            let mut session = layer.session.lock().expect("the session");
            let store = &session.app_mut().account(name).expect("open").store.store;
            let moved: Vec<u8> = store
                .query_row(
                    "SELECT id FROM message ORDER BY received_at_millis DESC, id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .expect("a message");
            store
                .execute(
                    "UPDATE message_location SET folder_id = ?1 WHERE message_id = ?2",
                    (sent, &moved),
                )
                .expect("move");
            moved
        };
        let moved = u128::from_be_bytes(moved.try_into().expect("sixteen bytes"));

        // Each sidebar row in turn, the way the shell walks them: cancel, then observe.
        let mut windows: Vec<Vec<u128>> = Vec::new();
        let mut observation = SiftObservation::NONE;
        let mut show = |anchor: SiftId, folder: i64| -> Option<Vec<u128>> {
            if observation.is_valid() {
                assert_eq!(
                    unsafe { sift_cancel_observation(app, observation) },
                    SiftStatus::Ok
                );
            }
            let before = windows.len();
            assert_eq!(
                unsafe {
                    sift_observe_messages(
                        app,
                        anchor,
                        folder,
                        500,
                        collect_windows,
                        (&raw mut windows).cast::<c_void>(),
                        &raw mut observation,
                    )
                },
                SiftStatus::Ok
            );
            assert!(
                windows.len() <= before + 1,
                "one registration delivered more than once"
            );
            windows.get(before).cloned()
        };

        let unified = show(SiftId::from_u128(0), 0).expect("the unified inbox delivered");
        let whole = show(account, 0).expect("the account delivered");
        assert_eq!(
            whole, unified,
            "one account is the whole of the unified inbox"
        );
        assert!(whole.contains(&moved) && whole.len() > 1);

        let in_inbox = show(account, inbox).expect("the Inbox delivered");
        assert!(
            !in_inbox.contains(&moved),
            "the Inbox lists a message recorded only in Sent"
        );
        assert_eq!(in_inbox.len(), whole.len() - 1);

        assert_eq!(
            show(account, sent),
            Some(vec![moved]),
            "Sent is not exactly the message recorded there"
        );

        // Nothing in the bin, so nothing arrives — the shell, not the layer, empties the list.
        assert_eq!(
            show(account, trash),
            None,
            "an empty folder delivered a window"
        );

        // And back to the whole account after a folder, which is a fresh window rather than a
        // diff against the folder's.
        assert_eq!(show(account, 0), Some(whole));

        let _ = unsafe { sift_shutdown(app) };
    }

    /// An adapter that stops inside the round trips a test names until the test lets it go —
    /// a slow provider, held at the one moment that matters — and otherwise is the account's
    /// own.
    struct Gated {
        inner: sift_app::Live,
        gates: &'static [&'static str],
        entered: std::sync::mpsc::Sender<&'static str>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Gated {
        /// Put a gate in front of `account`'s adapter: the receiver hears each gated round trip
        /// begin, and the sender lets one finish.
        fn install(
            layer: &Layer,
            account: &str,
            gates: &'static [&'static str],
        ) -> (
            std::sync::mpsc::Receiver<&'static str>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (entered, entering) = std::sync::mpsc::channel();
            let (release, releasing) = std::sync::mpsc::channel();
            let mut session = layer.session.lock().expect("session");
            let open = session.app_mut().account(account).expect("open");
            let inner = open.adapter.take().expect("an adapter");
            open.adapter = Some(Box::new(Self {
                inner,
                gates,
                entered,
                release: std::sync::Mutex::new(releasing),
            }));
            (entering, release)
        }

        fn hold(&self, what: &'static str) {
            if self.gates.contains(&what) {
                let _ = self.entered.send(what);
                // Bounded, so a test that never lets go fails rather than hangs.
                let _ = self
                    .release
                    .lock()
                    .expect("gate")
                    .recv_timeout(std::time::Duration::from_secs(30));
            }
        }
    }

    impl sift_provider::erased::ErasedAdapter for Gated {
        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            self.inner.capabilities()
        }
        fn enumerate_folders(
            &self,
        ) -> Result<Vec<sift_provider::adapter::RemoteFolder>, sift_provider::erased::ProviderError>
        {
            self.inner.enumerate_folders()
        }
        fn delta(
            &self,
            folder: &sift_provider::adapter::RemoteFolderId,
            cursor: Option<&sift_provider::adapter::Cursor>,
        ) -> Result<sift_provider::adapter::Delta, sift_provider::erased::ProviderError> {
            self.hold("delta");
            self.inner.delta(folder, cursor)
        }
        fn fetch_envelopes(
            &self,
            ids: &[sift_provider::adapter::RemoteMessageId],
        ) -> Result<Vec<sift_provider::adapter::Envelope>, sift_provider::erased::ProviderError>
        {
            self.inner.fetch_envelopes(ids)
        }
        fn structure(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, sift_provider::erased::ProviderError>
        {
            self.inner.structure(id)
        }
        fn fetch_part(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
            part: &str,
        ) -> Result<Vec<u8>, sift_provider::erased::ProviderError> {
            self.hold("fetch_part");
            self.inner.fetch_part(id, part)
        }
        fn fetch_source(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Option<Vec<u8>>, sift_provider::erased::ProviderError> {
            self.inner.fetch_source(id)
        }
        fn authentication(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<
            sift_provider::adapter::AuthenticationReport,
            sift_provider::erased::ProviderError,
        > {
            self.inner.authentication(id)
        }
        fn apply(
            &self,
            batch: &[sift_provider::adapter::WireMutation],
        ) -> Result<
            Vec<sift_provider::adapter::MutationOutcome>,
            sift_provider::erased::ProviderError,
        > {
            self.hold("apply");
            self.inner.apply(batch)
        }
        fn watch(
            &self,
            folders: &[sift_provider::adapter::RemoteFolderId],
        ) -> Result<(), sift_provider::erased::ProviderError> {
            self.inner.watch(folders)
        }
        fn search(
            &self,
            terms: &[sift_provider::adapter::SearchTerm],
            limit: usize,
        ) -> Result<
            Vec<sift_provider::adapter::RemoteMessageId>,
            sift_provider::erased::ProviderError,
        > {
            self.hold("search");
            self.inner.search(terms, limit)
        }
        fn present_credential(&self, secret: &str) {
            self.inner.present_credential(secret);
        }
        fn mailbox_address(&self) -> Result<Option<String>, sift_provider::erased::ProviderError> {
            self.inner.mailbox_address()
        }
        fn wire_bytes(&self) -> (u64, u64) {
            self.inner.wire_bytes()
        }
    }

    /// Wait for the gated round trip to begin — the worker is inside the provider now.
    fn entered(entering: &std::sync::mpsc::Receiver<&'static str>, what: &str) {
        assert_eq!(
            entering
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("the round trip never began"),
            what
        );
    }

    /// One call a shell makes on its loop, driven with a message.
    type LoopCall = fn(*mut SiftApp, SiftId) -> SiftStatus;

    /// #262, #182, D-122 — a server search lets go of the session across its provider round
    /// trip. While the worker is inside the provider's search, every call the shell's loop makes
    /// that takes the session — the next keystroke's local search, a selection, a thread, a
    /// query check, a gesture — returns at once.
    ///
    /// And correctness holds across the gap: a local search made meanwhile supersedes the
    /// server half, whose answer is then never delivered; and an account removed while its
    /// request was out contributes nothing and is written to by nothing, its half reported as
    /// not completed rather than failing the search.
    #[test]
    fn a_server_search_lets_go_of_the_session_across_its_round_trip() {
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let (entering, release) = Gated::install(layer, "mail", &["search"]);
        let answers: &'static Answers = Box::leak(Box::default());

        // The query changes while the provider is being asked.
        let _ = ask_server(app, "quokka", answers);
        entered(&entering, "search");
        let handle = app as usize;
        let calls: [(&str, LoopCall); 6] = [
            ("sift_search", |app, _| {
                let query = "quokka";
                let mut out = core::mem::MaybeUninit::uninit();
                unsafe {
                    sift_search(
                        app,
                        query.as_ptr(),
                        query.len(),
                        SiftId::from_u128(0),
                        0,
                        20,
                        out.as_mut_ptr(),
                    )
                }
            }),
            ("sift_select", |app, message| unsafe {
                sift_select(app, &raw const message, 1)
            }),
            ("sift_thread_rows", |app, message| {
                let mut out = core::mem::MaybeUninit::uninit();
                unsafe { sift_thread_rows(app, message, 10, out.as_mut_ptr()) }
            }),
            ("sift_check_query", |app, _| {
                let query = "from:alice";
                let mut out = core::mem::MaybeUninit::uninit();
                unsafe { sift_check_query(app, query.as_ptr(), query.len(), out.as_mut_ptr()) }
            }),
            ("sift_invoke_action", |app, _| {
                do_action(app, "message.mark-read")
            }),
            ("sift_message_row", |app, message| {
                let mut out = core::mem::MaybeUninit::uninit();
                unsafe { sift_message_row(app, message, out.as_mut_ptr()) }
            }),
        ];
        for (entry, call) in calls {
            assert!(
                returns_promptly(move || {
                    let _ = call(handle as *mut SiftApp, message);
                }),
                "{entry} waited for a server search's round trip"
            );
        }
        release.send(()).expect("released");
        settle(app);
        assert!(
            answers.lock().expect("answers").is_empty(),
            "an answer to a query superseded during its round trip was delivered"
        );

        // The account goes while the provider is being asked.
        let account = {
            let session = layer.session.lock().expect("session");
            session
                .app()
                .accounts()
                .find(|(n, _)| n.as_str() == "mail")
                .expect("the account")
                .1
                .id
                .as_u128()
        };
        let generation = ask_server(app, "quokka", answers);
        entered(&entering, "search");
        let removals: &'static AccountAnswers = Box::leak(Box::default());
        let (asked, asking) = std::sync::mpsc::channel();
        assert!(
            returns_promptly(move || {
                let _ = asked.send(ask_forget(handle as *mut SiftApp, account, removals));
            }),
            "asking for an account's removal waited for its search's round trip"
        );
        // #271: the removal runs on its own lane, beside the search, and is answered while the
        // search is still inside the provider.
        let removal = asking.recv().expect("a ticket");
        assert_eq!(removals.wait(removal).status, SiftStatus::Ok);
        release.send(()).expect("released");
        settle(app);
        let answers = answers.lock().expect("answers");
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(answers[0].generation, generation);
        assert_eq!(answers[0].status, SiftStatus::Ok, "{answers:?}");
        assert_eq!(
            answers[0].rows, 0,
            "the removed account's mail was answered"
        );
        assert_eq!(answers[0].failed, 1, "{answers:?}");
        assert!(
            layer
                .session
                .lock()
                .expect("session")
                .app()
                .accounts()
                .next()
                .is_none(),
            "the search brought the removed account back"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    /// #262 — the runtime panel's flush is asked, not made: the call returns at once, the
    /// round trip runs on the worker with the session let go of, and the answer — with its
    /// counts — arrives on the hop.
    #[test]
    fn a_flush_returns_at_once_and_is_answered_on_the_hop() {
        let app = start(run_inline, ignored_root());
        let name = "mail";
        let message = hostile_message(app);
        assert_eq!(
            unsafe { sift_set_writes_enabled(app, name.as_ptr(), name.len(), 1) },
            SiftStatus::Ok
        );
        assert_eq!(
            unsafe { sift_select(app, &raw const message, 1) },
            SiftStatus::Ok
        );
        assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let (entering, release) = Gated::install(layer, name, &["apply"]);

        let flushes: &'static Flushes = Box::leak(Box::default());
        let ticket = ask_flush(app, name, flushes);
        entered(&entering, "apply");
        // The provider is being asked. Nothing has been answered, and the session is free.
        assert!(
            flushes.take(ticket).is_none(),
            "answered before it was sent"
        );
        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
                drop(live.session.lock().expect("session"));
            }),
            "the flush held the session across its round trip"
        );
        release.send(()).expect("released");
        settle(app);
        let answered = flushes.take(ticket).expect("the flush was answered");
        assert_eq!(answered.status, SiftStatus::Ok);
        let flushed = answered
            .flush
            .expect("an answer with Ok carries its counts");
        assert_eq!(flushed.authorized, 1);
        assert_eq!(flushed.issued, 1, "the archive was not sent");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// #262 — a save of an attachment returns before the part is fetched: the worker is held
    /// inside the fetch, the call has already returned, the session is free, and nothing is on
    /// disk until the provider answers. Then the file is written and the answer arrives.
    #[test]
    fn a_save_returns_before_its_fetch_and_is_written_off_the_loop() {
        let directory = scratch();
        let app = start(run_inline, ignored_root());
        let message = hostile_message(app);
        let _document = open(app, message);
        let (status, plan) = plan_save(app, message, "2", directory.to_str().expect("utf-8"));
        assert_eq!(status, SiftStatus::Ok);
        let shown = std::path::PathBuf::from(text(plan.final_path));
        let layer = unsafe { layer(app) }.expect("a live layer");
        let (entering, release) = Gated::install(layer, "mail", &["fetch_part"]);

        let heard: &'static Heard = Box::leak(Box::default());
        let (status, ticket) = ask_save(app, plan.plan, heard);
        assert_eq!(status, SiftStatus::Ok);
        entered(&entering, "fetch_part");
        assert!(
            heard.take(ticket).is_none(),
            "answered before it was fetched"
        );
        assert!(!shown.exists(), "written before the part arrived");
        let handle = app as usize;
        assert!(
            returns_promptly(move || {
                let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
                drop(live.session.lock().expect("session"));
            }),
            "the save held the session across its fetch"
        );
        release.send(()).expect("released");
        let saved = heard.answer(app, ticket);
        assert_eq!(saved.status, SiftStatus::Ok);
        assert!(shown.exists(), "the shown path was not written");
        let _ = unsafe { sift_shutdown(app) };
    }

    /// #262's guard — a provider round trip made on the thread that initialized the layer, the
    /// shell's loop, fails a debug build; the same round trip on a job's thread does not. And a
    /// blocking stream call made there is answered with the caught-panic status rather than
    /// run.
    #[test]
    #[cfg(debug_assertions)]
    fn a_round_trip_on_the_shells_loop_fails_a_debug_build() {
        let app = start(run_inline, ignored_root());
        let message = ordinary_message(app);
        let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
        let layer = unsafe { layer(app) }.expect("a live layer");

        // The synchronous open the harness drives reaches the provider in the calling thread.
        let on_the_loop = {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut session = layer.session.lock().expect("session");
                session.app_mut().open_document(id, false, false)
            }));
            std::panic::set_hook(previous);
            caught
        };
        assert!(
            on_the_loop.is_err(),
            "a provider round trip on the shell's loop went unnoticed"
        );
        let in_a_job = as_a_job(move || {
            let mut session = layer.session.lock().unwrap_or_else(|p| p.into_inner());
            session.app_mut().open_document(id, false, false).is_ok()
        });
        assert!(in_a_job, "the same round trip off the loop was refused");

        let mut mime = SiftStr::null();
        let status = unsafe { sift_resource_begin(core::ptr::null_mut(), &raw mut mime) };
        assert_eq!(
            status,
            SiftStatus::Panicked,
            "a blocking stream call on the shell's loop was run"
        );
        let _ = unsafe { sift_shutdown(app) };
    }

    // ── #271: account work is asked, not made ─────────────────────────────────────────────

    /// A layer whose hops wait for the test to run them, configured with one browser kind's
    /// client and the scheme it returns on.
    fn start_holding_configured(posted: &'static Posted, kind: &str) -> *mut SiftApp {
        ephemeral();
        let clients: &'static str = Box::leak(format!("{kind}={DERIVED_CLIENT}").into_boxed_str());
        let schemes: &'static str = Box::leak(
            sift_foundation::identifiers::callback_scheme_for(DERIVED_CLIENT).into_boxed_str(),
        );
        let mut app: *mut SiftApp = core::ptr::null_mut();
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: hold_post,
            schedule_context: core::ptr::from_ref(posted).cast_mut().cast(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(clients),
            registered_schemes: SiftStr::new(schemes),
            core_dumps_disabled: 1,
        };
        assert_eq!(
            unsafe { sift_initialize(callbacks(), init, &raw mut app) },
            SiftStatus::Ok
        );
        app
    }

    /// The launch's open is a request: answered on the hop, and asked once.
    #[test]
    fn the_launch_is_opened_on_the_worker_and_answered_on_the_hop() {
        let posted: &'static Posted = Box::leak(Box::default());
        let app = start_holding(posted);
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let mut ticket = 0;
        assert_eq!(
            unsafe { sift_request_open(app, heard_answer, answers.context(), &raw mut ticket) },
            SiftStatus::Ok
        );
        settle(app);
        assert!(
            answers.take(ticket).is_none(),
            "the open was answered somewhere other than the shell's loop"
        );
        run_posted(posted);
        assert_eq!(answers.wait(ticket).status, SiftStatus::Ok);
        let mut again = 0;
        assert_eq!(
            unsafe { sift_request_open(app, heard_answer, answers.context(), &raw mut again) },
            SiftStatus::Failed,
            "the container was opened twice"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A browser sign-in's completion returns at once with a ticket, runs on the worker, and is
    /// answered on the hop. A callback that matches no flow adds nothing and reaches no token
    /// endpoint; one with no flow begun is refused in the call.
    #[test]
    fn a_sign_in_is_completed_on_the_worker_and_answered_on_the_hop() {
        let kind = kinds()[0];
        let posted: &'static Posted = Box::leak(Box::default());
        let app = start_holding_configured(posted, kind);
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let ask = |callback: &str| {
            let name = "Work";
            let mut ticket = 0;
            let status = unsafe {
                sift_request_authorization(
                    app,
                    callback.as_ptr(),
                    callback.len(),
                    name.as_ptr(),
                    name.len(),
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            };
            (status, ticket)
        };
        let forged = format!(
            "{}?state=not-the-state&code=a-code",
            sift_app::authorize::redirect_uri(DERIVED_CLIENT)
        );

        // No flow begun: nothing to complete, and nothing queued.
        assert_eq!(ask(&forged).0, SiftStatus::Failed);

        begin(app, kind).expect("began");
        let (status, ticket) = ask(&forged);
        assert_eq!(status, SiftStatus::Ok, "the call itself refused");
        assert_ne!(ticket, 0);
        settle(app);
        assert!(
            answers.take(ticket).is_none(),
            "the completion was answered somewhere other than the shell's loop"
        );
        run_posted(posted);
        let answered = answers.wait(ticket);
        assert_eq!(answered.status, SiftStatus::Failed);
        assert_eq!(answered.account, 0);
        assert_eq!(
            unsafe { sift_account_count(app) },
            0,
            "a forged callback added an account"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// A new password is written on the worker and answered on the hop, and a label no account
    /// has is answered as failed there rather than refused in the call.
    #[test]
    fn a_new_password_is_written_on_the_worker_and_answered_on_the_hop() {
        let posted: &'static Posted = Box::leak(Box::default());
        let app = start_holding(posted);
        replayed_servers(app);
        let kind = sift_app::authorize::password_kinds()
            .next()
            .expect("a password kind")
            .kind
            .as_str();
        let signins: &'static SignIns = Box::leak(Box::default());
        assert_eq!(
            begin_password_account(
                app,
                kind,
                "mail.example.com",
                "someone",
                "a-password",
                "home",
                signins
            ),
            SiftStatus::Ok
        );
        settle(app);
        run_posted(posted);
        assert_eq!(unsafe { sift_account_count(app) }, 1);

        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let set = |label: &str| {
            let password = "another-password";
            let mut ticket = 0;
            assert_eq!(
                unsafe {
                    sift_request_set_password(
                        app,
                        label.as_ptr(),
                        label.len(),
                        password.as_ptr(),
                        password.len(),
                        heard_answer,
                        answers.context(),
                        &raw mut ticket,
                    )
                },
                SiftStatus::Ok
            );
            ticket
        };
        let home = set("home");
        let nobody = set("nobody");
        settle(app);
        assert!(
            answers.take(home).is_none() && answers.take(nobody).is_none(),
            "a new password was answered somewhere other than the shell's loop"
        );
        run_posted(posted);
        assert_eq!(answers.wait(home).status, SiftStatus::Ok);
        assert_eq!(answers.wait(nobody).status, SiftStatus::Failed);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// FR-4 while a sync has the account lent: the removal runs on its own lane, beside the
    /// sync that is inside a round trip, and is answered before that round trip ends. The sync
    /// then finds no account, writes nothing, and drops its adapter.
    #[test]
    fn a_removal_is_made_beside_a_lent_sync_and_is_safe() {
        let app = start(run_inline, ignored_root());
        let _ = hostile_message(app);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let (account, root) = {
            let session = layer.session.lock().expect("session");
            let id = session
                .app()
                .accounts()
                .find(|(n, _)| n.as_str() == "mail")
                .expect("the account")
                .1
                .id
                .as_u128();
            (id, session.app().root.clone().expect("a scratch root"))
        };
        let naming = move || -> Vec<String> {
            let stem = format!(
                "{}",
                sift_foundation::identity::AccountId::from_u128(account)
            );
            std::fs::read_dir(&root)
                .expect("readable")
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.starts_with(&stem))
                .collect()
        };
        assert!(!naming().is_empty(), "the account wrote nothing to remove");

        let (entering, release) = Gated::install(layer, "mail", &["delta"]);
        let name = "mail";
        assert_eq!(
            unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
            SiftStatus::Ok
        );
        entered(&entering, "delta");
        assert!(
            layer.session.lock().expect("session").app().any_lent(),
            "the sync did not have the account lent"
        );

        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let ticket = ask_forget(app, account, answers);
        // Answered while the sync is still inside the provider: nothing on the loop, and
        // nothing on the account lane, waited for it.
        assert_eq!(answers.wait(ticket).status, SiftStatus::Ok);
        assert_eq!(unsafe { sift_account_count(app) }, 0);
        assert!(naming().is_empty(), "files survived: {:?}", naming());

        // The sync comes back to nothing.
        for _ in 0..16 {
            let _ = release.send(());
        }
        settle(app);
        assert_eq!(unsafe { sift_account_count(app) }, 0);
        assert!(
            !layer.session.lock().expect("session").app().any_lent(),
            "the removed account's adapter is still counted as out"
        );
        assert!(
            naming().is_empty(),
            "the sync wrote into the removed account: {:?}",
            naming()
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }

    /// #262's guard covers the work the requests above moved (#271): made directly on the
    /// thread that initialized the layer — the shell's loop — a removal and a new password
    /// fail a debug build before they reach the disk or the credential store. Asked for
    /// through their requests, the same work runs on the worker and succeeds.
    #[test]
    #[cfg(debug_assertions)]
    fn account_work_on_the_shells_loop_fails_a_debug_build() {
        let app = start(run_inline, ignored_root());
        replayed_servers(app);
        let kind = sift_app::authorize::password_kinds()
            .next()
            .expect("a password kind")
            .kind
            .as_str();
        let (outcome, ..) = add_password_account(
            app,
            kind,
            "mail.example.com",
            "someone",
            "a-password",
            "home",
        )
        .expect("asked");
        assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
        let layer = unsafe { layer(app) }.expect("a live layer");
        let on_the_loop = |work: &dyn Fn() -> Result<(), String>| -> String {
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .expect_err("it ran on the shell's loop and nothing failed");
            caught.downcast_ref::<String>().cloned().unwrap_or_default()
        };
        let why = on_the_loop(&|| {
            sift_app::App::set_password_held(
                &mut crate::layer::Held::new(layer),
                "home",
                "another-password",
            )
        });
        assert!(why.contains("shell's loop"), "{why}");
        let why = on_the_loop(&|| {
            sift_app::App::forget_account_held(&mut crate::layer::Held::new(layer), "home")
                .map(|_| ())
        });
        assert!(why.contains("shell's loop"), "{why}");

        // The account the failed removal had already closed is gone from the application; the
        // request path erases what is left of a second one without tripping anything.
        let (outcome, second, _) = add_password_account(
            app,
            kind,
            "mail.example.com",
            "someone",
            "a-password",
            "work",
        )
        .expect("asked");
        assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
        assert_eq!(forget(app, second), SiftStatus::Ok);
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }
}
