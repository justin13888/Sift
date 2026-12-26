//! Reaching an account's server: a reconnect, a sync walked through a [`Locked`], the token
//! refresh in front of it, and the loan of an account's adapter to the job.

use crate::{
    AccessRefusal, App, Live, Locked, OpenAccount, OutOfReach, REPLAYED_KIND, UNREACHABLE,
    Unreached, authorize, diagnostics,
    open_account::{NotRenewed, Reached, SignIn, unanswered},
    prefetch, takes_password,
};
use sift_foundation::identity::{AccountId, LocalId, LocalIdGenerator};
use sift_provider::erased::ErasedAdapter;
use sift_store::account::Account;

/// A sync's loan of one account, and what was read with it.
struct SyncLoan {
    id: AccountId,
    adapter: Live,
    /// Whether the account's address is still unknown.
    address_unknown: bool,
    /// NFR-52's budget, which the walk's backfill stops at.
    budget: u64,
    /// Whether the walk may resume history that budget passed over.
    catch_up: bool,
    /// Whether the walk is the inbox alone.
    inbox_only: bool,
}

/// Who a sync or a flush is for: what the network tier may narrow, and D-137 put off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// A person: every watched folder in every tier, as any fetch they ask for is (NFR-31), and
    /// never held back.
    ByAPerson,
    /// The wheel's own poll or flush.
    ByTheWheel,
}

/// One account's store, reached by identity through a [`Locked`] for each of the driver's
/// held steps.
///
/// **By identity rather than by name**, because an account removed between two steps and
/// another added under the same label is a different account, and a page fetched for the
/// first must not be written into the second.
struct AccountHold<'l, 'a, L: ?Sized> {
    lock: &'l mut L,
    id: AccountId,
    /// The adapter the walk has lent, so a body request waiting for this account is served
    /// between two of its pages through the conversation already open (#258).
    adapter: &'a dyn ErasedAdapter,
    /// NFR-52's budget, read once when the walk began (#290).
    budget: u64,
    /// Whether the tier the walk began in lets it resume history that budget passed over.
    catch_up: bool,
}

impl<L: Locked + ?Sized> sift_sync::run::Hold for AccountHold<'_, '_, L> {
    fn envelope_budget(&self) -> Option<u64> {
        Some(self.budget)
    }

    fn resumes_history(&self) -> bool {
        self.catch_up
    }

    fn with<R>(&mut self, step: impl FnOnce(&mut Account, &LocalIdGenerator) -> R) -> Option<R> {
        let id = self.id;
        let (result, waiting) = self.lock.with(|app| {
            // Asked in the same hold as the step, so a walk with nothing waiting pays nothing.
            let waiting = app.bodies_pending();
            (app.by_id(id).map(|a| step(&mut a.store, &a.ids)), waiting)
        })?;
        // **Between two held steps**, which is between two round trips: a request waits for
        // the page in flight and not for the walk (#258).
        if waiting && self.lock.serves_bodies() {
            App::serve_bodies_held(self.lock, Some((id, self.adapter)));
        }
        result
    }
}

/// Adding an account with a provider behind it, and walking it.
///
/// These sit here rather than in a shell because **both shells need the same ones**, and a
/// capability that exists for one shell and not the other is a defect in the boundary rather
/// than a feature of that shell.
impl App {
    /// D-65's fixture account: a real adapter over the recorded corpus rather than a socket.
    ///
    /// Not a convenience and not a mock. `docs/build/verification.md` puts the fixture harness
    /// in P0 **before the adapters it tests**, because it is what makes a provider's behaviour
    /// assertable "against servers nobody has" — and it is what lets a shell be driven, and
    /// looked at, with no account and no network at all.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_replayed_account(&mut self, name: &str) -> Result<AccountId, String> {
        let descriptor = sift_registry::KINDS
            .first()
            .ok_or("this build has no provider adapters")?;
        self.add_account_of_kind(name, descriptor.replayed(), REPLAYED_KIND)
    }

    /// Give an account restored from the container a provider to reach again.
    ///
    /// # What each kind needs
    ///
    /// D-65's recorded corpus needs nothing: no credential, no network, and the same adapter
    /// this process would have built to add it.
    ///
    /// A real mailbox needs its access token, and the stored one is very likely spent — the
    /// provider's are good for an hour and a resident application is restarted after longer
    /// than that far more often than not. So this refreshes rather than presenting what it
    /// holds and hoping: the cost is one round trip per account per launch, and the failure it
    /// avoids is a whole sync rejected with nothing retrying it. D-88's rules all apply, and
    /// the ones that matter here are that the write precedes the use and the previous pair is
    /// retained, so a refresh interrupted between receiving a pair and using it does not
    /// strand the account.
    ///
    /// # Errors
    /// There is no such account, the build has no adapter for it, no client identifier is
    /// configured, or the credential store or the provider refused.
    pub fn reconnect(&mut self, name: &str) -> Result<(), String> {
        self.reconnect_classified(name).map_err(String::from)
    }

    /// [`Self::reconnect`], saying *why* where it could not.
    ///
    /// The reason is what the sync that asked writes to NFR-55's log, and what D-49's
    /// condition is set from here, in one place, so no way of failing to reach an account can
    /// leave it reading healthy:
    ///
    /// - no stored token pair or password: *needs authentication* — a person signing in again
    ///   is the only thing that ends it;
    /// - the credential store refused: *storage unavailable*, until it does not;
    /// - no client, no adapter, or no server for it in this build: *degraded*, until a
    ///   reconnect succeeds.
    ///
    /// A refresh the provider refused latches as it always has — only a well-formed denial
    /// (D-88) — and anything transient changes no condition here. A sync counts one that never
    /// reached the token endpoint towards L-37 (#413).
    fn reconnect_classified(&mut self, name: &str) -> Result<(), Unreached> {
        // Rebuilt, not kept: this is the call that asks for a fresh adapter. A lent one is left
        // with its job, and the reconnect answers busy.
        if let Ok(account) = self.account(name)
            && !account.lent
        {
            account.adapter = None;
        }
        Self::reconnect_held(self, name)
            .map_err(|why| Unreached::new(diagnostics::Skip::NotAProvider, why.to_owned()))?
    }

    /// Discover folders and walk the delta, in that order.
    ///
    /// Folders first, because a delta needs somewhere to put what it finds and D-83 assigns
    /// local identity on discovery rather than on first use.
    ///
    /// # Errors
    /// The account has no provider behind it, or the walk failed. The adapter is returned to
    /// the account either way — a failed sync must not leave an account unreachable.
    pub fn sync(&mut self, name: &str, pages: usize) -> Result<SyncReport, String> {
        Self::sync_held(self, name, pages)
    }

    /// [`App::sync`] through a [`Locked`], holding it only across store work — D-122.
    ///
    /// The adapter is lent to this call for the walk and the application is let go of for
    /// every round trip, so a gesture on the shell's loop waits for a store write rather than
    /// for a provider.
    ///
    /// **A password account's address is read here** (D-89), after a walk that succeeded and
    /// while it is still unknown, and recorded as [`App::add_provider_account`] records one.
    ///
    /// # Errors
    /// As [`App::sync`]; and the account was removed mid-walk, or is already talking to its
    /// provider, or the application could not be reached.
    pub fn sync_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        pages: usize,
    ) -> Result<SyncReport, String> {
        Self::sync_asked(lock, name, pages, Asked::ByAPerson)
    }

    /// [`App::sync_held`] as the wheel's own poll, which the Minimal tier narrows to the
    /// inbox's envelopes (#169).
    ///
    /// **Not while an intent waits on a whole sync** ([`OpenAccount::waits_on_whole_sync`]):
    /// mutations flush in Minimal, and no inbox-only poll would ever free that one.
    ///
    /// # Errors
    /// As [`App::sync_held`].
    pub(crate) fn poll_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        pages: usize,
    ) -> Result<SyncReport, String> {
        Self::sync_asked(lock, name, pages, Asked::ByTheWheel)
    }

    fn sync_asked<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        pages: usize,
        asked: Asked,
    ) -> Result<SyncReport, String> {
        // D-95's pause, honoured where the work is rather than only where the badge is. It was
        // a flag that produced a condition and nothing else read it, so "Pause Syncing"
        // painted the annunciator and the next gesture that reached this function synced
        // anyway.
        // An account the last run left behind has no adapter yet. Its reconnect reads the
        // credential store and may refresh a token, so it is made between two held steps with
        // the application let go of (#271), and then the loan is asked for again — once.
        let mut reconnected = false;
        let SyncLoan {
            id,
            adapter,
            address_unknown,
            budget,
            catch_up,
            inbox_only,
        } = loop {
            let begun = lock
                .with(|app| -> Result<Option<Option<SyncLoan>>, String> {
                    if app.is_paused(name) {
                        app.diagnose_not_begun(name, diagnostics::Skip::Paused);
                        return Ok(None);
                    }
                    if !reconnected && app.needs_reconnect(name) {
                        return Ok(Some(None));
                    }
                    // A sync that cannot begin says why, in the log and — where it will not
                    // pass on its own — in the account's condition. Before, a restored
                    // account whose reconnect failed here returned an error the wheel's
                    // fire discarded, and the account read healthy while nothing ever
                    // synced it.
                    let (id, adapter) = app.lend(name).map_err(|unreached| {
                        app.diagnose_not_begun(name, unreached.skip);
                        // Another conversation had the account, so this interval's poll was
                        // not made: it is owed at the next fire, not at the next interval.
                        if asked == Asked::ByTheWheel
                            && unreached.skip == diagnostics::Skip::Busy
                            && let Ok(id) = app.account(name).map(|account| account.id)
                        {
                            app.owe_poll(id);
                        }
                        unreached.why
                    })?;
                    // D-89 for a password account: its add made no request, so its first
                    // successful sync is its sign-in, and the address is read there.
                    let unknown = app
                        .by_id(id)
                        .is_some_and(|a| a.address.is_none() && takes_password(&a.kind));
                    let tier = app.network_tier();
                    let inbox_only = asked == Asked::ByTheWheel
                        && tier.polls_inbox_only()
                        && !app.by_id(id).is_some_and(|a| a.waits_on_whole_sync());
                    Ok(Some(Some(SyncLoan {
                        id,
                        adapter,
                        address_unknown: unknown,
                        budget: app.envelope_budget(),
                        catch_up: tier.permits_catch_up(),
                        inbox_only,
                    })))
                })
                .ok_or(UNREACHABLE)??;
            match begun {
                None => return Ok(SyncReport::default()),
                Some(Some(lent)) => break lent,
                Some(None) => {
                    reconnected = true;
                    if let Err(unreached) = Self::reconnect_held(lock, name)? {
                        lock.with(|app| {
                            app.diagnose_not_begun(name, unreached.skip);
                            let sign_in = unreached.sign_in();
                            if let Ok(id) = app.account(name).map(|account| account.id) {
                                match sign_in {
                                    // Neither granted nor denied: the account's provider was no
                                    // more reached than by a poll nothing answered.
                                    SignIn::Failed(kind)
                                        if asked == Asked::ByTheWheel
                                            && !kind.is_non_transient() =>
                                    {
                                        app.poll_unanswered(id);
                                    }
                                    SignIn::Granted => app.end_waits(id),
                                    SignIn::Failed(_) | SignIn::Unasked => {}
                                }
                                app.reached(id, Reached::by_refresh(sign_in));
                            }
                        });
                        return Err(unreached.why);
                    }
                }
            }
        };

        let started = std::time::Instant::now();
        let mut hold = AccountHold {
            lock,
            id,
            adapter: adapter.as_ref(),
            budget,
            catch_up,
        };
        // Whether every watched folder was read: what an applied intent's overlay waits for.
        let whole = std::cell::Cell::new(true);
        let walk = |hold: &mut AccountHold<'_, '_, L>| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if inbox_only {
                    let walk = sift_sync::run::sync_inbox_held(adapter.as_ref(), hold, pages)?;
                    whole.set(walk.whole);
                    return Ok(SyncReport::of(walk.discovered, walk.page));
                }
                let folders = sift_sync::run::discover_folders_held(adapter.as_ref(), hold)?;
                let page = sift_sync::run::sync_account_held(adapter.as_ref(), hold, pages)?;
                Ok(SyncReport::of(folders.discovered.len(), page))
            }))
        };
        let mut outcome = walk(&mut hold);

        // #240 — the access token expired while the application ran. A token account's
        // refused credential is the one a refresh replaces, so D-88's refresh runs here, off
        // the hold but for its store work, and the walk is tried again **once**: a second
        // refusal after a fresh credential is not about the credential. Only the refresh can
        // conclude the grant is gone, and it latches FR-2's *needs authentication* itself.
        let mut refreshed = false;
        let mut not_renewed = None;
        if matches!(
            &outcome,
            Ok(Err(sift_sync::run::RunError::Provider {
                failure: sift_provider::adapter::Failure::CredentialRefused,
                ..
            }))
        ) {
            match Self::refresh_held(hold.lock, id) {
                Ok(Some(access)) => {
                    adapter.present_credential(&access);
                    refreshed = true;
                    outcome = walk(&mut hold);
                }
                Ok(None) => {}
                Err(why) => not_renewed = Some(why),
            }
        }

        // The adapter goes back before the result is examined — and before a panic travels
        // on, which is why the walk is caught at all. An account whose sync failed is an
        // account in a condition, not one that can never be reached again, and one left lent
        // to a job that has ended would be refused as busy for the life of the process.
        //
        // A refused password is latched in the same step, before the adapter is back, so a new
        // password entered while this walk was out is what decides — see `password_refused`.
        let refused = matches!(
            &outcome,
            Ok(Err(sift_sync::run::RunError::Provider {
                failure: sift_provider::adapter::Failure::CredentialRefused,
                ..
            }))
        );
        // NFR-55: the outcome by class, in the same hold. A panic is recorded before it
        // travels on, because a sync that panicked is the one a person most needs a trace of.
        let ended = match &outcome {
            Ok(result) => diagnostics::sync_ended(result),
            Err(_) => Some(diagnostics::Ended::Local(diagnostics::Local::Panicked)),
        };
        let elapsed = started.elapsed();
        // Read off the lock, and only after a walk that succeeded: discovery has just answered,
        // so the adapter states it from what it already holds rather than asking again, and a
        // walk that failed would make this a second request to a server that just refused or
        // could not be reached. A failed read leaves it unknown, and the next sync asks again.
        let address = (address_unknown && matches!(&outcome, Ok(Ok(_))))
            .then(|| adapter.mailbox_address().ok().flatten())
            .flatten();
        // D-73, while the adapter is still lent: the newest unread inbox bodies, where the
        // tier, the governor and the cache allow it. After a walk that succeeded only.
        if matches!(&outcome, Ok(Ok(_))) {
            let _ = prefetch::after_sync(hold.lock, id, adapter.as_ref());
            // D-129, on the same lent adapter: messages in no location, asked about again.
            let _ = crate::search::reconcile::after_sync(hold.lock, id, adapter.as_ref());
            // #288, likewise: attachment presence owed to mail held from before ingest
            // recorded it.
            let _ = crate::search::presence::after_sync(hold.lock, id, adapter.as_ref());
        }
        let reached = match &outcome {
            Ok(Ok(_)) => Reached::Answered {
                synced: true,
                refused: None,
            },
            Ok(Err(sift_sync::run::RunError::Provider {
                reason, failure, ..
            })) => OutOfReach::of(*reason).map_or(
                Reached::Answered {
                    synced: false,
                    refused: AccessRefusal::of(*failure, *reason),
                },
                Reached::Not,
            ),
            // A store refusal or a panic says nothing about the server.
            Ok(Err(_)) | Err(_) => Reached::Unknown,
        };
        // The refused token was the mail server's answer, and the sync went on to the sign-in
        // server: what came of *that* is what the sync came to (#413). Unless the refusal said
        // why, for the whole account, which no new token changes.
        let renewal = not_renewed.as_ref().filter(|_| {
            !matches!(
                reached,
                Reached::Answered {
                    refused: Some(_),
                    ..
                }
            )
        });
        let reached = renewal.map_or(reached, |not| Reached::by_refresh(not.sign_in));
        // D-137: whether anything answered at all, which is wider than what L-37 counts.
        let answered = match &outcome {
            // A sign-in server that was asked and neither granted nor denied, as at a launch.
            _ if renewal.is_some_and(NotRenewed::undecided) => Some(false),
            Ok(Ok(_)) => Some(true),
            Ok(Err(sift_sync::run::RunError::Provider { reason, .. })) => {
                Some(!unanswered(*reason))
            }
            Ok(Err(_)) | Err(_) => None,
        };
        hold.lock.with(|app| {
            match answered {
                Some(true) => app.end_waits(id),
                // A person asking again and again must not put the wheel's own poll off.
                Some(false) if asked == Asked::ByTheWheel => app.poll_unanswered(id),
                Some(false) | None => {}
            }
            if refused {
                app.password_refused(id);
            }
            app.reached(id, reached);
            if let Some(address) = address
                && let Some(name) = app
                    .accounts
                    .iter()
                    .find_map(|(name, a)| (a.id == id).then(|| name.clone()))
            {
                app.record_address(&name, id, Some(address));
            }
            app.give_back(id, adapter);
            if let Some(ended) = ended {
                app.diagnose(&diagnostics::sync_event(id.as_u128(), ended, elapsed));
            }
            // D-88's fourth point: the new pair completed a request, so the one it superseded
            // can go — not before, because a crash in between would leave a rotating provider's
            // account holding a token the provider has already spent.
            if refreshed && matches!(&outcome, Ok(Ok(_))) && app.by_id(id).is_some() {
                let _ = app.broker.confirm(id);
            }
            // D-51 (#329): every intent applied before this walk has had its delta walked, so
            // the base now says what the provider did with it and its overlay can go. The
            // adapter was lent to this walk, so no flush settled one during it: a walk that
            // ends here began after every applied intent the set holds. A walk that failed
            // keeps them, because its delta may not have been read.
            //
            // D-85 (#335), on the same reasoning: an intent left `Reconciling` before this walk
            // began now has current server state behind it, so it goes back to be issued again.
            //
            // Only a walk that read every watched folder says so (#169). A Minimal poll that
            // read the inbox alone knows nothing of a message moved between two other folders,
            // and retiring its overlay would show it back where the person took it from.
            if matches!(&outcome, Ok(Ok(_)))
                && whole.get()
                && let Some(account) = app.by_id(id)
            {
                account.queue.retire_confirmed();
                account.queue.reconcile();
            }
            // D-38 (#334): a corrected message the walk removed has no row left to mark.
            // Whatever the outcome, because a walk that failed part-way has still removed
            // what it removed.
            if let Some(account) = app.by_id(id) {
                account.prune_corrected();
                // Before the eviction below, which is not a deletion and must not read as one.
                account.settle_stopped_gone();
            }
            // D-102, after the store step: the walk may have moved mail into Archive or Trash
            // or out of every folder, so the retired marks are recomputed and the body cache
            // is brought back under NFR-14's budget in one batch. Whatever the walk's outcome,
            // because a walk that failed part-way has still written what it wrote.
            //
            // NFR-52 first (#290): what this walk added past the account's envelope budget is
            // evicted oldest-first, and the cached bodies of the messages it takes go with
            // them, so the body-cache pass after it sees what is really left.
            app.tend_envelopes(id);
            app.tend_body_cache();
        });
        match outcome {
            Ok(outcome) => outcome.map_err(|e| match not_renewed {
                Some(NotRenewed { why, .. }) => format!(
                    "the provider refused the access token, and it could not be renewed: {why}"
                ),
                None => e.to_string(),
            }),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// D-88's refresh for an account whose access token was refused mid-run (#240), holding
    /// the application only across its store work — D-122.
    ///
    /// Three steps, as a flush is: take the broker's single-flight slot and read the refresh
    /// token (held); present it to the token endpoint (not held); store what was granted and
    /// give the slot back (held). `None` where the account has nothing a refresh could renew:
    /// a password account, a kind this build cannot refresh, one already latched as needing a
    /// person — a denied grant is denied again on every try — or one removed meanwhile.
    ///
    /// # Errors
    /// The refresh could not be made, or the provider did not grant it. A well-formed denial
    /// has latched FR-2's *needs authentication* by the time this returns, as an absent pair
    /// has, and a credential store that refused has set *storage unavailable*.
    pub(crate) fn refresh_held<L: Locked + ?Sized>(
        lock: &mut L,
        id: AccountId,
    ) -> Result<Option<String>, NotRenewed> {
        let Some((refreshing, mut transport)) = lock
            .with(|app| app.begin_token_refresh(id))
            .ok_or_else(|| NotRenewed::unasked(UNREACHABLE))??
        else {
            return Ok(None);
        };
        let answer = refreshing.exchange(&mut *transport);
        lock.with(|app| app.finish_token_refresh(id, refreshing, answer))
            .ok_or_else(|| NotRenewed::unasked(UNREACHABLE))?
            .map(Some)
    }

    /// The first held step of [`Self::refresh_held`].
    #[allow(clippy::type_complexity)]
    fn begin_token_refresh(
        &mut self,
        id: AccountId,
    ) -> Result<
        Option<(
            sift_credentials::oauth::Refreshing,
            Box<dyn sift_provider::transport::Transport + Send>,
        )>,
        NotRenewed,
    > {
        let Some(account) = self.by_id(id) else {
            return Ok(None);
        };
        if account.needs_authentication {
            return Ok(None);
        }
        let Some(descriptor) = sift_registry::by_persisted(&account.kind) else {
            return Ok(None);
        };
        if descriptor.authentication == sift_registry::Authentication::Password {
            return Ok(None);
        }
        // The account's own kind's client, never the first one registered — as `reconnect`.
        let client = self
            .oauth_client(descriptor.kind.as_str())
            .ok_or_else(|| {
                NotRenewed::unasked(
                    "this build has no OAuth client configured for this account's provider, so \
                     its access token cannot be renewed",
                )
            })?
            .to_owned();
        let registration =
            authorize::registration(descriptor.kind, &client).map_err(NotRenewed::unasked)?;
        let refreshing = match self.grants.begin(&mut self.broker, &registration, id) {
            Ok(refreshing) => refreshing,
            Err(error) => {
                self.diagnose(&diagnostics::refresh_event(id.as_u128(), &error));
                self.refresh_ended(id, Some(&error));
                return Err(error.into());
            }
        };
        match (self.token_transport)(refreshing.host()) {
            Ok(transport) => Ok(Some((refreshing, transport))),
            Err(why) => {
                // The slot goes back with nothing sent and nothing stored.
                self.broker.release_refresh(id);
                self.refresh_ended(id, None);
                Err(NotRenewed::unasked(why))
            }
        }
    }

    /// The last held step of [`Self::refresh_held`]: store what was granted — or, for an
    /// account removed while the request was out, what [`crate::released::Grants`] says — and
    /// set the condition it leaves.
    fn finish_token_refresh(
        &mut self,
        id: AccountId,
        refreshing: sift_credentials::oauth::Refreshing,
        answer: Result<sift_provider::oauth::TokenAnswer, sift_credentials::oauth::AuthError>,
    ) -> Result<String, NotRenewed> {
        use sift_credentials::oauth::AuthError;
        let settled = self
            .grants
            .settle(self.broker.store(), id, refreshing, answer);
        self.broker.release_refresh(id);
        if self.by_id(id).is_none() {
            return Err(NotRenewed::unasked(
                "the account was removed while its token was being renewed",
            ));
        }
        self.refresh_ended(id, settled.as_ref().err());
        match settled {
            Ok(pair) => {
                self.diagnose(&diagnostics::refresh_renewed_event(id.as_u128()));
                Ok(pair.access)
            }
            Err(error) => {
                self.diagnose(&diagnostics::refresh_event(id.as_u128(), &error));
                Err(match &error {
                    // Granted, and not stored: the sign-in server answered.
                    AuthError::Store(_) => NotRenewed::not_stored(&error),
                    _ => error.into(),
                })
            }
        }
    }

    fn refresh_ended(
        &mut self,
        id: AccountId,
        failed: Option<&sift_credentials::oauth::AuthError>,
    ) {
        if let Some(account) = self.by_id(id) {
            account.refresh_ended(failed);
        }
    }

    /// The account by identity, which is how every held step after the first finds it.
    pub(crate) fn by_id(&mut self, id: AccountId) -> Option<&mut OpenAccount> {
        self.accounts.values_mut().find(|a| a.id == id)
    }

    /// The same, or an account being removed (D-147) — for a job handing back what it had out,
    /// and for nothing else: a refused removal puts the account back, and one still marked
    /// lent then would be busy for the life of the process.
    pub(crate) fn by_id_or_leaving(&mut self, id: AccountId) -> Option<&mut OpenAccount> {
        self.accounts
            .values_mut()
            .chain(self.leaving.values_mut())
            .find(|a| a.id == id)
    }

    /// Lend this account's adapter to the caller for one conversation with its provider —
    /// D-122.
    ///
    /// An account the last run left behind opens with no adapter: the store is sealed on disk
    /// and its queue is rebuilt from the journal, but nothing reaches the provider. It is
    /// reconnected by the job about to make the first network call rather than at
    /// `open_container` — a launch that waits on the network is the opposite of what a resident
    /// mail client should do — and **not here**: this is a held step, and the reconnect reads
    /// the credential store and may refresh a token, which [`App::reconnect_held`] does with
    /// the application let go of (#271). A caller reconnects first, then lends.
    ///
    /// # Errors
    /// There is no such account, it has no adapter, or **its adapter is already lent**. That
    /// last is refused rather than waited for or reconnected around: one conversation per
    /// account at a time.
    pub(crate) fn lend(&mut self, name: &str) -> Result<(AccountId, Live), Unreached> {
        use diagnostics::Skip;
        let gone = |why: String| Unreached::new(Skip::NotAProvider, why);
        if self.account(name).map_err(gone)?.lent {
            return Err(Unreached::new(
                Skip::Busy,
                format!("`{name}` is already talking to its provider"),
            ));
        }
        // Not once a minute with a password the server has already refused.
        self.account(name)
            .map_err(gone)?
            .may_send(name)
            .map_err(|why| Unreached::new(Skip::PasswordRefused, why))?;
        let account = self.account(name).map_err(gone)?;
        let adapter = account
            .adapter
            .take()
            .ok_or_else(|| gone("this account has no provider behind it".to_owned()))?;
        account.lent = true;
        Ok((account.id, adapter))
    }

    /// `id`'s server answered something that was not a sync: a flush, a message's body, a
    /// search (#404). It ends *server unreachable* and the account's waits, as an answered sync
    /// does. It is no sync, so *storage unavailable* and *access refused* are left alone.
    pub(crate) fn answered(&mut self, id: AccountId) {
        self.end_waits(id);
        self.reached(
            id,
            Reached::Answered {
                synced: false,
                refused: None,
            },
        );
    }

    /// The same where the exchange stopped at `name`'s sign-in server, before the mail server
    /// was asked: what that server said is read as a sync reads it (#413), except that one out
    /// of reach is not counted, because L-37 counts syncs.
    pub(crate) fn stopped_at_sign_in(&mut self, name: &str, sign_in: SignIn) {
        let Ok(id) = self.account(name).map(|account| account.id) else {
            return;
        };
        if sign_in == SignIn::Granted {
            self.end_waits(id);
        }
        if let answered @ Reached::Answered { .. } = Reached::by_refresh(sign_in) {
            self.reached(id, answered);
        }
    }

    /// D-49's *server unreachable*, from what one sync came to — L-37 — or from an answer
    /// outside one ([`Self::answered`]).
    ///
    /// **Counted only while the network path is up.** With no path every account fails at
    /// once, and that is offline's, which is the network's and not an account's: such a failure
    /// neither counts nor clears. Any answer from the server — a refusal is one — clears it.
    /// For a sync that had to renew its token first, the server is the sign-in server (#413).
    fn reached(&mut self, id: AccountId, reached: Reached) {
        let up = self.network_up();
        let Some(account) = self.by_id(id) else {
            return;
        };
        match reached {
            Reached::Answered { synced, refused } => {
                account.transport_failures = 0;
                account.server_unreachable = None;
                if synced {
                    account.last_synced = Some(std::time::SystemTime::now());
                    account.access_refused = None;
                    account.credentials_unavailable = false;
                }
                // D-49's *access refused*: a settled refusal of the whole account. Any other
                // failure leaves it as it was — a server error says nothing about whether the
                // refusal has been lifted, and only a sync that succeeds does.
                if refused.is_some() {
                    account.access_refused = refused;
                }
            }
            Reached::Not(why) if up => {
                account.transport_failures = account.transport_failures.saturating_add(1);
                if account.transport_failures >= sift_foundation::limits::L37_UNREACHABLE_AFTER {
                    account.server_unreachable = Some(why);
                }
            }
            Reached::Not(_) | Reached::Unknown => {}
        }
    }

    /// Whether the network path was last reported up — online, rather than offline, limited
    /// or behind a portal. Unreported is not up: nothing is concluded about a server from a
    /// path nobody has described.
    #[must_use]
    pub fn network_up(&self) -> bool {
        self.observed
            .as_ref()
            .is_some_and(|c| c.reachability == sift_net::condition::Reachability::Online)
    }

    /// Whether the network path was last reported as no path at all — what a shell draws as
    /// *offline*, beside every account at once.
    #[must_use]
    pub fn network_offline(&self) -> bool {
        self.observed
            .as_ref()
            .is_some_and(|c| c.reachability == sift_net::condition::Reachability::Offline)
    }

    /// Return a lent adapter. An account removed while it was out has nothing to return it to,
    /// and the adapter is dropped.
    pub(crate) fn give_back(&mut self, id: AccountId, adapter: Live) {
        if let Some(account) = self.by_id_or_leaving(id) {
            if let Some(password) = account.fresh_password.take() {
                adapter.present_credential(&password);
            }
            account.adapter = Some(adapter);
            account.lent = false;
            // An adapter may refine what it declares once it has spoken to its server — a
            // batch size the server publishes in its session, say — and the job that just
            // ended is where that happens.
            self.adopt_declared_of(id);
        }
    }

    /// Whether any account's adapter is out to a job — D-122. Nothing on the shell's loop
    /// waits for this to clear: a call there that needs a lent account is refused as busy.
    #[must_use]
    pub fn any_lent(&self) -> bool {
        self.accounts.values().any(|a| a.lent)
    }
}

/// What one turn of the sync loop did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncReport {
    pub discovered: usize,
    pub inserted: usize,
    pub updated: usize,
    pub removed: usize,
    /// FR-23's new mail: delivered-and-unread at this moment, and not reconstructable later.
    pub delivered: usize,
    /// The most recently received of those — what FR-23's notification names and opens.
    /// `None` exactly when `delivered` is zero.
    pub newest: Option<LocalId>,
    /// Each of those arrivals, with the folder it arrived in — what FR-23's per-folder rules
    /// and its cross-account duplicate comparison are applied to.
    pub arrivals: Vec<sift_sync::ingest::Arrival>,
}

impl SyncReport {
    fn of(discovered: usize, page: sift_sync::ingest::PageReport) -> Self {
        Self {
            discovered,
            inserted: page.inserted,
            updated: page.updated,
            removed: page.removed,
            delivered: page.delivered,
            newest: page.newest.map(|a| a.id),
            arrivals: page.arrivals,
        }
    }
}
