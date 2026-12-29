//! The layer as one process holds it: starting it, stopping it, and D-122's held step.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use sift_foundation::condition::AttentionReason;
use sift_runtime::worker::Worker;
use sift_session::Session;

use crate::carrying::Carrying;
use crate::documents::OpenDocument;
use crate::jobs::run_job;
use crate::post::{Task, abandon_all, ensure_timer, post};
use crate::reads::Reads;
use crate::searching::Local;
use crate::work::{
    AccountRequests, BodySinks, Flow, Flushes, Job, Launch, ServerSearch, SignIn, Sink,
};
use crate::{Failed, Host, Refused, Unreachable};

/// What the layer is started with, beside its [`Host`].
#[derive(Debug, Clone, Default)]
pub struct Init {
    /// The container the application's files live under.
    ///
    /// **The shell supplies it; the layer never computes one.** The container API is platform
    /// code, and D-1's economics rest on the core having no platform toolkit. Deriving a path
    /// from `$HOME` would also be wrong under both the macOS sandbox and Flatpak, and would
    /// give the test harness no way to ask for a scratch root. An empty one is refused.
    pub container_root: String,
    /// The OAuth clients this bundle was configured with, one `kind=client` per line — empty
    /// where there are none. Keyed by the register's opaque kind string, never by a provider
    /// name (D-12).
    pub oauth_clients: String,
    /// Every URI scheme this shell's bundle claims, one per line — D-36 and D-109. A fact the
    /// shell reports; what it means is the layer's to decide.
    pub registered_schemes: String,
    /// D-35 and Q-20 — whether the shell lowered the core-dump limit to zero and read it back
    /// as zero.
    pub core_dumps_disabled: bool,
    /// Run over a scratch container and no credential store, ignoring
    /// [`Init::container_root`]. The tests' session: `SIFT_EPHEMERAL` in the environment asks
    /// for the same thing, and a shell never does.
    pub ephemeral: bool,
}

/// What an account's status line says beside its condition, and what a shell offers beside it:
/// why it needs attention, and whether it is paused.
type Status = (
    i64,
    Option<Unreachable>,
    Option<Refused>,
    Option<AttentionReason>,
    bool,
);

/// What a test stands at.
#[cfg(any(test, feature = "test-support"))]
pub(crate) type Hook = Mutex<Option<Arc<dyn Fn() + Send + Sync>>>;

/// The running layer.
///
/// Started by [`Layer::start`] and stopped by [`Layer::shut_down`], which every shell calls
/// from its main loop before letting go of it.
pub struct Layer {
    /// This layer, for a ticket posted from it to hold — weakly, so a ticket the shell never
    /// runs keeps nothing alive.
    pub(crate) me: Weak<Layer>,
    pub(crate) session: Mutex<Session>,
    /// Held by whoever is waiting for the session, except the reads lane, which waits for this
    /// to be free before it asks (D-152). Taken before the session and never while holding it.
    turn: Mutex<()>,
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
    /// D-67's eleven and the two that post, registered **once** and unregistered only at shutdown.
    ///
    /// Held from initialization rather than at first use because a host callback has no
    /// observation and therefore no generation to discard by — there is nothing to register
    /// it against later. They are invoked as the states they carry become computable; the
    /// set is closed and stored whole so that a shell cannot be asked for one it did not
    /// supply.
    pub(crate) host: Box<dyn Host>,
    /// Whether a platform timer is outstanding.
    ///
    /// **One at a time, or an account added is a wakeup added.** Every path that changes what
    /// is armed — initialization, adding an account, opening a container — has to make sure a
    /// timer exists, and without this each of them would arm its own. Five accounts added in
    /// one session would then be five timers firing a second apart, which is precisely the
    /// per-account sleep loop the wheel exists to replace.
    pub(crate) timer_pending: AtomicBool,
    /// The outstanding platform timer's ticket and when it is due, while one is armed and has
    /// not yet run — what [`hasten_timer`](crate::post::hasten_timer) compares an earlier
    /// deadline against.
    pub(crate) timer_posted: Mutex<Option<(u64, std::time::Instant)>>,
    /// Observation handle to the shell's callback for it.
    pub(crate) sinks: Mutex<BTreeMap<u64, Sink>>,
    /// Open documents, by token.
    ///
    /// A rendered body outlives the call that produced it: the shell holds the HTML while it
    /// renders and resolves resources against the token afterwards. So the strings live here,
    /// keyed on the token, and closing the document is the one gesture that both revokes the
    /// token and lets go of them — one lifetime rather than two that can disagree.
    pub(crate) documents: Mutex<BTreeMap<String, Arc<OpenDocument>>>,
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
    /// D-49's condition, per account, as the shell was last told it.
    ///
    /// **What makes the push a push.** The condition is computable at any moment and a shell
    /// can poll it, but FR-2's re-authentication has to reach a user with no window open —
    /// and a window-less process has nothing to poll from. So the layer compares against what
    /// it last said and calls the host callback on a change, which is also what keeps the
    /// callback from firing on every delivery with the same answer.
    pub(crate) conditions: Mutex<BTreeMap<u128, sift_foundation::condition::AccountCondition>>,
    /// What each account's status line last said beside its condition — the minute it last
    /// synced, why its server is unreachable, why it refused access, why it needs attention and
    /// whether it is paused — so a change to any is pushed like a condition's (#250), and only
    /// on a change.
    pub(crate) statuses: Mutex<BTreeMap<u128, Status>>,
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
    /// Which search is current — FR-21's supersession.
    ///
    /// Every local search takes the next value when it is asked, and so do every server request
    /// and every cancellation, and a server answer is delivered only while its own value is
    /// still the current one. So a slow provider's answer to an older query never replaces the
    /// rows of a fresher local one, which is what typing produces: the server half a keystroke
    /// outran arrives afterwards and is discarded.
    pub(crate) search_generation: AtomicU64,
    /// The server half of a search: what was asked, and what came back, between the call on
    /// the shell's loop, the worker that runs it, and the hop that delivers it.
    pub(crate) server_search: Mutex<ServerSearch>,
    /// The search of what is held that was asked for last, between its call, the reads lane and
    /// the hop (D-158).
    pub(crate) local_search: Mutex<Local>,
    /// Which selection is current (D-158). Whatever selects something else, or takes away what
    /// was selected, takes the next value, and every hit of a search is selected only while the
    /// value it was asked under is still this one.
    pub(crate) selection_epoch: AtomicU64,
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
    pub(crate) worker: OnceLock<Worker<Job>>,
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
    pub(crate) account_worker: OnceLock<Worker<Job>>,
    /// The third lane, for the reads a list and a sidebar are drawn from (D-152).
    ///
    /// **A lane of its own, because a person is waiting for it** and both others can be inside
    /// a provider round trip: a folder clicked during a sync would be drawn when the sync
    /// ended. It lends nothing and reaches no provider, and every job on it is the same one, so
    /// its queue holds at most one. Parked when idle, like the others, with no timer.
    pub(crate) reads_worker: OnceLock<Worker<Job>>,
    /// The fourth lane, for turning a body into a document (#492).
    ///
    /// **A lane of its own, because how long it takes is a sender's choice.** On the shell's loop
    /// it was the interface that waited; on the first lane a body already here would wait for a
    /// sync's round trip, and a sync's next page for the body. It lends nothing and reaches no
    /// provider, holds the session for the short steps either side of the long one, and is
    /// parked when idle, like the others.
    pub(crate) render_worker: OnceLock<Worker<Job>>,
    /// What the reads lane was asked for and what it has read.
    pub(crate) reads: Mutex<Reads>,
    /// What it has to tell the shell about a gesture it is carrying out in steps (D-156).
    pub(crate) carrying: Mutex<Carrying>,
    /// Run before each held step of the reads lane, so a test can stand between two.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) between_reads: Hook,
    /// Run before each render, with the session let go of, so a test can stand inside one.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) before_render: Hook,
    /// How many jobs any lane has been handed, so a test can tell that none was handed another
    /// while it waited for them.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) dispatched: AtomicU64,
    /// Whether the shell may still be called from the worker, and the lock that makes that
    /// question answerable.
    ///
    /// **Held across the call it guards.** A worker that checked, released, and then called
    /// the shell could be overtaken by [`Layer::shut_down`] in between and reach a context the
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
    #[cfg(feature = "test-support")]
    pub(crate) dropped_last: Arc<()>,
}

impl core::fmt::Debug for Layer {
    /// Names the layer and nothing it holds: the session reaches the store, and the requests
    /// waiting in it can carry a query, a callback's code or a password.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Layer").finish_non_exhaustive()
    }
}

impl Layer {
    /// Start the layer, on the thread that is the shell's main loop.
    ///
    /// **It opens nothing** (#271). Opening the container reads every account's key from the
    /// credential store and opens every account's files, so the layer is handed back at once
    /// over an application with no accounts, and the shell asks for the open with
    /// [`Layer::request_open`]. Until that is answered a shell calls nothing that changes the
    /// application, because the open replaces it.
    ///
    /// # Errors
    /// The container root is empty, the ephemeral session's scratch directory could not be
    /// made, the scale corpus it was given could not be opened, or a worker thread could not be
    /// started.
    pub fn start(host: Box<dyn Host>, init: Init) -> Result<Arc<Self>, Failed> {
        // The container is the shell's to name and is not optional. A layer that fell back to a
        // path of its own would be wrong under the sandbox and under Flatpak, and would give
        // the harness no way to ask for a scratch root.
        if init.container_root.is_empty() {
            return Err(Failed);
        }
        let mut app = sift_app::App::new();
        // D-36, D-71 and D-109 in one place, and deliberately *here* rather than in the shell
        // that reported the facts. The shell says which clients it was configured with and
        // which schemes its bundle claims; which scheme each client requires is the derivation
        // in `sift-foundation`, and whether it is among them is arithmetic. A shell has nothing
        // left to assert, which is what stops the previous failure — a hardcoded `true` beside
        // a bundle that registered no such scheme — recurring.
        let registered_schemes: Vec<String> = init
            .registered_schemes
            .lines()
            .map(|claimed| claimed.trim().to_owned())
            .filter(|claimed| !claimed.is_empty())
            .collect();
        app.configure_oauth_clients(&init.oauth_clients);
        app.registered_schemes.clone_from(&registered_schemes);
        // The tests run without a credential store, which on a machine with one would prompt.
        // `SIFT_EPHEMERAL` is what they set, and what `mise run measure-footprint` sets on the
        // shell it launches, for the same reason; a shell never sets it itself.
        //
        // **It ignores the root it was given rather than sharing it.** An ephemeral session
        // writing into the real container collides with what is already there — an identity
        // that is taken, a file that is sealed under a key this session does not have — and
        // the collision surfaces as an account that silently fails to be added and a first-run
        // screen where a mailbox should be. Which is how it was found.
        //
        // **Opened here rather than by the open**, because it waits on nothing: a temporary
        // directory, no registry and no credential store. **Owned by the `App`, and removed
        // with it** — #137.
        let ephemeral = init.ephemeral || std::env::var_os("SIFT_EPHEMERAL").is_some();
        if ephemeral {
            app.open_scratch("sift-ephemeral").map_err(|_| Failed)?;
            // Q-12's measurement at scale: the accounts `sift-corpus --unattended` wrote, sealed
            // under keys drawn from its seed, so no credential store is asked. Read only in a
            // scratch session, which holds nobody's mail. A corpus named and not opened refuses
            // the launch: measured without it, the figure would be a different state's under
            // this one's name.
            if let Some(dir) = std::env::var_os("SIFT_SCALE_CORPUS") {
                let measured = sift_corpus::Scratch::measured();
                sift_corpus::attach(&mut app, Path::new(&dir), &measured).map_err(|_| Failed)?;
            }
            // NFR-55's log. **Never a refused launch:** a log Sift cannot write is a missing
            // diagnostic, not a missing application.
            let _ = app.open_diagnostic_log(init.core_dumps_disabled);
        }
        let launch = Launch {
            root: init.container_root,
            oauth_clients: init.oauth_clients,
            registered_schemes,
            core_dumps_disabled: init.core_dumps_disabled,
            ephemeral,
        };
        // **Shared, not boxed** — #49. The worker can be inside a provider round trip when the
        // shell quits, and D-70 forbids waiting for it, so the layer cannot be freed out from
        // under it at shutdown. The shell holds one reference and a running job another;
        // whichever is dropped last frees it.
        let layer = Arc::new_cyclic(|me| Self::new(me.clone(), host, app, launch));
        layer.start_workers()?;
        // **Arm the wheel before handing the layer back.** Everything periodic in the
        // specification — the aligned poll, the queue flush — was armed by nobody, so mail
        // arrived only when a person did something. The first timer is posted here because this
        // is the first moment there is both a wheel to read and a shell to ask; any later point
        // is a policy about when residency begins, and residency begins at initialization.
        if let Ok(mut session) = layer.locked() {
            session.app_mut().arm_periodic();
        }
        ensure_timer(&layer);
        // D-48 rule 2 makes the thread that initializes the boundary the shell's loop, and
        // #262's guard holds it to that: a provider round trip asked for on this thread fails a
        // debug build.
        sift_foundation::shell_loop::enter();
        Ok(layer)
    }

    fn new(me: Weak<Self>, host: Box<dyn Host>, app: sift_app::App, launch: Launch) -> Self {
        Self {
            me,
            session: Mutex::new(Session::new(app)),
            turn: Mutex::default(),
            refused: Mutex::default(),
            host,
            timer_pending: AtomicBool::new(false),
            timer_posted: Mutex::default(),
            sinks: Mutex::default(),
            documents: Mutex::default(),
            bodies: Mutex::default(),
            plans: Mutex::default(),
            next_plan: Mutex::new(1),
            flows: Mutex::default(),
            conditions: Mutex::default(),
            statuses: Mutex::default(),
            new_mail: Mutex::default(),
            notices: Mutex::default(),
            search_generation: AtomicU64::new(0),
            server_search: Mutex::default(),
            local_search: Mutex::default(),
            selection_epoch: AtomicU64::new(0),
            sign_in: Mutex::default(),
            flushes: Mutex::default(),
            accounts: Mutex::default(),
            launch: Mutex::new(Some(launch)),
            worker: OnceLock::new(),
            account_worker: OnceLock::new(),
            reads_worker: OnceLock::new(),
            render_worker: OnceLock::new(),
            reads: Mutex::default(),
            carrying: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            between_reads: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_render: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            dispatched: AtomicU64::new(0),
            live: Mutex::new(true),
            #[cfg(feature = "test-support")]
            dropped_last: Arc::new(()),
        }
    }

    /// Start every lane. Each thread holds the layer **weakly**: a strong reference would be a
    /// cycle — the layer owns the worker — and the layer would never be freed; a job upgrades
    /// it for as long as it runs and no longer.
    ///
    /// A layer that cannot start its worker has nowhere to sync, and the fallback would be the
    /// main loop this exists to keep the network off. D-71's rule for the scheduler's wheel is
    /// the same shape: refuse rather than degrade into the thing the constraint forbids.
    fn start_workers(&self) -> Result<(), Failed> {
        for (name, lane) in [
            ("sift-worker", &self.worker),
            // The account work's own lane (#271).
            ("sift-accounts", &self.account_worker),
            // The lists' and the counts' own (D-152).
            ("sift-reads", &self.reads_worker),
            // The bodies' own (#492).
            ("sift-render", &self.render_worker),
        ] {
            let weak = self.me.clone();
            let worker = Worker::spawn(name, move |job| {
                if let Some(layer) = weak.upgrade() {
                    run_job(&layer, job);
                }
            })
            .map_err(|_| Failed)?;
            let _ = lane.set(worker);
        }
        Ok(())
    }

    /// Stop the layer. Called from the shell's main loop, once, before the last reference to it
    /// is dropped.
    ///
    /// D-70's teardown is bounded and **flushes nothing**. The worker goes first: after this it
    /// reaches the shell no more and takes no more work, and a job already running is
    /// **abandoned, not joined** — D-70 awaits no provider call — and finishes on its own time
    /// holding its own reference. Every ticket the shell never ran is then reclaimed rather
    /// than waited for.
    pub fn shut_down(&self) {
        self.retire();
        abandon_all(self);
        sift_foundation::shell_loop::leave();
    }

    /// The session, for one call's store work.
    ///
    /// **Everybody but the reads lane takes it here**, holding the turn while it waits, so a
    /// long read's next step goes behind it rather than beating it to the lock every time.
    pub(crate) fn locked(&self) -> Result<MutexGuard<'_, Session>, Failed> {
        let _turn = self.turn.lock()?;
        Ok(self.session.lock()?)
    }

    /// Wait until nobody is waiting for the session. The reads lane's side of [`Layer::locked`].
    pub(crate) fn stand_aside(&self) {
        drop(self.turn.lock());
    }

    /// Whether the layer has not been shut down.
    pub(crate) fn is_live(&self) -> bool {
        self.live.lock().is_ok_and(|live| *live)
    }

    /// Whether nobody is waiting for the session.
    #[cfg(test)]
    pub(crate) fn turn_is_free(&self) -> bool {
        self.turn.try_lock().is_ok()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn before_read_step(&self) {
        Self::stand(&self.between_reads);
    }

    #[cfg(any(test, feature = "test-support"))]
    fn stand(at: &Hook) {
        let hook = at.lock().ok().and_then(|hook| hook.clone());
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Wait until every lane is idle and none was handed anything meanwhile: a job on one may
    /// end by handing another to a lane that was already waited for. `false` where a lane did
    /// not finish within `limit` of being waited for.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn lanes_idle(&self, limit: std::time::Duration) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        loop {
            let before = self.dispatched.load(SeqCst);
            let idle = (self.lanes().iter())
                .all(|lane| lane.get().is_some_and(|worker| worker.wait_idle(limit)));
            if !idle {
                return false;
            }
            if self.dispatched.load(SeqCst) == before {
                return true;
            }
        }
    }

    const fn lanes(&self) -> [&OnceLock<Worker<Job>>; 4] {
        [
            &self.worker,
            &self.account_worker,
            &self.reads_worker,
            &self.render_worker,
        ]
    }

    /// Whether `account` is lent to a job — and if it is, remember that a call was refused for
    /// it, so the shell is told when to ask again (D-122). Called under the session, so the
    /// answer cannot change before the caller acts on it.
    ///
    /// **Never waits.** The job holding the account may hold it for a sync's whole turn, and a
    /// job queued behind it would be a second conversation waiting for the first — D-122. An
    /// account that is not lent — or is not there — is not refused: the job goes on and
    /// reports whatever it finds.
    fn refuse_if_lent(&self, app: &sift_app::App, account: &str) -> bool {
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
    /// one [`Layer::shut_down`] is called from, so it cannot be overtaken by it.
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
    fn retire(&self) {
        if let Ok(mut live) = self.live.lock() {
            *live = false;
        }
        for lane in self.lanes() {
            if let Some(worker) = lane.get() {
                worker.close();
            }
        }
    }

    /// Hand work to the worker — account work, and the filter engine's build, to the second
    /// lane, reads to the third, and renders to the fourth. `false` means nothing will run it.
    pub(crate) fn dispatch(&self, job: Job) -> bool {
        use sift_runtime::worker::Submitted;
        let lane = match job {
            Job::Accounts | Job::Filter => &self.account_worker,
            Job::Reads => &self.reads_worker,
            Job::Render => &self.render_worker,
            _ => &self.worker,
        };
        let taken = lane
            .get()
            .is_some_and(|w| w.submit(job) != Submitted::Closed);
        // After it was handed over, so that whoever waits for the lane that handed it finds
        // either the job or the count.
        #[cfg(any(test, feature = "test-support"))]
        self.dispatched
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        taken
    }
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
    /// Whether the first step found that account lent and refused it.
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
        let mut session = self.layer.locked().ok()?;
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
        layer.while_live(|| post(layer, Task::Answered));
    }

    /// The render lane does (#492). Where it takes nothing more, the layer is shutting down and
    /// nobody is waiting for the document.
    fn renders_elsewhere(&mut self) -> bool {
        self.layer.dispatch(Job::Render);
        true
    }

    fn wants_provider(&mut self) {
        self.layer.dispatch(Job::Bodies);
    }

    #[cfg(any(test, feature = "test-support"))]
    fn let_go(&mut self) {
        Layer::stand(&self.layer.before_render);
    }
}

// **The layer is used from the worker as well as from the shell's loop**, and nothing in this
// crate may assert that with `unsafe`. This is where the compiler is asked instead.
const _: fn() = || {
    fn is_shared<T: Send + Sync>() {}
    is_shared::<Layer>();
};
