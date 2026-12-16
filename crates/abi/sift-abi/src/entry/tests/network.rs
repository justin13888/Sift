use super::*;

fn report_network(app: *mut SiftApp, reachability: u32, link: u32, metered: u32) -> SiftStatus {
    unsafe {
        sift_set_network_conditions(
            app,
            SiftNetworkConditions {
                reachability,
                link,
                metered,
                constrained: 0,
                network_identity: SiftStr::new(""),
            },
        )
    }
}

fn tier(app: *mut SiftApp) -> u32 {
    let mut tier = u32::MAX;
    assert_eq!(
        unsafe { sift_network_tier(app, &raw mut tier) },
        SiftStatus::Ok
    );
    tier
}

/// D-14 reaches the application: until a shell reports, NFR-30's Conservative; after, the
/// tier D-58's table resolves — and with no path the server half is skipped with a caveat
/// rather than attempted.
#[test]
fn the_reported_network_decides_the_tier_and_offline_skips_the_server_half() {
    let app = start(run_inline, ignored_root());
    let _ = hostile_message(app);
    assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);

    assert_eq!(
        report_network(app, SIFT_REACH_ONLINE, SIFT_LINK_WIRED, SIFT_METERED_NO),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
    // An ordinal the layer does not know is refused, and the tier stands.
    assert_eq!(
        report_network(app, 99, SIFT_LINK_WIRED, SIFT_METERED_NO),
        SiftStatus::Failed
    );
    assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);

    assert_eq!(
        report_network(
            app,
            SIFT_REACH_OFFLINE,
            SIFT_LINK_UNKNOWN,
            SIFT_METERED_UNKNOWN
        ),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_OFFLINE_NO_PATH);

    let query = "quokka";
    let mut found = SiftSearch {
        rows: SiftRows::empty(),
        interpretation: SiftStr::null(),
        caveats: SiftStr::null(),
        delegable_accounts: 0,
        sources: SiftRows::empty(),
        failed_accounts: 0,
        more: 0,
        next: SiftSearchCursor::of(None),
    };
    assert_eq!(
        unsafe {
            sift_search(
                app,
                query.as_ptr(),
                query.len(),
                SiftId::from_u128(0),
                0,
                20,
                &raw mut found,
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(
        found.delegable_accounts, 0,
        "the shell was sent to ask offline"
    );
    let caveats = text(found.caveats);
    assert!(
        caveats.contains("was not searched on its server")
            && caveats.contains("no network connection"),
        "{caveats}"
    );

    // Asked anyway, the server half says the same and finds nothing new.
    let answers: &'static Answers = Box::leak(Box::default());
    let _ = ask_server(app, query, answers);
    settle(app);
    let answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1);
    assert!(!answers[0].sources.contains(&SIFT_SOURCE_SERVER));
    assert!(answers[0].caveats.contains("no network connection"));
    let _ = unsafe { sift_shutdown(app) };
}

fn report_identified(app: *mut SiftApp, reachability: u32, identity: &str) -> SiftStatus {
    unsafe {
        sift_set_network_conditions(
            app,
            SiftNetworkConditions {
                reachability,
                link: SIFT_LINK_WIFI,
                metered: SIFT_METERED_UNKNOWN,
                constrained: 0,
                network_identity: SiftStr::new(identity),
            },
        )
    }
}

fn held_override(app: *mut SiftApp) -> u32 {
    let mut held = u32::MAX;
    assert_eq!(
        unsafe { sift_network_override(app, &raw mut held) },
        SiftStatus::Ok
    );
    held
}

/// FR-35 across the boundary: an identified network takes the user's tier over
/// detection, another network does not, an unidentified one offers none, and no override
/// lifts a missing path.
#[test]
fn a_networks_override_crosses_the_boundary_and_wins_only_where_it_should() {
    let app = start(run_inline, ignored_root());
    assert_eq!(
        held_override(app),
        SIFT_OVERRIDE_UNAVAILABLE,
        "nothing reported yet"
    );

    assert_eq!(
        report_identified(app, SIFT_REACH_ONLINE, ""),
        SiftStatus::Ok
    );
    assert_eq!(held_override(app), SIFT_OVERRIDE_UNAVAILABLE);
    assert_eq!(
        unsafe { sift_set_network_override(app, SIFT_TIER_UNRESTRICTED) },
        SiftStatus::Failed,
        "an answer was taken for a network nothing can recognise again"
    );

    assert_eq!(
        report_identified(app, SIFT_REACH_ONLINE, "home"),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);
    assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);
    for refused in [SIFT_TIER_PAUSED, SIFT_TIER_OFFLINE_NO_PATH, 99] {
        assert_eq!(
            unsafe { sift_set_network_override(app, refused) },
            SiftStatus::Failed,
            "{refused}"
        );
    }
    assert_eq!(
        unsafe { sift_set_network_override(app, SIFT_TIER_UNRESTRICTED) },
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
    assert_eq!(held_override(app), SIFT_TIER_UNRESTRICTED);

    assert_eq!(
        report_identified(app, SIFT_REACH_ONLINE, "café"),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE, "another network took it");
    assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);

    // NFR-38: the path is gone, whatever was said about the network.
    assert_eq!(
        report_identified(app, SIFT_REACH_OFFLINE, "home"),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_OFFLINE_NO_PATH);

    assert_eq!(
        report_identified(app, SIFT_REACH_ONLINE, "home"),
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_UNRESTRICTED);
    assert_eq!(
        unsafe { sift_set_network_override(app, SIFT_OVERRIDE_NONE) },
        SiftStatus::Ok
    );
    assert_eq!(tier(app), SIFT_TIER_CONSERVATIVE);
    assert_eq!(held_override(app), SIFT_OVERRIDE_NONE);
    let _ = unsafe { sift_shutdown(app) };
}
