//! NFR-55 — the diagnostic log has a writer.
//!
//! `sift_observe::log` was complete and tested and nothing opened it, so a bug a person hit left
//! nothing behind to debug. These drive the application through the call sites NFR-55 permits
//! and read the file back: the launch with D-35's core-dump readback, a sync and a flush by
//! class, a D-93 tier change, a D-49 transition, and L-34's retention on a wheel fire.

use core::time::Duration;
use sift_app::App;
use sift_foundation::condition::AccountCondition;
use sift_observe::log::{CURRENT, DIRECTORY, line_is_permitted};
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

/// When a gesture made now is enqueued: a flush expires one enqueued L-17 ago (#374).
fn now() -> u64 {
    use sift_scheduler::clock::Clock;
    sift_scheduler::clock::SystemClock.wall_millis()
}

/// A clock the test advances itself: monotonic nanoseconds and wall milliseconds.
#[derive(Debug, Default)]
struct Hand(Mutex<(u64, u64)>);

#[derive(Debug)]
struct Shared(Arc<Hand>);

impl Clock for Shared {
    fn monotonic(&self) -> Monotonic {
        Monotonic(self.0.0.lock().expect("clock").0)
    }

    fn wall_millis(&self) -> u64 {
        self.0.0.lock().expect("clock").1
    }
}

fn advance(hand: &Hand, by: Duration) {
    let mut state = hand.0.lock().expect("clock");
    state.0 += u64::try_from(by.as_nanos()).expect("fits");
    state.1 += u64::try_from(by.as_millis()).expect("fits");
}

fn log_text(app: &App) -> String {
    let root = app.root.as_deref().expect("a root is open");
    std::fs::read_to_string(root.join(DIRECTORY).join(CURRENT)).unwrap_or_default()
}

fn opened() -> App {
    let mut app = App::new();
    app.open_scratch("sift-diagnostics").expect("scratch");
    app.open_diagnostic_log(true).expect("the log opens");
    app
}

#[test]
fn the_launch_is_recorded_with_the_core_dump_readback() {
    let app = opened();
    let text = log_text(&app);
    assert!(
        text.lines()
            .any(|l| l.ends_with(" runtime launch core_dumps=disabled")),
        "{text}"
    );

    let mut other = App::new();
    other.open_scratch("sift-diagnostics").expect("scratch");
    other.open_diagnostic_log(false).expect("the log opens");
    assert!(log_text(&other).contains("core_dumps=enabled"));
}

#[test]
fn a_log_with_no_root_to_live_in_is_refused_and_nothing_else_stops() {
    let mut app = App::new();
    assert!(app.open_diagnostic_log(true).is_err());
    // Recording into a log that is not open is a no-op, never a failure.
    app.diagnose_condition(1, None, AccountCondition::Healthy);
    assert!(app.diagnostic_log().is_none());
}

#[test]
fn a_sync_and_a_flush_are_recorded_by_class_and_name_no_mailbox() {
    use sift_mutations::intent::Intent;

    let mut app = opened();
    let name = "Alice Personal";
    let id = app.add_replayed_account(name).expect("added");
    app.sync(name, 1).expect("sync");
    app.set_writes_enabled(name, true).expect("authorized");
    let message = sift_app::list_messages(app.account(name).expect("open"))
        .expect("list")
        .first()
        .expect("a message")
        .0;
    app.account(name)
        .expect("open")
        .queue
        .enqueue(1, message, Intent::Archive, now());
    let flushed = app.flush(name).expect("flushed");
    assert_eq!(flushed.report.issued, 1, "{flushed:?}");

    let text = log_text(&app);
    let account = format!("account={:032x}", id.as_u128());
    assert!(
        text.lines().any(|l| l.contains(" sync sync ")
            && l.contains(&account)
            && l.contains(" outcome=ok ")),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l.contains(" mutations flush ")
            && l.contains(&account)
            && l.contains(" outcome=ok issued=1 ")),
        "{text}"
    );
    // The display name is the user's text, and NFR-55 keeps it out.
    assert!(
        !text.contains("Alice") && !text.contains("Personal"),
        "{text}"
    );
    assert!(text.lines().all(|l| line_is_permitted(&format!("{l}\n"))));
}

#[test]
fn a_flush_that_cannot_begin_is_recorded_by_class() {
    use sift_mutations::intent::Intent;

    // A move to a folder no sync has given a remote identifier fails before anything is sent:
    // the branch that hands the account back at once must still leave its line.
    let mut app = opened();
    let name = "mail";
    let id = app.add_replayed_account(name).expect("added");
    app.sync(name, 1).expect("sync");
    app.set_writes_enabled(name, true).expect("authorized");
    let message = sift_app::list_messages(app.account(name).expect("open"))
        .expect("list")
        .first()
        .expect("a message")
        .0;
    app.account(name).expect("open").queue.enqueue(
        1,
        message,
        Intent::MoveTo { folder: i64::MAX },
        now(),
    );
    let before = log_text(&app);
    let flushed = app.flush(name).expect("the account is handed back");
    assert_eq!(flushed.report.issued, 0, "{flushed:?}");

    let text = log_text(&app);
    let added = text
        .strip_prefix(before.as_str())
        .expect("the log only grows");
    let account = format!("account={:032x}", id.as_u128());
    assert!(
        added.lines().any(|l| l.contains(" mutations flush ")
            && l.contains(&account)
            && l.contains(" outcome=transient ")),
        "{text}"
    );
    assert!(added.lines().all(|l| line_is_permitted(&format!("{l}\n"))));
}

#[test]
fn an_empty_queue_on_every_fire_writes_nothing() {
    let mut app = opened();
    app.add_replayed_account("mail").expect("added");
    app.set_writes_enabled("mail", true).expect("authorized");
    let before = log_text(&app);
    app.flush("mail").expect("flushed");
    assert_eq!(
        log_text(&app),
        before,
        "a flush that issued nothing was logged"
    );
}

#[test]
fn a_tier_change_and_a_condition_transition_are_recorded() {
    let mut app = opened();
    let _ = app.memory_pressure(sift_governor::Pressure::Critical);
    app.diagnose_condition(
        5,
        Some(AccountCondition::Healthy),
        AccountCondition::NeedsAuthentication,
    );
    app.diagnose_condition(6, None, AccountCondition::Healthy);
    let text = log_text(&app);
    assert!(text.contains(" governor pressure tier="), "{text}");
    assert!(
        text.contains(&format!(
            " presentation condition account={:032x} from=healthy to=needs_authentication",
            5
        )),
        "{text}"
    );
    assert!(text.contains(" from=none to=healthy"), "{text}");
}

#[test]
fn a_wheel_fire_ages_the_log_out_with_nothing_written_to_it() {
    // L-34 holds while nothing is logged: a held tier arms the wheel with no account, and a
    // fire a week later removes every line, without a timer of the log's own.
    let hand = Arc::new(Hand::default());
    advance(&hand, Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(Shared(Arc::clone(&hand))));
    app.open_scratch("sift-diagnostics").expect("scratch");
    app.open_diagnostic_log(true).expect("the log opens");
    let _ = app.memory_pressure(sift_governor::Pressure::Critical);
    assert!(app.diagnostic_log().expect("open").live_bytes() > 0);
    assert!(app.next_wake().is_some(), "the held tier armed nothing");

    advance(&hand, Duration::from_secs(8 * 24 * 60 * 60));
    let _ = app.tick();
    assert_eq!(
        app.diagnostic_log().expect("open").live_bytes(),
        0,
        "lines older than L-34 survived a wheel fire"
    );
}

/// An adapter whose every round trip fails for one stated reason, saying so in words the log
/// must never carry.
#[derive(Debug, Clone)]
struct Failing {
    capabilities: sift_provider::capability::Capabilities,
    failure: sift_provider::adapter::Failure,
    reason: sift_provider::adapter::Reason,
}

#[derive(Debug)]
struct Said;

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Mail.Example.Test said no to Alice")
    }
}

mod failing {
    use super::{Failing, Said};
    use sift_provider::adapter::{
        Adapter, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor, Reason,
        RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
    };
    use sift_provider::capability::Capabilities;

    impl Adapter for Failing {
        type Error = Said;

        fn capabilities(&self) -> &Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
            Err(Said)
        }
        fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Said> {
            Err(Said)
        }
        fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Said> {
            Err(Said)
        }
        fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Said> {
            Err(Said)
        }
        fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Said> {
            Err(Said)
        }
        fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Said> {
            Err(Said)
        }
        fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Said> {
            Err(Said)
        }
        fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Said> {
            Err(Said)
        }
        fn classify(&self, _: &Said) -> Failure {
            self.failure
        }
        fn reason(&self, _: &Said) -> Reason {
            self.reason
        }
    }
}

#[test]
fn a_failed_sync_is_recorded_with_its_reason_and_not_its_words() {
    // #237: two accounts failed every other poll, and the log said only by which class.
    use sift_provider::adapter::{Denial, Failure, MethodError, Reason};

    let mut app = opened();
    let capabilities = sift_app::authorize::replayed().capabilities().clone();
    let kind = sift_registry::KINDS
        .first()
        .expect("the register has a kind")
        .kind
        .as_str();
    for (name, failure, reason, expected) in [
        (
            "unresolved",
            Failure::Transient,
            Reason::NameUnresolved,
            " outcome=transient reason=name_unresolved elapsed=",
        ),
        (
            "refused",
            Failure::Permanent,
            Reason::Method(MethodError::InvalidArguments),
            " outcome=non_transient reason=method_error method=invalid_arguments elapsed=",
        ),
        (
            "timed out",
            Failure::Permanent,
            Reason::Status(408),
            " outcome=non_transient reason=http_4xx status=408 elapsed=",
        ),
        (
            // The provider's machine reason, by the neutral meaning the adapter matched it to.
            "turned off",
            Failure::Permanent,
            Reason::Denied {
                status: 403,
                denial: Denial::ServiceDisabled,
            },
            " outcome=non_transient reason=http_4xx status=403 provider_reason=service_disabled elapsed=",
        ),
    ] {
        let adapter = Failing {
            capabilities: capabilities.clone(),
            failure,
            reason,
        };
        let id = app
            .add_account_of_kind(name, Box::new(adapter), kind)
            .expect("added");
        assert!(app.sync(name, 1).is_err(), "{name} synced");

        let text = log_text(&app);
        let account = format!("account={:032x}", id.as_u128());
        assert!(
            text.lines()
                .any(|l| l.contains(" sync sync ") && l.contains(&account) && l.contains(expected)),
            "{name}: {text}"
        );
        assert!(
            !text.contains("Example") && !text.contains("Alice") && !text.contains("said"),
            "{text}"
        );
        assert!(text.lines().all(|l| line_is_permitted(&format!("{l}\n"))));
    }
}
