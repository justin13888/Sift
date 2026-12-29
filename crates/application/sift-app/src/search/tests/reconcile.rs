//! D-129 (#130) — a server-search hit held in no folder, re-checked over D-65's recorded
//! Gmail corpus — and the pass's gates, its stops and its spared set, over a provider that
//! holds nothing it is asked for or fails every fetch.

use super::*;
use sift_foundation::identity::AccountId;
use sift_foundation::limits::L41_LOCATIONLESS_RECHECK;
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

/// A clock the test moves.
#[derive(Clone, Default)]
pub(super) struct Hand(Arc<Mutex<u64>>);

impl Clock for Hand {
    fn monotonic(&self) -> Monotonic {
        Monotonic(*self.0.lock().expect("clock"))
    }
    fn wall_millis(&self) -> u64 {
        *self.0.lock().expect("clock") / 1_000_000
    }
}

impl Hand {
    pub(super) fn advance(&self, by: core::time::Duration) {
        *self.0.lock().expect("clock") += u64::try_from(by.as_nanos()).expect("fits");
    }
}

fn holds(app: &mut App, remote: &str) -> bool {
    app.account("mail")
        .unwrap()
        .store
        .store
        .query_row(
            "SELECT count(*) FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        == 1
}

#[test]
fn an_archived_hit_the_server_deleted_leaves_the_store_and_local_search() {
    let hand = Hand::default();
    hand.advance(core::time::Duration::from_secs(1_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();

    // The archived m5 is in no folder, so only the provider's search finds it, and it is held
    // in no location from then on.
    app.search_with_server("quokka", None, 20).unwrap();
    assert!(holds(&mut app, "m5"), "the archived hit was not held");
    let subject = "statement";
    assert_eq!(app.search(subject, None, 20).unwrap().hits.len(), 1);

    // Deleted in the web client. No delta will ever say so: no folder held it.
    app.account("mail").unwrap().adapter = sift_registry::replayed("archived-hit-deleted");

    // Inside L-41 of the launch's first pass, a sync does not ask again.
    app.sync("mail", 10).unwrap();
    assert!(
        holds(&mut app, "m5"),
        "the re-check ran again inside L-41 of the last"
    );

    // Past it, the sync that follows asks, hears nothing back for m5, and lets it go.
    hand.advance(L41_LOCATIONLESS_RECHECK);
    app.sync("mail", 10).unwrap();
    assert!(
        !holds(&mut app, "m5"),
        "a hit the provider no longer has outlived the re-check"
    );
    assert!(
        app.search(subject, None, 20).unwrap().hits.is_empty(),
        "local search still finds a message the server deleted"
    );
    // Everything the provider still answers for, and everything with a location, is kept.
    for remote in ["m1", "m3", "m4"] {
        assert!(holds(&mut app, remote), "{remote} went with it");
    }
}

/// A provider that holds none of what it is asked for, or fails every envelope fetch, and
/// counts the fetches it is sent.
struct Silent {
    capabilities: sift_provider::capability::Capabilities,
    fails: bool,
    asked: Arc<Mutex<usize>>,
}

mod silent {
    use super::Silent;
    use sift_provider::adapter as wire;
    use sift_provider::erased::ProviderError;

    impl wire::Adapter for Silent {
        type Error = ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
            Ok(Vec::new())
        }
        fn delta(
            &self,
            _: &wire::RemoteFolderId,
            _: Option<&wire::Cursor>,
        ) -> Result<wire::Delta, Self::Error> {
            unreachable!("the re-check walks nothing")
        }
        fn fetch_envelopes(
            &self,
            _: &[wire::RemoteMessageId],
        ) -> Result<Vec<wire::Envelope>, Self::Error> {
            *self.asked.lock().expect("asked") += 1;
            if self.fails {
                return Err(ProviderError {
                    failure: wire::Failure::Transient,
                    reason: wire::Reason::Unstated,
                    detail: String::new(),
                });
            }
            Ok(Vec::new())
        }
        fn structure(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<Vec<wire::PartDescriptor>, Self::Error> {
            unreachable!("the re-check reads no structure")
        }
        fn fetch_part(&self, _: &wire::RemoteMessageId, _: &str) -> Result<Vec<u8>, Self::Error> {
            unreachable!("the re-check reads no part")
        }
        fn opened_headers(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<wire::OpenedHeaders, Self::Error> {
            unreachable!("the re-check reads no verdict")
        }
        fn apply(
            &self,
            _: &[wire::WireMutation],
        ) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
            unreachable!("the re-check writes nothing")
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

/// An account holding `n` rows with remote identifiers `r1..` and no location, fetched one
/// per batch, on an unmetered network — and the provider `fails` or holds none of them. In a
/// container at `root` where one is named, which a setting needs.
fn unplaced(
    n: u128,
    fails: bool,
    root: Option<&std::path::Path>,
) -> (App, AccountId, Silent, Arc<Mutex<usize>>) {
    use sift_provider::capability::{Magnitude, MagnitudeSource};
    let mut app = App::new();
    if let Some(root) = root {
        // In memory: the platform's store would be the developer's keychain.
        app.credentials = crate::Credentials(Arc::new(crate::tests::Keys::default()));
        app.open_container(root).expect("container");
    }
    app.add_account("mail", "rich").expect("add");
    app.set_network_tier(sift_net::tier::Tier::Unrestricted);
    let account = app.account("mail").expect("open");
    account.capabilities.max_fetch_batch_size = Magnitude::Known {
        value: 1,
        source: MagnitudeSource::Measured,
    };
    for i in 1..=n {
        let id = LocalId::from_u128(i);
        crate::insert_message(account, id, "unplaced", 1).expect("insert");
        let key = id.to_bytes().to_vec();
        account
            .store
            .store
            .execute("DELETE FROM message_location WHERE message_id = ?1", [&key])
            .expect("unplace");
        account
            .store
            .store
            .execute(
                "UPDATE message SET remote_id = ?2 WHERE id = ?1",
                rusqlite::params![key, format!("r{i}")],
            )
            .expect("remote");
    }
    let id = account.id;
    let asked = Arc::new(Mutex::new(0));
    let silent = Silent {
        capabilities: crate::shape_named("rich").expect("shape"),
        fails,
        asked: Arc::clone(&asked),
    };
    (app, id, silent, asked)
}

fn held(app: &mut App) -> i64 {
    app.account("mail")
        .unwrap()
        .store
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap()
}

fn recheck(app: &mut App, id: AccountId, adapter: &Silent) -> Option<usize> {
    crate::search::reconcile::after_sync(app, id, adapter)
}

#[test]
fn the_recheck_waits_for_a_tier_that_permits_catch_up() {
    let (mut app, id, silent, asked) = unplaced(1, false, None);
    // Minimal too (#169): nobody asked for it, so it is deferred rather than refused.
    for tier in [
        sift_net::tier::Tier::OfflinePortal,
        sift_net::tier::Tier::Minimal,
    ] {
        app.set_network_tier(tier);
        assert_eq!(recheck(&mut app, id, &silent), None);
        assert_eq!(*asked.lock().unwrap(), 0, "{tier:?} sent a fetch");
    }
    assert_eq!(held(&mut app), 1);

    // The refusal did not spend the pass: the tier's return runs it.
    app.set_network_tier(sift_net::tier::Tier::Unrestricted);
    assert_eq!(recheck(&mut app, id, &silent), Some(1));
    assert_eq!(held(&mut app), 0);
}

#[test]
fn the_recheck_does_not_run_for_a_paused_account() {
    let root = std::env::temp_dir().join(format!(
        "sift-app-recheck-paused-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (mut app, id, silent, asked) = unplaced(1, false, Some(&root));
    app.set_account_setting("mail", "sync.paused", "true")
        .expect("pause");
    assert_eq!(recheck(&mut app, id, &silent), None);
    assert_eq!(*asked.lock().unwrap(), 0, "a paused account sent a fetch");
    assert_eq!(held(&mut app), 1);
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failed_batch_ends_the_pass_and_deletes_nothing() {
    let (mut app, id, silent, asked) = unplaced(2, true, None);
    assert_eq!(recheck(&mut app, id, &silent), Some(0));
    assert_eq!(
        *asked.lock().unwrap(),
        1,
        "the pass went on past a failed batch"
    );
    assert_eq!(held(&mut app), 2, "a failed batch was read as absence");
}

#[test]
fn a_store_that_refuses_the_settle_ends_the_pass() {
    let (mut app, id, silent, asked) = unplaced(2, false, None);
    app.account("mail")
        .unwrap()
        .store
        .store
        .execute_batch("PRAGMA query_only = ON")
        .unwrap();
    assert_eq!(recheck(&mut app, id, &silent), Some(0));
    assert_eq!(
        *asked.lock().unwrap(),
        1,
        "the pass went on past a refused store"
    );
    app.account("mail")
        .unwrap()
        .store
        .store
        .execute_batch("PRAGMA query_only = OFF")
        .unwrap();
    assert_eq!(held(&mut app), 2);
}

#[test]
fn a_row_a_queued_intent_or_a_reader_names_is_spared() {
    use sift_mutations::intent::Intent;
    let (mut app, id, silent, _) = unplaced(3, false, None);
    app.account("mail")
        .unwrap()
        .queue
        .enqueue(1, LocalId::from_u128(1), Intent::Archive, 0);
    app.open_message = Some(LocalId::from_u128(2));
    assert_eq!(recheck(&mut app, id, &silent), Some(1));
    let left: Vec<String> = {
        let store = &app.account("mail").unwrap().store.store;
        let mut stmt = store
            .prepare("SELECT remote_id FROM message ORDER BY remote_id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(left, ["r1", "r2"], "a queued or open message was deleted");
}

#[test]
fn a_hit_the_server_still_holds_is_kept_by_the_recheck() {
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    app.search_with_server("quokka", None, 20).unwrap();
    // A launch's first sync re-checks, and the recorded corpus still answers for m5.
    app.account("mail").unwrap().rechecked = None;
    app.sync("mail", 10).unwrap();
    assert!(
        holds(&mut app, "m5"),
        "a hit the server still has was deleted"
    );
}
