//! D-49's *access refused*: a sync the server answered with a settled refusal of the whole
//! account — the provider's API turned off for this application, or a refusal by policy — sets
//! a condition rather than leaving the account *healthy* while nothing syncs. A grant that does
//! not cover mail is *needs authentication* instead, because signing in again fixes it. The
//! next sync that succeeds clears either.

use sift_app::{AccessRefusal, App};
use sift_foundation::condition::AccountCondition;
use sift_provider::adapter::{
    Adapter, Cursor, Delta, Denial, Envelope, Failure, MutationOutcome, PartDescriptor, Reason,
    RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use std::sync::{Arc, Mutex};

/// When a gesture made now is enqueued: a flush expires one enqueued L-17 ago (#374).
fn now() -> u64 {
    use sift_scheduler::clock::Clock;
    sift_scheduler::clock::SystemClock.wall_millis()
}

/// A server that answers, or refuses every exchange as the test says.
#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    failing: Arc<Mutex<Option<(Failure, Reason)>>>,
}

#[derive(Debug)]
struct Said;

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("refused")
    }
}

impl Server {
    fn new() -> Self {
        Self {
            capabilities: sift_app::authorize::replayed().capabilities().clone(),
            failing: Arc::new(Mutex::new(None)),
        }
    }

    fn fail_as(&self, failing: Option<(Failure, Reason)>) {
        *self.failing.lock().expect("lock") = failing;
    }

    fn failing(&self) -> (Failure, Reason) {
        self.failing
            .lock()
            .expect("lock")
            .unwrap_or((Failure::Transient, Reason::Unstated))
    }
}

impl Adapter for Server {
    type Error = Said;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
        match *self.failing.lock().expect("lock") {
            Some(_) => Err(Said),
            None => Ok(Vec::new()),
        }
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
        Ok(())
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Said> {
        Err(Said)
    }
    fn classify(&self, _: &Said) -> Failure {
        self.failing().0
    }
    fn reason(&self, _: &Said) -> Reason {
        self.failing().1
    }
}

fn added(server: &Server) -> App {
    let mut app = App::new();
    let kind = sift_registry::KINDS
        .first()
        .expect("the register has a kind")
        .kind
        .as_str();
    app.add_account_of_kind("mail", Box::new(server.clone()), kind)
        .expect("added");
    app
}

fn condition(app: &mut App) -> AccountCondition {
    app.condition_of("mail").expect("a condition")
}

const fn denied(denial: Denial) -> Option<(Failure, Reason)> {
    Some((
        Failure::Permanent,
        Reason::Denied {
            status: 403,
            denial,
        },
    ))
}

#[test]
fn a_disabled_api_is_access_refused_and_a_sync_that_succeeds_clears_it() {
    let server = Server::new();
    let mut app = added(&server);
    assert_eq!(condition(&mut app), AccountCondition::Healthy);

    server.fail_as(denied(Denial::ServiceDisabled));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);
    assert_eq!(
        app.account("mail").expect("open").access_refused,
        Some(AccessRefusal::ServiceDisabled)
    );

    // A server error afterwards says nothing about whether the refusal was lifted.
    server.fail_as(Some((Failure::Transient, Reason::Status(503))));
    app.sync("mail", 1).expect_err("the server's own trouble");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);

    server.fail_as(None);
    app.sync("mail", 1).expect("the API was turned on");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    assert_eq!(app.account("mail").expect("open").access_refused, None);
}

#[test]
fn another_account_level_refusal_is_access_refused_too() {
    let server = Server::new();
    let mut app = added(&server);
    server.fail_as(denied(Denial::Other));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);
    assert_eq!(
        app.account("mail").expect("open").access_refused,
        Some(AccessRefusal::Other)
    );
}

#[test]
fn a_grant_that_does_not_cover_mail_needs_a_sign_in() {
    let server = Server::new();
    let mut app = added(&server);
    server.fail_as(denied(Denial::ScopeInsufficient));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::NeedsAuthentication);

    server.fail_as(None);
    app.sync("mail", 1).expect("granted after signing in again");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
}

/// D-38 (#316): a write the provider refused, sent by the **wheel's** flush — how almost every
/// intent leaves — raises the reconciliation notice naming the intent and the count, puts the
/// row back, and leaves the account's condition as it was. A refusal of one write says nothing
/// about the account.
#[test]
fn a_write_the_wheels_flush_had_refused_raises_the_reconciliation_notice() {
    use sift_foundation::state::State;
    use sift_mutations::intent::Intent;

    let mut app = App::new();
    let adapter = sift_app::authorize::replayed_from("jmap-refusing").expect("a variant");
    let id = app
        .add_account_of_kind("mail", adapter, "jmap")
        .expect("added");
    app.sync("mail", 1).expect("the walk");
    app.sync("mail", 1).expect("the delta");
    app.set_writes_enabled("mail", true).expect("authorized");
    let listed = |app: &mut App| -> Vec<_> {
        sift_app::list_messages(app.account("mail").expect("open"))
            .expect("list")
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };
    let message = arrival(&mut app);
    // The server answers the archive of the delta's arrival as forbidden. A role-less account
    // no longer reaches its adapter with either write it used to refuse: it declares neither
    // archive (#330) nor junk reporting (#332), so the flush holds both back.
    app.account("mail")
        .expect("open")
        .queue
        .enqueue(1, message, Intent::Archive, now());
    let before = condition(&mut app);

    let mut report = sift_app::TickReport::default();
    app.perform(&sift_app::Due::Flush(id), &mut report);

    assert_eq!(
        report.notices,
        vec![State::reconciliation_notice(id, "archive", 1)],
        "{report:?}"
    );
    assert!(listed(&mut app).contains(&message), "the row is not back");
    assert!(app.account("mail").expect("open").queue.is_empty());
    assert_eq!(condition(&mut app), before);

    // #334: the row the refusal put back is marked, and no other is, until the reader has
    // rendered it.
    let marked = |app: &mut App| -> Vec<_> {
        sift_app::rows::message_rows(app.account("mail").expect("open"), 100)
            .expect("rows")
            .into_iter()
            .filter(|row| row.corrected)
            .map(|row| row.id)
            .collect()
    };
    assert_eq!(marked(&mut app), vec![message]);
    assert!(app.corrected_seen(message), "the mark was there to go");
    assert!(marked(&mut app).is_empty());
    assert!(!app.corrected_seen(message), "a second look clears nothing");

    // Acting on a corrected row clears its mark too, so it cannot outlive a later change.
    let mut report = sift_app::TickReport::default();
    app.account("mail")
        .expect("open")
        .queue
        .enqueue(2, message, Intent::Archive, now());
    app.perform(&sift_app::Due::Flush(id), &mut report);
    assert_eq!(
        marked(&mut app),
        vec![message],
        "refused again, marked again"
    );
    app.enqueue_intent("mail", message, &Intent::Flag, 3, 0)
        .expect("flagged");
    assert!(marked(&mut app).is_empty());

    // A marked message the server then expunged — never rendered or acted on again — has its
    // entry dropped by the next sync walk, so the set holds only what the store holds. Marked
    // here directly: how a mark is set is asserted above, and this is about how one goes. The
    // message still held keeps its mark.
    let other = *listed(&mut app).last().expect("a second message");
    assert_ne!(other, message);
    app.account("mail")
        .expect("open")
        .corrected
        .extend([message, other]);
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute(
            "DELETE FROM message WHERE id = ?1",
            [other.to_bytes().to_vec()],
        )
        .expect("expunged");
    app.sync("mail", 1).expect("the walk after the expunge");
    assert_eq!(
        app.account("mail")
            .expect("open")
            .corrected
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![message],
        "an expunged message keeps its mark for the session, or a held one lost it"
    );
}

/// The panel's flush carries the same notice, and a flush that applied everything carries none.
#[test]
fn a_flush_carries_a_notice_only_for_what_was_refused() {
    use sift_mutations::intent::Intent;

    let mut app = App::new();
    // Every label change `gmail-refusing`'s server is sent is answered as not found, so both
    // archives below are refused, and the notice adds them up as one intent's count.
    let adapter = sift_app::authorize::replayed_from("gmail-refusing").expect("a variant");
    let id = app
        .add_account_of_kind("mail", adapter, "gmail")
        .expect("added");
    app.sync("mail", 1).expect("the walk");
    app.set_writes_enabled("mail", true).expect("authorized");
    let flushed = app.flush("mail").expect("an empty flush");
    assert!(flushed.notices.is_empty(), "{flushed:?}");

    let listed = sift_app::list_messages(app.account("mail").expect("open")).expect("list");
    let queue = &mut app.account("mail").expect("open").queue;
    for (n, (message, _)) in listed.iter().take(2).enumerate() {
        queue.enqueue(n as u128 + 1, *message, Intent::Archive, now());
    }
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.refused, 2, "{flushed:?}");
    assert_eq!(
        flushed.notices,
        vec![sift_foundation::state::State::reconciliation_notice(
            id, "archive", 2
        )]
    );
}

/// The message the replayed JMAP account's delta brought in, whose archive `jmap-refusing`'s
/// server answers as forbidden.
fn arrival(app: &mut App) -> sift_foundation::identity::LocalId {
    let listed = sift_app::list_messages(app.account("mail").expect("open")).expect("list");
    listed
        .iter()
        // Matched within the isolates the stored subject is wrapped in.
        .find(|(_, subject)| subject.contains("Something new"))
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no arrival in {listed:?}"))
}

#[test]
fn a_refusal_that_is_not_of_the_account_changes_nothing() {
    for failing in [
        // A bare status says nothing about whether the account or one request was refused.
        (Failure::Permanent, Reason::Status(403)),
        // A stated rate limit passes on its own.
        (
            Failure::Transient,
            Reason::Denied {
                status: 403,
                denial: Denial::RateLimited,
            },
        ),
        // A refusal the adapter does not settle on is not a standing condition.
        (
            Failure::Transient,
            Reason::Denied {
                status: 403,
                denial: Denial::ServiceDisabled,
            },
        ),
        // A provider reason the table does not hold, on a status that is not a refusal.
        (
            Failure::Permanent,
            Reason::Denied {
                status: 404,
                denial: Denial::Other,
            },
        ),
    ] {
        let server = Server::new();
        let mut app = added(&server);
        server.fail_as(Some(failing));
        app.sync("mail", 1).expect_err("failed");
        assert_eq!(
            condition(&mut app),
            AccountCondition::Healthy,
            "{failing:?}"
        );
    }
}
