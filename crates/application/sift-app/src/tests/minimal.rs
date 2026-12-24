//! #169 — the Minimal tier's poll: the inbox's envelopes, every L-46, and nothing else.

use super::*;
use core::time::Duration;
use sift_foundation::limits::{L30_SYNC_POLL, L31_WHEEL_SLACK, L46_MINIMAL_POLL};
use sift_net::tier::Tier;

/// The recorded corpus, with a second folder that never changes: the recording holds the
/// inbox's exchanges alone. Records which folders were walked.
struct Quiet {
    recorded: Live,
    capabilities: sift_provider::capability::Capabilities,
    walked: Walked,
}

/// The folders whose delta was asked for, in order.
type Walked = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

mod quiet {
    use super::Quiet;
    use sift_provider::adapter as wire;
    use sift_provider::adapter::Adapter;
    use sift_provider::erased::ProviderError;

    impl wire::Adapter for Quiet {
        type Error = ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
            Adapter::enumerate_folders(self.recorded.as_ref())
        }
        fn delta(
            &self,
            folder: &wire::RemoteFolderId,
            cursor: Option<&wire::Cursor>,
        ) -> Result<wire::Delta, Self::Error> {
            self.walked.lock().expect("walked").push(folder.0.clone());
            if folder.0 == "INBOX" {
                return Adapter::delta(self.recorded.as_ref(), folder, cursor);
            }
            Ok(wire::Delta {
                changes: Vec::new(),
                next: wire::Cursor(b"quiet".to_vec()),
                more: false,
            })
        }
        fn fetch_envelopes(
            &self,
            ids: &[wire::RemoteMessageId],
        ) -> Result<Vec<wire::Envelope>, Self::Error> {
            Adapter::fetch_envelopes(self.recorded.as_ref(), ids)
        }
        fn structure(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<Vec<wire::PartDescriptor>, Self::Error> {
            unreachable!("a poll opens nothing")
        }
        fn fetch_part(&self, _: &wire::RemoteMessageId, _: &str) -> Result<Vec<u8>, Self::Error> {
            unreachable!("a poll opens nothing")
        }
        fn authentication(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<wire::AuthenticationReport, Self::Error> {
            unreachable!("a poll reads no verdict")
        }
        fn apply(
            &self,
            _: &[wire::WireMutation],
        ) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
            unreachable!("writes are not authorized")
        }
        fn watch(&self, _: &[wire::RemoteFolderId]) -> Result<(), Self::Error> {
            Ok(())
        }
        fn search(
            &self,
            _: &[wire::SearchTerm],
            _: usize,
        ) -> Result<Vec<wire::RemoteMessageId>, Self::Error> {
            Ok(Vec::new())
        }
        fn classify(&self, error: &Self::Error) -> wire::Failure {
            error.failure
        }
    }
}

/// The recorded account, watching its inbox and one folder more, on the wheel at an aligned
/// instant.
fn watching_two(tier: Tier) -> (App, Hand, Walked) {
    watching_two_in(None, tier)
}

/// [`watching_two`], kept under `root` where the test records a setting.
fn watching_two_in(root: Option<&std::path::Path>, tier: Tier) -> (App, Hand, Walked) {
    let hand = Hand::default();
    hand.advance(L46_MINIMAL_POLL * 1000);
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.credentials = Credentials(std::sync::Arc::new(Keys::default()));
    if let Some(root) = root {
        app.open_container(root).expect("container");
    }
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 10).expect("first sync");
    let walked = Walked::default();
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute(
            "UPDATE folder SET watched = 1
             WHERE id = (SELECT min(id) FROM folder WHERE special_use IS NOT 'Inbox')",
            [],
        )
        .expect("watched");
    let recorded = account.adapter.take().expect("connected");
    account.adapter = Some(Box::new(Quiet {
        capabilities: recorded.capabilities().clone(),
        recorded,
        walked: walked.clone(),
    }));
    app.set_network_tier(tier);
    app.arm_periodic();
    (app, hand, walked)
}

/// How many folders have been walked since this was last asked, the inbox being one of them.
fn taken(walked: &Walked) -> usize {
    let folders = std::mem::take(&mut *walked.lock().expect("walked"));
    assert!(folders.iter().any(|f| f == "INBOX"), "{folders:?}");
    folders.len()
}

/// Move to the wheel's next fire, take it, and say whether it polled the account.
fn fire(app: &mut App, hand: &Hand) -> bool {
    hand.advance(app.next_wake().expect("armed"));
    let report = app.tick();
    assert!(report.failures.is_empty(), "{report:?}");
    !report.synced.is_empty()
}

/// Fire the wheel until `span` has passed, and count the polls.
fn polls_in(app: &mut App, hand: &Hand, span: Duration) -> usize {
    use sift_scheduler::clock::Clock;
    let start = hand.wall_millis();
    let mut polls = 0;
    while u128::from(hand.wall_millis() - start) < span.as_millis() {
        polls += usize::from(fire(app, hand));
    }
    polls
}

#[test]
fn a_minimal_poll_reads_the_inbox_and_an_ordinary_one_reads_what_is_watched() {
    for (tier, folders) in [(Tier::Minimal, 1), (Tier::Conservative, 2)] {
        let (mut app, hand, walked) = watching_two(tier);
        assert!(fire(&mut app, &hand));
        assert_eq!(taken(&walked), folders, "{tier:?}");
    }
}

#[test]
fn a_sync_a_person_asks_for_is_not_narrowed() {
    let (mut app, _, walked) = watching_two(Tier::Minimal);
    app.sync("mail", 1).expect("synced");
    assert_eq!(taken(&walked), 2);
}

#[test]
fn an_hour_in_minimal_is_four_polls_and_the_flush_keeps_its_minute() {
    let (mut app, hand, _) = watching_two(Tier::Minimal);
    // The first fire: this interval has not been polled yet, so a launch does not wait for the
    // next one.
    assert!(fire(&mut app, &hand));

    let hour = Duration::from_secs(60 * 60);
    assert_eq!(polls_in(&mut app, &hand, hour), 4);
    assert!(
        app.next_wake().expect("armed") <= L30_SYNC_POLL + L31_WHEEL_SLACK,
        "a mutation would wait for the poll"
    );
    // D-94: the poll joins the flush's fire rather than taking one of its own.
    use sift_scheduler::clock::Clock;
    let start = hand.wall_millis();
    let mut fires = 0;
    while hand.wall_millis() - start < 3_600_000 {
        fire(&mut app, &hand);
        fires += 1;
    }
    assert!(fires <= 60, "{fires} fires in an hour");
}

#[test]
fn a_change_of_tier_takes_the_interval_with_it() {
    let (mut app, hand, _) = watching_two(Tier::Conservative);
    assert!(fire(&mut app, &hand));

    // Into Minimal: this interval has been polled, so the armed minute's poll is withdrawn.
    app.set_network_tier(Tier::Minimal);
    assert!(!fire(&mut app, &hand), "polled again a minute later");

    // Out of it: at the next fire, not the next quarter of an hour.
    app.set_network_tier(Tier::Conservative);
    assert!(fire(&mut app, &hand));
}

#[test]
fn an_interval_slept_through_or_spent_offline_is_polled_at_the_next_fire() {
    let (mut app, hand, _) = watching_two(Tier::Minimal);
    assert!(fire(&mut app, &hand));
    assert!(!fire(&mut app, &hand));

    // Asleep past the aligned instant: the wall clock moved and the monotonic one did not.
    hand.0.lock().expect("clock").1 +=
        u64::try_from((L46_MINIMAL_POLL * 3).as_millis()).expect("fits");
    // The first fire finds the clock moved and re-arms; the poll is the one after it.
    let polled = fire(&mut app, &hand) || fire(&mut app, &hand);
    assert!(polled, "the wake waited out another interval");

    // A fire with no path polls nothing that counts.
    app.set_network_tier(Tier::OfflineNoPath);
    hand.advance(L46_MINIMAL_POLL);
    fire(&mut app, &hand);
    app.set_network_tier(Tier::Minimal);
    assert!(fire(&mut app, &hand), "the path came back to a long wait");
}

#[test]
fn a_poll_another_conversation_kept_out_is_owed_at_once() {
    let (mut app, hand, _) = watching_two(Tier::Minimal);
    let (id, adapter) = app.lend("mail").map_err(|u| u.why).expect("lent");
    hand.advance(app.next_wake().expect("armed"));
    let report = app.tick();
    assert_eq!(report.failures.len(), 1, "{report:?}");
    app.give_back(id, adapter);

    assert!(fire(&mut app, &hand), "a busy minute cost another");
    assert!(!fire(&mut app, &hand), "the poll owed was made twice");
}

#[test]
fn an_account_resumed_in_minimal_is_polled_at_the_next_fire() {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-minimal-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    let (mut app, hand, _) = watching_two_in(Some(&scratch.0), Tier::Minimal);
    app.set_account_setting("mail", "sync.paused", "true")
        .expect("paused");
    // The interval's poll comes due while the account is paused, and is not made.
    assert!(!fire(&mut app, &hand));
    app.set_account_setting("mail", "sync.paused", "false")
        .expect("resumed");
    assert!(fire(&mut app, &hand), "the pause counted as a poll");
}

#[test]
fn an_intent_on_a_held_departure_has_every_folder_read_at_the_next_fire() {
    // D-44 leaves a message that left the inbox with no identifier until every watched folder
    // has been read, and no flush can send an intent that names it. Undoing an archive makes
    // one, and mutations flush in Minimal (D-132).
    use sift_mutations::intent::Intent;
    use sift_provider::capability::IdStability::UnstableOnMove;
    let (mut app, hand, _) = watching_two(Tier::Minimal);
    let message = crate::list_messages(app.account("mail").expect("open")).expect("list")[0].0;
    let account = app.account("mail").expect("open");
    account.capabilities.id_stability = UnstableOnMove;
    let recorded = account.adapter.take().expect("connected");
    let mut capabilities = recorded.capabilities().clone();
    capabilities.id_stability = UnstableOnMove;
    let walked = Walked::default();
    account.adapter = Some(Box::new(Quiet {
        recorded,
        capabilities,
        walked: walked.clone(),
    }));
    assert!(fire(&mut app, &hand));
    assert_eq!(taken(&walked), 1);

    let account = app.account("mail").expect("open");
    let key = rusqlite::params![message.to_bytes().to_vec()];
    let store = &account.store.store;
    store
        .execute("DELETE FROM message_location WHERE message_id = ?1", key)
        .expect("left its folder");
    store
        .execute("UPDATE message SET remote_id = NULL WHERE id = ?1", key)
        .expect("held");
    // Held and named by nothing, it costs no more than the inbox.
    assert!(!fire(&mut app, &hand));
    assert!(!fire(&mut app, &hand));

    let account = app.account("mail").expect("open");
    account.queue.enqueue(1, message, Intent::MarkRead, 0);
    assert!(account.waits_on_whole_sync());
    // This fire's flush finds it cannot go, and the next one polls for it.
    assert!(!fire(&mut app, &hand));
    assert!(fire(&mut app, &hand), "the intent waited out the interval");
    assert_eq!(taken(&walked), 2, "the inbox alone cannot free it");
    let account = app.account("mail").expect("open");
    assert!(!account.waits_on_whole_sync());
    assert!(!fire(&mut app, &hand), "polled again with nothing waiting");
}

#[test]
fn an_applied_intent_keeps_its_overlay_until_every_folder_is_read() {
    use sift_mutations::intent::{Intent, State};
    let (mut app, hand, walked) = watching_two(Tier::Minimal);
    let message = crate::list_messages(app.account("mail").expect("open")).expect("list")[0].0;
    let account = app.account("mail").expect("open");
    account.queue.enqueue(1, message, Intent::Archive, 0);
    account.queue.confirm(1);

    assert!(fire(&mut app, &hand));
    let account = app.account("mail").expect("open");
    assert_eq!(
        account.queue.confirming().len(),
        1,
        "the inbox alone was taken as word of every folder"
    );

    // An unanswered intent goes out again only after a whole sync, and in Minimal it still
    // goes out: the poll widens for it, and settles the overlay with it.
    account.queue.enqueue(2, message, Intent::MarkRead, 0);
    account.queue.set_state(2, State::Reconciling);
    assert_eq!(taken(&walked), 1);
    assert!(!fire(&mut app, &hand));
    assert!(fire(&mut app, &hand), "the intent waited out the interval");
    assert_eq!(taken(&walked), 2);
    let queue = &app.account("mail").expect("open").queue;
    assert!(queue.confirming().is_empty());
    assert!(
        queue
            .entries()
            .iter()
            .all(|q| q.state != State::Reconciling)
    );
}

#[test]
fn attachment_presence_owed_waits_for_a_tier_that_permits_catch_up() {
    let (mut app, ..) = watching_two(Tier::Minimal);
    let owed = |app: &mut App| {
        let store = &app.account("mail").expect("open").store.store;
        sift_sync::ingest::attachment_presence_owed(store).expect("read")
    };
    // The recorded provider says it with a body; one that says it at ingest is what owes it.
    let account = app.account("mail").expect("open");
    account.capabilities.attachment_presence =
        sift_provider::capability::AttachmentPresence::WithEnvelope;
    let store = &account.store.store;
    sift_sync::ingest::owe_attachment_presence(store).expect("owed");
    let id = account.id;
    let adapter = account.adapter.take().expect("connected");
    let pay = |app: &mut App| crate::search::presence::after_sync(app, id, adapter.as_ref());
    assert_eq!(pay(&mut app), None);
    assert!(owed(&mut app), "Minimal refetched held envelopes");
    app.set_network_tier(Tier::Conservative);
    assert!(pay(&mut app).is_some());
    assert!(!owed(&mut app));
}
