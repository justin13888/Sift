//! The read-only posture and what leaves the process under it: settings, removing an account,
//! and the work a wheel fire performs.

use crate::{
    App, Due, Locked, TickReport, authorize, diagnostics, may_be_one_mailbox, reach::AnswerWait,
    settings,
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

    /// Pause every account, or resume every account the user paused — D-95's gesture.
    ///
    /// Recorded for every account it changes or for none, so a refusal leaves each as it was. An
    /// account already in the wanted state is left alone: resuming one that was not paused must
    /// not start L-17 again for what it holds.
    ///
    /// # Errors
    /// A journal or the registry refused, or there is no container to record it in.
    pub fn set_all_paused(&mut self, paused: bool) -> Result<(), String> {
        let changing: Vec<(String, AccountId)> = self
            .accounts
            .iter()
            .filter(|(name, _)| self.is_paused(name) != paused)
            .map(|(name, account)| (name.clone(), account.id))
            .collect();
        if changing.is_empty() {
            return Ok(());
        }
        if self.container.is_none() {
            return Err(
                "this session has no container, so a pause would not survive it".to_owned(),
            );
        }
        if !paused {
            // Before the flag, as for one account: an account resumed on the clock from before
            // its pause could expire what the pause held.
            let now = self.clock.wall_millis();
            for (name, _) in &changing {
                self.account(name)?.restart_expiry(now)?;
            }
        }
        let ids: Vec<AccountId> = changing.iter().map(|(_, id)| *id).collect();
        if let Some(container) = self.container.as_mut() {
            container.set_account_settings(
                &ids,
                "sync.paused",
                if paused { "true" } else { "false" },
            )?;
        }
        if !paused {
            for (name, _) in &changing {
                self.account(name)?.flush_wait = AnswerWait::default();
            }
        }
        self.hang_up_streams(false);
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
