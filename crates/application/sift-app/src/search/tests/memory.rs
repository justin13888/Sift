//! NFR-5 (#291) — the index's memory is a declared, budgeted cache, and memory pressure's L2
//! and L3 give it back.

use super::*;
use sift_foundation::limits::L42_ACCOUNT_PAGE_CACHE;
use sift_governor::{Pressure, Tier};

/// One account with enough indexed mail that a search warms more than a handful of pages.
fn indexed() -> App {
    let mut app = one_account();
    for received in 1..=400 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: "Quarterly budget review with the whole finance team",
                received,
                ..Mail::default()
            },
        );
    }
    app
}

#[test]
fn a_search_warms_a_declared_and_bounded_cache() {
    let mut app = indexed();
    assert_eq!(found(&mut app, "budget", 500).len(), 400);

    let report = app.database_cache_report();
    assert!(report.live_bytes > 0, "a search warmed nothing: {report:?}");
    assert_eq!(report.capacity_bytes, L42_ACCOUNT_PAGE_CACHE, "one account");
    assert!(
        report.hits + report.misses > 0,
        "the engine's counters are not read"
    );

    let declared = app.declared_caches();
    assert_eq!(declared.reports(), [app.shared_images_report(), report]);
    assert!(declared.unbounded().is_empty());
}

#[test]
fn no_account_declares_no_database_cache() {
    // Declared with no budget would be the unbounded cache the registry names as a defect.
    let app = App::new();
    let declared = app.declared_caches();
    assert!(declared.reports().iter().all(|r| r.name != "page-cache"));
    assert!(declared.unbounded().is_empty());
}

#[test]
fn l2_gives_the_cache_back_and_l3_takes_it_to_its_floor() {
    let mut app = indexed();
    found(&mut app, "budget", 500);
    let warm = app.database_cache_report();

    app.memory_pressure(Pressure::Warning);
    assert_eq!(app.tier(), Tier::L2);
    let shed = app.database_cache_report();
    assert!(
        shed.live_bytes < warm.live_bytes,
        "{shed:?} after L2, {warm:?} before"
    );
    assert_eq!(shed.evictions, warm.evictions + 1);

    // Warmed again while L2 holds, then critical: L3 releases again rather than relying on
    // what L2 already gave back.
    found(&mut app, "budget", 500);
    let rewarmed = app.database_cache_report();
    app.memory_pressure(Pressure::Critical);
    assert_eq!(app.tier(), Tier::L3);
    let floor = app.database_cache_report();
    assert!(floor.live_bytes < rewarmed.live_bytes);
    assert_eq!(floor.evictions, shed.evictions + 1);
}

#[test]
fn a_signal_that_changes_no_tier_releases_nothing() {
    // Keyed on a climb: a repeated warning at L2 is no transition, so nothing is released and
    // a search's warm cache is left alone.
    let mut app = indexed();
    app.memory_pressure(Pressure::Warning);
    found(&mut app, "budget", 500);
    let warm = app.database_cache_report();
    app.memory_pressure(Pressure::Warning);
    assert_eq!(app.database_cache_report().evictions, warm.evictions);
}
