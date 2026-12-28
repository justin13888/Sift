//! Why an account needs attention, whether it is paused, and D-95's gesture over all of them
//! (#453).

use super::*;
use sift_foundation::condition::AttentionReason;
use sift_foundation::limits::L17_INTENT_EXPIRY;
use sift_mutations::intent::{Intent, State};

const NAMES: [&str; 2] = ["home", "work"];

/// Two accounts in a durable container, which is where a pause is recorded.
fn two(label: &str) -> (Scratch, std::sync::Arc<Keys>, App) {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-standing-{label}-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&scratch.0);
    let keys = std::sync::Arc::new(Keys::default());
    let mut app = launch(&scratch.0, &keys);
    for name in NAMES {
        app.add_replayed_account(name).expect("added");
    }
    (scratch, keys, app)
}

fn paused(app: &App) -> [bool; 2] {
    NAMES.map(|name| app.is_paused(name))
}

/// Queue a flag on one of the account's messages, enqueued at `at`.
fn queue_a_flag(app: &mut App, name: &str, at: u64) {
    if crate::list_messages(app.account(name).expect("open")).is_ok_and(|m| m.is_empty()) {
        for _ in 0..3 {
            app.sync(name, 10).expect("sync");
        }
    }
    let message = crate::list_messages(app.account(name).expect("open")).expect("list")[0].0;
    app.enqueue_intent(name, message, &Intent::Flag, 1, at)
        .expect("queued");
}

#[test]
fn a_quarantined_change_with_writes_off_is_both_reasons() {
    let (scratch, keys, mut app) = two("both");
    let now = app.clock.wall_millis();
    assert_eq!(app.attention_of("home"), Ok(None));
    queue_a_flag(&mut app, "home", now);
    assert_eq!(
        app.attention_of("home"),
        Ok(Some(AttentionReason::HeldWhileWatching))
    );

    // An operation a later build wrote, which NFR-48 quarantines at the next launch.
    app.account("home")
        .expect("open")
        .store
        .journal
        .execute("UPDATE intent SET operation = 'from-a-later-build'", [])
        .expect("rewritten");
    drop(app);
    let mut app = launch(&scratch.0, &keys);
    let state = app.account("home").expect("open").queue.entries()[0].state;
    assert_eq!(state, State::Quarantined);
    assert_eq!(app.condition_of("home"), Ok(AccountCondition::Attention));
    assert_eq!(app.attention_of("home"), Ok(Some(AttentionReason::Both)));

    app.set_writes_enabled("home", true).expect("authorized");
    assert_eq!(
        app.attention_of("home"),
        Ok(Some(AttentionReason::FailedChange))
    );
    // The badge counts and explains only the accounts in the condition it draws.
    let shown = app.annunciator();
    assert_eq!(
        (shown.condition, shown.accounts),
        (AccountCondition::Attention, 1)
    );
    assert_eq!(shown.attention, Some(AttentionReason::FailedChange));

    queue_a_flag(&mut app, "work", now);
    let shown = app.annunciator();
    assert_eq!(shown.accounts, 2);
    assert_eq!(shown.attention, Some(AttentionReason::Both));

    // A condition that ranks higher takes the badge, and the account still says why.
    app.account("work").expect("open").needs_authentication = true;
    assert_eq!(app.annunciator().attention, None);
    assert_eq!(
        app.attention_of("work"),
        Ok(Some(AttentionReason::HeldWhileWatching))
    );
}

#[test]
fn a_pause_on_an_account_that_needs_a_sign_in_is_still_known_and_undone() {
    let (_scratch, _keys, mut app) = two("sign-in");
    let shown = app.annunciator();
    assert_eq!((shown.offers_pause, shown.offers_resume), (true, false));

    app.account("home").expect("open").needs_authentication = true;
    app.set_all_paused(true).expect("paused");
    // The two facts D-49 can only draw one of.
    assert_eq!(
        app.condition_of("home"),
        Ok(AccountCondition::NeedsAuthentication)
    );
    assert_eq!(paused(&app), [true, true]);
    let shown = app.annunciator();
    assert_eq!((shown.offers_pause, shown.offers_resume), (false, true));

    // Some paused and some not is neither, so both verbs are there.
    app.set_account_setting("work", "sync.paused", "false")
        .expect("resumed");
    let shown = app.annunciator();
    assert_eq!((shown.offers_pause, shown.offers_resume), (true, true));

    app.set_all_paused(false).expect("resumed");
    assert_eq!(paused(&app), [false, false]);
}

#[test]
fn with_no_account_the_surface_offers_a_pause_and_nothing_to_resume() {
    let shown = App::new().annunciator();
    assert_eq!((shown.offers_pause, shown.offers_resume), (true, false));
    assert_eq!(shown.condition, AccountCondition::Healthy);
}

#[test]
fn a_pause_of_everything_survives_a_restart() {
    let (scratch, keys, mut app) = two("restart");
    app.set_all_paused(true).expect("paused");
    drop(app);
    let mut app = launch(&scratch.0, &keys);
    assert_eq!(paused(&app), [true, true]);
    app.set_all_paused(false).expect("resumed");
    drop(app);
    assert_eq!(paused(&launch(&scratch.0, &keys)), [false, false]);
}

/// The registry takes the first account's row and refuses the second's: neither is changed.
#[test]
fn a_refused_pause_or_resume_leaves_every_account_as_it_was() {
    let (_scratch, _keys, mut app) = two("refused");
    let refuse = |app: &App, statement: &str| {
        app.container
            .as_ref()
            .expect("container")
            .run_for_test(&format!(
                "CREATE TEMP TRIGGER refuse BEFORE {statement} ON account_setting
             WHEN (SELECT count(*) FROM account_setting WHERE value = NEW.value) = 1
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ));
    };
    let allow = |app: &App| {
        app.container
            .as_ref()
            .expect("container")
            .run_for_test("DROP TRIGGER refuse");
    };
    refuse(&app, "INSERT");
    assert!(app.set_all_paused(true).is_err(), "said to have paused");
    assert_eq!(paused(&app), [false, false]);
    allow(&app);

    app.set_all_paused(true).expect("paused");
    refuse(&app, "UPDATE");
    assert!(app.set_all_paused(false).is_err(), "said to have resumed");
    assert_eq!(paused(&app), [true, true]);
    allow(&app);
    app.set_all_paused(false).expect("resumed");
}

/// Resuming starts L-17 again for what the pause held, and for nothing else.
#[test]
fn resuming_everything_restarts_expiry_only_where_there_was_a_pause() {
    let (_scratch, _keys, mut app) = two("expiry");
    let now = app.clock.wall_millis();
    let old = now - u64::try_from(L17_INTENT_EXPIRY.as_millis()).expect("fits") / 2;
    for name in NAMES {
        queue_a_flag(&mut app, name, old);
    }
    let deadlines = |app: &mut App| {
        NAMES.map(|name| {
            app.account(name)
                .expect("open")
                .store
                .journal
                .query_row("SELECT expires_millis FROM intent", [], |r| {
                    r.get::<_, i64>(0)
                })
                .expect("one intent")
        })
    };
    let before = deadlines(&mut app);
    app.set_account_setting("home", "sync.paused", "true")
        .expect("paused");
    app.set_all_paused(false).expect("resumed");
    let after = deadlines(&mut app);
    assert!(
        after[0] > before[0],
        "expires on the clock from before the pause"
    );
    assert_eq!(
        after[1], before[1],
        "an account never paused was given longer"
    );
}
