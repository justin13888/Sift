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

    /// Hand work to the worker — account work to its own lane. `false` means nothing will run
    /// it.
    pub(crate) fn dispatch(&self, job: Job) -> bool {
        use sift_runtime::worker::Submitted;
        let lane = if job == Job::Accounts {
            &self.account_worker
        } else {
            &self.worker
        };
        lane.get()
            .is_some_and(|w| w.submit(job) != Submitted::Closed)
    }
}

/// Work that runs on the layer's worker rather than on the shell's loop.
///
/// A closed vocabulary rather than a boxed closure, for the reason [`Task`] is one — and
/// because the worker coalesces equal jobs, which is what bounds its queue: there is at most
/// one of each of these waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Job {
    /// A wheel fire came due. Do its work, hop the completion, and re-arm.
    Fire,
    /// A shell asked for one account to be synced now.
    Sync(String),
    /// FR-4's best-effort revocation of a removed account's grant — a provider round trip,
    /// so it runs here and not on the loop that asked for the removal. Its `Debug` names the
    /// kind and not the token it carries.
    Revoke(sift_app::Revocation),
    /// FR-21's server half of a search. **Carries nothing**: the request is read from
    /// [`ServerSearch::request`] when the job runs, so every queued search is equal to every
    /// other and the worker coalesces them into one — the queue holds at most one search
    /// however fast a person types, and the one that runs asks the newest question. It also
    /// keeps the query out of the job's `Debug`, because a query is not retained.
    Search,
    /// FR-1's check of a password sign-in against its server, and the add that follows it.
    /// **Carries nothing**, for the reason [`Job::Search`] does: the sign-in — and the password
    /// in it — is read from [`SignIn::request`], so it is in no job's `Debug` and the queue
    /// holds at most one.
    SignIn,
    /// Body requests waiting for a provider (#258). **Carries nothing**, for the reason
    /// [`Job::Search`] does: the requests are the application's queue, so the worker's holds at
    /// most one of these however many a reader makes.
    Bodies,
    /// FR-34's runtime panel asked for one account's queue to be sent now (#262). The tickets
    /// waiting for it are in [`Flushes`]; two asks for one account coalesce into one job, and
    /// one asked after its flush began is served by another.
    Flush(String),
    /// Account work a shell asked for (#271). **Carries nothing**, for the reason
    /// [`Job::Search`] does: the requests — a password among them — are read from
    /// [`AccountRequests`] in the order they were asked, so none is in a job's `Debug`.
    Accounts,
}

/// The launch's facts, held from initialization to the open (#271).
#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) root: String,
    pub(crate) oauth_clients: String,
    pub(crate) registered_schemes: Vec<String>,
    pub(crate) core_dumps_disabled: bool,
    /// `SIFT_EPHEMERAL`: the tests' scratch session, already opened at initialization —
    /// a temporary directory and no credential store, so nothing for the open to wait on.
    pub(crate) ephemeral: bool,
}

/// Account work asked for and not yet answered, by ticket (#271).
///
/// **Exactly one answer per ticket**, in the order asked: a removal asked after a sign-in is
/// made after it, so a person who adds an account and removes the one it replaces sees both
/// happen in that order.
#[derive(Debug, Default)]
pub(crate) struct AccountRequests {
    /// The last ticket issued. Tickets start at one.
    pub(crate) next: u64,
    pub(crate) waiting: std::collections::VecDeque<(u64, AccountRequest, AnswerSink)>,
    /// Answers made on the worker, waiting for the hop: the status, and the account it names.
    pub(crate) done: Vec<(u64, AnswerSink, crate::repr::SiftStatus, u128)>,
    /// Whether the launch's open has been asked for. It is asked once.
    pub(crate) open_asked: bool,
}

/// One piece of account work (#271).
pub(crate) enum AccountRequest {
    /// Open the container the launch named.
    Open,
    /// Redeem a browser sign-in's callback, with the kind and the client the flow was begun
    /// with.
    Authorize {
        callback: String,
        display_name: String,
        kind: sift_app::authorize::ProviderKind,
        client_id: String,
    },
    /// Remove an account, by D-89's identity.
    Forget(u128),
    /// Store a new password for an account, by label.
    SetPassword { label: String, password: String },
}

/// Names the work and nothing it carries: a callback holds a code, and a password is one.
impl core::fmt::Debug for AccountRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Open => "Open",
            Self::Authorize { .. } => "Authorize",
            Self::Forget(_) => "Forget",
            Self::SetPassword { .. } => "SetPassword",
        })
    }
}

/// Who a piece of account work is answered to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AnswerSink {
    pub(crate) callback: crate::entry::SiftAnswerCallback,
    pub(crate) context: usize,
}

/// Who each body request is answered to (#258).
///
/// **Exactly one answer per ticket.** A request is answered with what it asked for, with a
/// failure, or — where a newer request from the same reader for the same kind superseded it —
/// with a failure the reader discards because its ticket is no longer the one it is waiting
/// for. So a shell that retained its context for the request can release it in the callback.
#[derive(Debug, Default)]
pub(crate) struct BodySinks {
    /// The last ticket issued. Tickets start at one, so zero is never one.
    pub(crate) next: u64,
    /// Every request not yet answered, by ticket.
    pub(crate) sinks: BTreeMap<u64, BodySink>,
    /// The newest request from each reader for each kind — by context and kind. An answer to
    /// any other ticket is stale, and its document is revoked rather than handed over.
    pub(crate) current: BTreeMap<(usize, u8), u64>,
}

/// Where one body request's answer goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodySink {
    pub(crate) context: usize,
    pub(crate) reply: Reply,
}

/// The callback a body request is answered through — one per kind, because each carries a
/// different payload.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Reply {
    Document(crate::entry::SiftDocumentCallback),
    Source(crate::entry::SiftSourceCallback),
    Attachments(crate::entry::SiftAttachmentsCallback),
    /// NFR-53's save (#262).
    Save(crate::entry::SiftSaveCallback),
    /// What a verdict read after a cached open changes (#269).
    Verdict(crate::entry::SiftVerdictCallback),
}

impl Reply {
    /// The kind, as the supersession key reads it.
    pub(crate) const fn kind(self) -> u8 {
        match self {
            Self::Document(_) => 0,
            Self::Source(_) => 1,
            Self::Attachments(_) => 2,
            Self::Save(_) => 3,
            Self::Verdict(_) => 4,
        }
    }

    /// Whether a newer request of this kind from the same reader makes an older one stale.
    ///
    /// **A save never does.** Each is a file the person confirmed by its path, and two saves in
    /// a row are two files: withdrawing the first would drop a write somebody asked for, and
    /// answering a written file as failed would tell them the file is not there when it is.
    pub(crate) const fn supersedes(self) -> bool {
        !matches!(self, Self::Save(_))
    }
}

/// FR-34's flushes asked for and not yet answered, by ticket (#262).
///
/// **Exactly one answer per ticket**, as for a body. A flush job answers the tickets that were
/// waiting when it began, so one asked while a flush was already out is answered by the next
/// flush — which sends what was queued after the first began — rather than by a flush that may
/// not have included it.
#[derive(Debug, Default)]
pub(crate) struct Flushes {
    /// The last ticket issued, shared with nothing else. Tickets start at one.
    pub(crate) next: u64,
    /// Every flush asked for and not yet begun, by ticket: the account, and who to answer.
    pub(crate) waiting: BTreeMap<u64, (String, FlushSink)>,
    /// Answers made on the worker, waiting for the hop.
    pub(crate) done: Vec<(u64, FlushSink, FlushAnswer)>,
}

/// Who a flush is answered to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FlushSink {
    pub(crate) callback: crate::entry::SiftFlushCallback,
    pub(crate) context: usize,
}

/// What a flush came to, before it crosses.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FlushAnswer {
    Flushed(crate::entry::SiftFlush),
    /// Another job had the account's adapter out — D-122 — and the job did not wait for it.
    Busy,
    Failed,
}

/// FR-1's sign-in by password, between the call, the worker and the hop (#248).
///
/// **One at a time.** A newer sign-in replaces an older one that has not been taken, and one
/// already being checked is superseded: its answer is not delivered and — the point — its
/// account is not added, because the person has moved on from the screen that asked.
#[derive(Debug, Default)]
pub(crate) struct SignIn {
    /// The current sign-in. Every request and every cancellation takes the next value.
    pub(crate) generation: u64,
    /// The newest sign-in not yet taken by the worker, with its generation.
    pub(crate) request: Option<(u64, sift_app::signin::PasswordSignIn)>,
    /// Where the answer to the current sign-in goes. Cleared by a cancellation.
    pub(crate) sink: Option<SignInSink>,
    /// The answer computed on the worker, waiting for the main-loop hop.
    pub(crate) done: Option<(u64, SignInAnswer)>,
}

/// The shell's callback for one sign-in, and the context it is handed back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SignInSink {
    pub(crate) generation: u64,
    pub(crate) callback: crate::entry::SiftSignInCallback,
    pub(crate) context: usize,
}

/// What a sign-in came to: one of the `SIFT_SIGN_IN_*` outcomes, the account where one was
/// added, and the mailbox address the server stated, where it stated one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SignInAnswer {
    pub(crate) outcome: u32,
    pub(crate) account: u128,
    pub(crate) address: String,
}

/// FR-21's server half, between the call that asks for it and the delivery that answers it.
#[derive(Debug, Default)]
pub(crate) struct ServerSearch {
    /// The newest request not yet taken by the worker.
    pub(crate) request: Option<SearchRequest>,
    /// Where the answer to the current request goes. Replaced by the next request, and cleared
    /// by a cancellation, so a delivery finds nothing to call once its asker has moved on.
    pub(crate) sink: Option<SearchSink>,
    /// The answer computed on the worker, waiting for the main-loop hop. `None` inside is a
    /// search the store refused.
    pub(crate) done: Option<(u64, Option<sift_app::search::Report>)>,
}

/// One server-half request, as the worker reads it.
pub(crate) struct SearchRequest {
    pub(crate) generation: u64,
    pub(crate) query: String,
    /// Zero is every account — the same anchor [`crate::entry::sift_search`] takes.
    pub(crate) account: u128,
    /// One of that account's folders, or zero for all of them — FR-20's narrowing (#196).
    pub(crate) folder: i64,
    pub(crate) limit: u32,
}

impl core::fmt::Debug for SearchRequest {
    /// Without the query: privacy's *queries are not retained*, and a `Debug` is how one would
    /// end up in a log.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SearchRequest")
            .field("generation", &self.generation)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// The shell's callback for one server-half request, and the context it is handed back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SearchSink {
    pub(crate) generation: u64,
    pub(crate) callback: crate::entry::SiftSearchCallback,
    pub(crate) context: usize,
}

/// One thread's rows, and the text they borrow — held for the reason a search's are.
#[derive(Debug, Default)]
pub(crate) struct ThreadRows {
    /// The rows themselves, owned here; `rows` borrows from them.
    pub(crate) owned: Vec<sift_app::rows::MessageRow>,
    pub(crate) rows: Vec<crate::entry::SiftMessageRow<'static>>,
}

/// One search's results, and the text they borrow.
#[derive(Debug, Default)]
pub(crate) struct SearchResult {
    /// The rows themselves, owned here. The `repr(C)` records below borrow from these, and
    /// something has to hold them past the call that returns them.
    pub(crate) owned: Vec<sift_app::rows::MessageRow>,
    pub(crate) rows: Vec<crate::entry::SiftMessageRow<'static>>,
    /// In step with `rows`. Kept beside them rather than in them so that a result row is
    /// byte-identical to a list row and a shell draws both with one code path.
    pub(crate) sources: Vec<u32>,
    pub(crate) interpretation: String,
    pub(crate) caveats: String,
    pub(crate) delegable: u32,
    pub(crate) failed: u32,
}

/// One authorization in progress. Empty means none.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    /// The kind the flow was begun for. The callback is completed against this one and no
    /// other: its code is redeemable only at the token endpoint of the provider that issued
    /// it.
    pub(crate) kind: Option<sift_app::authorize::ProviderKind>,
    pub(crate) client_id: String,
    pub(crate) url: String,
    /// The callback scheme last asked for, kept alive for the string handed back.
    ///
    /// Separate from a flow's own lifetime on purpose: a shell asks for this *before* it
    /// begins anything, to find out whether it can receive a callback at all.
    pub(crate) scheme: String,
}

/// The layer-owned text behind a [`SiftDocument`](crate::entry::SiftDocument).
///
/// The whole document rather than only its HTML, because the reader's chrome is drawn from
/// the parts *around* the body — what was withheld, where each link goes — and those are
/// borrowed row arrays under D-66. A row array has to point at something with a lifetime, and
/// the document's lifetime is the only one that is already correct: it ends at the revocation
/// that makes every address in it dead.
#[derive(Debug)]
pub(crate) struct OpenDocument {
    /// The message this document renders.
    ///
    /// Held because FR-8's consent is a decision about the *message*: accepting re-renders,
    /// and a re-render mints a new token, so an allowance recorded against the token would
    /// not survive the click that granted it. A shell has only a token, so this is where the
    /// token resolves back to what the user actually decided about.
    pub(crate) message: sift_foundation::identity::LocalId,
    pub(crate) document: sift_app::document::Document,
    /// Row arrays are handed out as pointers into a contiguous slice, so the rows are built
    /// once when the document opens rather than per call — a per-call `Vec` would be freed
    /// before the shell read it.
    pub(crate) withheld: Vec<crate::entry::SiftWithheld<'static>>,
    pub(crate) links: Vec<crate::entry::SiftLink<'static>>,
}

/// Where one observation's batches go.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sink {
    pub(crate) callback: crate::entry::SiftRowsCallback,
    pub(crate) context: usize,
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

/// The scheduled work a ticket names.
///
/// It is an enum rather than a boxed closure because a closure would put
/// the shell's callback pointers behind a trait object whose lifetime is harder to reason
/// about than the thing it saves.
pub(crate) enum Task {
    /// Deliver whatever the session has to say.
    Deliver { layer: usize },
    /// A wheel fire came due. Hand its work to the worker, which re-arms when it is done.
    Tick { layer: usize },
    /// A server-half search finished on the worker. Deliver it, if it is still wanted.
    Searched { layer: usize },
    /// A password sign-in's check finished on the worker. Answer it, if it is still wanted.
    SignedIn { layer: usize },
    /// Body requests were answered. Hand each to the reader that asked (#258).
    Answered { layer: usize },
    /// A flush the runtime panel asked for finished on the worker. Answer it (#262).
    Flushed { layer: usize },
    /// Account work a shell asked for finished on the worker. Answer it (#271).
    Accounted { layer: usize },
}

struct Slab {
    tasks: BTreeMap<u64, Task>,
    next: u64,
}

fn slab() -> &'static Mutex<Slab> {
    static SLAB: OnceLock<Mutex<Slab>> = OnceLock::new();
    SLAB.get_or_init(|| {
        Mutex::new(Slab {
            tasks: BTreeMap::new(),
            next: 1,
        })
    })
}

/// Put a task in the slab and hand the shell its ticket.
pub(crate) fn post(layer: &Layer, task: Task) {
    let ticket = {
        let Ok(mut slab) = slab().lock() else {
            // A poisoned slab means a previous delivery panicked while holding it. The
            // barrier turned that into a status rather than an unwind; dropping this
            // delivery is the honest consequence, and the observation stays registered so
            // the next signal tries again.
            return;
        };
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(ticket, task);
        ticket
    };
    (layer.schedule)(
        layer.schedule_context as *mut core::ffi::c_void,
        crate::entry::sift_run_scheduled,
        ticket,
    );
}

/// Arm the platform timer for the layer's next wheel fire.
///
/// **Nothing armed means no timer at all.** A resident process with no work outstanding must
/// take no wakeups, so an absent deadline arms nothing rather than arming a poll that would
/// wake the machine to discover there was nothing to do.
pub(crate) fn ensure_timer(layer: &Layer) {
    use std::sync::atomic::Ordering;
    // **Claimed with a compare-exchange, not a load then a store.** Two entry points can add
    // an account at once — nothing in this ABI confines callers to one thread, and `Layer` is
    // `Sync` — and a load-then-store lets both observe `false` and both arm. The doubling is
    // permanent, because each fire re-arms its own successor, so a race that happened once
    // spends a wakeup a minute forever against a budget of two.
    if layer
        .timer_pending
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // One is already outstanding, and the fire it belongs to re-arms from the wheel as it
        // finds it then. Arming a second here would add a wakeup to say nothing new.
        return;
    }
    let next = {
        match layer.session.lock() {
            Ok(session) => session.app().next_wake(),
            // Release the claim. Holding it would leave the flag true with no timer behind
            // it, and nothing would ever arm one again.
            Err(_) => {
                layer.timer_pending.store(false, Ordering::SeqCst);
                return;
            }
        }
    };
    match next {
        Some(delay) => post_timer(layer, delay),
        // Nothing to schedule. The claim is released so that the next account added can take
        // it — a resident process with no work takes no wakeups, and must still be able to
        // start taking them.
        None => layer.timer_pending.store(false, Ordering::SeqCst),
    }
}

/// Bring the platform timer forward to the wheel's next fire, where that is now earlier than
/// the timer outstanding — #261.
///
/// [`ensure_timer`] arms only where no timer is outstanding, which is right for periodic work:
/// every fire re-arms from the wheel as it finds it. A one-shot armed *between* fires — D-52's
/// read dwell, a couple of seconds out while the next poll is most of a minute away — would
/// otherwise wait for that poll. So the outstanding ticket is withdrawn and one armed for the
/// earlier deadline in its place: still **one** live timer, and the withdrawn one, when the
/// platform fires it, resolves to nothing. A deadline within L-31 of the outstanding timer
/// joins it instead, which is the coalescing the wheel exists for.
pub(crate) fn hasten_timer(layer: &Layer) {
    use std::sync::atomic::Ordering;
    let Some(next) = layer
        .session
        .lock()
        .ok()
        .and_then(|session| session.app().next_wake())
    else {
        return;
    };
    let due = std::time::Instant::now() + next;
    {
        let Ok(mut posted) = layer.timer_posted.lock() else {
            return;
        };
        match *posted {
            Some((ticket, at)) if due + sift_foundation::limits::L31_WHEEL_SLACK < at => {
                // Already taken by the shell's loop: that fire is running, and re-arms from
                // the wheel — which now holds this deadline — when it ends.
                if take(ticket).is_none() {
                    return;
                }
                *posted = None;
            }
            Some(_) => return,
            None => {
                drop(posted);
                // Nothing outstanding arms one; a fire in progress re-arms when it ends.
                ensure_timer(layer);
                return;
            }
        }
    }
    // The claim on `timer_pending` was never let go, so nothing else armed in between.
    debug_assert!(layer.timer_pending.load(Ordering::SeqCst));
    post_timer(layer, next);
}

/// The platform ran `ticket`: it is no longer the outstanding timer.
pub(crate) fn timer_ran(layer: &Layer, ticket: u64) {
    if let Ok(mut posted) = layer.timer_posted.lock()
        && posted.is_some_and(|(outstanding, _)| outstanding == ticket)
    {
        *posted = None;
    }
}

/// Arm the platform timer. The caller has already claimed `timer_pending`.
pub(crate) fn post_timer(layer: &Layer, delay: core::time::Duration) {
    let ticket = {
        let Ok(mut slab) = slab().lock() else {
            layer
                .timer_pending
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        };
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(
            ticket,
            Task::Tick {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
        ticket
    };
    if let Ok(mut posted) = layer.timer_posted.lock() {
        *posted = Some((ticket, std::time::Instant::now() + delay));
    }
    // A poisoned slab is the one path that reaches here with nothing armed, and it must not
    // leave the claim standing — see the release in `ensure_timer` for why.
    (layer.arm_timer)(
        layer.schedule_context as *mut core::ffi::c_void,
        crate::entry::sift_run_scheduled,
        ticket,
        u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
        u64::try_from(sift_foundation::limits::L31_WHEEL_SLACK.as_millis()).unwrap_or(u64::MAX),
    );
}

/// Take a task out of the slab. A ticket run twice resolves to nothing the second time.
pub(crate) fn take(ticket: u64) -> Option<Task> {
    slab().lock().ok()?.tasks.remove(&ticket)
}

/// Discard every ticket the shell has not run.
///
/// D-70's teardown is bounded and waits for nothing, so a posted delivery that never came
/// back is reclaimed here rather than waited for. Called after [`Layer::retire`], so the
/// worker cannot post a ticket behind it.
///
/// **Only this layer's.** The slab is the process's, and clearing all of it would drop
/// another layer's pending fire — whose re-arm happens only when that fire runs, so the
/// other layer would never poll again.
pub(crate) fn abandon_all(layer: &Layer) {
    abandon_for(core::ptr::from_ref(layer) as usize);
}

fn abandon_for(this: usize) {
    if let Ok(mut slab) = slab().lock() {
        slab.tasks.retain(|_, task| match task {
            Task::Deliver { layer }
            | Task::Tick { layer }
            | Task::Searched { layer }
            | Task::SignedIn { layer }
            | Task::Answered { layer }
            | Task::Flushed { layer }
            | Task::Accounted { layer } => *layer != this,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_resolves_once() {
        // A shell that ran a ticket twice — a double-posted block, a loop that drained
        // itself — must not get the delivery twice, and must not reach freed memory.
        let mut slab = slab().lock().expect("slab");
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(ticket, Task::Deliver { layer: 0 });
        drop(slab);

        assert!(take(ticket).is_some());
        assert!(
            take(ticket).is_none(),
            "a ticket resolved twice, so a delivery would be handed over twice"
        );
    }

    #[test]
    fn shutting_one_layer_down_leaves_anothers_tickets_alone() {
        // Two addresses no real layer has, so a test running beside this one cannot own them.
        let (mine, theirs) = (usize::MAX - 16, usize::MAX - 32);
        let mut slab = slab().lock().expect("slab");
        let (a, b) = (slab.next, slab.next + 1);
        slab.next += 2;
        slab.tasks.insert(a, Task::Tick { layer: mine });
        slab.tasks.insert(b, Task::Tick { layer: theirs });
        drop(slab);

        abandon_for(mine);
        assert!(take(a).is_none(), "the layer shut down kept its ticket");
        assert!(
            take(b).is_some(),
            "another layer's pending fire was dropped, and its re-arm with it"
        );
    }

    #[test]
    fn a_ticket_that_was_never_issued_resolves_to_nothing() {
        assert!(take(u64::MAX).is_none());
    }
}
