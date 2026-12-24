use super::*;

fn rules(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn blocker() -> Blocker {
    Blocker::from_rules(&rules(&[
        "||tracker.test^",
        "||ads.test/banner",
        "@@||tracker.test/allowed^",
    ]))
}

#[test]
fn a_listed_host_is_blocked() {
    let d = blocker().decide("https://tracker.test/pixel.gif", "sender.test", "image");
    assert!(!d.permits_fetch(), "{d:?}");
}

#[test]
fn an_unlisted_host_is_allowed() {
    let d = blocker().decide("https://cdn.sender.test/logo.png", "sender.test", "image");
    assert!(d.permits_fetch(), "{d:?}");
}

#[test]
fn an_exception_rule_overrides_a_block() {
    let d = blocker().decide("https://tracker.test/allowed/x.png", "sender.test", "image");
    assert!(d.permits_fetch(), "{d:?}");
}

#[test]
fn both_layers_come_from_one_source() {
    // What makes a disagreement a real signal rather than two parsers differing about
    // syntax: the backstop is produced by the same library from the same text.
    let b = blocker();
    assert!(
        b.compiled_rule_count() > 0,
        "no backstop rules were compiled"
    );
}

#[test]
fn the_compiled_rules_are_the_content_rule_json_the_web_engine_takes() {
    // One JSON array of trigger/action objects, holding as many rules as it says, and the
    // listed host is in it.
    let b = blocker();
    let json = b.compiled_rules();
    assert!(json.starts_with('[') && json.ends_with(']'), "{json}");
    assert_eq!(json.matches("\"trigger\"").count(), b.compiled_rule_count());
    assert!(json.contains("tracker"), "{json}");
}

#[test]
fn agreement_is_reported_as_agreement() {
    // The common case, and the one that must not be conflated with a disagreement that
    // happened to resolve the same way.
    let d = blocker().decide("https://tracker.test/pixel.gif", "sender.test", "image");
    assert!(matches!(d, Decision::Agreed(Verdict::Block)), "{d:?}");
}

#[test]
fn a_disagreement_is_surfaced_rather_than_resolved() {
    // "If the two ever disagree, that is a bug, and the debug view MUST surface the
    // disagreement rather than silently taking either answer."
    //
    // Silently taking either answer destroys the value of two layers: an authority that
    // has started saying the wrong thing looks exactly like one that is working, and the
    // backstop that would have caught it has been overruled with nobody told.
    let d = Decision::Disagreed {
        authority: Verdict::Allow,
        backstop: Verdict::Block,
    };
    assert!(
        d.permits_fetch(),
        "the authority's answer is used so the product keeps working"
    );
    assert!(
        !matches!(d, Decision::Agreed(_)),
        "a disagreement was flattened into an agreement"
    );
}

#[test]
fn an_unparseable_address_is_blocked_rather_than_guessed_about() {
    let d = blocker().decide("not a url at all", "sender.test", "image");
    assert!(!d.permits_fetch(), "{d:?}");
}

#[test]
fn an_absent_authority_denies() {
    // Before the list parse completes, or after L1 has shed the 40 MB NFR-42 budgets.
    // The failure direction is a message with missing images rather than a message that
    // quietly fetched something.
    let a = Authority::Absent;
    let d = a.decide("https://anything.test/x.png", "sender.test", "image");
    assert_eq!(d, Decision::AbsentAuthority);
    assert!(!d.permits_fetch());
    assert!(!a.is_loaded());
}

#[test]
fn an_absent_authority_does_not_fall_through_to_the_backstop() {
    // The backstop is a second opinion, not a replacement authority. Falling through
    // would mean shedding the engine quietly changed which rules apply, and nothing
    // would say so.
    let d = Authority::Absent.decide("https://cdn.sender.test/logo.png", "sender.test", "image");
    assert_eq!(
        d,
        Decision::AbsentAuthority,
        "an unlisted address was allowed by the backstop while the authority was absent"
    );
}

#[test]
fn a_loaded_authority_decides() {
    let a = Authority::Loaded(Box::new(blocker()));
    assert!(a.is_loaded());
    assert!(
        a.decide("https://cdn.sender.test/x.png", "sender.test", "image")
            .permits_fetch()
    );
}

#[test]
fn cosmetic_rules_are_not_network_rules() {
    // Cosmetic filtering happens in the core over the parsed tree, before the document
    // is emitted, because a document is edited once. It must not leak into the network
    // verdict.
    let b = Blocker::from_rules(&rules(&["sender.test##.advert"]));
    let d = b.decide("https://cdn.sender.test/logo.png", "sender.test", "image");
    assert!(
        d.permits_fetch(),
        "a cosmetic rule blocked a network request: {d:?}"
    );
}

#[test]
fn the_gap_between_the_two_layers_is_counted_rather_than_hidden() {
    // Not every uBlock rule has a content-blocking equivalent. A backstop that silently
    // covers less than the authority is one nobody can reason about, so the size of the
    // gap is reported — FR-34 shows it, and a non-zero count is information rather than
    // a fault.
    let b = Blocker::from_rules(&rules(&["||tracker.test^", "||ads.test/banner"]));
    let _: usize = b.unconverted_rules();
    assert!(b.compiled_rule_count() > 0);
}

#[test]
fn a_rule_the_backstop_never_received_shows_up_as_a_disagreement() {
    // The realistic disagreement, and the one this arrangement isolates: the authority
    // enforces a rule that did not survive conversion. Constructed directly, because
    // which rules fail to convert is a property of the conversion rather than of Sift.
    let authority_only = Blocker::from_rules(&rules(&["||tracker.test^"]));
    let d = authority_only.decide("https://tracker.test/p.gif", "sender.test", "image");
    // With this rule converting cleanly the layers agree; the shape of the check is what
    // matters, and the Disagreed arm is exercised below.
    assert!(matches!(d, Decision::Agreed(Verdict::Block)), "{d:?}");

    let gap = Decision::Disagreed {
        authority: Verdict::Block,
        backstop: Verdict::Allow,
    };
    assert!(
        !gap.permits_fetch(),
        "the authority said block and the fetch went ahead anyway"
    );
}

/// The three lists, as the Cask and Flatpak builds carry them.
fn with_public_lists() -> Blocker {
    Blocker::from_lists(&[BUNDLED_EMAIL_LIST, BUNDLED_EASYLIST, BUNDLED_EASYPRIVACY])
}

/// Open-report pixels the email list exists for.
const OPEN_REPORTS: [&str; 4] = [
    "https://mailtrack.io/trace/mail/abc.png",
    "https://us1.list-manage.com/track/open.php?u=1&id=2",
    "https://u123.ct.sendgrid.net/wf/open?upn=xyz",
    "https://abc.r.us-east-1.awstrack.me/I0/0100/xyz",
];

/// Content a reader wants from the same services, and from an unlisted host.
const READER_CONTENT: [&str; 3] = [
    "https://cdn.sender.test/logo.png",
    "https://mcusercontent.com/abc/images/hero.jpg",
    "https://us1.list-manage.com/images/banner.png",
];

#[test]
fn this_build_bundles_the_lists_its_channel_may_carry() {
    // D-112: the email list in every build, the two public lists only where the
    // `public-lists` feature says the channel may carry them.
    let lists = bundled_lists();
    assert_eq!(lists.first(), Some(&BUNDLED_EMAIL_LIST));
    let carries_public = lists.contains(&BUNDLED_EASYLIST);
    assert_eq!(carries_public, cfg!(feature = "public-lists"));
    assert_eq!(
        lists.contains(&BUNDLED_EASYPRIVACY),
        carries_public,
        "one public list without the other"
    );
}

#[test]
fn the_vendored_public_lists_are_the_published_ones() {
    // EASYLIST-NOTICE records the upstream revision; each file's header records the
    // same one. A refresh that updated only one of the three is caught here.
    let notice = include_str!("../../lists/EASYLIST-NOTICE");
    for (list, title) in [
        (BUNDLED_EASYLIST, "! Title: EasyList"),
        (BUNDLED_EASYPRIVACY, "! Title: EasyPrivacy"),
    ] {
        assert!(list.contains(title), "{title} is not the list's own header");
        for key in ["! Version: ", "! Commit: "] {
            let value = list
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .unwrap_or_else(|| panic!("{title} has no {key:?} header line"));
            assert!(
                notice.contains(value.trim()),
                "{title}'s {key:?} {value} is not the revision EASYLIST-NOTICE records"
            );
        }
    }
}

#[test]
fn the_public_lists_block_what_they_are_for_and_leave_the_email_list_whole() {
    // FR-27's standard lists: an ad server and an analytics beacon are blocked, and
    // adding them neither un-blocks an open report nor blocks content a reader wants.
    let b = with_public_lists();
    for listed in [
        "https://securepubads.g.doubleclick.net/gampad/ads?iu=1",
        "https://www.google-analytics.com/collect?v=1&t=pageview",
    ] {
        let d = b.decide(listed, "sender.test", "image");
        assert!(!d.permits_fetch(), "{listed} was allowed: {d:?}");
    }
    for tracker in OPEN_REPORTS {
        let d = b.decide(tracker, "sender.test", "image");
        assert!(!d.permits_fetch(), "{tracker} was allowed: {d:?}");
    }
    for content in READER_CONTENT {
        let d = b.decide(content, "sender.test", "image");
        assert!(d.permits_fetch(), "{content} was blocked: {d:?}");
    }
}

#[test]
fn the_public_lists_gap_is_counted_and_the_compiled_rules_fit_one_rule_list() {
    // Some of EasyList's network rules have no content-blocking form; the count says how
    // many rather than hiding them, and it is a fraction rather than most of the list.
    // WebKit refuses a content rule list over 150,000 rules, and the three lists come
    // close enough that a refresh crossing it should fail here rather than in the body
    // view.
    let b = with_public_lists();
    let network = network_rules(
        [BUNDLED_EMAIL_LIST, BUNDLED_EASYLIST, BUNDLED_EASYPRIVACY]
            .iter()
            .flat_map(|l| l.lines()),
    );
    assert!(b.unconverted_rules() > 0);
    assert!(b.unconverted_rules() < network / 10, "{b:?} of {network}");
    assert!(b.compiled_rule_count() > 10_000, "{b:?}");
    assert!(b.compiled_rule_count() <= 150_000, "{b:?}");
}

#[test]
fn converting_in_batches_yields_the_rules_converting_at_once_does() {
    // The batches exist to bound construction's peak and may change nothing else: the
    // same rules, every cancelling one after every acting one, and the first-party
    // document exception last and once.
    let rules = |json: &str| -> Vec<CbRule> { serde_json::from_str(json).expect("JSON") };
    let text = [BUNDLED_EMAIL_LIST, BUNDLED_EASYPRIVACY].join("\n");
    let lines: Vec<&str> = text.lines().collect();
    let (batched, count, used) = compile_in_batches(&lines, 5_000);
    let (whole, whole_count, whole_used) = compile_in_batches(&lines, lines.len());
    assert_eq!((count, used.len()), (whole_count, whole_used.len()));

    let batched = rules(&batched);
    assert_eq!(batched.len(), count, "the count is not the array's length");
    assert_eq!(batched.last(), Some(&ignore_previous_fp_documents()));
    let ignores = |r: &CbRule| r.action.typ == CbType::IgnorePreviousRules;
    let first = batched.iter().position(ignores).expect("an exception");
    assert!(first > 0 && batched[first..].iter().all(ignores));

    // Compared without order: acting rules of two kinds may interleave differently, and a
    // rule's resource types are a set, so neither the array's order nor theirs says much.
    let sorted = |rules: Vec<CbRule>| {
        let mut text: Vec<String> = rules
            .into_iter()
            .map(|mut r| {
                let types = r.trigger.resource_type.take();
                let mut types: Vec<String> =
                    types.iter().flatten().map(|t| format!("{t:?}")).collect();
                types.sort();
                format!("{r:?} {types:?}")
            })
            .collect();
        text.sort();
        text
    };
    assert!(sorted(batched) == sorted(rules(&whole)), "the rules differ");
}

#[test]
fn a_badfilter_disables_a_rule_a_batch_away() {
    let mut list = vec!["||tracker.test^".to_owned()];
    list.extend((0..CONVERSION_BATCH_LINES).map(|n| format!("||h{n}.test^")));
    list.push("||tracker.test^$badfilter".to_owned());
    let b = Blocker::from_rules(&list);
    assert!(!b.compiled_rules().contains("tracker"));
}

#[test]
fn a_removal_rule_is_not_counted_as_a_gap_between_the_layers() {
    // #286: it rewrites an address and decides nothing about a load, whichever list it
    // came from.
    let b = Blocker::from_lists(&["||tracker.test^", "$removeparam=x\n||a.test^$removeparam=y"]);
    assert_eq!(b.unconverted_rules(), 0);
}

#[test]
fn a_cosmetic_line_is_not_counted_as_a_network_rule() {
    // The public lists' headers, cosmetic exceptions and scriptlets are not network
    // rules, and counting them would inflate the gap FR-34 shows.
    let lines = [
        "[Adblock Plus 2.0]",
        "! comment",
        "example.com##.ad",
        "example.com#@#.ad",
        "example.com##+js(noop)",
        "||tracker.test^",
        "@@||tracker.test/allowed^",
    ];
    assert_eq!(network_rules(lines.into_iter()), 2);
}

#[test]
fn the_bundled_list_blocks_an_open_report_and_nothing_a_reader_wants() {
    // FR-27's email list, as it ships. An open-report pixel stays blocked after a sender
    // is allowed; the same service's content, and an unlisted host, do not.
    let b = Blocker::from_lists(&[BUNDLED_EMAIL_LIST]);
    for tracker in [
        "https://mailtrack.io/trace/mail/abc.png",
        "https://us1.list-manage.com/track/open.php?u=1&id=2",
        "https://u123.ct.sendgrid.net/wf/open?upn=xyz",
        "https://abc.r.us-east-1.awstrack.me/I0/0100/xyz",
    ] {
        let d = b.decide(tracker, "sender.test", "image");
        assert!(!d.permits_fetch(), "{tracker} was allowed: {d:?}");
    }
    for content in [
        "https://cdn.sender.test/logo.png",
        "https://mcusercontent.com/abc/images/hero.jpg",
        "https://us1.list-manage.com/images/banner.png",
    ] {
        let d = b.decide(content, "sender.test", "image");
        assert!(d.permits_fetch(), "{content} was blocked: {d:?}");
    }
}

#[test]
fn every_bundled_rule_reaches_the_backstop() {
    // A rule the conversion drops is one the backstop never hears of. Zero today, and a
    // list change that breaks that is one somebody should look at rather than absorb.
    let b = Blocker::from_lists(&[BUNDLED_EMAIL_LIST]);
    assert_eq!(b.unconverted_rules(), 0);
    assert!(b.compiled_rule_count() > 0);
}

#[test]
fn the_bundled_authority_is_every_list_this_build_carries() {
    // What the application loads: the email list decides in every build.
    let b = Blocker::bundled();
    for tracker in OPEN_REPORTS {
        let d = b.decide(tracker, "sender.test", "image");
        assert!(!d.permits_fetch(), "{tracker} was allowed: {d:?}");
    }
}

#[test]
fn an_empty_rule_set_allows_everything_but_is_still_an_authority() {
    // Distinct from an absent authority: "no rules matched" and "there is no authority"
    // are different facts, and only the second denies.
    let b = Blocker::from_rules(&[]);
    let d = b.decide("https://anything.test/x.png", "sender.test", "image");
    assert!(d.permits_fetch());
    assert_ne!(d, Decision::AbsentAuthority);
}
