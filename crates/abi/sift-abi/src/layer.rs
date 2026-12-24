//! The running layer behind [`SiftApp`](crate::entry::SiftApp), and the main-loop hop.
//!
//! # The hop nothing implemented
//!
//! D-48's first rule is that **"every observer callback is delivered on the shell's own main
//! loop. The layer performs the hop; the shell never does."** The reasoning is stated: both
//! toolkits require view mutation on their own loop, and D-19 chose a work-stealing runtime,
//! so a completion lands on an arbitrary worker. If the layer does not hop, both shells grow
//! a hand-rolled marshal and the two will not be the same marshal.
//!
//! Nothing implemented it. `SiftHostCallbacks` carries D-67's callbacks and none of them is a
//! main-loop post, and there was no `pump`, `tick` or `drain` anywhere. A layer cannot hop
//! onto a loop it has no handle to, so the shell supplies one — **once, at initialization**,
//! beside the host callbacks it already supplies once.
//!
//! The shell's obligation is one line: when [`SiftSchedule`] is called, arrange for
//! [`sift_run_scheduled`] to be called with that ticket on the main loop, and return
//! immediately. On macOS that is `DispatchQueue.main.async`.
//!
//! # Why a ticket rather than a pointer
//!
//! The alternative is handing the shell a context pointer to call back with. A shell that
//! dropped one — a window closing between the post and the turn of the loop — would leak the
//! box behind it, and NFR-12 finds that in fourteen days. A ticket is an index into a slab
//! the layer owns, so a shutdown can reclaim every ticket the shell never ran, and a ticket
//! run twice or run after shutdown resolves to nothing instead of to freed memory.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use sift_session::Session;

use crate::host::SiftHostCallbacks;

mod post;
mod reply;

pub(crate) use post::*;
pub(crate) use reply::*;

/// Run a scheduled item. The shell calls this, on its main loop, with the ticket it was given.
pub type SiftRun = extern "C" fn(ticket: u64);

/// Arrange for `run(ticket)` to happen on the shell's main loop, and return immediately.
///
/// **It must not run it inline.** Running it inline would deliver a callback from inside the
/// call that produced it, which is the reentrancy D-48 forbids outright.
///
/// **It is called from any thread**, and that is the point of it: a sync finishes on the
/// layer's worker, and this is how its completion reaches the main loop. On macOS that is
/// `DispatchQueue.main.async`, which is safe from anywhere.
pub type SiftSchedule = extern "C" fn(context: *mut core::ffi::c_void, run: SiftRun, ticket: u64);

/// Arm a coalescing platform timer, and call `run(ticket)` on the main loop when it fires.
///
/// **The leeway is the whole point.** D-25 rejects the async runtime's own timer precisely
/// because it cannot tell the kernel "this may fire late, batch it with something else", and
/// that hint is the entire mechanism by which wakeups coalesce. A shell that ignores
/// `leeway_millis` and arms an exact timer satisfies this signature and fails NFR-11.
///
/// On macOS this is a dispatch source timer with an explicit leeway; on Linux, an
/// absolute-mode timer file descriptor.
///
/// **Called from any thread**, like [`SiftSchedule`]: the re-arm after a wheel fire happens
/// where the fire's work finished, which is the layer's worker.
pub type SiftArmTimer = extern "C" fn(
    context: *mut core::ffi::c_void,
    run: SiftRun,
    ticket: u64,
    delay_millis: u64,
    leeway_millis: u64,
);

/// What the layer needs from the shell that the host callbacks do not carry.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftInit {
    /// The container the application's files live under — UTF-8, pointer and length.
    ///
    /// **The shell supplies it; the layer never computes one.** The container API is platform
    /// code, and D-1's economics rest on the core having no platform toolkit. Deriving a path
    /// from `$HOME` would also be wrong under both the macOS sandbox and Flatpak, and would
    /// give the test harness no way to ask for a scratch root.
    pub container_root: crate::repr::SiftStr<'static>,
    /// D-48's hop.
    pub schedule: SiftSchedule,
    pub schedule_context: *mut core::ffi::c_void,
    /// D-25's platform timer, armed by the shell on the layer's behalf.
    ///
    /// It shares `schedule_context`: both are the same shell object, and a second context
    /// would be a second thing to keep alive for no gain. The layer computes *when* from its
    /// own wheel; the shell owns the one thing only it can do, which is asking the platform
    /// for a timer that is allowed to fire late.
    pub arm_timer: SiftArmTimer,
    /// The OAuth clients this bundle was configured with, one `kind=client` per line — empty
    /// where there are none.
    ///
    /// **Keyed by the register's opaque kind string, never by a provider name.** D-12 keeps
    /// the name out of this boundary; a kind is a string the layer hands out through
    /// `sift_providers` and takes back, and a shell copies it from its bundle without reading
    /// it. One client per kind, because an identifier one identity platform issued means
    /// nothing to another. A kind with none is absent from the add-account choices.
    ///
    /// **Configuration, not a secret.** A public client's identifier appears in every
    /// authorization URL it generates, which is why PKCE exists; D-88 forbids an embedded
    /// secret outright. It is stated once, here, rather than repeated at every call, because
    /// the layer needs it for three things a shell should not be answering separately.
    ///
    /// Neither a kind nor a client identifier contains a newline or `=`, so this needs no
    /// escaping.
    pub oauth_clients: crate::repr::SiftStr<'static>,
    /// Every URI scheme this shell's bundle claims, separated by newlines — D-36 and D-109.
    ///
    /// **A fact, not a conclusion, and the difference is the bug this replaced.** The macOS
    /// shell used to pass a boolean saying the scheme was registered, hardcoded to true beside
    /// a comment asserting the Info.plist did it. A configuration shipped without the derived
    /// scheme, the layer was told otherwise, D-71's refusal could not fire, and the failure
    /// surfaced as a browser page after the user had granted consent.
    ///
    /// A bundle is what registers a scheme, so only a shell can report this. Deciding what it
    /// *means* — which scheme this client requires, and whether it is among them — is the
    /// layer's, where the derivation already lives and where one rule serves both shells.
    ///
    /// A URI scheme cannot contain a newline, so this needs no escaping.
    pub registered_schemes: crate::repr::SiftStr<'static>,
    /// D-35 and Q-20 — `1` where the shell lowered the core-dump limit to zero and read it back
    /// as zero, `0` otherwise, including where it did not try.
    ///
    /// **Measured by the shell, recorded by the layer.** The limit has to be lowered before
    /// anything else at launch, which is before the layer exists; the layer's part is writing
    /// the answer into NFR-55's log with the launch, so the readback is kept beside every
    /// later line rather than only on a panel nobody had open.
    pub core_dumps_disabled: u8,
}

/// The layer, as one process holds it.
pub(crate) struct Layer {
    pub(crate) session: Mutex<Session>,
    /// The accounts a call from the shell's loop was refused for as busy, by name, each with
    /// its identity — D-122.
    ///
    /// **Why a refusal is remembered.** A call that needs an account's adapter while a job has
    /// it out is refused at once rather than waiting on the shell's loop for the job, and the
    /// shell asks again when told the account is back: the main-loop hop that follows a job
    /// finds each entry here whose account is home, removes it, and invokes the
    /// `account_returned` host callback. Bounded by the number of accounts, because an entry is
    /// keyed on the account rather than appended per refusal.
    pub(crate) refused: Mutex<BTreeMap<String, u128>>,
    /// D-67's eight, registered **once** and unregistered only at shutdown.
    ///
    /// Held from initialization rather than at first use because a host callback has no
    /// observation and therefore no generation to discard by — there is nothing to register
    /// it against later. They are invoked as the states they carry become computable; the
    /// set is closed and stored whole so that a shell cannot be asked for one it did not
    /// supply.
    pub(crate) host: SiftHostCallbacks,
    pub(crate) schedule: SiftSchedule,
    pub(crate) schedule_context: usize,
    /// D-25's platform timer. Shares `schedule_context`.
    pub(crate) arm_timer: SiftArmTimer,
    /// Whether a platform timer is outstanding.
    ///
    /// **One at a time, or an account added is a wakeup added.** Every path that changes what
    /// is armed — initialization, adding an account, opening a container — has to make sure a
    /// timer exists, and without this each of them would arm its own. Five accounts added in
    /// one session would then be five timers firing a second apart, which is precisely the
    /// per-account sleep loop the wheel exists to replace.
    pub(crate) timer_pending: std::sync::atomic::AtomicBool,
    /// The outstanding platform timer's ticket and when it is due, while one is armed and has
    /// not yet run — what [`hasten_timer`] compares an earlier deadline against.
    pub(crate) timer_posted: Mutex<Option<(u64, std::time::Instant)>>,
    /// Observation handle to the shell's callback for it.
    pub(crate) sinks: Mutex<BTreeMap<u64, Sink>>,
    /// Open documents, by token.
    ///
    /// A rendered body outlives the call that produced it: the shell holds the HTML while it
    /// renders and resolves resources against the token afterwards. So the strings live here,
    /// keyed on the token, and closing the document is the one gesture that both revokes the
    /// token and frees them — one lifetime rather than two that can disagree.
    pub(crate) documents: Mutex<BTreeMap<String, OpenDocument>>,
    /// Who each body request is answered to, between the call that asks and the hop that
    /// answers (#258).
    pub(crate) bodies: Mutex<BodySinks>,
    /// NFR-53's resolved save plans, by handle. A plan is *the* thing the user was shown, so
    /// writing takes the handle rather than a path — re-deriving a path at write time would
    /// let the written one differ from the shown one, which is the whole requirement.
    pub(crate) plans: Mutex<BTreeMap<u64, sift_app::attachment::SavePlan>>,
    pub(crate) next_plan: Mutex<u64>,
    /// The authorization in progress, if any.
    ///
    /// **The layer holds it, not the shell.** PKCE binds the exchange to the process that
    /// started the flow, and a shell holding the client identifier and the address would be a
    /// shell that could be asked to complete a flow it did not begin.
    pub(crate) flows: Mutex<Flow>,
    /// FR-34's tables. Held because their rows are borrowed, and replaced by each call rather
    /// than accumulated — a debug panel that grew its own memory would be measuring itself.
    pub(crate) queue_rows: Mutex<Vec<crate::entry::SiftQueued<'static>>>,
    pub(crate) memory_rows: Mutex<Vec<crate::entry::SiftSubsystemBytes<'static>>>,
    pub(crate) cache_rows: Mutex<Vec<crate::entry::SiftCache<'static>>>,
    pub(crate) stage_rows: Mutex<Vec<crate::repr::SiftStr<'static>>>,
    pub(crate) setting_rows: Mutex<Vec<crate::entry::SiftSetting<'static>>>,
    /// The account list, and the text it borrows.
    ///
    /// **A shell cannot name an account without this.** Every other account-taking entry point
    /// takes a label, and until now nothing across the boundary said what the labels were —
    /// so a shell could add an account and then never sync, pause, authorize or flush it
    /// again, and the runtime panel asked the user to type one in.
    pub(crate) account_rows: Mutex<Vec<crate::entry::SiftAccount<'static>>>,
    /// Each account's label and kind, paired. Paired rather than concatenated so that an
    /// index cannot mean one account's name and another's kind.
    pub(crate) account_names: Mutex<Vec<(String, String)>>,
    /// One account's folders as last listed (#196), and the text they borrow — held for the
    /// reason the account list is, and replaced by each call.
    pub(crate) folder_rows: Mutex<Vec<crate::entry::SiftFolder<'static>>>,
    /// Each folder's name and role, paired for the reason the account list's are.
    pub(crate) folder_names: Mutex<Vec<(String, String)>>,
    /// The tags last listed for a selection or an account (#312), and the names they borrow —
    /// one table for both calls, replaced by each.
    pub(crate) tag_rows: Mutex<Vec<crate::entry::SiftTag<'static>>>,
    pub(crate) tag_names: Mutex<Vec<sift_session::Tag>>,
    /// One account's tag tree as last listed (#341), and the text it borrows — replaced by
    /// each call, apart from the tag table so a sheet's offer and the sidebar never free each
    /// other's rows.
    pub(crate) tag_tree_rows: Mutex<Vec<crate::entry::SiftTagNode<'static>>>,
    pub(crate) tag_tree: Mutex<Vec<sift_session::TagNode>>,
    /// The saved searches as last listed (FR-44), and each one's name and query, paired for
    /// the reason the account list's are — replaced by each call.
    pub(crate) saved_rows: Mutex<Vec<crate::entry::SiftSavedSearch<'static>>>,
    pub(crate) saved_text: Mutex<Vec<(String, String)>>,
    /// FR-20's vocabulary as last listed, and the joined value words its records borrow.
    pub(crate) query_operators: Mutex<(Vec<crate::entry::SiftQueryOperator<'static>>, Vec<String>)>,
    /// How the last query checked was read, token by token. Its text is the grammar's own
    /// `'static` words, so only the records need holding.
    pub(crate) query_check: Mutex<Vec<crate::entry::SiftQueryToken<'static>>>,
    /// The add-account choices last listed. The text they borrow is the register's own and
    /// lives for the process; the rows are held here for the same reason every other table is.
    pub(crate) provider_rows: Mutex<Vec<crate::entry::SiftProvider<'static>>>,
    /// The last account setting read back, held for the string handed out.
    pub(crate) account_setting_value: Mutex<String>,
    /// D-89's last answer — the label of an account on the same mailbox — held for the string
    /// handed out.
    pub(crate) same_mailbox: Mutex<String>,
    /// D-49's condition, per account, as the shell was last told it.
    ///
    /// **What makes the push a push.** The condition is computable at any moment and a shell
    /// can poll it, but FR-2's re-authentication has to reach a user with no window open —
    /// and a window-less process has nothing to poll from. So the layer compares against what
    /// it last said and calls the host callback on a change, which is also what keeps the
    /// callback from firing on every delivery with the same answer.
    ///
    /// Held as the condition itself rather than its wire value, so a change can be written to
    /// NFR-55's log by name, from and to.
    pub(crate) conditions: Mutex<BTreeMap<u128, sift_foundation::condition::AccountCondition>>,
    /// What each account's status line last said beside its condition — when it last synced,
    /// why its server is unreachable, and why it refused access — so a change to any is pushed
    /// like a condition's (#250), and only on a change.
    pub(crate) statuses: Mutex<BTreeMap<u128, (i64, u32, u32)>>,
    /// FR-23's new mail, computed on the worker and waiting for the main-loop hop that
    /// announces it — by account, so that two fires landing before one hop merge into one
    /// announcement rather than two.
    ///
    /// **Bounded by the number of accounts**, because an entry is merged rather than
    /// appended: a main loop that stalled for an hour holds one entry per account, not sixty.
    /// And it is not dropped when a hop finds nothing else to do, because "delivered and unread
    /// at that moment" cannot be recomputed afterwards — an announcement lost here is lost.
    pub(crate) new_mail: Mutex<BTreeMap<u128, sift_app::NewMail>>,
    /// D-38's reconciliation notices — how many messages each refused intent did not take
    /// effect on, by account and intent — waiting for the hop that announces them. Merged as
    /// `new_mail` is, so bounded by the accounts times the closed intent set.
    pub(crate) notices: Mutex<BTreeMap<(u128, &'static str), u64>>,
    /// The row `sift_message_row` last handed out, and the text it borrows.
    pub(crate) looked_up: Mutex<Option<sift_app::rows::MessageRow>>,
    /// The thread `sift_thread_rows` last listed (#199), and the text its records borrow.
    pub(crate) thread: Mutex<ThreadRows>,
    /// The text the setting rows borrow. Held separately because the rows are `repr(C)` and
    /// cannot own a `String`.
    pub(crate) setting_values: Mutex<Vec<String>>,
    /// The last search. Held for the same reason every other table here is: the rows are
    /// borrowed, and something has to own them past the call that returns them.
    pub(crate) search: Mutex<SearchResult>,
    /// Which search is current — FR-21's supersession.
    ///
    /// Every local search, every server request and every cancellation takes the next value,
    /// and a server answer is delivered only while its own value is still the current one. So
    /// a slow provider's answer to an older query never replaces the rows of a fresher local
    /// one, which is what typing produces: each keystroke's local half lands at once, and the
    /// server half it outran arrives afterwards and is discarded.
    pub(crate) search_generation: std::sync::atomic::AtomicU64,
    /// The server half of a search: what was asked, and what came back, between the call on
    /// the shell's loop, the worker that runs it, and the hop that delivers it.
    pub(crate) server_search: Mutex<ServerSearch>,
    /// FR-1's sign-in by password, between the call that asks for it, the worker that asks the
    /// server, and the hop that answers the shell (#248).
    pub(crate) sign_in: Mutex<SignIn>,
    /// FR-34's flushes waiting for the worker or for the hop (#262).
    pub(crate) flushes: Mutex<Flushes>,
    /// The account work a shell asked for that waits on the credential store, the disk or a
    /// provider — the launch's open, a browser sign-in's completion, a removal, a new password
    /// — waiting for the worker or for the hop (#271).
    pub(crate) accounts: Mutex<AccountRequests>,
    /// What the launch's open needs, stated at initialization and taken by the one open that
    /// runs (#271). `None` once taken.
    pub(crate) launch: Mutex<Option<Launch>>,
    /// D-19's blocking pool, where a sync and a wheel fire's work run — #49.
    ///
    /// Set once, immediately after the layer is shared, because the thread holds a weak
    /// reference to the layer and there is no layer to refer to until it exists.
    pub(crate) worker: OnceLock<sift_runtime::worker::Worker<Job>>,
    /// The pool's second thread, for the account work a shell asks for (#271) — opening the
    /// container, completing a sign-in, a removal, a new password.
    ///
    /// **A lane of its own, because none of it lends an adapter** and every job on the first
    /// thread may: a removal or a sign-in queued behind a sync would wait for the sync's whole
    /// turn, which is the wait D-122 exists to remove, moved from the loop to the person. The
    /// two run beside each other because nothing either holds is held across a round trip.
    ///
    /// The filter engine's build runs here too (#120): it lends no adapter either, and behind a
    /// sync it would leave every body opened meanwhile without its images for the sync's turn.
    /// Set once, as `worker` is.
    pub(crate) account_worker: OnceLock<sift_runtime::worker::Worker<Job>>,
    /// Whether the shell may still be called from the worker, and the lock that makes that
    /// question answerable.
    ///
    /// **Held across the call it guards.** A worker that checked, released, and then called
    /// the shell could be overtaken by `sift_shutdown` in between and reach a context the
    /// shell has already freed. Holding it is bounded, because both calls it guards return
    /// immediately by contract — they post, they do not run.
    pub(crate) live: Mutex<bool>,
    /// What a test watches to learn that this layer has been dropped, not only that nothing
    /// holds it (#370).
    ///
    /// **Declared last, and that is the point.** An `Arc`'s count reaches zero before its value
    /// is dropped, and a struct's fields are dropped in declaration order, so this one going
    /// means every field above it — the session, and the scratch directory its `App` owns — is
    /// already gone.
    #[cfg(test)]
    pub(crate) dropped_last: std::sync::Arc<()>,
}

/// The session, taken for one held step at a time — D-122.
///
/// What a job that reaches a provider is handed instead of a guard held for its whole walk:
/// every step takes the lock and lets go of it, so a round trip is made with it released and
/// a gesture on the shell's loop waits for a store write rather than for a provider.
pub(crate) struct Held<'a> {
    layer: &'a Layer,
    /// For a call on the shell's loop: the account whose adapter it needs, checked in its first
    /// step so that a lent one is refused rather than waited for.
    refusing: Option<&'a str>,
    /// Whether the first step found that account lent and refused it — [`SiftStatus::Busy`].
    ///
    /// [`SiftStatus::Busy`]: crate::repr::SiftStatus::Busy
    pub(crate) busy: bool,
}

impl<'a> Held<'a> {
    /// For the worker's jobs, which are the ones that lend: every step takes the lock as it is.
    pub(crate) fn new(layer: &'a Layer) -> Self {
        Self {
            layer,
            refusing: None,
            busy: false,
        }
    }

    /// For a job asked for one account — the runtime panel's flush (#262): its first step finds
    /// `account` lent or not under the same hold that would lend it, and a lent one ends the
    /// job there — with [`Held::busy`] set and the refusal remembered — rather than queueing
    /// behind another job's conversation.
    pub(crate) fn refusing_lent(layer: &'a Layer, account: &'a str) -> Self {
        Self {
            layer,
            refusing: Some(account),
            busy: false,
        }
    }
}

impl sift_app::Locked for Held<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut sift_app::App) -> R) -> Option<R> {
        let mut session = self.layer.session.lock().ok()?;
        if let Some(account) = self.refusing.take()
            && self.layer.refuse_if_lent(session.app(), account)
        {
            self.busy = true;
            return None;
        }
        Some(step(session.app_mut()))
    }

    /// A body request was answered on the worker: hop it to the shell's loop now, rather than
    /// when the job that served it ends (#258).
    fn answered(&mut self) {
        let layer = self.layer;
        layer.while_live(|| {
            post(
                layer,
                Task::Answered {
                    layer: core::ptr::from_ref(layer) as usize,
                },
            );
        });
    }
}

impl Layer {
    /// Whether `account` is lent to a job — and if it is, remember that a call was refused for
    /// it, so the shell is told when to ask again (D-122). Called under the session, so the
    /// answer cannot change before the caller acts on it.
    ///
    /// **Never waits.** The job holding the account may hold it for a sync's whole turn, and a
    /// job queued behind it would be a second conversation waiting for the first — D-122. An
    /// account that is not lent — or is not there — is not refused: the job goes on and
    /// reports whatever it finds.
    pub(crate) fn refuse_if_lent(&self, app: &sift_app::App, account: &str) -> bool {
        let Some((name, open)) = app.accounts().find(|(name, _)| name.as_str() == account) else {
            return false;
        };
        if !open.lent {
            return false;
        }
        if let Ok(mut refused) = self.refused.lock() {
            refused.insert(name.clone(), open.id.as_u128());
        }
        true
    }

    /// Run `call` — which reaches the shell — only if the layer has not been shut down, and
    /// keep it from being shut down until `call` returns.
    ///
    /// **Only the worker needs this.** Every other caller is on the shell's own loop, the same
    /// one `sift_shutdown` is called from, so it cannot be overtaken by it.
    pub(crate) fn while_live(&self, call: impl FnOnce()) {
        let Ok(live) = self.live.lock() else {
            return;
        };
        if *live {
            call();
        }
    }

    /// Stop the worker reaching the shell, and stop it taking more work. Waits for nothing but
    /// a post already in progress, which returns immediately by contract — D-70.
    pub(crate) fn retire(&self) {
        if let Ok(mut live) = self.live.lock() {
            *live = false;
        }
        if let Some(worker) = self.worker.get() {
            worker.close();
        }
        if let Some(worker) = self.account_worker.get() {
            worker.close();
        }
    }

    /// Hand work to the worker — account work, and the filter engine's build, to the second
    /// lane. `false` means nothing will run it.
    pub(crate) fn dispatch(&self, job: Job) -> bool {
        use sift_runtime::worker::Submitted;
        let lane = if matches!(job, Job::Accounts | Job::Filter) {
            &self.account_worker
        } else {
            &self.worker
        };
        lane.get()
            .is_some_and(|w| w.submit(job) != Submitted::Closed)
    }
}

// SAFETY: every field is either owned outright or is an integer the layer never dereferences
// on its own. The context values are opaque to the layer — D-67 says so of the host context
// and the same is true of the schedule's — and the session is behind a mutex.
unsafe impl Send for Layer {}
unsafe impl Sync for Layer {}

// **The claim above is checked where it can be.** The session is used from the worker as well
// as from the shell's loop, one at a time under its mutex, which is sound only if it may move
// between threads at all. The `unsafe impl` would hide a session that could not, so this is
// the compiler saying it can.
const _: fn() = || {
    fn is_send<T: Send>() {}
    is_send::<Session>();
};
