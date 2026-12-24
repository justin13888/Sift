use super::*;
use crate::document::fetch::{fetched_target, remote_headers, remote_target};

#[test]
fn a_pause_refusal_says_so() {
    let text = describe(&Reason::Paused, true);
    assert_eq!(
        text,
        "syncing is paused for this account, so nothing is fetched"
    );
    in_the_readers_terms(&text);
}

#[test]
fn a_validation_refusal_and_a_raster_bound_are_in_the_readers_terms() {
    for reason in [
        Reason::Validation("not a raster format the broker passes through"),
        Reason::Bounds("L-12 rasterized pixels"),
    ] {
        in_the_readers_terms(&describe(&reason, true));
    }
    assert_eq!(
        describe(&Reason::Bounds("L-12 rasterized pixels"), true),
        describe(&Reason::Bounds("L-11 decoded pixels"), true),
        "the two pixel bounds are one sentence to a reader"
    );
}

#[test]
fn a_remote_address_is_fetched_over_tls_at_its_own_host_and_path() {
    assert_eq!(
        remote_target("https://cdn.example.test/a/b.png?x=1#frag"),
        Some(("cdn.example.test".to_owned(), "/a/b.png?x=1".to_owned()))
    );
    // Upgraded, never fetched in the clear.
    assert_eq!(
        remote_target("http://CDN.example.test:80?q"),
        Some(("cdn.example.test".to_owned(), "/?q".to_owned()))
    );
    assert_eq!(
        remote_target("https://cdn.example.test/a b/é"),
        Some(("cdn.example.test".to_owned(), "/a%20b/%C3%A9".to_owned()))
    );
}

#[test]
fn an_allowed_image_is_fetched_without_its_tracking_parameters() {
    // #286: the bundled lists' removal rules apply to what the broker fetches, not only to
    // what a reader is shown.
    assert_eq!(
        fetched_target("https://cdn.example.test/hero.png?w=600&utm_source=news&mc_eid=7f3a#x"),
        Some(("cdn.example.test".to_owned(), "/hero.png?w=600".to_owned()))
    );
    assert_eq!(
        fetched_target("https://cdn.example.test/hero.png?utm_campaign=spring"),
        Some(("cdn.example.test".to_owned(), "/hero.png".to_owned()))
    );
}

#[test]
fn an_opened_documents_links_are_shown_without_their_tracking_parameters() {
    // #286: through the open path itself, so the removal set the render hands to `unwrap`
    // is what is asserted — an empty one leaves every parameter below in place.
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let html = br#"<p><a href="https://shop.example.test/sale?id=42&amp;utm_source=news&amp;utm_medium=email&amp;fbclid=IwAR0">Sale</a> <a href="https://click.tracker.test/c?u=https%3A%2F%2Fexample.test%2Foffer%3Fgclid%3Dx1%26ref%3Dkept&amp;rcpt=7f3a91">Offer</a> <a href="mailto:list@example.test?subject=utm_source">Write</a></p>"#;
    let structure = vec![PartDescriptor {
        id: "1".to_owned(),
        media_type: "text/html".to_owned(),
        filename: None,
        size: html.len() as u64,
    }];
    let now = app.clock.wall_millis();
    let store = &app.account("mail").expect("open").store.store;
    crate::body_cache::put(
        store,
        id,
        &crate::body_cache::Body {
            structure,
            parts: vec![("1".to_owned(), html.to_vec())],
            invitation: None,
        },
        now,
    )
    .expect("cached");

    let document = app.open_document(id, false, false).expect("opened");
    let targets: Vec<&str> = document.links.iter().map(|l| l.target.as_str()).collect();
    assert!(
        targets.contains(&"https://shop.example.test/sale?id=42"),
        "{targets:?}"
    );
    // Unwrapped first, then stripped: the wrapper's destination loses its own parameters.
    assert!(
        targets.contains(&"https://example.test/offer?ref=kept"),
        "{targets:?}"
    );
    // A mailto query is the message it composes, not a tracker.
    assert!(
        targets.contains(&"mailto:list@example.test?subject=utm_source"),
        "{targets:?}"
    );
}

#[test]
fn a_remote_fetch_carries_exactly_the_generic_header_set() {
    // #286, Thunderbird parity: a generic user agent, no `accept-language`, no client hints,
    // no cookie, no referrer — the request as it reaches the wire, framing included.
    let (host, target) = fetched_target("https://cdn.example.test/a.png").expect("fetchable");
    let bytes = sift_http::wire::serialize_accepting(
        "GET",
        &target,
        &host,
        &remote_headers(),
        b"",
        "identity",
    );
    let request = String::from_utf8(bytes).expect("ascii");
    let mut lines: Vec<&str> = request.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.remove(0), "GET /a.png HTTP/1.1");
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "accept-encoding: identity",
            "accept: image/png,image/gif,image/jpeg,image/webp",
            "connection: keep-alive",
            "host: cdn.example.test",
            "user-agent: Mozilla/5.0",
        ]
    );
}

#[test]
fn an_address_that_reaches_the_readers_own_network_is_not_fetched() {
    for url in [
        "https://localhost/x.png",
        "https://printer.local/x.png",
        "https://192.168.1.1/x.png",
        "https://[::1]/x.png",
        "https://user:pass@cdn.example.test/x.png",
        "https://cdn.example.test:8443/x.png",
        "http://cdn.example.test:443/x.png",
        "ftp://cdn.example.test/x.png",
        "file:///etc/passwd",
        "https:///x.png",
        "https://intranet/x.png",
    ] {
        assert_eq!(remote_target(url), None, "{url}");
    }
}

#[test]
fn a_control_character_refuses_the_address_rather_than_reaching_the_request_line() {
    // The target is written into `GET <target> HTTP/1.1`, so a line break in it would be
    // a second header the sender wrote.
    assert_eq!(
        remote_target("https://cdn.example.test/x.png\r\nx-injected: 1"),
        None
    );
}

#[test]
fn an_allowed_image_is_fetched_on_demand_in_every_tier_that_permits_a_fetch() {
    use sift_net::tier::Tier;
    for tier in [Tier::Unrestricted, Tier::Conservative, Tier::Minimal] {
        assert!(fetches_on_demand(tier), "{tier:?}");
    }
    for tier in [Tier::OfflinePortal, Tier::OfflineNoPath, Tier::Paused] {
        assert!(!fetches_on_demand(tier), "{tier:?}");
    }
}

#[test]
fn the_broker_follows_the_recorded_tier_and_never_prefetches_outside_unrestricted() {
    use sift_net::tier::Tier;
    let mut app = App::new();
    assert!(
        !app.resources.may_prefetch(),
        "the unknown state prefetched"
    );
    assert!(app.resources.tier_permits_fetch);
    app.set_network_tier(Tier::Paused);
    assert!(!app.resources.tier_permits_fetch, "a pause still fetched");
    app.set_network_tier(Tier::Unrestricted);
    assert!(app.resources.may_prefetch());
}

#[test]
fn a_rule_refusal_names_a_filter_list_not_the_layer_verdict() {
    let text = describe(
        &Reason::Rule("authority and backstop agreed: Block".to_owned()),
        true,
    );
    assert_eq!(text, "a filter list identifies this address as a tracker");
    in_the_readers_terms(&text);
}

#[test]
fn a_heuristic_refusal_names_each_sign_in_words() {
    let findings = vec![
        Finding {
            reason: Sign::PixelDimensions,
            evidence: "1x1".to_owned(),
        },
        Finding {
            reason: Sign::HiddenByStyle,
            evidence: "display:none".to_owned(),
        },
    ];
    let text = describe(&Reason::Heuristic(findings), true);
    assert_eq!(
        text,
        "it looks like a tracker: tracking-pixel dimensions, hidden by style"
    );
    in_the_readers_terms(&text);
    assert_eq!(
        describe(&Reason::Heuristic(Vec::new()), true),
        "it looks like a tracker"
    );
}

#[test]
fn a_network_policy_refusal_says_so() {
    let text = describe(&Reason::NetworkPolicy, true);
    assert_eq!(text, "the current network policy allows no fetches");
    in_the_readers_terms(&text);
}

#[test]
fn a_bound_refusal_names_the_size_not_the_register_entry() {
    let pixels = describe(&Reason::Bounds("L-11 decoded pixels"), true);
    assert_eq!(
        pixels,
        "the image's dimensions are larger than Sift will decode"
    );
    in_the_readers_terms(&pixels);
    let bytes = describe(&Reason::Bounds("L-10 image bytes"), true);
    assert_eq!(bytes, "the image is larger than Sift will load");
    in_the_readers_terms(&bytes);
}
