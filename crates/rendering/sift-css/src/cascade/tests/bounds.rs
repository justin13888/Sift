//! L-58 and L-9 — what the cascade costs, counted (D-150, NFR-41).

use super::*;
use sift_foundation::limits::L58_CASCADE_STEPS;

/// Resolve, and the budget it leaves.
fn spend(css: &str, nodes: &[Node], inline: &[Option<String>]) -> (Result<(), CssError>, Budget) {
    spend_from(Budget::default(), css, nodes, inline)
}

/// Resolve with what is left of `budget`.
fn spend_from(
    mut budget: Budget,
    css: &str,
    nodes: &[Node],
    inline: &[Option<String>],
) -> (Result<(), CssError>, Budget) {
    let verdict = Stylesheet::parse(css, Viewport::default(), &mut budget)
        .and_then(|sheet| resolve(&sheet, inline, nodes, &mut budget).map(drop));
    (verdict, budget)
}

/// `count` elements side by side, each with the one class.
fn siblings(count: usize) -> Vec<Node> {
    (0..count).map(|_| with_class("p", "a", None)).collect()
}

/// The next number of a sequence that looks random and is the same every run.
fn next(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    usize::try_from(*state % 1_000_003).expect("small")
}

#[test]
fn filing_the_selectors_changes_nothing_they_match() {
    // Against testing every selector on every element, over generated trees and stylesheets.
    let mut seed = 0x5eed_0443;
    let mut from = |items: &[&'static str]| items[next(&mut seed) % items.len()];
    let mut matched = 0;
    for _ in 0..300 {
        let mut css = String::new();
        for _ in 0..12 {
            let mut list = Vec::new();
            for _ in 0..from(&["1", "1", "2", "3"]).parse().expect("a number") {
                let mut selector = String::new();
                for join in &["", " ", " > "][..from(&["1", "2", "3"]).parse().expect("a number")] {
                    let compound = [
                        from(&["", "p", "P", "td", "*"]),
                        from(&["", "", "#x", "#y"]),
                        from(&["", "", ".a", ".b", ".a.b", ".b.a"]),
                        from(&["", "", "", "[title]", "[title=t]"]),
                    ]
                    .concat();
                    let compound = if compound.is_empty() { "*" } else { &compound };
                    selector += &[join, compound].concat();
                }
                list.push(selector + from(&["", "", "", "", ":hover"]));
            }
            css += &format!(
                "{}{{{}:{}{};{}:{}{}}}",
                list.join(","),
                from(&["color", "background-color", "margin"]),
                from(&["red", "blue", "#123", "x"]),
                from(&["", "", "!important"]),
                from(&["color", "border", "background"]),
                from(&["green", "#456", "none"]),
                from(&["", "", "!important"]),
            );
        }
        let mut nodes: Vec<Node> = Vec::new();
        for at in 0..15_usize {
            let classes = from(&["", "a", "b", "a b", "b b a"]);
            nodes.push(Node {
                tag: from(&["p", "td", "P", "div"]).into(),
                id: Some(from(&["", "x", "y"]).to_owned()).filter(|id| !id.is_empty()),
                classes: classes.split_whitespace().map(str::to_owned).collect(),
                attrs: match from(&["", "t", "u"]) {
                    "" => vec![],
                    title => vec![("title".into(), title.into())],
                },
                parent: at.checked_sub(from(&["1", "1", "2", "9"]).parse().expect("a number")),
            });
        }

        let mut budget = Budget::default();
        let sheet = Stylesheet::parse(&css, Viewport::default(), &mut budget).expect("small");
        let filed = resolve::<_, &str>(&sheet, &[], &nodes, &mut budget).expect("small");
        for (at, node) in nodes.iter().enumerate() {
            // The cascade as it is written down: everything that applies, in order, last wins.
            let mut candidates = Vec::new();
            for selector in sheet.index.all() {
                if selector.matches_alone(&nodes, at) {
                    for d in &sheet.rules[selector.rule] {
                        let rank = (d.important, selector.specificity, selector.rule);
                        candidates.push((rank, d));
                    }
                }
            }
            matched += candidates.len();
            candidates.sort_by(|(a, _), (b, _)| cascade_order(*a, *b));
            let mut expected = Computed::default();
            for (_, d) in candidates {
                expected.0[d.property] = Some(Rc::clone(&d.value));
            }
            if let (None, Some(parent)) = (&expected.0[0], node.parent) {
                expected.0[0].clone_from(&filed[parent].0[0]);
            }
            assert_eq!(filed[at], expected, "element {at} under {css}");
        }
    }
    assert!(matched > 10_000, "{matched}");
}

#[test]
fn a_selector_costs_only_the_elements_it_could_match() {
    // The first three rows of #443's table, and the selectors real mail is mostly made of.
    let nodes: Vec<Node> = (0..20_000).map(|_| node("p", None)).collect();
    for one in [".a", "#a", "td", "p .a", ".a.b", "td[title]"] {
        let css = format!("{one}{{color:red}}").repeat(20_000);
        let (verdict, budget) = spend(&css, &nodes, &[]);
        assert_eq!(verdict, Ok(()), "{one}");
        assert_eq!(budget.count(Work::Look), 0, "{one}");
    }
    // And its last: one rule of many selectors.
    let list: Vec<String> = (0..100_000).map(|i| format!(".a{i}")).collect();
    let (verdict, budget) = spend(
        &format!("{}{{color:red}}", list.join(",")),
        &nodes[..10_000],
        &[],
    );
    assert_eq!((verdict, budget.count(Work::Look)), (Ok(()), 0));
}

#[test]
fn a_selector_that_cannot_match_or_cannot_win_is_not_climbed_for() {
    // A long thread, whose every reply brings the same stylesheet: the depth and the number of
    // rules grow together.
    let mut nodes: Vec<Node> = (0..400_usize)
        .map(|i| node("div", i.checked_sub(1)))
        .collect();
    nodes.push(node("p", Some(399)));
    let looks = |css: &str| {
        let (verdict, budget) = spend(css, &nodes, &[]);
        assert_eq!(verdict, Ok(()));
        budget.count(Work::Look)
    };
    // Nothing above is a list or has the class, whatever the depth.
    assert_eq!(looks(&"li p{color:red}.x p{color:red}".repeat(100)), 200);
    // The last of these wins, and the others are not asked about.
    assert_eq!(looks(&"p{color:red}".repeat(100)), 2);
    // The filter is of names alone: this is climbed for, once to the root.
    assert!(looks("div[title] p{color:red}") >= 400);
}

#[test]
fn a_stylesheet_that_costs_too_much_is_refused_and_stops_there() {
    let nodes = siblings(10_000);
    let of = |count: usize, one: &str| {
        let list: Vec<String> = (0..count)
            .map(|i| one.replace('N', &i.to_string()))
            .collect();
        list.join(",")
    };
    for (name, css) in [
        ("a class they all have", ".a{color:red}".repeat(1_000)),
        (
            "a class and one they lack",
            ".a.b{color:red}".repeat(20_000),
        ),
        ("their tag", "p{color:red}".repeat(1_000)),
        ("no name at all", "*{color:red}".repeat(1_000)),
        (
            "an attribute",
            format!("{}{{color:red}}", of(5_000, "[aN]")),
        ),
        // Each of these is refused while it is read, before it fills the memory it asks for.
        (
            "a long list",
            format!("{}a{{color:red}}", "a,".repeat(4_000_000)),
        ),
        (
            "a long selector",
            format!("{}a{{color:red}}", "a ".repeat(4_000_000)),
        ),
        (
            "many classes",
            format!("a{}{{color:red}}", ".a".repeat(4_000_000)),
        ),
    ] {
        let (verdict, budget) = spend_from(Budget::nearly_spent(5_000_000), &css, &nodes, &[]);
        assert_eq!(verdict, Err(CssError::TooMuchWork), "{name}");
        // It stopped within a little of the bound rather than finishing first.
        assert!(
            budget.steps() < L58_CASCADE_STEPS + 1_000,
            "{name}: {}",
            budget.steps()
        );
    }
}

#[test]
fn a_climb_past_the_bound_stops_part_way() {
    // One selector and one element can cost the square of the depth, times what each look reads.
    let nodes: Vec<Node> = (0..512_usize)
        .map(|i| Node {
            attrs: vec![("title".into(), "b".repeat(4_000))],
            ..node("p", i.checked_sub(1))
        })
        .collect();
    let selector = selector(&format!("i > {} p", vec!["[title*=b]"; 250].join(" > ")));
    let mut budget = Budget::default();
    assert!(!matches_selector(&selector, &nodes, 511, &mut budget));
    assert!(budget.steps() > 50_000_000, "{}", budget.steps());
    let mut budget = Budget::nearly_spent(1_000_000);
    assert!(!matches_selector(&selector, &nodes, 511, &mut budget));
    assert!(budget.steps() < L58_CASCADE_STEPS + 2_000);
}

#[test]
fn a_long_attribute_costs_its_length_each_time_it_is_compared() {
    let looks = |length: usize, selector: &str| {
        let nodes = [Node {
            attrs: vec![("title".into(), "b".repeat(length))],
            ..node("p", None)
        }];
        let (verdict, budget) = spend(&format!("{selector}{{color:red}}"), &nodes, &[]);
        assert_eq!(verdict, Ok(()));
        budget.count(Work::Look)
    };
    for selector in ["[title*=a]", "[title=a i]", "[title~=a]"] {
        assert!(
            looks(4_000, selector) >= looks(0, selector) + 1_000,
            "{selector}"
        );
    }
    assert_eq!(looks(4_000, "[title]"), looks(0, "[title]"));
}

#[test]
fn a_value_every_element_has_is_held_once() {
    let long = format!("rgb({})", "1".repeat(100_000));
    let mut nodes = siblings(1_000);
    nodes.extend((0..1_000).map(|i| node("b", Some(i))));
    let mut budget = Budget::default();
    let css = format!(".a{{color:{long};background-color:{long}}}");
    let sheet = Stylesheet::parse(&css, Viewport::default(), &mut budget).expect("small");
    let computed = resolve::<_, &str>(&sheet, &[], &nodes, &mut budget).expect("small");
    let first = computed[0].0[0].as_ref().expect("a colour");
    for style in &computed {
        let value = style.0[0].as_ref().expect("a colour, inherited or not");
        assert!(Rc::ptr_eq(value, first));
    }
    assert_eq!(budget.count(Work::Colour), 3_000);
}

#[test]
fn a_rule_keeps_one_declaration_for_each_property() {
    let css = format!(
        "p{{{}color:blue}}",
        "color:red;color:green!important;".repeat(1_000)
    );
    let sheet =
        Stylesheet::parse(&css, Viewport::default(), &mut Budget::default()).expect("small");
    let [rule] = &sheet.rules[..] else {
        panic!("one rule")
    };
    let kept: Vec<_> = rule.iter().map(|d| (&*d.value.text, d.important)).collect();
    assert_eq!(kept, [("green", true)]);
    // A rule that keeps none is not a rule any element is tested against.
    let (_, budget) = spend("p{margin:0}", &siblings(10), &[]);
    assert_eq!(budget.count(Work::Look), 0);
}

#[test]
fn l9_counts_style_attributes_with_the_stylesheet() {
    let half = usize::try_from(L9_CSS_DECLARATIONS / 2).expect("small");
    let css = format!("p{{{}}}", "margin:0;".repeat(half));
    let nodes = siblings(half + 1);
    let inline = |count: usize| vec![Some("top:0;;".to_owned()); count];
    assert_eq!(spend(&css, &nodes, &inline(half)).0, Ok(()));
    assert_eq!(
        spend(&css, &nodes, &inline(half + 1)).0,
        Err(CssError::TooManyDeclarations)
    );
}

#[test]
fn the_cascade_does_no_more_work_than_its_input_calls_for() {
    // R-9 doubts the cascade fits its share of NFR-41's 30 ms. This is not that measurement:
    // it is a tripwire for an order-of-magnitude regression, and it counts work rather than
    // reading a clock so that a busy machine cannot fail it.
    const RULES: usize = 400;
    const CLASSES: usize = 40;
    const GROUPS: usize = 200;

    // Ten rules name each class, so each span has candidates to compare, and every third rule is
    // `!important` so that they do not arrive already in order.
    let css = (0..RULES)
        .map(|i| {
            format!(
                ".c{} p > span {{ color: #11223{}{}; background: #fff }}",
                i % CLASSES,
                i / CLASSES,
                if i % 3 == 0 { " !important" } else { "" },
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut nodes = vec![node("body", None)];
    let mut inline = vec![Some("outline-color: #444; color: #333".to_owned())];
    for group in 0..GROUPS {
        let at = nodes.len();
        nodes.push(with_class("div", &format!("c{}", group % CLASSES), Some(0)));
        nodes.push(node("p", Some(at)));
        nodes.push(node("span", Some(at + 1)));
        inline.extend([None, Some("border: red".to_owned()), None]);
    }

    let mut budget = Budget::default();
    let sheet = Stylesheet::parse(&css, Viewport::default(), &mut budget).expect("within bounds");
    let computed = resolve(&sheet, &inline, &nodes, &mut budget).expect("within bounds");

    // The rules matched, so the counts below are not of nothing. For the second group's span the
    // last `!important` rule is 321, although 361 comes after it.
    let span = &computed[6];
    assert_eq!(span.get("color"), Some("#112238"));
    assert_eq!(span.get("background-color"), Some("#fff"));
    assert_eq!(computed[5].get("color"), Some("#333"));
    assert_eq!(computed[5].get("border-color"), Some("red"));

    // What the input calls for. A span is matched by ten rules of two declarations. The style
    // attributes hold two declarations on the body and one on each paragraph.
    let bytes = css.len() + inline.iter().flatten().map(String::len).sum::<usize>();
    for (kind, expected) in [
        // No token is shorter than a byte.
        (Work::Token, bytes),
        // Three compounds and a class.
        (Work::Part, RULES * 4),
        (Work::Element, nodes.len()),
        // For each span, one in forty rules asks for a class that is above it. Each of those
        // looks at the span, its paragraph and the class of the element above that.
        (Work::Look, RULES * GROUPS + GROUPS * 10 * 4),
        // Every rule names a span.
        (Work::Candidate, RULES * GROUPS * 2),
        // A colour each, inherited or not, and a second on the body, paragraphs and spans.
        (Work::Colour, nodes.len() + 1 + GROUPS * 2),
    ] {
        let done = budget.count(kind);
        // Twice what is called for leaves room to change the code, and none for ten times.
        assert!(
            (1..=2 * expected).contains(&done),
            "the cascade did {done} units of {kind:?} where its input calls for about {expected}"
        );
    }
}
