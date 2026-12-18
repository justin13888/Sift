//! D-85 across a restart of a durable container (#335, #347).

use super::*;
use sift_mutations::intent::{Intent, State};

/// One launch of the product over `root`, with the keychain every launch of it shares.
fn launch(root: &std::path::Path, keys: &std::sync::Arc<Keys>) -> App {
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
        keys: keys.clone(),
        refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    }));
    app.open_container(root).expect("container");
    app
}

/// What the account's queue holds, by state and attempts.
fn queued(app: &mut App) -> Vec<(State, u32)> {
    let account = app.account("mail").expect("open");
    account
        .queue
        .entries()
        .iter()
        .map(|q| (q.state, q.attempts))
        .collect()
}

/// #347: a write the provider applied leaves the journal in the step that settles it, so the
/// next launch restores nothing for it. Before #335 the row stayed `Issued`, and every write
/// ever applied came back at each launch as a `Reconciling` overlay nothing resolved.
#[test]
fn an_applied_write_is_not_restored_by_the_next_launch() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-applied-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let message = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .first()
        .expect("the corpus holds mail")
        .0;
    app.enqueue_intent("mail", message, &Intent::Flag, 1, 0)
        .expect("enqueued");
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    let rows: i64 = app
        .account("mail")
        .expect("open")
        .store
        .journal
        .query_row("SELECT COUNT(*) FROM intent", [], |r| r.get(0))
        .expect("counted");
    assert_eq!(rows, 0, "the applied write is still in the journal");
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        queued(&mut app),
        vec![],
        "the next launch restored a write the provider had applied"
    );
}

/// A write whose request went out and whose answer the process never saw: the journal holds
/// it `Issued` when the run ends. The next launch restores it as `Reconciling` — held, with
/// nothing for its message overtaking it — and sends it again only once that run's first sync
/// has completed.
#[test]
fn a_write_in_flight_at_exit_is_reconciled_after_the_next_runs_first_sync() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-reconcile-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let message = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .first()
        .expect("the corpus holds mail")
        .0;
    app.enqueue_intent("mail", message, &Intent::Flag, 1, 0)
        .expect("enqueued");
    // What the marker leaves when the process ends before the answer arrives.
    let written = app
        .account("mail")
        .expect("open")
        .store
        .journal
        .execute(
            "UPDATE intent SET state = 'Issued', attempt_count = attempt_count + 1",
            [],
        )
        .expect("marked");
    assert_eq!(written, 1);
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        queued(&mut app),
        vec![(State::Reconciling, 1)],
        "the open did not move the in-flight write to Reconciling"
    );
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(
        flushed.report.issued, 0,
        "re-sent before a sync established server state"
    );

    app.sync("mail", 10).expect("the run's first sync");
    assert_eq!(queued(&mut app), vec![(State::Pending, 1)]);
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.issued, 1, "{flushed:?}");
}
