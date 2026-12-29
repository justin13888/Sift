//! The flush: one account's batch chosen, sent and settled, and D-137's wait before the wheel's
//! next one.

use crate::{
    App, Live, Locked, Remote, UNREACHABLE, diagnostics, journal,
    reach::{SignIn, answers},
    sync::Asked,
};
use sift_foundation::identity::AccountId;
use sift_scheduler::clock::Monotonic;

mod read_back;

impl App {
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
            // An adapter can settle a whole batch without a request (#404).
            let before = adapter.answers();
            let answer = sift_mutations::flush::send(adapter.as_ref(), &issued);
            (answer, adapter.answers() > before)
        }));
        let (answer, heard) = match answer {
            Ok(sent) => sent,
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
        // What no sync will say of the batch is asked for now (#498).
        if let Ok(outcomes) = &answer {
            read_back::applied(lock, id, adapter.as_ref(), issued.ids(), outcomes);
        }
        // Deferred before the answer is what never left: a message with no remote identifier
        // yet. Anything deferred beyond it, the provider answered as transient.
        let unsent = issued.report().deferred;
        let flushed = lock
            .with(|app| app.end_flush(id, adapter, issued, answer, (asked, heard, started)))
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
        (asked, heard, started): (Asked, bool, std::time::Instant),
    ) -> Result<Flushed, String> {
        // Before the settle consumes it: whether the server said anything (D-137, L-37). What the
        // adapter settled with no exchange `heard` says nothing of the server either way.
        let answered = match &answer {
            Ok(_) => true,
            Err(sift_mutations::flush::FlushError::Provider {
                failure, reason, ..
            }) => answers(*failure, *reason),
            Err(sift_mutations::flush::FlushError::NotYetSynced(_)) => false,
        };
        if answered && heard {
            self.answered(id);
        } else if !answered && asked == Asked::ByTheWheel {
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
        // D-87: the stated delay becomes the floor `begin_flush` honours.
        if let Err(failure) = &outcome
            && let Some(millis) = failure.report.retry_after_millis
        {
            account.flush_not_before = Some(floor(now, millis));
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
}

/// When a delay of `millis` stated at `now` is over. Saturating, because the number is the
/// server's and its nanoseconds can exceed what the clock holds.
fn floor(now: Monotonic, millis: u64) -> Monotonic {
    let nanos = core::time::Duration::from_millis(millis).as_nanos();
    Monotonic(
        now.0
            .saturating_add(u64::try_from(nanos).unwrap_or(u64::MAX)),
    )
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
