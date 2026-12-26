//! The read-only posture and what leaves the process under it: settings, removing an account,
//! the flush, and the work a wheel fire performs.

use crate::{
    App, Due, Live, Locked, Remote, TickReport, UNREACHABLE, authorize, diagnostics, journal,
    may_be_one_mailbox,
    open_account::{AnswerWait, SignIn, answers},
    settings,
    sync::Asked,
};
use sift_foundation::identity::AccountId;

/// The read-only posture: what it gates, and what it does not.
impl App {
    /// Whether this account's mutations may leave the process.
    ///
    /// **The gate is here and nowhere else.** Not inside `flush_once`, which is a pure
    /// application function that should stay ignorant of policy, and not inside an adapter,
    /// where refusing would be per-provider policy D-12 forbids. An intent that reaches the
    /// flush has passed this, and that is the invariant worth testing.
    #[must_use]
    pub fn may_issue(&self, name: &str) -> bool {
        self.accounts.get(name).is_some_and(|a| a.writes_enabled)
    }

    /// Authorize, or withdraw authorization for, writes to one account.
    ///
    /// Withdrawing takes effect immediately for anything not yet issued. Intents already on
    /// the wire are not recalled — they settle or move to *Reconciling* like any other,
    /// because a request that has left cannot be unsent and pretending otherwise would be
    /// the one lie a mutation queue must not tell.
    ///
    /// Authorizing starts L-17 for what was held: it was waiting for this, not failing.
    ///
    /// # Errors
    /// No such account, or the choice could not be recorded.
    pub fn set_writes_enabled(&mut self, name: &str, enabled: bool) -> Result<(), String> {
        let now = self.clock.wall_millis();
        let account = self
            .accounts
            .get_mut(name)
            .ok_or_else(|| format!("no account named `{name}`"))?;
        if enabled && !account.writes_enabled {
            account.restart_expiry(now)?;
            account.flush_wait = AnswerWait::default();
        }
        account.writes_enabled = enabled;
        let id = account.id;
        // Durable, and in the registry rather than in the account's own store. An
        // authorisation that only lived in memory would be withdrawn by a restart, which
        // sounds safe until a user turns it on, closes the window, and finds their triage
        // silently held again with nothing saying why.
        if let Some(container) = self.container.as_mut() {
            container.set_writes_enabled(id, enabled)?;
        }
        Ok(())
    }

    /// What a setting currently holds — the recorded value, or D-101's default.
    ///
    /// # Errors
    /// The key is not one this build has.
    pub fn setting(&self, key: &str) -> Result<settings::Value, String> {
        let setting = settings::by_key(key)
            .ok_or_else(|| format!("`{key}` is not a setting this build has"))?;
        let recorded = self
            .container
            .as_ref()
            .and_then(|c| c.setting(key).ok().flatten());
        Ok(recorded
            .and_then(|text| setting.default.parse_like(&text))
            .unwrap_or_else(|| setting.default.clone()))
    }

    /// Record a setting.
    ///
    /// # Errors
    /// The key is unknown, the value is not one it can hold, it is security state, or there is
    /// no container to record it in — which is the scratch mode, and saying so is better than
    /// accepting a value that will not survive the process.
    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<(), String> {
        let container = self
            .container
            .as_mut()
            .ok_or("this session has no container, so a setting would not survive it")?;
        let set = container.set_setting(key, value);
        if key == crate::document::proxied::IMAGE_PROXY {
            self.reroute_images();
        }
        set
    }

    /// What an account setting currently holds — the recorded value, or D-101's default.
    ///
    /// # Errors
    /// There is no such account, or the key is not one this build has.
    pub fn account_setting(&self, name: &str, key: &str) -> Result<settings::Value, String> {
        let setting = settings::by_key(key)
            .ok_or_else(|| format!("`{key}` is not a setting this build has"))?;
        let id = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account named `{name}`"))?
            .id;
        let recorded = self
            .container
            .as_ref()
            .and_then(|c| c.account_setting(id, key).ok().flatten());
        Ok(recorded
            .and_then(|text| setting.default.parse_like(&text))
            .unwrap_or_else(|| setting.default.clone()))
    }

    /// Record an account setting.
    ///
    /// # Errors
    /// There is no such account, the key is unknown or is not account-scoped, the value is not
    /// one it can hold, it is security state, or there is no container to record it in.
    ///
    /// Pausing an account (D-95) hangs up its held change stream, under NFR-33's teardown
    /// (#327). Resuming one starts L-17 again for what the pause held.
    pub fn set_account_setting(
        &mut self,
        name: &str,
        key: &str,
        value: &str,
    ) -> Result<(), String> {
        let id = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account named `{name}`"))?
            .id;
        // FR-23's rule is text with a grammar, and a rule that cannot be read is refused here
        // rather than stored and quietly read back as the default.
        if key == settings::FOLDER_RULES {
            settings::FolderRule::parse(value)?;
        }
        let resumes = key == "sync.paused"
            && settings::Value::Flag(true).parse_like(value) == Some(settings::Value::Flag(false))
            && self.is_paused(name);
        if resumes {
            let now = self.clock.wall_millis();
            let account = self.account(name)?;
            account.restart_expiry(now)?;
            account.flush_wait = AnswerWait::default();
        }
        let container = self
            .container
            .as_mut()
            .ok_or("this session has no container, so a setting would not survive it")?;
        container.set_account_setting(id, key, value)?;
        if key == "sync.paused" {
            self.hang_up_streams(false);
        }
        Ok(())
    }

    /// FR-4 — erase an account: its files, its registry row, and every credential item.
    ///
    /// Provable by enumeration, which is what the registry is for: what it does not list does
    /// not exist. The ordinal is not freed, because D-78 never reuses local identity.
    ///
    /// # Teardown comes first, and in this order
    ///
    /// 1. **The grant is read out**, where it may be revoked afterwards — see
    ///    [`Revocation`]. Only while the credential store still holds it: after step 3 there
    ///    is nothing to read.
    /// 2. **The account leaves the list**, and is kept aside until the erasure has answered.
    ///    What had not been flushed is *discarded* with it, and the count comes back so the
    ///    caller can say so — D-32 notes a queued mutation is the one thing a resync cannot
    ///    restore, which is why the confirmation states it first.
    /// 3. **The wheel is re-armed without it**, so no deadline names an identity that is
    ///    going. A fire already taken off the wheel resolves by identity and skips it.
    /// 4. **Nothing in front of the user still names it** — the selection, the open message
    ///    and FR-8's show-once allowance are dropped where they belonged to it.
    /// 5. **It is erased** — credentials, both files and their siblings, and the registry and
    ///    setting rows in one transaction, in D-147's order.
    ///
    /// # Refused
    ///
    /// The account goes back in the list and on the wheel, and can be removed again. Where the
    /// refusal came after its keys began to go, the next launch finishes the removal.
    ///
    /// Work already running for this account is not something this has to wait for. A sync
    /// or flush holds the application only across its store work (D-122), so this can run
    /// while one is inside a round trip: its next held step finds no account with that
    /// identity, writes nothing, and gives up the adapter it was lent.
    ///
    /// # Errors
    /// There is no such account, or the credential store or the registry refused.
    pub fn forget_account(&mut self, name: &str) -> Result<Forgotten, String> {
        Self::forget_account_held(self, name)
    }

    /// Whether removing this account should also revoke its grant at the provider, and as
    /// what — FR-4's best effort, decided **before** the credential store is emptied.
    ///
    /// `None` wherever revoking is either impossible or unsafe:
    ///
    /// - the account has no provider behind it, or its provider declares no revocation
    ///   endpoint, or this build has no client for it — nothing to send, or nothing to send
    ///   it as;
    /// - there is no container, which is the scratch mode, where nothing was ever stored;
    /// - **another open account of the same kind may be the same mailbox.** A grant belongs
    ///   to a client and a person, not to a Sift account, and a provider that revokes a token
    ///   revokes the grant it came from — so revoking here would sign out the *other* account
    ///   whenever the two are one mailbox, which is precisely the replace-after-re-
    ///   authentication case. Each sign-in reads the mailbox's address (D-89), so a second
    ///   mailbox of one provider is told apart from the same one; where either address is
    ///   unknown, the rule is the conservative one: a grant left standing is revocable from
    ///   the provider's own console, and an account signed out behind the user's back is not
    ///   recoverable at all.
    pub(crate) fn revocation_plan(
        &self,
        id: AccountId,
        kind: &str,
    ) -> Option<(sift_registry::ProviderKind, String)> {
        self.container.as_ref()?;
        let descriptor = sift_registry::by_persisted(kind)?;
        let mine = self
            .accounts
            .values()
            .find(|a| a.id == id)
            .and_then(|a| a.address.as_deref());
        // Compared as resolved kinds rather than as the recorded strings, because a row written
        // before kinds were recorded names the same provider by a different string.
        if self.accounts.values().any(|other| {
            other.id != id
                && sift_registry::by_persisted(&other.kind).map(|d| d.kind) == Some(descriptor.kind)
                && may_be_one_mailbox(mine, other.address.as_deref())
        }) {
            return None;
        }
        descriptor.profile()?.revoke.as_ref()?;
        let client_id = self.oauth_client(descriptor.kind.as_str())?.to_owned();
        // The token is read with the application let go of, before the erasure (#271).
        Some((descriptor.kind, client_id))
    }

    /// Send what is queued for one account, once.
    ///
    /// **The read-only posture is checked before anything is issued**, and before the adapter
    /// is even taken. Everything up to here has already happened: the intents were built,
    /// checked against declared capabilities, written durably and applied optimistically. This
    /// is the one step that cannot be taken back, and it is the one step an account that is
    /// only being watched does not take.
    ///
    /// It lives here rather than in a shell because both shells need it and D-17 makes a
    /// capability that exists in one of them a defect. The harness keeps two branches of its
    /// own on top of this — an account with no provider behind it, and stopping after the
    /// issue so the crash path can be driven — and both are test affordances rather than
    /// things a person does.
    ///
    /// # Errors
    /// There is no such account, it has no provider behind it, or the journal refused the
    /// durable marker D-85 requires before a request goes out.
    pub fn flush(&mut self, name: &str) -> Result<Flushed, String> {
        Self::flush_held(self, name)
    }

    /// [`App::flush`] through a [`Locked`], holding it only across the queue work — D-122.
    ///
    /// Three steps, and only the middle one is not held: choose the batch and make it durable
    /// as `Issued` (held — D-85's marker still precedes the request); send it (not held); and
    /// record the answer (held). A person may triage between the first and the last, which
    /// [`sift_mutations::flush::settle`] is written to tolerate.
    ///
    /// A person asked, so D-137's wait does not hold it, and going unanswered does not lengthen
    /// that wait.
    ///
    /// # Errors
    /// As [`App::flush`]; and the account was removed while its batch was out, or is already
    /// talking to its provider, or the application could not be reached.
    pub fn flush_held<L: Locked + ?Sized>(lock: &mut L, name: &str) -> Result<Flushed, String> {
        Self::flush_step(lock, name, Asked::ByAPerson).map(|(flushed, _)| flushed)
    }

    /// [`App::flush_held`], and whether the provider sent any intent of the batch back to
    /// `Pending` — what tells a drain that another batch now would resend it (#317).
    pub(crate) fn flush_step<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        asked: Asked,
    ) -> Result<(Flushed, bool), String> {
        let started = std::time::Instant::now();
        let mut reconnected = false;
        let (id, adapter, issued) = loop {
            match lock
                .with(|app| app.begin_flush(name, reconnected, asked))
                .ok_or(UNREACHABLE)??
            {
                // An account the last run left behind is reconnected with the application let
                // go of (#271), and the flush begun again — once.
                Begun::Reconnect => {
                    reconnected = true;
                    if let Err(unreached) = Self::reconnect_held(lock, name)? {
                        lock.with(|app| {
                            let sign_in = unreached.sign_in();
                            // Neither granted nor denied, as for a poll.
                            if asked == Asked::ByTheWheel
                                && matches!(sign_in, SignIn::Failed(kind) if !kind.is_non_transient())
                                && let Ok(id) = app.account(name).map(|account| account.id)
                            {
                                app.flush_unanswered(id);
                            }
                            app.stopped_at_sign_in(name, sign_in);
                        });
                        return Err(unreached.why);
                    }
                }
                Begun::Done(flushed) => return Ok((flushed, false)),
                Begun::Out {
                    id,
                    adapter,
                    issued,
                } => break (id, adapter, issued),
            }
        };
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sift_mutations::flush::send(adapter.as_ref(), &issued)
        }));
        let answer = match answer {
            Ok(answer) => answer,
            Err(panic) => {
                // Returned before the panic travels on, for the reason a sync returns it. The
                // batch stays `Issued`, which is exactly what a crash in the same place leaves
                // and what D-85's recovery already answers.
                let count = issued.report().issued;
                lock.with(|app| {
                    app.give_back(id, adapter);
                    app.diagnose(&diagnostics::flush_event(
                        id.as_u128(),
                        diagnostics::Ended::Local(diagnostics::Local::Panicked),
                        count,
                        started.elapsed(),
                    ));
                });
                std::panic::resume_unwind(panic)
            }
        };
        // A body request waiting for this account is answered through the conversation already
        // open, before the adapter goes back (#258).
        if lock.serves_bodies() && lock.with(|app| app.bodies_pending()).unwrap_or(false) {
            App::serve_bodies_held(lock, Some((id, adapter.as_ref())));
        }
        // Deferred before the answer is what never left: a message with no remote identifier
        // yet. Anything deferred beyond it, the provider answered as transient.
        let unsent = issued.report().deferred;
        let flushed = lock
            .with(|app| app.end_flush(id, adapter, issued, answer, (asked, started)))
            .ok_or(UNREACHABLE)??;
        let sent_back = flushed.report.deferred > unsent;
        Ok((flushed, sent_back))
    }

    /// Whether lending this account would first need a reconnect — it is there, nobody has it,
    /// and it has no adapter (#271). The reconnect is the caller's, between two held steps.
    pub(crate) fn needs_reconnect(&mut self, name: &str) -> bool {
        self.account(name)
            .is_ok_and(|a| !a.lent && a.adapter.is_none())
    }

    /// The first held step of a flush: the gates, the loan, and the durable `Issued` marker —
    /// or, where the loan needs a reconnect not yet tried, [`Begun::Reconnect`].
    fn begin_flush(
        &mut self,
        name: &str,
        reconnected: bool,
        asked: Asked,
    ) -> Result<Begun, String> {
        let started = std::time::Instant::now();
        // A paused account holds its queue for the same reason a watched one does: the user
        // asked it to stop. D-58 makes pause a policy tier everything resolves to, and the
        // tier that still flushes is the network's rather than the user's.
        if self.is_paused(name) {
            return Ok(Begun::Done(Flushed {
                authorized: false,
                held: self.account(name)?.queue.len(),
                report: sift_mutations::flush::FlushReport::default(),
                queued: self.account(name)?.queue.len(),
                error: None,
                notices: Vec::new(),
            }));
        }
        if !self.may_issue(name) {
            return Ok(Begun::Done(Flushed {
                authorized: false,
                held: self.held(name),
                report: sift_mutations::flush::FlushReport::default(),
                queued: self.account(name)?.queue.len(),
                error: None,
                notices: Vec::new(),
            }));
        }
        // L-17, before anything that can end this flush early: a provider that is throttling or
        // cannot be reached is what an intent runs out of time against. Only here, past both
        // gates above, because an intent either one holds is waiting for a person. A refused
        // password is not such a hold: it is the provider's answer, and L-17 runs through it.
        // The flush is the wheel's (D-25), so the sweep takes no timer of its own.
        let wall = self.clock.wall_millis();
        self.account(name)?.expire_queued(wall)?;
        // D-87: a delay the provider stated is a floor under the next batch, honoured by the
        // first fire at or after it rather than by a wait. Reported with what is left of it.
        let now = self.clock.monotonic();
        let behind_portal = self.network_tier() == sift_net::tier::Tier::OfflinePortal;
        let account = self.account(name)?;
        if let Some(floor) = account.flush_not_before.filter(|floor| *floor > now) {
            let left = floor.since(now).as_millis();
            return Ok(Begun::Done(Flushed {
                authorized: true,
                held: 0,
                report: sift_mutations::flush::FlushReport {
                    retry_after_millis: Some(u64::try_from(left).unwrap_or(u64::MAX)),
                    ..sift_mutations::flush::FlushReport::default()
                },
                queued: account.queue.len(),
                error: None,
                notices: Vec::new(),
            }));
        }
        account.flush_not_before = None;
        // D-137, for the wheel's own flush alone, and after the sweep above, which a wait does
        // not put off. Behind a captive portal no wait applies: L-28 reattempts every minute.
        if asked == Asked::ByTheWheel && !behind_portal && account.flush_wait.runs(wall) {
            return Ok(Begun::Done(Flushed {
                authorized: true,
                held: 0,
                report: sift_mutations::flush::FlushReport::default(),
                queued: account.queue.len(),
                error: None,
                notices: Vec::new(),
            }));
        }
        // Reconnect for the same reason `sync` does: an account the last run left behind
        // opens with no adapter, and someone who triaged before the first sync of a session
        // would be told Sift cannot reach an account it can reach. This is already the one
        // call that goes to the provider, so the round trip costs nothing that was not
        // already being paid.
        if !reconnected && self.needs_reconnect(name) {
            return Ok(Begun::Reconnect);
        }
        let (id, adapter) = self.lend(name).map_err(String::from)?;
        let account = self.account(name)?;

        // The durable half of D-85's marker. It is a callback because the journal is the
        // store's and the queue cannot reach it — the two sit side by side in this layer and
        // D-59 gives neither an edge to the other.
        let journal = &account.store.journal;
        let mut mark_issued = |ids: &[u128]| -> Result<(), String> {
            let transaction = journal.unchecked_transaction().map_err(|e| e.to_string())?;
            for id in ids {
                transaction
                    .execute(
                        // The attempt is counted with the marker, so a restart restores an
                        // intent a request has carried as one, which nothing coalesces with.
                        "UPDATE intent SET state = 'Issued', attempt_count = attempt_count + 1
                         WHERE id = ?1",
                        rusqlite::params![id.to_be_bytes().to_vec()],
                    )
                    .map_err(|e| e.to_string())?;
            }
            transaction.commit().map_err(|e| e.to_string())
        };

        let resolve = Remote(&account.store.store);
        let issued = sift_mutations::flush::issue(
            adapter.capabilities(),
            &mut account.queue,
            &resolve,
            &mut mark_issued,
        );
        // Out of the journal, or recorded there as quarantined, in the step that decided it. A
        // refusal is reported where nothing is on its way out; either way the next launch's
        // first flush finds the same again.
        let done = match &issued {
            Ok(issued) => issued.report(),
            Err(failure) => &failure.report,
        };
        let left = [done.gone.as_slice(), &done.withdrawn].concat();
        let recorded = if left.is_empty() {
            Ok(())
        } else {
            journal::record_settled(journal, &left, &account.queue)
        };
        let mut ended = None;
        let (report, error) = match issued {
            Ok(issued) if !issued.is_empty() => {
                return Ok(Begun::Out {
                    id,
                    adapter,
                    issued,
                });
            }
            Ok(issued) => (issued.report().clone(), None),
            Err(failure) => {
                ended = Some(diagnostics::flush_ended(&failure.error));
                (*failure.report, Some(failure.error.to_string()))
            }
        };
        let error = error.or_else(|| {
            recorded
                .err()
                .map(|why| format!("the journal refused the settled intents: {why}"))
        });
        // Nothing to send, or the marker could not be written: returned at once, because a
        // failed flush must not leave an account unreachable, for the same reason a failed
        // sync must not.
        account.adapter = Some(adapter);
        account.lent = false;
        let queued = account.queue.len();
        // NFR-55 — only the failure. An empty queue on every fire would be a line a minute
        // saying nothing happened.
        if let Some(ended) = ended {
            let event =
                diagnostics::flush_event(id.as_u128(), ended, report.issued, started.elapsed());
            self.diagnose(&event);
        }
        Ok(Begun::Done(Flushed {
            authorized: true,
            held: 0,
            report,
            queued,
            error,
            notices: Vec::new(),
        }))
    }

    /// The last held step of a flush: the answer recorded, and the adapter returned.
    fn end_flush(
        &mut self,
        id: AccountId,
        adapter: Live,
        issued: sift_mutations::flush::Issued,
        answer: Result<
            Vec<sift_provider::adapter::MutationOutcome>,
            sift_mutations::flush::FlushError,
        >,
        (asked, started): (Asked, std::time::Instant),
    ) -> Result<Flushed, String> {
        // Before the settle consumes it: whether the server said anything (D-137, L-37).
        let answered = match &answer {
            Ok(_) => true,
            Err(sift_mutations::flush::FlushError::Provider {
                failure, reason, ..
            }) => answers(*failure, *reason),
            Err(sift_mutations::flush::FlushError::NotYetSynced(_)) => false,
        };
        if answered {
            self.answered(id);
        } else if asked == Asked::ByTheWheel {
            self.flush_unanswered(id);
        }
        let now = self.clock.monotonic();
        // Removed while the batch was out: its queue went with it under FR-4, so the answer
        // has nothing to settle, and the adapter nothing to go back to. One still being removed
        // is settled, because a refusal puts it back (D-147).
        let account = self
            .by_id_or_leaving(id)
            .ok_or("the account was removed while its queue was being sent")?;
        let ids = issued.ids().to_vec();
        let outcome = sift_mutations::flush::settle(&mut account.queue, issued, answer);
        // In the same held step as the settle, so no flush or restart sees the two disagree.
        let recorded = journal::record_settled(&account.store.journal, &ids, &account.queue);
        account.adapter = Some(adapter);
        account.lent = false;
        // D-87: the stated delay becomes the floor `begin_flush` honours. Saturating, because
        // the number is the server's and its nanoseconds can exceed what the clock holds.
        if let Err(failure) = &outcome
            && let Some(millis) = failure.report.retry_after_millis
        {
            let nanos = u64::try_from(core::time::Duration::from_millis(millis).as_nanos())
                .unwrap_or(u64::MAX);
            account.flush_not_before = Some(sift_scheduler::clock::Monotonic(
                now.0.saturating_add(nanos),
            ));
        }
        let queued = account.queue.len();
        let (report, error, ended) = match outcome {
            Ok(report) => (
                report,
                None,
                diagnostics::Ended::Class(sift_observe::log::Outcome::Ok),
            ),
            Err(failure) => {
                let ended = diagnostics::flush_ended(&failure.error);
                (*failure.report, Some(failure.error.to_string()), ended)
            }
        };
        let error = error.or_else(|| {
            recorded
                .err()
                .map(|why| format!("the journal refused the settled batch: {why}"))
        });
        // D-38 (#334) — each row a refusal put back is marked until the person looks at it.
        account
            .corrected
            .extend(report.refusals.iter().map(|(message, _)| *message));
        // NFR-55 — a batch went out, so its outcome is recorded whichever way it ended.
        let event = diagnostics::flush_event(id.as_u128(), ended, report.issued, started.elapsed());
        self.diagnose(&event);
        let notices = reconciliation_notices(id, &report);
        Ok(Flushed {
            authorized: true,
            held: 0,
            report,
            queued,
            error,
            notices,
        })
    }

    /// The expensive half of a fire: one account's sync or flush, which reaches the provider.
    ///
    /// The account is resolved here rather than when the fire began, because the two can be
    /// apart: an account removed in between has nothing left to do, and is skipped rather than
    /// reported as a failure it did not have.
    pub fn perform(&mut self, due: &Due, report: &mut TickReport) {
        Self::perform_held(self, due, report);
    }

    /// [`App::perform`] through a [`Locked`], holding it only across store work — D-122.
    ///
    /// What [`App::tick`]'s documentation says a caller behind a lock does, one step further:
    /// the lock was already let go of between accounts, and is now let go of between round
    /// trips within one.
    pub fn perform_held<L: Locked + ?Sized>(lock: &mut L, due: &Due, report: &mut TickReport) {
        let (Due::Sync(id) | Due::Flush(id) | Due::Reindex(id)) = *due;
        let Some(Some((name, paused))) = lock.with(|app| {
            app.name_of(id).map(|name| {
                let paused = app.is_paused(&name);
                (name, paused)
            })
        }) else {
            return;
        };
        match due {
            // A paused account is armed like any other — disarming it would mean resuming had
            // to re-arm from somewhere — but it is not *reported* as having polled. `sync`
            // returns an empty report for it, so recording the name here would make FR-34's
            // panel show a paused account polling every minute.
            Due::Sync(_) if paused => {
                lock.with(|app| app.diagnose_not_begun(&name, diagnostics::Skip::Paused));
                report.paused.push(name);
            }
            Due::Sync(_) => match Self::poll_held(lock, &name, 1) {
                Ok(outcome) => {
                    report.inserted += outcome.inserted;
                    if outcome.delivered > 0 {
                        // One held step straight after the write, so that what is announced is
                        // the row as near as possible to how it arrived — and so that quiet
                        // mode, the account's rule and the fire's earlier announcements are
                        // read together rather than across a gap something could change in.
                        let announced = &mut report.announced;
                        if let Some(new) = lock
                            .with(|app| app.announcement(id, &name, &outcome.arrivals, announced))
                            .flatten()
                        {
                            report.new_mail.push(new);
                        }
                    }
                    report.synced.push(name);
                }
                Err(why) => report.failures.push((name, why)),
            },
            // Local store work, so a pause, which holds back the provider, does not hold it.
            Due::Reindex(_) => Self::reindex_held(lock, id, name, report),
            Due::Flush(_) if paused => {}
            // The queue drained, not one batch of it (#317).
            Due::Flush(_) => {
                let drained = Self::drain_held(lock, &name);
                // #169: an intent only a whole sync frees is not left to wait out L-46. While it
                // waits it also holds a place in every batch, ahead of intents that could go.
                lock.with(|app| {
                    if app.network_tier().polls_inbox_only()
                        && app.by_id(id).is_some_and(|a| a.waits_on_whole_sync())
                    {
                        app.owe_poll(id);
                    }
                });
                // D-38 — kept, because this flush is how almost every intent is sent and a
                // refusal it found cannot be recomputed once the intent has settled.
                report.notices.extend(drained.notices);
                let sent = drained.batches.iter().map(|b| b.issued).filter(|n| *n > 0);
                let before = report.batches.len();
                report.batches.extend(sent);
                if report.batches.len() > before {
                    report.flushed.push(name.clone());
                }
                if let Some(why) = drained.failure {
                    report.failures.push((name, why));
                }
            }
        }
    }

    /// D-80's rebuild of `id`'s index to the end, one L-44 step per hold of `lock` (#339).
    ///
    /// A shell action waits for at most one step rather than the whole rebuild, and a reader
    /// waiting on a body is served between steps, as a sync serves one between its pages. A
    /// failure ends the run where it is; the next fire that reaches the account resumes it.
    fn reindex_held<L: Locked + ?Sized>(
        lock: &mut L,
        id: AccountId,
        name: String,
        report: &mut TickReport,
    ) {
        use sift_store::text::Rebuild;
        loop {
            match lock.with(|app| app.reindex(id)).flatten() {
                Some(Ok(Rebuild::Stepped { .. })) => {}
                Some(Ok(Rebuild::Finished { .. })) => return report.reindexed.push(name),
                Some(Err(why)) => return report.failures.push((name, why)),
                // Rebuilt already, or no longer open.
                Some(Ok(Rebuild::Current)) | None => return,
            }
            if lock.serves_bodies() && lock.with(|app| app.bodies_pending()).unwrap_or(false) {
                App::serve_bodies_held(lock, None);
            }
        }
    }

    /// The label an identity is open under, if it is open at all.
    pub(crate) fn name_of(&self, id: AccountId) -> Option<String> {
        self.accounts
            .iter()
            .find(|(_, a)| a.id == id)
            .map(|(name, _)| name.clone())
    }
}

/// What one turn of the flush did, including the turn an unauthorized account does not take.
///
/// **`authorized` is not an error case.** An account that is only being watched has a queue
/// that grows and sends nothing, and that is the state the user chose — so it is reported as a
/// result with a count in it rather than as a failure, which is what lets a surface say
/// "nothing has been sent, and nothing will be until you say so" instead of showing a fault.
#[derive(Debug, Clone)]
pub struct Flushed {
    pub authorized: bool,
    /// Intents held because writes are not authorized. Zero once they are.
    pub held: usize,
    pub report: sift_mutations::flush::FlushReport,
    /// What is still queued afterwards.
    pub queued: usize,
    /// The provider or the journal refused, in the layer's own words.
    pub error: Option<String>,
    /// D-38's reconciliation notices: one per intent the provider refused, with how many
    /// messages it did not take effect on. Empty unless something was refused.
    pub notices: Vec<sift_foundation::state::State>,
}

/// D-38 — what one flush's refusals say, as the state register's reconciliation notice.
///
/// One per intent rather than one per message, so a bulk archive the provider refused is one
/// notice naming the count, ordered by the intent's identifier.
fn reconciliation_notices(
    account: AccountId,
    report: &sift_mutations::flush::FlushReport,
) -> Vec<sift_foundation::state::State> {
    let mut counts: std::collections::BTreeMap<&'static str, u64> =
        std::collections::BTreeMap::new();
    for (_, intent) in &report.refusals {
        *counts.entry(intent.name()).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|(intent, count)| {
            sift_foundation::state::State::reconciliation_notice(account, intent, count)
        })
        .collect()
}

/// Where a flush stands after its first held step.
enum Begun {
    /// The account must be reconnected before it can be lent — a released step (#271).
    Reconnect,
    /// Nothing leaves: held, paused, empty, or refused before anything was sent.
    Done(Flushed),
    /// A batch is durable as `Issued` and the adapter is lent to send it.
    Out {
        id: AccountId,
        adapter: Live,
        issued: sift_mutations::flush::Issued,
    },
}

/// What removing an account came to — FR-4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgotten {
    /// The identity that no longer exists. D-89 never gives it to another account.
    pub id: AccountId,
    /// Intents that had not been flushed and were discarded with the account. The
    /// confirmation says this before removal, from the same count; this is what it came to.
    pub discarded: usize,
    /// The grant to revoke at the provider, where that is both possible and safe. Carried out
    /// rather than performed here, because it is a network round trip and removal is not:
    /// the caller runs it wherever provider calls run, after the erasure has already happened.
    pub revocation: Option<Revocation>,
}

/// FR-4's best-effort revocation of a removed account's grant.
///
/// **It holds a refresh token**, read out of the credential store before the erasure because
/// afterwards there is nothing to read. It lives in memory only, for as long as it takes to
/// send it once, and its `Debug` does not print it — a type that carries a credential and
/// derives `Debug` is one `{:?}` away from putting it in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Revocation {
    pub(crate) kind: sift_registry::ProviderKind,
    pub(crate) client_id: String,
    pub(crate) token: String,
}

impl std::fmt::Debug for Revocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revocation")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Revocation {
    /// Send it, once.
    ///
    /// **Never retried and never in the way.** The account is already gone when this runs,
    /// FR-4's erasure is local and provable without it, and a provider that is unreachable or
    /// refuses leaves a grant the person can still revoke from the provider's own console.
    ///
    /// # Errors
    /// The provider could not be reached or refused, in the credential layer's words.
    pub fn send(self) -> Result<sift_credentials::oauth::Revoked, String> {
        let registration = authorize::registration(self.kind, &self.client_id)?;
        let Some(endpoint) = registration.profile.revoke.as_ref() else {
            return Ok(sift_credentials::oauth::Revoked::NoEndpoint);
        };
        let mut transport = sift_http::Https::to(&endpoint.host)
            .map_err(|why| format!("the trust store could not be consulted: {why}"))?;
        sift_credentials::oauth::revoke(&mut transport, &registration.profile, &self.token)
            .map_err(|e| e.to_string())
    }
}
