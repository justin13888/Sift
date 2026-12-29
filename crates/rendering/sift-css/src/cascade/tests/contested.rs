//! What a rule whose selector Sift does not model may colour (D-154).

use super::*;
use sift_foundation::limits::L58_CASCADE_STEPS;

/// A paragraph with a class, a link in it that has a title, and an anchor that is no link.
fn tree() -> [Node; 3] {
    let with = |tag, attrs: &[(&str, &str)]| Node {
        attrs: attrs
            .iter()
            .map(|(n, v)| ((*n).into(), (*v).into()))
            .collect(),
        ..node(tag, Some(0))
    };
    [
        with_class("p", "a", None),
        with("a", &[("href", "/"), ("title", "t")]),
        with("a", &[("name", "n")]),
    ]
}

/// Which elements of [`tree`] have a text colour that is contested.
fn contested_by(selector: &str) -> [bool; 3] {
    let c = resolve_css(&format!("{selector}{{color:red}}"), &tree(), &[]);
    assert!(
        c.iter().all(|s| !s.ground_is_contested()),
        "{selector}: a background nothing sets"
    );
    std::array::from_fn(|at| c[at].ink_is_contested())
}

#[test]
fn what_a_selector_could_match_is_contested() {
    let (all, none) = ([true; 3], [false; 3]);
    let (paragraph, link, anchors) = (
        [true, false, false],
        [false, true, false],
        [false, true, true],
    );
    for (selector, expected) in [
        // What the last compound asks for and Sift can read narrows it.
        ("p:first-child", paragraph),
        (".a:nth-child(2n + 1)", paragraph),
        ("p.a:is(p, a):hover", paragraph),
        ("p.b:hover", none),
        ("a:hover", anchors),
        ("a[title]:not(.x)", link),
        ("a:link:hover", link),
        ("p + a", anchors),
        ("p ~ a[href]", link),
        ("i:first-child > a", anchors),
        ("td:first-child a.b", none),
        // Of one that is only in doubt over a state, all of it does.
        ("i:hover > a", none),
        ("p:hover > a:focus", anchors),
        // Nothing else does, whatever is before it.
        (":first-child", all),
        ("*:not(p)", all),
        ("&", all),
        ("*|a", all),
        ("[*|title]", all),
        // One that Sift reads is not contested, and nor is one that is not CSS.
        ("p", none),
        ("a:link", none),
        ("p > a", none),
        (":root", none),
        ("p:", none),
        // No link is visited, so these are no element whatever else they say.
        ("a:visited", none),
        ("a:visited:hover", none),
        ("a:visited + a", none),
        // These are not the element itself.
        ("p::first-line", none),
        ("p:first-child:before", none),
        // After one, an engine takes nothing, or something Sift does not know of.
        ("p::x a", anchors),
    ] {
        assert_eq!(contested_by(selector), expected, "{selector}");
    }
}

#[test]
fn only_the_colour_a_rule_sets_is_contested() {
    let of = |css: &str| {
        let c = resolve_css(css, &[node("p", None)], &[]);
        (c[0].ink_is_contested(), c[0].ground_is_contested())
    };
    for (css, expected) in [
        ("p:hover{color:red}", (true, false)),
        ("p:hover{background:red}", (false, true)),
        ("p:hover{color:red;background-color:red}", (true, true)),
        (
            "p:hover{color:red}p:active{background-color:red}",
            (true, true),
        ),
        // The value does not matter, because it is overridden. No value is no rule.
        ("p:hover{color:var(--x)}", (true, false)),
        ("p:hover{color:bogus}", (false, false)),
        ("p:hover{border-color:red;margin:0}", (false, false)),
        ("@media print{p:hover{color:red}}", (false, false)),
    ] {
        assert_eq!(of(css), expected, "{css}");
    }
    // What is known of the element is what it was.
    let c = resolve_css("p{color:blue}p:hover{color:red}", &tree(), &[]);
    assert_eq!(c[0].get("color"), Some("blue"));
}

#[test]
fn a_rule_in_a_group_sift_cannot_evaluate_is_contested_and_never_competes() {
    let of = |css: &str| {
        let c = resolve_css(&format!("p{{color:blue}}{css}"), &tree(), &[]);
        let ink = c[0].get("color").map(str::to_owned);
        (ink, [0, 1, 2].map(|at| c[at].ink_is_contested()))
    };
    let (blue, red) = (Some("blue".to_owned()), Some("red".to_owned()));
    let (none, paragraph) = ([false; 3], [true, false, false]);
    for (css, ink, contested) in [
        // #475's three, which apply.
        ("@media not print{p{color:red}}", &red, none),
        ("@media print,(min-width:1px){p{color:red}}", &red, none),
        (
            "@media not all and (max-width:400px){p{color:red}}",
            &red,
            none,
        ),
        ("@media (hover){p{color:red!important}}", &blue, paragraph),
        ("@supports (color:red){p{color:red}}", &blue, paragraph),
        ("@supports (x:y){p{color:red}}", &blue, paragraph),
        // What is around a group counts, whichever way they are nested, and only while it is open.
        ("@media (hover){@media all{p{color:red}}}", &blue, paragraph),
        ("@media all{@media (hover){p{color:red}}}", &blue, paragraph),
        ("@media print{@media (hover){p{color:red}}}", &blue, none),
        ("@media (hover){@media print{p{color:red}}}", &blue, none),
        ("@media (hover){i{color:red}}p{color:red}", &red, none),
        // The whole selector is known, so what is above the element narrows it too.
        (
            "@media (hover){.a > a[title]{color:red}}",
            &blue,
            [false, true, false],
        ),
        (
            "@media (hover){.a a{color:red}}",
            &blue,
            [false, true, true],
        ),
        ("@media (hover){td a,i{color:red}}", &blue, none),
        // One that is not is contested as it is outside, and a part is still named.
        ("@media (hover){p:hover{color:red}}", &blue, paragraph),
        ("@media (hover){p::before{color:red}}", &blue, none),
        ("@media (hover){p{margin:0}}", &blue, none),
    ] {
        assert_eq!(of(css), (ink.clone(), contested), "{css}");
    }
}

#[test]
fn the_pseudo_classes_of_links_match_links() {
    for (selector, expected) in [
        (":link", true),
        ("a:LINK", true),
        (":any-link", true),
        ("p > a:link[title]", true),
        ("p:link", false),
        ("a:visited", false),
        ("a:link:visited", false),
        ("a:visited, a:link", true),
    ] {
        let c = resolve_css(&format!("{selector}{{color:red}}"), &tree(), &[]);
        let red = [0, 1, 2].map(|at| c[at].get("color") == Some("red"));
        assert_eq!(red, [false, expected, false], "{selector}");
    }
    // Each counts as a class does.
    let c = resolve_css("a:link{color:red}a{color:blue}", &tree(), &[]);
    assert_eq!(c[1].get("color"), Some("red"));
}

#[test]
fn the_parts_a_rule_colours_are_named() {
    let parts = |css: &str| {
        let sheet = Stylesheet::parse(css, Viewport::default(), &mut Budget::default());
        let sheet = sheet.expect("small");
        let parts: Vec<_> = sheet.coloured_parts().map(str::to_owned).collect();
        (parts.join(" "), sheet.colours_an_unnamed_part())
    };
    for (selector, expected) in [
        ("p::first-line", "::first-line"),
        ("p:first-line", "::first-line"),
        ("::FIRST-letter", "::first-letter"),
        ("p:hover::marker", "::marker"),
        ("p::selection:window-inactive", "::selection"),
        ("li::before::marker", "::before::marker"),
        ("p::a,p,b::b,i::a", "::a ::b"),
        ("a:visited::before", ""),
        ("p", ""),
    ] {
        for (sets, expected) in [
            ("color", expected),
            ("background", expected),
            ("margin", ""),
        ] {
            let css = format!("{selector}{{{sets}:red}}");
            assert_eq!(parts(&css), (expected.to_owned(), false), "{css}");
        }
    }
    for selector in [
        "p::part(x)",
        "p::part(x)::before",
        "p::\\7d",
        "p::\\3c\\/style\\3e",
        "p::é",
    ] {
        assert_eq!(
            parts(&format!("{selector}{{color:red}}")),
            (String::new(), true),
            "{selector}"
        );
        assert_eq!(
            parts(&format!("{selector}{{margin:0}}")),
            (String::new(), false)
        );
    }
}

#[test]
fn contested_rules_cost_no_more_than_the_bound() {
    let nodes: Vec<Node> = (0..10_000).map(|_| with_class("p", "a", None)).collect();
    let spend = |css: &str, mut budget: Budget| {
        let verdict = Stylesheet::parse(css, Viewport::default(), &mut budget)
            .and_then(|sheet| resolve::<_, &str>(&sheet, &[], &nodes, &mut budget).map(drop));
        (verdict, budget)
    };
    // Once both colours of an element are contested nothing more is asked.
    let both = "p:hover{color:red;background-color:red}".repeat(1_000);
    let (verdict, budget) = spend(&both, Budget::default());
    assert_eq!(verdict, Ok(()));
    assert_eq!(budget.count(Work::Candidate), 2 * nodes.len());
    // Those for other elements are not looked at.
    let (_, budget) = spend(&"td:hover{color:red}".repeat(1_000), Budget::default());
    assert_eq!(budget.count(Work::Candidate), 0);

    for css in [
        "p:hover{color:red}".repeat(1_000),
        ".a.b:hover{color:red}".repeat(1_000),
        ":not(b){color:red}".repeat(1_000),
        format!("@media (hover){{{}}}", "i p{color:red}".repeat(1_000)),
        format!("@media (hover){{{}}}", ".a.b{color:red}".repeat(1_000)),
        format!("p{}{{color:red}}", ":link".repeat(1_000_000)),
        format!("p{}{{color:red}}", "::a".repeat(1_000_000)),
    ] {
        let (verdict, budget) = spend(&css, Budget::nearly_spent(5_000_000));
        assert_eq!(verdict, Err(CssError::TooMuchWork), "{}", &css[..20]);
        assert!(budget.steps() < L58_CASCADE_STEPS + 1_000);
    }
}

#[test]
fn a_rule_for_a_part_is_paid_for_once_and_again_for_every_element() {
    let nodes = [node("p", None), node("b", Some(0)), node("p", None)];
    let mut budget = Budget::default();
    // Three names, one of them twice, and one whose colour nothing sets.
    let css = "p::a,b::a,p::b,::c{color:red}::d{margin:0}";
    let sheet = Stylesheet::parse(css, Viewport::default(), &mut budget).expect("small");
    assert_eq!(budget.count(Work::PartRule), 3);
    resolve::<_, &str>(&sheet, &[], &nodes, &mut budget).expect("small");
    assert_eq!(budget.count(Work::PartRule), 3);
    assert_eq!(budget.count(Work::PartTried), 3 * nodes.len());
}

fn sheet(css: &str) -> Stylesheet {
    Stylesheet::parse(css, Viewport::default(), &mut Budget::default()).expect("small")
}

/// D-157 asks about these on every text and every ground, because which they are on is not known.
#[test]
fn the_colours_a_contested_rule_may_give_are_named_or_nothing_is() {
    for (css, expected) in [
        ("p{color:red}", Some((0, 0, false))),
        ("p:first-child{color:red}", Some((1, 0, false))),
        ("p:hover,b:focus{color:red}", Some((1, 0, false))),
        (
            "@media (hover){p{color:red;background-color:blue}}",
            Some((1, 1, false)),
        ),
        ("p+p{color:inherit}", Some((0, 0, true))),
        ("p+p{color:currentcolor}", Some((0, 0, true))),
        ("p+p{color:var(--x)}", None),
        ("p+p{background-color:inherit}", None),
        ("p+p{background-color:currentcolor}", None),
    ] {
        let named = sheet(css)
            .doubtful()
            .map(|all| (all.inks.len(), all.grounds.len(), all.inherits));
        assert_eq!(named, expected, "{css}");
    }
}

#[test]
fn a_rule_that_may_ask_for_an_attribute_of_the_page_is_told_from_one_that_does_not() {
    for (css, asks) in [
        // It need set no colour. One that moves or hides text does as much.
        ("[bgcolor] p{display:none}", true),
        ("body[text]{margin:0}", true),
        ("*[style*=color]{margin:0}", true),
        (".a[link]{margin:0}", true),
        (":not([bgcolor])>p{margin:0}", true),
        ("p+b[title]{margin:0}", true),
        ("@media (hover){[bgcolor]{margin:0}}", true),
        // One an engine might read where Sift cannot.
        ("[bgcolor]:is(p,{}){margin:0}", true),
        ("td[bgcolor],div[style*='16px'],a[href]{margin:0}", false),
        ("[title] p,body[class=x]{margin:0}", false),
        ("p:first-child{margin:0}", false),
        ("p{color:red}", false),
    ] {
        assert_eq!(sheet(css).asks_of_the_page(), asks, "{css}");
    }
}

#[test]
fn a_rule_that_may_give_html_a_border_is_told_from_one_that_does_not() {
    for (css, borders) in [
        ("html{border-top:9px solid red}", true),
        ("p,:root{BORDER-STYLE:Dotted}", true),
        ("*{border:var(--x)}", true),
        ("@media (hover){:not(p){border:9px/*;*/double}}", true),
        ("html{border:0;margin:0}", false),
        ("*{border:none;color:rgb(1,2,3)}", false),
        (
            "p,.a,#a,body,html>body,* *,html::before{border:1px solid}",
            false,
        ),
    ] {
        assert_eq!(sheet(css).borders_html(), borders, "{css}");
    }
}

#[test]
fn a_doubt_that_waits_for_a_pointer_does_not_last() {
    for (css, lasts) in [
        ("p:hover{color:red}", false),
        ("p{color:red}", false),
        ("p:first-child{color:red}", true),
        ("p:first-child:hover{color:red}", true),
        ("@media (hover){p:hover{color:red}}", true),
        (
            "p:hover{color:red}p:first-child{background-color:red}",
            true,
        ),
    ] {
        let c = resolve_css(css, &tree(), &[]);
        assert_eq!(c[0].is_in_lasting_doubt(), lasts, "{css}");
    }
}
