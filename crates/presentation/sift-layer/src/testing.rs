//! What the C ABI's tests reach behind the layer's surface — the `test-support` feature.
//!
//! Those tests drive the boundary as a shell does and then ask what happened underneath: which
//! accounts are lent, whether a timer is outstanding, what a job was holding. **No shell's
//! build has this**, because the session is a path to the store, and `cargo xtask arch` fails a
//! crate that asks for the feature outside its dev-dependencies.

use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use sift_app::container::OpenRefusal;
use sift_foundation::state::State;
use sift_session::Session;

use crate::layer::{Held, Layer};
use crate::work::Job;

impl Layer {
    /// A test's view behind the surface.
    #[must_use]
    pub fn testing(&self) -> Testing<'_> {
        Testing {
            layer: self,
            session: &self.session,
            timer_pending: &self.timer_pending,
            timer_posted: &self.timer_posted,
            new_mail: &self.new_mail,
            plans: &self.plans,
        }
    }
}

/// A load of a grant a test made with a broker of its own.
#[must_use]
pub fn resource_load(
    grant: sift_broker::broker::Grant,
    route: sift_app::document::proxied::ImageRoute,
) -> crate::ResourceLoad {
    crate::ResourceLoad(crate::resources::Fetching::Granted(grant, route))
}

/// See the module's own words. The fields are the layer's, by reference.
#[derive(Debug, Clone, Copy)]
pub struct Testing<'a> {
    layer: &'a Layer,
    pub session: &'a Mutex<Session>,
    pub timer_pending: &'a AtomicBool,
    pub timer_posted: &'a Mutex<Option<(u64, Instant)>>,
    pub new_mail: &'a Mutex<std::collections::BTreeMap<u128, sift_app::NewMail>>,
    pub plans: &'a Mutex<std::collections::BTreeMap<u64, sift_app::attachment::SavePlan>>,
}

impl<'a> Testing<'a> {
    /// The layer, held weakly: its count is who holds it.
    #[must_use]
    pub fn weak(&self) -> Weak<Layer> {
        self.layer.me.clone()
    }

    /// Dead once the layer has been **dropped**, and not only once nothing holds it (#370).
    #[must_use]
    pub fn dropped_last(&self) -> Weak<()> {
        std::sync::Arc::downgrade(&self.layer.dropped_last)
    }

    /// The hold the worker's own jobs take, a step at a time — D-122.
    #[must_use]
    pub fn held(&self) -> impl sift_app::Locked + 'a {
        Held::new(self.layer)
    }

    /// Wait for the workers to finish what they were handed, on every lane. `false` where one did
    /// not within `limit` of being waited for.
    #[must_use]
    pub fn settle(&self, limit: Duration) -> bool {
        // The account lane first: a removal it finishes hands a revocation to the other.
        [
            &self.layer.account_worker,
            &self.layer.worker,
            &self.layer.account_worker,
            // The reads last: every other lane ends in a signal that asks for them.
            &self.layer.reads_worker,
        ]
        .into_iter()
        .all(|lane| lane.get().is_some_and(|worker| worker.wait_idle(limit)))
    }

    /// Hold the account lane where it is: its next job waits until what is returned is dropped.
    #[must_use]
    pub fn hold_account_lane(&self) -> impl Sized + 'a {
        let held = self.layer.accounts.lock();
        assert!(self.layer.dispatch(Job::Accounts), "a live layer");
        held
    }

    /// Call `between` before every held step of the reads lane, on its thread, with nothing held.
    ///
    /// # Panics
    /// The hook is poisoned.
    pub fn between_reads(&self, between: impl Fn() + Send + Sync + 'static) {
        *self.layer.between_reads.lock().expect("between") = Some(std::sync::Arc::new(between));
    }

    /// Say a launch's open was refused, over `root`.
    ///
    /// # Panics
    /// The open was already made.
    pub fn refuse_open(&self, root: &str, reason: OpenRefusal, can_set_aside: bool) {
        self.layer
            .launch
            .lock()
            .expect("launch")
            .as_mut()
            .expect("not yet opened")
            .root = root.to_owned();
        let mut accounts = self.layer.accounts.lock().expect("accounts");
        accounts.open_asked = true;
        accounts.refused = Some((reason, can_set_aside));
    }

    /// The kind the authorization in progress was begun for.
    #[must_use]
    pub fn flow_kind(&self) -> Option<&'static str> {
        self.layer
            .flows
            .lock()
            .ok()
            .and_then(|flows| flows.kind.map(|kind| kind.as_str()))
    }

    /// How many documents are open.
    #[must_use]
    pub fn open_documents(&self) -> usize {
        self.layer.documents.lock().map_or(0, |open| open.len())
    }

    /// Whether a ticket is still waiting for the shell to run it.
    #[must_use]
    pub fn is_waiting(&self, ticket: u64) -> bool {
        crate::post::is_waiting(ticket)
    }

    pub fn ensure_timer(&self) {
        crate::post::ensure_timer(self.layer);
    }

    pub fn run_tick(&self) {
        crate::jobs::run_tick(self.layer);
    }

    pub fn ask_filter_build(&self) {
        crate::jobs::ask_filter_build(self.layer);
    }

    pub fn deliver(&self) {
        crate::announce::deliver(self.layer);
    }

    pub fn announce_conditions(&self) {
        crate::announce::announce_conditions(self.layer);
    }

    pub fn hold_new_mail(&self, arrived: Vec<sift_app::NewMail>) {
        crate::announce::hold_new_mail(self.layer, arrived);
    }

    pub fn hold_notices(&self, notices: Vec<State>) {
        crate::announce::hold_notices(self.layer, notices);
    }
}
