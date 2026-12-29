//! The accounts an installation holds, and the account work a shell asks for: the launch's
//! open, a removal, a new password, the set-aside and the refill (#271).

use sift_app::container::OpenRefusal;
use sift_foundation::condition::{AccountCondition, AttentionReason};
use sift_foundation::identity::AccountId;

use crate::jobs::rearm_accounts;
use crate::layer::{Held, Layer};
use crate::post::{Task, post};
use crate::sign_in::authorize_now;
use crate::work::{AccountRequest, Job};
use crate::{Failed, count};

/// One account, as a shell draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// D-89's Sift-assigned identity — the anchor a message-list observation takes.
    pub id: AccountId,
    /// What the account was added as, and what every call naming an account takes.
    pub name: String,
    /// What the container recorded so a later run knows how to reconnect it. **Not something
    /// to branch on**: everything plans against declared capabilities.
    pub kind: String,
    /// D-49's condition.
    pub condition: AccountCondition,
    /// Why it needs attention, whatever its condition: one that ranks higher does not hide this.
    pub attention: Option<AttentionReason>,
    /// Whether the user paused it (D-95), whatever its condition.
    pub paused: bool,
    pub writes_enabled: bool,
    /// How many changes the overlay holds because writes are off.
    pub held: u32,
    pub queued: u32,
    /// Why the server could not be reached, where it could not.
    pub unreachable: Option<Unreachable>,
    /// Whether a job has the account's adapter out.
    pub syncing: bool,
    pub network_offline: bool,
    /// When it last synced, in seconds since the Unix epoch; zero where it has not.
    pub last_synced: i64,
    /// Why the provider refused access, where it did.
    pub refused: Option<Refused>,
}

/// Why an account's server could not be reached — the cause its status names (#284).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    NameUnresolved,
    NoAddressAnswered,
    CertificateUntrusted,
    NoAnswer,
    SecureConnectionFailed,
    ClosedWithoutAnswer,
    NoAnswerInTime,
}

impl Unreachable {
    pub(crate) const fn of(why: sift_app::OutOfReach) -> Self {
        use sift_app::{OutOfReach, Stage};
        match why {
            OutOfReach::NameUnresolved => Self::NameUnresolved,
            OutOfReach::NoAddressAnswered => Self::NoAddressAnswered,
            OutOfReach::CertificateUntrusted => Self::CertificateUntrusted,
            OutOfReach::NoAnswer(Stage::Tls) => Self::SecureConnectionFailed,
            OutOfReach::NoAnswer(Stage::Reset) => Self::ClosedWithoutAnswer,
            OutOfReach::NoAnswer(Stage::FirstByte) => Self::NoAnswerInTime,
            OutOfReach::NoAnswer(Stage::Write | Stage::Answer) => Self::NoAnswer,
        }
    }
}

/// Why a provider refused an account access, where signing in again is not the remedy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The provider's API is turned off for the application Sift signs in as.
    ServiceDisabled,
    Other,
}

impl Refused {
    /// `None` for a grant that was declined: the condition already says *needs
    /// authentication*, and granting it is the remedy.
    pub(crate) const fn of(why: sift_app::AccessRefusal) -> Option<Self> {
        match why {
            sift_app::AccessRefusal::NotGranted => None,
            sift_app::AccessRefusal::ServiceDisabled => Some(Self::ServiceDisabled),
            sift_app::AccessRefusal::Other => Some(Self::Other),
        }
    }
}

/// What a piece of account work came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountAnswer {
    /// Done. The account it added or removed, where it was about one.
    Done(Option<AccountId>),
    Failed,
    /// It panicked and was caught — D-47, which forbids reporting one as an ordinary failure.
    Panicked,
}

/// When an account last synced, in seconds since the Unix epoch; zero where it has not.
pub(crate) fn synced_secs(account: &sift_app::OpenAccount) -> i64 {
    account
        .last_synced
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The label of the account with this identity, where one is held.
pub(crate) fn label_of(app: &sift_app::App, account: AccountId) -> Option<String> {
    app.accounts()
        .find(|(_, a)| a.id == account)
        .map(|(name, _)| name.clone())
}

/// The folder a list or a search is narrowed to, checked against the account beside it (#196).
///
/// A folder's identity is a primary key of one account's store, so a folder under every account
/// names nothing.
pub(crate) const fn folder_scope(
    account: Option<AccountId>,
    folder: Option<i64>,
) -> Result<Option<i64>, Failed> {
    match (account, folder) {
        (None, Some(_)) => Err(Failed),
        (_, folder) => Ok(folder),
    }
}

impl Layer {
    /// How many accounts this installation has, including the ones a previous run added.
    #[must_use]
    pub fn account_count(&self) -> u32 {
        self.locked()
            .map_or(0, |session| count(session.app().accounts().count()))
    }

    /// Every account, with what a shell draws beside each.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn accounts(&self) -> Result<Vec<Account>, Failed> {
        let mut session = self.locked()?;
        let names: Vec<String> = session
            .app()
            .accounts()
            .map(|(name, _)| name.clone())
            .collect();
        // One pass, and the condition first, because computing it needs the application
        // mutably and a borrow of the account cannot be alive across that call.
        let mut gathered = Vec::with_capacity(names.len());
        for name in names {
            let condition = session
                .app_mut()
                .condition_of(&name)
                .unwrap_or(AccountCondition::Healthy);
            let attention = session.app_mut().attention_of(&name).unwrap_or(None);
            let app = session.app();
            let paused = app.is_paused(&name);
            let held = count(app.held(&name));
            let network_offline = app.network_offline();
            let Some((_, account)) = app.accounts().find(|(n, _)| **n == name) else {
                continue;
            };
            gathered.push(Account {
                id: account.id,
                kind: account.kind.clone(),
                condition,
                attention,
                paused,
                writes_enabled: account.writes_enabled,
                held,
                queued: count(account.queue.len()),
                unreachable: account.server_unreachable.map(Unreachable::of),
                syncing: account.lent,
                network_offline,
                last_synced: synced_secs(account),
                refused: account.access_refused.and_then(Refused::of),
                name,
            });
        }
        Ok(gathered)
    }

    /// Every folder of one account, as a tree walked depth first (#196) — **as last read**, by
    /// the refresh [`Layer::request_counts`] asks for, so this waits for nothing (D-152).
    ///
    /// `None` where it has not been read yet, or no such account is held. That is not an
    /// account with no folders, and a shell must not draw it as one.
    #[must_use]
    pub fn folders(&self, account: AccountId) -> Option<Vec<sift_app::folder::Folder>> {
        self.published_folders(account)
    }

    /// Add an account backed by D-65's recorded corpus rather than by a socket — the fixture
    /// path, through the door a shell uses rather than one of its own (D-98).
    ///
    /// # Errors
    /// The label is taken, or the account's store could not be made.
    pub fn add_replayed_account(&self, label: &str) -> Result<AccountId, Failed> {
        let id = self.locked()?.app_mut().add_replayed_account(label)?;
        rearm_accounts(self);
        post(self, Task::Deliver);
        Ok(id)
    }

    /// Discover an account's folders and walk its delta, on the worker — D-19, #49.
    ///
    /// `Ok` means the sync is queued, not that it succeeded, nor that the label names an
    /// account: what it changed arrives as a delivery and a condition.
    ///
    /// # Errors
    /// The layer is shutting down.
    pub fn sync_account(&self, label: &str) -> Result<(), Failed> {
        self.dispatch(Job::Sync(label.to_owned()))
            .then_some(())
            .ok_or(Failed)
    }

    /// Open the container the layer was started over (#271). Asked for once; a refused open is
    /// opened again only by [`Layer::request_set_aside_registry`].
    ///
    /// # Errors
    /// The open was already asked for, or the layer is shutting down. `answer` is then never
    /// called — the same for every request below.
    pub fn request_open(
        &self,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        {
            let mut accounts = self.accounts.lock()?;
            if accounts.open_asked {
                return Err(Failed);
            }
            accounts.open_asked = true;
        }
        self.ask_worker(AccountRequest::Open, answer)
    }

    /// Remove an account and everything held for it — FR-4.
    ///
    /// # Errors
    /// The layer is shutting down.
    pub fn request_forget_account(
        &self,
        account: AccountId,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_worker(AccountRequest::Forget(account), answer)
    }

    /// Discard the cached mail with the secret that seals it, and refill it — D-43 (#154).
    ///
    /// # Errors
    /// The layer is shutting down.
    pub fn request_discard_and_refill(
        &self,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_worker(AccountRequest::DiscardAndRefill, answer)
    }

    /// Store a new password for an account, by label — FR-2.
    ///
    /// # Errors
    /// The layer is shutting down.
    pub fn request_set_password(
        &self,
        label: String,
        password: String,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_worker(AccountRequest::SetPassword { label, password }, answer)
    }

    /// Save the login for the image proxy now set, or — with both empty — remove it (D-135).
    /// The answer names no account.
    ///
    /// # Errors
    /// The layer is shutting down.
    pub fn request_image_proxy_login(
        &self,
        user: String,
        password: String,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_worker(
            AccountRequest::SetImageProxyLogin { user, password },
            answer,
        )
    }

    /// Why the launch's open was last refused, and whether the registry could be set aside
    /// (#231). `None` where it was not.
    ///
    /// # Errors
    /// The requests are poisoned.
    pub fn open_refusal(&self) -> Result<Option<(OpenRefusal, bool)>, Failed> {
        Ok(self.accounts.lock()?.refused)
    }

    /// Set aside the registry the launch's open refused, and open again (#231).
    ///
    /// # Errors
    /// The refusal was not one a set-aside answers, or the layer is shutting down.
    pub fn request_set_aside_registry(
        &self,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        {
            let mut accounts = self.accounts.lock()?;
            if accounts.refused != Some((OpenRefusal::Registry, true)) {
                return Err(Failed);
            }
            // Asked once per refusal: a second ask before the first is answered would find
            // the registry already gone.
            accounts.refused = None;
        }
        self.ask_worker(AccountRequest::SetAsideRegistry, answer)
    }

    /// Queue one piece of account work for the worker, and hand back its ticket.
    pub(crate) fn ask_worker(
        &self,
        request: AccountRequest,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let issued = {
            let mut accounts = self.accounts.lock()?;
            accounts.next += 1;
            let issued = accounts.next;
            accounts
                .waiting
                .push_back((issued, request, Box::new(answer)));
            issued
        };
        if self.dispatch(Job::Accounts) {
            Ok(issued)
        } else {
            // Nothing will run it, which happens only once the layer is shutting down.
            if let Ok(mut accounts) = self.accounts.lock() {
                accounts.waiting.retain(|(t, _, _)| *t != issued);
            }
            Err(Failed)
        }
    }
}

/// FR-4's removal, on the worker: the account taken out of the list, erased with the session
/// let go of, and put back in the list where the erasure was refused (D-147).
fn forget_now(layer: &Layer, account: AccountId) -> Result<AccountId, Failed> {
    forget_through(layer, &mut Held::new(layer), account)
}

/// [`forget_now`], its held steps after the first made through `lock` — which is how a test has
/// one refuse without a credential store to refuse it.
fn forget_through<L: sift_app::Locked>(
    layer: &Layer,
    lock: &mut L,
    account: AccountId,
) -> Result<AccountId, Failed> {
    let wanted = account.as_u128();
    let forgetting = {
        let mut session = layer.locked()?;
        let name = label_of(session.app(), account).ok_or(Failed)?;
        let forgetting = session.app_mut().begin_forget(&name)?;
        // Its messages have left the selection, and one still being gathered may hold some.
        layer.selection_changed();
        forgetting
    };
    // Forgotten rather than left to go stale. A condition remembered for an identity that
    // no longer exists is harmless until a comparison reads it; new mail held for one is an
    // announcement that would open nothing.
    layer.conditions.lock()?.remove(&wanted);
    layer.new_mail.lock()?.remove(&wanted);
    // The wheel is armed through the shell, so only while it is here.
    layer.while_live(|| rearm_accounts(layer));

    let forgotten = match sift_app::App::complete_forget_held(lock, forgetting) {
        Ok(forgotten) => forgotten,
        Err(why) => {
            // Its deadlines are the wheel's again, and its lists fill again.
            layer.while_live(|| {
                rearm_accounts(layer);
                post(layer, Task::Deliver);
            });
            return Err(why.into());
        }
    };
    let cancelled = layer.locked()?.cancel_anchored(account);
    layer.unpublish(account);
    {
        let mut sinks = layer.sinks.lock()?;
        for observation in &cancelled {
            sinks.remove(&observation.0);
        }
    }
    if let Some(revocation) = forgotten.revocation {
        // `false` is a layer shutting down, and a revocation nobody sends is a grant the
        // person can still revoke from the provider's own console.
        let _ = layer.dispatch(Job::Revoke(revocation));
    }
    Ok(account)
}

/// The account work the shell asked for, on the worker, in the order asked — each answered
/// through the hop as it is done, so a slow one does not hold back the answer to the one
/// before it.
pub(crate) fn accounts_now(layer: &Layer) {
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
            AccountRequest::Open => open_now(layer).map(|()| None),
            AccountRequest::Authorize {
                callback,
                display_name,
                kind,
                client_id,
            } => authorize_now(layer, &callback, &display_name, kind, &client_id).map(Some),
            AccountRequest::Forget(account) => forget_now(layer, account).map(Some),
            AccountRequest::SetPassword { label, password } => {
                sift_app::App::set_password_held(&mut Held::new(layer), &label, &password)
                    .map(|()| None)
                    .map_err(|_| Failed)
            }
            AccountRequest::SetAsideRegistry => set_aside_now(layer).map(|()| None),
            AccountRequest::SetImageProxyLogin { user, password } => {
                sift_app::App::set_image_proxy_login_held(&mut Held::new(layer), &user, &password)
                    .map(|()| None)
                    .map_err(|_| Failed)
            }
            AccountRequest::DiscardAndRefill => {
                sift_app::App::discard_and_refill_held(&mut Held::new(layer))
                    .map(|()| None)
                    .map_err(|_| Failed)
            }
        }));
        let answer = match answered {
            Ok(Ok(account)) => AccountAnswer::Done(account),
            Ok(Err(Failed)) => AccountAnswer::Failed,
            Err(_) => AccountAnswer::Panicked,
        };
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.done.push((ticket, sink, answer));
        }
        layer.while_live(|| {
            post(layer, Task::Accounted);
        });
    }
}

/// The launch's open, on the worker (#271): the container opened into an application of its
/// own, with the session let go of, then put in place of the one the layer started with.
pub(crate) fn open_now(layer: &Layer) -> Result<(), Failed> {
    let launch = layer.launch.lock()?.take().ok_or(Failed)?;
    if !launch.ephemeral {
        let mut app = sift_app::App::new();
        app.configure_oauth_clients(&launch.oauth_clients);
        // Cloned rather than moved: a refused open keeps the launch for a set-aside's (#231).
        app.registered_schemes
            .clone_from(&launch.registered_schemes);
        // The container, and everything the last run left in it: the accounts, sealed under
        // their own keys, with each queue rebuilt from its journal.
        let root = std::path::Path::new(&launch.root);
        if let Err(refused) = app.open_container(root) {
            // **The launch that most needs a diagnostic** (#232): the log needs no key, so a
            // refusal by the credential store or a registry sealed under a lost secret is
            // still recorded — by its class, never its text, which names paths.
            let _ = app.diagnose_refused_open(root, launch.core_dumps_disabled, refused.reason);
            // #231: what refused, for the alert to name, and the launch kept for the open a
            // set-aside asks for. Whether the registry can be set aside is read here, off the
            // shell's loop, because it lists the container.
            let can = refused.reason == sift_app::container::OpenRefusal::Registry
                && sift_app::container::registry_can_be_set_aside(root);
            if let Ok(mut accounts) = layer.accounts.lock() {
                accounts.refused = Some((refused.reason, can));
            }
            if let Ok(mut kept) = layer.launch.lock() {
                *kept = Some(launch);
            }
            return Err(Failed);
        }
        // NFR-55's log, under `<root>/Diagnostics` beside D-35's crash report, with the launch
        // and the core-dump readback the shell measured. **Never a refused launch:** a log
        // Sift cannot write is a missing diagnostic, not a missing application.
        let _ = app.open_diagnostic_log(launch.core_dumps_disabled);
        let mut session = layer.locked()?;
        *session.app_mut() = app;
        layer.selection_changed();
        layer.unpublish_all();
    }
    // The wheel learns the accounts the container held. Through the shell, so only while it is
    // here.
    layer.while_live(|| rearm_accounts(layer));
    Ok(())
}

/// Hand every finished piece of account work to whoever asked — on the shell's loop, every
/// lock let go of first, for the reason [`deliver`](crate::announce::deliver) gives.
pub(crate) fn deliver_accounts(layer: &Layer) {
    let done = match layer.accounts.lock() {
        Ok(mut accounts) => core::mem::take(&mut accounts.done),
        Err(_) => return,
    };
    for (ticket, sink, answer) in done {
        sink(ticket, answer);
    }
}

/// The set-aside, on the worker: the rename, then the launch's open again.
pub(crate) fn set_aside_now(layer: &Layer) -> Result<(), Failed> {
    let root = {
        let launch = layer.launch.lock()?;
        std::path::PathBuf::from(&launch.as_ref().ok_or(Failed)?.root)
    };
    if sift_app::container::set_aside_registry(&root, std::time::SystemTime::now()).is_err() {
        // Nothing moved. Still the registry's refusal, and whether a later ask could move it
        // is read again rather than assumed.
        let can = sift_app::container::registry_can_be_set_aside(&root);
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.refused = Some((OpenRefusal::Registry, can));
        }
        return Err(Failed);
    }
    open_now(layer)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::Init;

    /// A shell whose loop the test turns: it keeps what it was asked to run and to time.
    #[derive(Clone, Default)]
    struct Loop {
        scheduled: Arc<Mutex<Vec<u64>>>,
        timers: Arc<Mutex<Vec<u64>>>,
    }

    impl Loop {
        /// Run what was scheduled, as a turn of the loop does.
        fn turn(&self) {
            let tickets = std::mem::take(&mut *self.scheduled.lock().expect("scheduled"));
            for ticket in tickets {
                crate::run_scheduled(ticket);
            }
        }

        fn take_timers(&self) -> Vec<u64> {
            std::mem::take(&mut *self.timers.lock().expect("timers"))
        }
    }

    impl crate::Host for Loop {
        fn schedule(&self, ticket: u64) {
            self.scheduled.lock().expect("scheduled").push(ticket);
        }
        fn arm_timer(&self, ticket: u64, _: Duration, _: Duration) {
            self.timers.lock().expect("timers").push(ticket);
        }
        fn destroy_every_window(&self) {}
        fn reauthentication_needed(&self, _: AccountId) {}
        fn bundle_replaced(&self) {}
        fn notification_activated(&self, _: AccountId, _: crate::model::LocalId) {}
        fn account_condition_changed(&self, _: AccountId, _: AccountCondition) {}
        fn authorization_callback(&self, _: &str) {}
        fn new_mail(&self, _: AccountId, _: u32, _: Option<&crate::model::MessageRow>) {}
        fn account_returned(&self, _: AccountId) {}
        fn reconciliation_notice(&self, _: AccountId, _: &str, _: u64) {}
        fn destroy_every_body_view(&self) {}
        fn gesture_progressed(&self, _: &crate::GestureProgress) {}
    }

    /// The layer's hold, refusing its first step once `meanwhile` has run.
    struct RefusesOnce<'a, F> {
        held: Held<'a>,
        meanwhile: Option<F>,
    }

    impl<F: FnOnce()> sift_app::Locked for RefusesOnce<'_, F> {
        fn with<R>(&mut self, step: impl FnOnce(&mut sift_app::App) -> R) -> Option<R> {
            if let Some(meanwhile) = self.meanwhile.take() {
                meanwhile();
                return None;
            }
            self.held.with(step)
        }
    }

    fn idle(layer: &Layer) {
        for lane in [&layer.worker, &layer.reads_worker] {
            let worker = lane.get().expect("a worker");
            assert!(worker.wait_idle(Duration::from_secs(30)));
        }
    }

    /// Turn the loop, and again once the lists that asked for have been read.
    fn redraw(layer: &Layer, shell: &Loop) {
        shell.turn();
        idle(layer);
        shell.turn();
    }

    #[test]
    fn a_refused_removal_fills_the_accounts_lists_again_and_goes_on_polling_it() {
        let shell = Loop::default();
        let layer = Layer::start(
            Box::new(shell.clone()),
            Init {
                container_root: "/nonexistent/sift-layer-ignored-container".to_owned(),
                ephemeral: true,
                ..Init::default()
            },
        )
        .expect("a layer");
        let account = layer.add_replayed_account("mail").expect("added");
        layer.sync_account("mail").expect("asked");
        idle(&layer);
        let rows: Arc<Mutex<Vec<usize>>> = Arc::default();
        let drawn = rows.clone();
        layer
            .observe_messages(Some(account), None, 50, move |_, _, window| {
                drawn.lock().expect("rows").push(window.len());
            })
            .expect("observing");
        redraw(&layer, &shell);
        let full = *rows.lock().expect("rows").last().expect("drawn");
        assert!(full > 0, "an empty list proves nothing");
        let timers = shell.take_timers();
        assert!(
            !timers.is_empty(),
            "nothing polls the account to begin with"
        );

        // Off the shell's loop, as the worker makes it. While the account is out of the list a
        // turn of the loop empties what observes it, and the outstanding timer fires and finds
        // nothing to arm the next one for.
        let refused = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut lock = RefusesOnce {
                        held: Held::new(&layer),
                        meanwhile: Some(|| {
                            for ticket in timers {
                                crate::run_scheduled(ticket);
                            }
                            idle(&layer);
                            redraw(&layer, &shell);
                            assert_eq!(rows.lock().expect("rows").last(), Some(&0));
                            assert!(shell.take_timers().is_empty());
                        }),
                    };
                    forget_through(&layer, &mut lock, account)
                })
                .join()
                .expect("no panic")
        });
        assert!(refused.is_err(), "answered as done");
        assert_eq!(layer.account_count(), 1, "not listed again");

        redraw(&layer, &shell);
        assert_eq!(
            rows.lock().expect("rows").last(),
            Some(&full),
            "its list stayed empty"
        );
        assert_eq!(shell.take_timers().len(), 1, "nothing polls it any more");
        layer.shut_down();
    }
}
