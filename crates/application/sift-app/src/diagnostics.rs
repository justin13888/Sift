//! NFR-55 — where the application writes its diagnostic log, and what it may say there.
//!
//! The log itself is `sift_observe::log`: bounded by L-33, retained for L-34, and redacted by
//! construction, because nothing it accepts is text. This module is the other half — the call
//! sites NFR-55 permits, each through one of that module's typed constructors:
//!
//! - **the launch**, with D-35's core-dump readback as the shell measured it (Q-20), and —
//!   where the container refused to open — **the refusal's class**, an [`OpenRefusal`] (#232);
//! - **D-49 condition transitions**, named by their own identifiers;
//! - **sync and flush outcomes, by class** — D-88's transient versus non-transient, D-87's
//!   throttle, D-82's cursor invalidation — never by the provider's own words, which quote
//!   addresses and folder names back. A failure carries its **reason class** beside it (#237):
//!   the adapter's [`Reason`], by its fixed name, with an HTTP status's number or a method
//!   error's name from the adapter's closed table where the reason has one, and a refusal's
//!   machine reason by the neutral meaning the adapter matched it to (`provider_reason`). A class alone
//!   could not tell a name that did not resolve from a server error, and both are transient;
//!   *why* is what a person reading the log needs, and it is a name, never a sentence;
//! - **a sync that did not begin**, by a fixed [`Skip`] reason beside its class: an
//!   account restored with no adapter is reconnected before it can be walked, and every way
//!   that can stop — no stored token pair, no configured client, a credential store that
//!   refused — used to end the attempt with nothing written at all;
//! - **D-88 token refreshes that failed**, by the refresh's own failure kind;
//! - **D-93 tier changes**, by ordinal.
//!
//! **A log Sift cannot write is never a reason to stop.** Every call site records and drops
//! the answer: the work the line describes has already happened, and refusing it because the
//! disk is full would turn a missing diagnostic into a missing feature.

use crate::App;
use crate::container::OpenRefusal;
use sift_credentials::refresh::FailureKind;
use sift_foundation::condition::AccountCondition;
use sift_observe::log::{Event, Log, Outcome, Value, Word};
use sift_provider::adapter::{Failure, Reason};
use sift_subsystem::Subsystem;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A provider failure, as the class the log records.
///
/// A refused credential and a settled refusal are both non-transient: retrying changes
/// nothing until a person acts, which is the line D-88 draws.
#[must_use]
pub const fn outcome_of(failure: Failure) -> Outcome {
    match failure {
        Failure::CursorInvalidated => Outcome::CursorInvalidated,
        Failure::Throttled { .. } => Outcome::Throttled,
        Failure::Transient => Outcome::Transient,
        Failure::Unknown => Outcome::Unknown,
        Failure::CredentialRefused | Failure::Permanent => Outcome::NonTransient,
    }
}

/// A D-49 condition's identifier as a log word.
///
/// The same identifiers [`AccountCondition::name`] gives, with `_` for `-`, because a word
/// holds no hyphen.
#[must_use]
pub const fn condition_word(condition: AccountCondition) -> Word {
    Word::new(match condition {
        AccountCondition::NeedsAuthentication => "needs_authentication",
        AccountCondition::StorageUnavailable => "storage_unavailable",
        AccountCondition::PausedByUser => "paused_by_user",
        AccountCondition::PausedByDataCap => "paused_by_data_cap",
        AccountCondition::ServerUnreachable => "server_unreachable",
        AccountCondition::AccessRefused => "access_refused",
        AccountCondition::Recovering => "recovering",
        AccountCondition::Degraded => "degraded",
        AccountCondition::Attention => "attention",
        AccountCondition::Healthy => "healthy",
    })
}

/// A sync or flush that ended outside every provider class: the store refused a write, or
/// the work panicked and was caught at D-47's boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Local {
    Store,
    Panicked,
}

impl Local {
    const fn word(self) -> Word {
        Word::new(match self {
            Self::Store => "store_failed",
            Self::Panicked => "panicked",
        })
    }
}

/// Why a sync did not begin.
///
/// A sync is lent the account's adapter before it walks anything, and an account the last run
/// left behind is reconnected to get one. Each way that can stop is named here, so the line
/// says *which* rather than nothing: the restored token account that never synced again wrote
/// no line on any launch, because its token pair could not be found and nothing said so.
///
/// Names, never sentences: the sentence the caller gets back can name the account, and this
/// cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skip {
    /// D-95: the person paused it. Not a failure, and written so a silent account in the log
    /// can be told from a paused one.
    Paused,
    /// D-122: its adapter is already lent to another conversation, or D-88's refresh of its
    /// token is already out.
    Busy,
    /// D-88: its password was refused, and nothing is sent until a new one is entered.
    PasswordRefused,
    /// The credential store has no token pair or password for it.
    NoCredentials,
    /// The credential store refused the read — locked, or before first unlock.
    CredentialStore,
    /// This build has no OAuth client configured for its kind.
    NoClient,
    /// This build has no adapter for its kind, or the kind does not authorize.
    UnknownKind,
    /// A password account with no server recorded.
    NoServer,
    /// A capability shape — a planner fixture with no provider behind it.
    NotAProvider,
    /// D-88's refresh at reconnect failed, as this carries; its own `refresh` line says how, and
    /// a sync's writes its class.
    Refresh(FailureKind),
    /// No transport to the token endpoint could be made, so it was asked nothing: L-37 does not
    /// count it.
    TokenTransport,
    /// The adapter could not be built.
    Connect,
}

impl Skip {
    const fn name(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::Busy => "busy",
            Self::PasswordRefused => "password_refused",
            Self::NoCredentials => "no_credentials",
            Self::CredentialStore => "credential_store",
            Self::NoClient => "no_client",
            Self::UnknownKind => "unknown_kind",
            Self::NoServer => "no_server",
            Self::NotAProvider => "not_a_provider",
            Self::Refresh(_) => "refresh_failed",
            Self::TokenTransport => "token_transport",
            Self::Connect => "connect_failed",
        }
    }

    /// The class the line carries. A pause and a busy account are `skipped`: nothing failed,
    /// and the next fire asks again. The rest are D-88's two classes — non-transient where
    /// retrying changes nothing until a person or a build acts.
    const fn word(self) -> Word {
        match self {
            Self::Paused | Self::Busy => Word::new("skipped"),
            Self::PasswordRefused
            | Self::NoCredentials
            | Self::NoClient
            | Self::UnknownKind
            | Self::NoServer
            | Self::NotAProvider => Outcome::NonTransient.word(),
            Self::Refresh(kind) => refresh_outcome(kind).word(),
            Self::CredentialStore | Self::TokenTransport | Self::Connect => {
                Outcome::Transient.word()
            }
        }
    }
}

/// How a sync or flush ended, as the log records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// A class with nothing more to say: a success, or a flush waiting on a sync.
    Class(Outcome),
    /// A provider failure: its class, and the adapter's reason for it.
    Failed(Outcome, Reason),
    Local(Local),
    /// It never began.
    NotBegun(Skip),
}

impl Ended {
    const fn word(self) -> Word {
        match self {
            Self::Class(outcome) | Self::Failed(outcome, _) => outcome.word(),
            Self::Local(local) => local.word(),
            Self::NotBegun(skip) => skip.word(),
        }
    }
}

/// A reason, as the log writes it: its name, and what it carries where it carries anything.
///
/// `Word::try_new` rather than `Word::new`, so a name some future adapter chose outside the
/// log's alphabet costs the line its detail rather than the process its life. Nothing here is
/// text from the far end: a reason's name, a method error's name and a denial's name are all
/// `'static`, chosen by an adapter from a closed table, and a status is a number.
///
/// A denial is written as `provider_reason`: the provider's own machine reason for refusing,
/// by the provider-neutral meaning the adapter matched it to — never the provider's string,
/// and never its message, which names the project and quotes the account back.
pub(crate) fn reason_fields(reason: Reason) -> (Word, [Option<(Word, Value)>; 2]) {
    let other = Word::new("other");
    let name = Word::try_new(reason.name()).unwrap_or(other);
    let status = |status: u16| Some((Word::new("status"), Value::Count(u64::from(status))));
    let detail = match reason {
        Reason::Status(code) => [status(code), None],
        Reason::Denied {
            status: code,
            denial,
        } => [
            status(code),
            Some((
                Word::new("provider_reason"),
                Value::Word(Word::try_new(denial.name()).unwrap_or(other)),
            )),
        ],
        Reason::Method(method) => [
            Some((
                Word::new("method"),
                Value::Word(Word::try_new(method.name()).unwrap_or(other)),
            )),
            None,
        ],
        // #284: where on the connection the exchange was lost.
        Reason::NoAnswer(stage) => [
            Some((
                Word::new("stage"),
                Value::Word(Word::try_new(stage.name()).unwrap_or(other)),
            )),
            None,
        ],
        _ => [None, None],
    };
    (name, detail)
}

/// The outcome, then the reason where there is one, then whatever `rest` adds.
fn ended_fields(event: Event, ended: Ended) -> Event {
    let event = event.field(Word::new("outcome"), Value::Word(ended.word()));
    if let Ended::NotBegun(skip) = ended {
        return event.field(Word::new("reason"), Value::Word(Word::new(skip.name())));
    }
    let Ended::Failed(_, reason) = ended else {
        return event;
    };
    let (name, detail) = reason_fields(reason);
    detail.into_iter().flatten().fold(
        event.field(Word::new("reason"), Value::Word(name)),
        |event, (key, value)| event.field(key, value),
    )
}

pub(crate) fn sync_event(account: u128, ended: Ended, elapsed: Duration) -> Event {
    match ended {
        Ended::Class(outcome) => Event::sync(account, outcome, elapsed),
        // The same line `Event::sync` writes, with the reason, or the one word it has no
        // class for.
        Ended::Failed(..) | Ended::Local(_) | Ended::NotBegun(_) => ended_fields(
            Event::new(Subsystem::Sync, Word::new("sync")).account(account),
            ended,
        )
        .field(Word::new("elapsed"), Value::Millis(millis(elapsed))),
    }
}

pub(crate) fn flush_event(account: u128, ended: Ended, issued: usize, elapsed: Duration) -> Event {
    let issued = u64::try_from(issued).unwrap_or(u64::MAX);
    match ended {
        Ended::Class(outcome) => Event::flush(account, outcome, issued, elapsed),
        Ended::Failed(..) | Ended::Local(_) | Ended::NotBegun(_) => ended_fields(
            Event::new(Subsystem::Mutations, Word::new("flush")).account(account),
            ended,
        )
        .field(Word::new("issued"), Value::Count(issued))
        .field(Word::new("elapsed"), Value::Millis(millis(elapsed))),
    }
}

/// D-88 — a token refresh that failed, by its kind, and whether it latched the account into
/// needing a person.
///
/// Its own line rather than a sync's: the refresh runs before a sync can lend the adapter, so a
/// sync that could not begin because of it wrote nothing at all, and an account whose token
/// could not be renewed went silent in the log exactly when it most needed to speak. Only the
/// kind is written — never the provider's error document, which can quote the account back.
pub(crate) fn refresh_event(account: u128, error: &sift_credentials::oauth::AuthError) -> Event {
    use sift_credentials::oauth::AuthError;
    let none = [None, None];
    let ((reason, detail), outcome) = match error {
        AuthError::Failed(kind) => (
            match kind {
                // The transport's own reason, as a sync's failure is written (#413).
                FailureKind::Transport(reason) => reason_fields(*reason),
                FailureKind::AlreadyRunning => (Word::new("already_running"), none),
                FailureKind::ServerError => (Word::new("server_error"), none),
                FailureKind::Throttled => (Word::new("throttled"), none),
                FailureKind::Unparseable => (Word::new("unparseable"), none),
                FailureKind::ProviderDeniedTheGrant => (Word::new("grant_denied"), none),
            },
            refresh_outcome(*kind),
        ),
        AuthError::Store(_) => ((Word::new("credential_store"), none), Outcome::Transient),
        _ => ((Word::new("other"), none), Outcome::Transient),
    };
    detail.into_iter().flatten().fold(
        Event::new(Subsystem::Credentials, Word::new("refresh"))
            .account(account)
            .field(Word::new("outcome"), Value::Word(outcome.word()))
            .field(Word::new("reason"), Value::Word(reason)),
        |event, (key, value)| event.field(key, value),
    )
}

/// The class a failed refresh is logged under: only a well-formed denial is non-transient.
const fn refresh_outcome(kind: FailureKind) -> Outcome {
    if kind.is_non_transient() {
        Outcome::NonTransient
    } else {
        Outcome::Transient
    }
}

/// D-88 — a token refresh that renewed the account's access token mid-run (#240): one line an
/// hour per token account, so a log can show a refresh happened before the sync that needed it.
pub(crate) fn refresh_renewed_event(account: u128) -> Event {
    Event::new(Subsystem::Credentials, Word::new("refresh"))
        .account(account)
        .field(Word::new("outcome"), Value::Word(Outcome::Ok.word()))
}

/// A sync's result, by class and reason.
pub(crate) fn sync_ended<T>(result: &Result<T, sift_sync::run::RunError>) -> Option<Ended> {
    use sift_sync::run::RunError;
    match result {
        Ok(_) => Some(Ended::Class(Outcome::Ok)),
        Err(RunError::Provider {
            failure, reason, ..
        }) => Some(Ended::Failed(outcome_of(*failure), *reason)),
        Err(RunError::Store(_)) => Some(Ended::Local(Local::Store)),
        // The account was removed mid-walk: there is no account left to attribute a line to,
        // and the removal is not a failure of the sync.
        Err(RunError::Gone) => None,
    }
}

/// A flush's error, by class.
pub(crate) const fn flush_ended(error: &sift_mutations::flush::FlushError) -> Ended {
    use sift_mutations::flush::FlushError;
    match error {
        // Ordinary, and resolved by the sync that follows: a message enqueued before its
        // remote identifier arrived.
        FlushError::NotYetSynced(_) => Ended::Class(Outcome::Transient),
        FlushError::Provider {
            failure, reason, ..
        } => Ended::Failed(outcome_of(*failure), *reason),
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The tier as the ordinal the log records — the same one the boundary carries.
const fn tier_ordinal(tier: sift_governor::Tier) -> u8 {
    match tier {
        sift_governor::Tier::L0 => 0,
        sift_governor::Tier::L1 => 1,
        sift_governor::Tier::L2 => 2,
        sift_governor::Tier::L3 => 3,
    }
}

impl App {
    /// Open NFR-55's log in the root's `Diagnostics` directory, and record the launch with
    /// whether D-35's core dumps were disabled, as the shell measured it — Q-20's readback,
    /// in the log as well as the runtime panel.
    ///
    /// Opening applies L-34's retention to whatever the last run left.
    ///
    /// # Errors
    /// No root is open, or the directory or its current segment could not be opened. The
    /// caller reports that and carries on: the application runs without a log rather than
    /// refusing to start for want of one.
    pub fn open_diagnostic_log(&mut self, core_dumps_disabled: bool) -> Result<(), String> {
        let root = self.root.clone().ok_or("no container is open")?;
        self.open_diagnostic_log_under(&root, core_dumps_disabled)
    }

    /// A launch refused at the container (#232): the log opened under `root` — the root the
    /// open was given, since none is open — with the launch and the refusal's class.
    ///
    /// **The log needs no key**, which is what lets it be written here: whatever refused the
    /// open — the credential store, a registry sealed under a secret that is gone — has no part
    /// in it. Only the [`OpenRefusal`]'s word is written, never the refusal's text.
    ///
    /// # Errors
    /// The directory or its current segment could not be opened — a root that could not be
    /// made is one. The caller carries on as [`Self::open_diagnostic_log`]'s does.
    pub fn diagnose_refused_open(
        &mut self,
        root: &std::path::Path,
        core_dumps_disabled: bool,
        reason: OpenRefusal,
    ) -> Result<(), String> {
        self.open_diagnostic_log_under(root, core_dumps_disabled)?;
        self.diagnose(&Event::container_refused(reason.word()));
        Ok(())
    }

    fn open_diagnostic_log_under(
        &mut self,
        root: &std::path::Path,
        core_dumps_disabled: bool,
    ) -> Result<(), String> {
        let now = self.wall_now();
        let log = Log::open_default(&root.join(sift_observe::log::DIRECTORY), now)
            .map_err(|e| e.to_string())?;
        self.diagnostics = Some(log);
        self.diagnose(&Event::launch(core_dumps_disabled));
        Ok(())
    }

    /// Record one event, if the log is open. A write that fails is dropped.
    pub fn diagnose(&mut self, event: &Event) {
        let now = self.wall_now();
        if let Some(log) = self.diagnostics.as_mut() {
            let _ = log.record(now, event);
        }
    }

    /// A sync of `name` that did not begin, and why. An account that is not open has
    /// nothing to attribute a line to, and writes none.
    pub(crate) fn diagnose_not_begun(&mut self, name: &str, skip: Skip) {
        let Some(id) = self.accounts.get(name).map(|a| a.id) else {
            return;
        };
        self.diagnose(&sync_event(
            id.as_u128(),
            Ended::NotBegun(skip),
            Duration::ZERO,
        ));
    }

    /// D-49 — an account's condition changed, or was first computed (`from` is `None`).
    pub fn diagnose_condition(
        &mut self,
        account: u128,
        from: Option<AccountCondition>,
        to: AccountCondition,
    ) {
        let from = from.map_or(Word::new("none"), condition_word);
        self.diagnose(&Event::condition(account, from, condition_word(to)));
    }

    /// D-93 — the governor moved to `tier`.
    pub(crate) fn diagnose_pressure(&mut self, tier: sift_governor::Tier) {
        self.diagnose(&Event::pressure(tier_ordinal(tier)));
    }

    /// L-34 on a wheel fire that already happens, so the retention holds while nothing is
    /// being written — without a timer of the log's own, which the single scheduler forbids.
    pub(crate) fn prune_diagnostic_log(&mut self) {
        let now = self.wall_now();
        if let Some(log) = self.diagnostics.as_mut() {
            let _ = log.prune(now);
        }
    }

    /// The log, where it is open — its directory and live size, for a caller that shows them.
    #[must_use]
    pub const fn diagnostic_log(&self) -> Option<&Log> {
        self.diagnostics.as_ref()
    }

    /// Wall-clock time, from the clock the wheel reads, so a test that drives one drives both.
    fn wall_now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.clock.wall_millis())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_provider::adapter::{Denial, MethodError};
    use sift_provider::transport::Stage;

    #[test]
    fn every_provider_failure_has_a_class() {
        assert_eq!(
            outcome_of(Failure::CredentialRefused),
            Outcome::NonTransient
        );
        assert_eq!(outcome_of(Failure::Permanent), Outcome::NonTransient);
        assert_eq!(
            outcome_of(Failure::Throttled {
                retry_after_millis: 5
            }),
            Outcome::Throttled
        );
        assert_eq!(outcome_of(Failure::Transient), Outcome::Transient);
        assert_eq!(outcome_of(Failure::Unknown), Outcome::Unknown);
        assert_eq!(
            outcome_of(Failure::CursorInvalidated),
            Outcome::CursorInvalidated
        );
    }

    #[test]
    fn every_condition_is_a_word_that_says_its_own_name() {
        for condition in [
            AccountCondition::NeedsAuthentication,
            AccountCondition::StorageUnavailable,
            AccountCondition::PausedByUser,
            AccountCondition::PausedByDataCap,
            AccountCondition::ServerUnreachable,
            AccountCondition::AccessRefused,
            AccountCondition::Recovering,
            AccountCondition::Degraded,
            AccountCondition::Attention,
            AccountCondition::Healthy,
        ] {
            assert_eq!(
                condition_word(condition).as_str(),
                condition.name().replace('-', "_")
            );
        }
    }

    fn line(event: &Event) -> String {
        let mut line = String::new();
        event.format(1, &mut line);
        line
    }

    #[test]
    fn a_failed_sync_carries_its_reason_class() {
        // #237: a failure the log recorded by class alone could not be traced.
        let text = line(&sync_event(
            7,
            Ended::Failed(Outcome::NonTransient, Reason::Status(408)),
            Duration::from_millis(63),
        ));
        assert!(
            text.ends_with(" outcome=non_transient reason=http_4xx status=408 elapsed=63ms\n"),
            "{text}"
        );
        let text = line(&sync_event(
            7,
            Ended::Failed(Outcome::Transient, Reason::NameUnresolved),
            Duration::from_millis(2),
        ));
        assert!(
            text.ends_with(" outcome=transient reason=name_unresolved elapsed=2ms\n"),
            "{text}"
        );
        // #284: an exchange with no answer says where on the connection it was lost.
        let text = line(&sync_event(
            7,
            Ended::Failed(Outcome::Unknown, Reason::NoAnswer(Stage::Reset)),
            Duration::from_millis(11),
        ));
        assert!(
            text.ends_with(" outcome=unknown reason=no_answer stage=reset elapsed=11ms\n"),
            "{text}"
        );
        let text = line(&flush_event(
            7,
            Ended::Failed(
                Outcome::NonTransient,
                Reason::Method(MethodError::InvalidArguments),
            ),
            3,
            Duration::from_millis(5),
        ));
        assert!(
            text.ends_with(
                " outcome=non_transient reason=method_error method=invalid_arguments issued=3 elapsed=5ms\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_refusal_with_a_machine_reason_names_it_by_its_neutral_meaning() {
        for (denial, word) in [
            (Denial::ServiceDisabled, "service_disabled"),
            (Denial::ScopeInsufficient, "scope_insufficient"),
            (Denial::RateLimited, "rate_limited"),
            (Denial::Other, "other"),
        ] {
            let text = line(&sync_event(
                7,
                Ended::Failed(
                    Outcome::NonTransient,
                    Reason::Denied {
                        status: 403,
                        denial,
                    },
                ),
                Duration::from_millis(255),
            ));
            assert!(
                text.ends_with(&format!(
                    " outcome=non_transient reason=http_4xx status=403 provider_reason={word} elapsed=255ms\n"
                )),
                "{text}"
            );
            assert!(sift_observe::log::line_is_permitted(&text), "{text}");
        }
        // A flush carries the most fields any line does, and still fits.
        let text = line(&flush_event(
            7,
            Ended::Failed(
                Outcome::NonTransient,
                Reason::Denied {
                    status: 403,
                    denial: Denial::Other,
                },
            ),
            2,
            Duration::from_millis(5),
        ));
        assert!(
            text.ends_with(
                " outcome=non_transient reason=http_4xx status=403 provider_reason=other issued=2 elapsed=5ms\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_failed_refresh_names_its_kind_and_only_a_denial_is_non_transient() {
        use sift_credentials::oauth::AuthError;
        let denied = line(&refresh_event(
            7,
            &AuthError::Failed(FailureKind::ProviderDeniedTheGrant),
        ));
        assert!(
            denied.ends_with(" credentials refresh account=00000000000000000000000000000007 outcome=non_transient reason=grant_denied\n"),
            "{denied}"
        );
        for (error, reason) in [
            (AuthError::Failed(FailureKind::Unparseable), "unparseable"),
            (
                AuthError::Failed(FailureKind::Transport(Reason::CertificateUntrusted)),
                "certificate_untrusted",
            ),
            (
                AuthError::Failed(FailureKind::Transport(Reason::NoAnswer(Stage::FirstByte))),
                "no_answer stage=first_byte",
            ),
            (
                AuthError::Failed(FailureKind::AlreadyRunning),
                "already_running",
            ),
            (AuthError::Failed(FailureKind::ServerError), "server_error"),
            (AuthError::Failed(FailureKind::Throttled), "throttled"),
            (AuthError::NoSuchFlow, "other"),
        ] {
            let text = line(&refresh_event(7, &error));
            assert!(
                text.ends_with(&format!(" outcome=transient reason={reason}\n")),
                "{text}"
            );
            assert!(sift_observe::log::line_is_permitted(&text), "{text}");
        }
    }

    #[test]
    fn a_renewed_token_is_one_permitted_line_with_nothing_of_the_token() {
        let text = line(&refresh_renewed_event(7));
        assert!(
            text.ends_with(
                " credentials refresh account=00000000000000000000000000000007 outcome=ok\n"
            ),
            "{text}"
        );
        assert!(sift_observe::log::line_is_permitted(&text), "{text}");
    }

    #[test]
    fn a_success_carries_no_reason() {
        let text = line(&sync_event(
            7,
            Ended::Class(Outcome::Ok),
            Duration::from_millis(1),
        ));
        assert!(!text.contains("reason="), "{text}");
    }

    #[test]
    fn every_reason_writes_a_line_the_log_permits() {
        for reason in [
            Reason::Unstated,
            Reason::NameUnresolved,
            Reason::AddressRefused,
            Reason::Unreachable,
            Reason::Retryable,
            Reason::TransportRefused,
            Reason::CertificateUntrusted,
            Reason::NoAnswer(Stage::Tls),
            Reason::NoAnswer(Stage::Write),
            Reason::NoAnswer(Stage::Reset),
            Reason::NoAnswer(Stage::FirstByte),
            Reason::NoAnswer(Stage::Answer),
            Reason::TooLarge,
            Reason::NoFixture,
            Reason::Throttled,
            Reason::CredentialRejected,
            Reason::Status(0),
            Reason::Status(u16::MAX),
            Reason::Denied {
                status: 403,
                denial: Denial::ServiceDisabled,
            },
            Reason::Denied {
                status: u16::MAX,
                denial: Denial::Other,
            },
            Reason::Malformed,
            Reason::Method(MethodError::Other),
            Reason::Method(MethodError::CannotCalculateChanges),
            Reason::CursorInvalidated,
            Reason::CrossOrigin,
            Reason::NotMail,
            Reason::Unsupported,
        ] {
            for event in [
                sync_event(
                    7,
                    Ended::Failed(Outcome::Transient, reason),
                    Duration::from_millis(3),
                ),
                flush_event(
                    7,
                    Ended::Failed(Outcome::Transient, reason),
                    2,
                    Duration::from_millis(3),
                ),
            ] {
                let text = line(&event);
                assert!(sift_observe::log::line_is_permitted(&text), "{text}");
                assert!(text.contains(" reason="), "{text}");
            }
        }
    }

    #[test]
    fn a_local_ending_writes_a_line_the_log_permits() {
        for ended in [Ended::Local(Local::Store), Ended::Local(Local::Panicked)] {
            for event in [
                sync_event(7, ended, Duration::from_millis(3)),
                flush_event(7, ended, 2, Duration::from_millis(3)),
            ] {
                let mut line = String::new();
                event.format(1, &mut line);
                assert!(sift_observe::log::line_is_permitted(&line), "{line}");
            }
        }
    }
}
