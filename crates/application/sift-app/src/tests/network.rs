//! FR-35's per-network overrides.

use super::*;

fn network(identity: Option<&str>) -> sift_net::condition::Conditions {
    use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
    Conditions {
        reachability: Reachability::Online,
        link: LinkClass::Wifi,
        metered: Metered::Unknown,
        constrained: false,
        network_identity: identity.map(str::to_owned),
    }
}

#[test]
fn a_networks_override_wins_over_detection_and_outlives_the_run() {
    // FR-35, NFR-35: the user's answer for a network is planned against in place of
    // detection, every time that network is reported — including after a restart, and
    // including when the report reaches the layer before the container is open.
    use sift_net::tier::Tier;
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-network-override-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let store = || {
        Credentials(std::sync::Arc::new(RefusesPasswords {
            keys: keys.clone(),
            refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }))
    };

    let mut app = App::new();
    app.credentials = store();
    app.open_container(root).expect("container");
    app.observe_network(network(Some("home")));
    assert_eq!(
        app.network_tier(),
        Tier::Conservative,
        "NFR-30's unknown metered"
    );
    assert!(app.network_identified());
    assert_eq!(app.network_override(), None);

    app.set_network_override(Some(Tier::Unrestricted))
        .expect("overridden");
    assert_eq!(app.network_tier(), Tier::Unrestricted);
    assert_eq!(app.network_override(), Some(Tier::Unrestricted));
    assert!(
        app.set_network_override(Some(Tier::Paused)).is_err(),
        "pause is the account's, not a network's"
    );

    // Another network is detection's again, and coming back is the override's again.
    app.observe_network(network(Some("café")));
    assert_eq!(app.network_tier(), Tier::Conservative);
    app.observe_network(network(Some("home")));
    assert_eq!(app.network_tier(), Tier::Unrestricted);
    drop(app);

    let mut app = App::new();
    app.credentials = store();
    app.observe_network(network(Some("home")));
    assert_eq!(
        app.network_tier(),
        Tier::Conservative,
        "no container, no answers yet"
    );
    app.open_container(root).expect("reopened");
    assert_eq!(
        app.network_tier(),
        Tier::Unrestricted,
        "the override was forgotten across the restart"
    );

    app.set_network_override(None).expect("handed back");
    assert_eq!(app.network_tier(), Tier::Conservative);
    drop(app);
    let mut app = App::new();
    app.credentials = store();
    app.open_container(root).expect("reopened");
    app.observe_network(network(Some("home")));
    assert_eq!(
        app.network_tier(),
        Tier::Conservative,
        "forgetting the override did not persist"
    );
}

#[test]
fn a_network_with_no_identity_cannot_be_given_an_override() {
    use sift_net::tier::Tier;
    let mut app = App::new();
    app.observe_network(network(None));
    assert!(!app.network_identified());
    assert!(app.set_network_override(Some(Tier::Unrestricted)).is_err());
    assert_eq!(app.network_tier(), Tier::Conservative);
}
