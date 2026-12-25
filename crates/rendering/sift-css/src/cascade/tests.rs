use super::*;

/// A flat tree the matcher can walk.
struct Node {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, String)>,
    parent: Option<usize>,
}

impl Element for Node {
    fn tag(&self) -> &str {
        &self.tag
    }
    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
    fn classes(&self) -> &[String] {
        &self.classes
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
    fn parent(&self) -> Option<usize> {
        self.parent
    }
}

fn node(tag: &str, parent: Option<usize>) -> Node {
    Node {
        tag: tag.into(),
        id: None,
        classes: vec![],
        attrs: vec![],
        parent,
    }
}

fn with_class(tag: &str, class: &str, parent: Option<usize>) -> Node {
    Node {
        tag: tag.into(),
        id: None,
        classes: vec![class.into()],
        attrs: vec![],
        parent,
    }
}

fn resolve_css(css: &str, nodes: &[Node], inline: &[Option<String>]) -> Vec<Computed> {
    let sheet = Stylesheet::parse(css, Viewport::default()).expect("within bounds");
    resolve(&sheet, inline, nodes, Viewport::default())
}

#[test]
fn a_declaration_reaches_the_element_its_selector_names() {
    let nodes = [node("body", None), node("p", Some(0))];
    let c = resolve_css("p { color: red }", &nodes, &[None, None]);
    assert_eq!(c[1].get("color").map(String::as_str), Some("red"));
    assert!(!c[0].contains_key("color"));
}

#[test]
fn specificity_decides_between_two_declarations() {
    // The reason a colour-only subset cannot work: which `color` wins is a property of
    // the cascade as a whole, and a pass that only looked at colours would have to guess.
    let nodes = [with_class("p", "note", None)];
    let c = resolve_css("p { color: red } .note { color: blue }", &nodes, &[None]);
    assert_eq!(
        c[0].get("color").map(String::as_str),
        Some("blue"),
        "a class lost to a type"
    );
}

#[test]
fn document_order_breaks_a_specificity_tie() {
    let nodes = [node("p", None)];
    let c = resolve_css("p { color: red } p { color: green }", &nodes, &[None]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("green"));
}

#[test]
fn important_beats_specificity() {
    let nodes = [Node {
        tag: "p".into(),
        id: Some("x".into()),
        classes: vec![],
        attrs: vec![],
        parent: None,
    }];
    let c = resolve_css(
        "#x { color: blue } p { color: red !important }",
        &nodes,
        &[None],
    );
    assert_eq!(c[0].get("color").map(String::as_str), Some("red"));
}

#[test]
fn an_inline_style_outranks_every_selector() {
    let nodes = [Node {
        tag: "p".into(),
        id: Some("x".into()),
        classes: vec![],
        attrs: vec![],
        parent: None,
    }];
    let c = resolve_css("#x { color: blue }", &nodes, &[Some("color: green".into())]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("green"));
}

#[test]
fn colour_inherits_and_background_does_not() {
    // The asymmetry that makes a colour graph necessary rather than a per-element
    // lookup: a `<td>` with no colour of its own still has one, and inverting without
    // knowing it produces text the same shade as its background.
    let nodes = [
        node("body", None),
        node("table", Some(0)),
        node("td", Some(1)),
    ];
    let c = resolve_css(
        "body { color: red; background-color: white }",
        &nodes,
        &[None, None, None],
    );
    assert_eq!(
        c[2].get("color").map(String::as_str),
        Some("red"),
        "colour did not inherit"
    );
    assert!(
        !c[2].contains_key("background-color"),
        "background inherited"
    );
}

#[test]
fn a_descendant_selector_matches_through_intermediate_elements() {
    let nodes = [node("div", None), node("span", Some(0)), node("a", Some(1))];
    let c = resolve_css("div a { color: red }", &nodes, &[None, None, None]);
    assert_eq!(c[2].get("color").map(String::as_str), Some("red"));
}

#[test]
fn a_child_selector_does_not_match_a_grandchild() {
    let nodes = [node("div", None), node("span", Some(0)), node("a", Some(1))];
    let c = resolve_css("div > a { color: red }", &nodes, &[None, None, None]);
    assert!(
        !c[2].contains_key("color"),
        "a child combinator matched a grandchild"
    );
}

#[test]
fn a_selector_this_does_not_model_fails_to_match() {
    // An honest non-match. Matching approximately would apply declarations the engine
    // beside us will not, and the two documents would then differ.
    let nodes = [node("p", None), node("p", Some(0))];
    for css in [
        "p:nth-child(2) { color: red }",
        "p + p { color: red }",
        "p::before { color: red }",
    ] {
        let c = resolve_css(css, &nodes, &[None, None]);
        assert!(!c[1].contains_key("color"), "{css} matched approximately");
    }
}

#[test]
fn an_unsupported_selector_does_not_discard_the_rules_around_it() {
    let nodes = [node("p", None)];
    let c = resolve_css("p:has(x) { color: red } p { color: blue }", &nodes, &[None]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("blue"));
}

#[test]
fn a_media_query_is_resolved_rather_than_ignored() {
    // D-27 resolves them, which is what makes the cascade correct at *a* width — and is
    // the whole of Q-15's problem. Pinned at 800.
    let nodes = [node("p", None)];
    let applies = resolve_css(
        "@media (min-width: 600px) { p { color: red } }",
        &nodes,
        &[None],
    );
    assert_eq!(applies[0].get("color").map(String::as_str), Some("red"));

    let does_not = resolve_css(
        "@media (min-width: 2000px) { p { color: red } }",
        &nodes,
        &[None],
    );
    assert!(
        !does_not[0].contains_key("color"),
        "a query for a wider viewport applied"
    );
}

#[test]
fn a_max_width_query_resolves_the_other_way() {
    let nodes = [node("p", None)];
    let c = resolve_css(
        "@media (max-width: 400px) { p { color: red } }",
        &nodes,
        &[None],
    );
    assert!(!c[0].contains_key("color"));
}

#[test]
fn print_rules_do_not_apply_to_the_screen() {
    // The machinery scope's deferred printing item says is "already present".
    let nodes = [node("p", None)];
    let c = resolve_css("@media print { p { color: red } }", &nodes, &[None]);
    assert!(!c[0].contains_key("color"));
}

#[test]
fn a_shorthand_sets_the_longhand_the_transform_reads() {
    // `background: #fff` sets a background colour. A transform that only looked at
    // `background-color` would invert the text and leave the background alone.
    let nodes = [node("p", None)];
    let c = resolve_css(
        "p { background: #ffffff url(x) no-repeat }",
        &nodes,
        &[None],
    );
    assert_eq!(
        c[0].get("background-color").map(String::as_str),
        Some("#ffffff")
    );
}

#[test]
fn a_malformed_rule_is_skipped_and_the_stylesheet_continues() {
    // What an engine does. A stylesheet that stopped at the first bad rule would render
    // differently from the document beside it.
    let nodes = [node("p", None)];
    let c = resolve_css("@ ; } p { color: red }", &nodes, &[None]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("red"));
}

#[test]
fn a_stylesheet_over_l9_is_rejected_rather_than_truncated() {
    let huge = "p { ".to_owned() + &"color: red;".repeat(L9_CSS_DECLARATIONS as usize + 10) + " }";
    assert_eq!(
        Stylesheet::parse(&huge, Viewport::default()).err(),
        Some(CssError::TooManyDeclarations)
    );
}

#[test]
fn hostile_css_never_panics() {
    // The pass runs on attacker-controlled input inside a 30 ms budget. A panic here is
    // caught by D-47 and degrades the message, but it is still a defect.
    for css in [
        "",
        "{",
        "}}}}",
        "p {",
        "p { color",
        "p { color: }",
        "@media {",
        "@media (min-width:) { p { color: red } }",
        "p { color: rgb( }",
        &"@media screen {".repeat(50),
        &"p{color:red}".repeat(5_000),
        "p { content: \"unterminated",
    ] {
        let _ = Stylesheet::parse(css, Viewport::default());
    }
}

#[test]
fn the_cascade_fits_inside_its_share_of_thirty_milliseconds() {
    // R-9 doubts this fits: "a style system in miniature sharing a 30 ms budget with the
    // sanitizer and the blocker", and D-27 says this is where the pressure lands first if
    // NFR-41 is missed.
    //
    // This is **not** a conformance gate — it runs on whatever machine runs the tests, so a
    // figure from this machine describes this machine. What it is worth is a tripwire: an order of
    // magnitude regression shows up here rather than in a phase gate months later.
    let css = (0..400)
        .map(|i| {
            format!(
                ".c{i} p > span {{ color: #11223{}; background: #fff }}",
                i % 10
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let nodes: Vec<Node> = (0..600usize)
        .map(|i| with_class("span", &format!("c{}", i % 400), i.checked_sub(1)))
        .collect();
    let inline: Vec<Option<String>> = vec![None; nodes.len()];

    let start = std::time::Instant::now();
    let sheet = Stylesheet::parse(&css, Viewport::default()).expect("bounded");
    let computed = resolve(&sheet, &inline, &nodes, Viewport::default());
    let elapsed = start.elapsed();

    assert_eq!(computed.len(), nodes.len());
    assert!(
        elapsed < std::time::Duration::from_millis(300),
        "the cascade took {elapsed:?} on a document far smaller than L-7 permits — \
             R-9's doubt deserves a measurement on the reference rig rather than this one"
    );
}
