use super::*;
use std::cell::Cell;

mod inline;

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
fn a_descendant_step_tries_every_ancestor() {
    // The nearest `p` is not a child of `.a`, and the outer one is.
    let nodes = [
        with_class("div", "a", None),
        node("p", Some(0)),
        node("div", Some(1)),
        node("p", Some(2)),
        node("span", Some(3)),
    ];
    let c = resolve_css(".a > p span { color: red }", &nodes, &[]);
    assert_eq!(c[4].get("color").map(String::as_str), Some("red"));
}

fn selector(text: &str) -> Selector {
    let mut input = ParserInput::new(text);
    let mut list = parse_list(&mut Parser::new(&mut input), &mut || {}).expect("valid");
    assert_eq!(list.len(), 1);
    list.remove(0)
}

/// Whether a selector matches, by trying every choice of ancestors.
fn matches_by_trying_everything(
    parts: &[(Combinator, Compound)],
    nodes: &[Node],
    at: usize,
) -> bool {
    let Some(((combinator, compound), before)) = parts.split_last() else {
        return true;
    };
    if !compound.matches(&nodes[at]) {
        return false;
    }
    let mut parent = nodes[at].parent;
    match combinator {
        Combinator::Root => true,
        Combinator::Child => parent.is_some_and(|p| matches_by_trying_everything(before, nodes, p)),
        Combinator::Descendant => {
            while let Some(p) = parent {
                if matches_by_trying_everything(before, nodes, p) {
                    return true;
                }
                parent = nodes[p].parent;
            }
            false
        }
    }
}

#[test]
fn matching_agrees_with_trying_every_choice_of_ancestors() {
    // Every line of up to six elements from two tags, against every selector of up to four
    // compounds. Only an element's ancestors can matter, so a line is every tree.
    let mut selectors = vec![String::new()];
    let mut all = Vec::new();
    for _ in 0..4 {
        selectors = selectors
            .iter()
            .flat_map(|before| {
                ["a", "b", "*"].into_iter().flat_map(move |tag| {
                    let joins: &[&str] = if before.is_empty() {
                        &[""]
                    } else {
                        &[" ", " > "]
                    };
                    joins.iter().map(move |join| format!("{before}{join}{tag}"))
                })
            })
            .collect();
        all.extend(selectors.iter().map(|s| (s.clone(), selector(s))));
    }
    assert_eq!(all.len(), 3 + 18 + 108 + 648);

    let mut matched = 0;
    for depth in 1..=6_usize {
        for shape in 0..1_u32 << depth {
            let nodes: Vec<Node> = (0..depth)
                .map(|i| {
                    let tag = if shape >> i & 1 == 0 { "a" } else { "b" };
                    node(tag, i.checked_sub(1))
                })
                .collect();
            for (text, selector) in &all {
                let expected = matches_by_trying_everything(&selector.parts, &nodes, depth - 1);
                assert_eq!(
                    matches_selector(selector, &nodes, depth - 1),
                    expected,
                    "{text} against {depth} elements, shape {shape:b}"
                );
                matched += usize::from(expected);
            }
        }
    }
    assert!(matched > 0);
}

#[test]
fn matching_reads_no_more_than_depth_times_length() {
    // The shapes that make a matcher try again: every chain but the first fits everywhere, and
    // the first fits nowhere. Trying each choice of ancestors would never finish.
    const DEPTH: usize = 512;
    let nodes: Vec<Node> = (0..DEPTH).map(|i| node("div", i.checked_sub(1))).collect();
    let reads = Cell::new(0);
    let watched: Vec<Watched<'_>> = nodes
        .iter()
        .map(|node| Watched {
            node,
            reads: &reads,
        })
        .collect();
    for steps in [1, 8, 64] {
        for unit in [" div", " > div", " > div div", " > div > div > div div"] {
            for first in ["p", "p > div"] {
                let text = first.to_owned() + &unit.repeat(steps);
                let selector = selector(&text);
                reads.set(0);
                assert!(!matches_selector(&selector, &watched, DEPTH - 1));
                // A compound tried at an element reads its tag and then its parent.
                let bound = 2 * DEPTH * selector.parts.len();
                assert!(
                    (1..=bound).contains(&reads.get()),
                    "{} reads for {first} then {steps} of `{unit}`, past {bound}",
                    reads.get()
                );
            }
        }
    }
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

/// Whether `selector` matches a `<td>` that has the attributes given and sits in a `<div>`.
fn matches_a_cell(selector: &str, attrs: &[(&str, &str)]) -> bool {
    let attribute = |name: &str| {
        let found = attrs.iter().find(|(n, _)| *n == name)?;
        Some(found.1.to_owned())
    };
    let cell = Node {
        id: attribute("id"),
        classes: attribute("class")
            .map(|c| c.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        attrs: attrs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
        ..node("td", Some(0))
    };
    let c = resolve_css(
        &format!("{selector} {{ color: red }}"),
        &[node("div", None), cell],
        &[],
    );
    c[1].contains_key("color")
}

#[test]
fn an_attribute_selector_matches_only_what_it_names() {
    let attrs = [
        ("class", "a b"),
        ("lang", "en-GB"),
        ("align", "CENTER"),
        ("title", "One two"),
        ("name", ""),
    ];
    for (selector, expected) in [
        ("[title]", true),
        ("td[title]", true),
        ("[TITLE]", true),
        ("[href]", false),
        ("p[title]", false),
        ("td[title][href]", false),
        ("div [title] ", true),
        ("[title=\"One two\"]", true),
        ("[ title = 'One two' ]", true),
        ("[title=\"one two\"]", false),
        ("[title=\"one two\" i]", true),
        ("[title=One]", false),
        ("[title=\"\"]", false),
        ("[name=\"\"]", true),
        ("[class=\"a b\"]", true),
        ("[class=a]", false),
        ("[title~=two]", true),
        ("[title~=tw]", false),
        ("[title~=\"One two\"]", false),
        ("[lang|=en]", true),
        ("[lang|=e]", false),
        ("[title^=One]", true),
        ("[title^=two]", false),
        ("[title$=two]", true),
        ("[title$=One]", false),
        ("[title*=\"e t\"]", true),
        ("[title*=x]", false),
        // CSS has these match nothing, although every string contains the empty one.
        ("[title~=\"\"]", false),
        ("[title^=\"\"]", false),
        ("[title$=\"\"]", false),
        ("[title*=\"\"]", false),
        // HTML names the attributes whose values ignore case.
        ("[align=center]", true),
        ("[align=center s]", false),
    ] {
        assert_eq!(matches_a_cell(selector, &attrs), expected, "{selector}");
    }
}

#[test]
fn an_attribute_selector_counts_as_a_class_does() {
    let nodes = [Node {
        attrs: vec![("title".into(), "x".into())],
        ..node("p", None)
    }];
    let c = resolve_css("[title=x] { color: blue } p { color: red }", &nodes, &[]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("blue"));
}

#[test]
fn a_selector_never_matches_more_than_it_says() {
    // Each of these holds something beside what the cell has. Passed over, it would leave a
    // selector that matches the cell.
    let attrs = [("class", "x"), ("id", "i"), ("title", "t")];
    for selector in [
        "td", "*", ".x", "#i", "td.x#i", "div > td", "td/**/.x", "--> td",
    ] {
        assert!(matches_a_cell(selector, &attrs), "{selector}");
    }
    for selector in [
        "td:hover",
        ":not(td)",
        "td:is(td)",
        "td::before",
        "td + td",
        "div ~ td",
        "svg|td",
        "*|td",
        "&",
        "[svg|title]",
        "[*|title]",
        "[|title]",
        "#other#i",
        // Not CSS, so an engine drops the rule.
        "td:",
        "td::",
        "td: hover",
        "td.",
        "td. x",
        "td#",
        "td)",
        "td]",
        "}td",
        "td;",
        "a; td",
        "td!",
        "td\"t\"",
        "td(x)",
        "td 5",
        "td >",
        "> td",
        "div > > td",
        "*td",
        "t/**/d",
        "td[]",
        "td[title=]",
        "td[title=5]",
        "td[title t]",
        "td[title=t x]",
        "td,",
        ",td",
        "td,,td",
        "td, p:",
    ] {
        assert!(!matches_a_cell(selector, &attrs), "{selector}");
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
fn a_function_value_keeps_its_arguments() {
    let nodes = [node("p", None)];
    let c = resolve_css(
        "p { color: rgb(1, 2, 3) !important; width: calc(1px + (2px * min(3, 4))); \
         grid-area: [a] / b; height: 2px } p { color: red }",
        &nodes,
        &[None],
    );
    let value = |property: &str| c[0].get(property).map(String::as_str);
    assert_eq!(value("color"), Some("rgb(1, 2, 3)"));
    assert_eq!(value("width"), Some("calc(1px + (2px * min(3, 4)))"));
    assert_eq!(value("grid-area"), Some("[a] / b"));
    // What follows a function is still read, and so is a semicolon inside one.
    assert_eq!(value("height"), Some("2px"));
    let c = resolve_css("p { width: f(a;b:c); height: 1px }", &nodes, &[None]);
    assert_eq!(c[0].get("width").map(String::as_str), Some("f(a;b:c)"));
    assert_eq!(c[0].len(), 2);
}

#[test]
fn an_unclosed_function_takes_the_rest_of_the_stylesheet() {
    // What an engine does, so the colour is invalid there and must not become valid here.
    let nodes = [node("p", None)];
    let c = resolve_css("p { color: rgb(1, 2, 3 } p { color: red }", &nodes, &[None]);
    assert_eq!(
        c[0].get("color").map(String::as_str),
        Some("rgb(1, 2, 3 } p { color: red }")
    );
}

#[test]
fn nfr19_nested_brackets_do_not_exhaust_a_workers_stack() {
    // An overflow aborts the test binary, so returning at all is the assertion that there was
    // none. L-1 admits eight times this, but at this size a call per level already has less
    // than twenty bytes of stack, which no call fits in.
    const BYTES: usize = 1024 * 1024;
    for (before, open, close) in [
        ("p{color:", "f(", ")"),
        ("p{color:", "(", ")"),
        ("p{color:", "[", "]"),
        ("p{", "f(", ")"),
        ("p", "[", "]"),
        ("p:is", "(", ")"),
        ("p", ":is(", ")"),
        ("@media ", "(", ")"),
    ] {
        let unclosed = before.to_owned() + &open.repeat((BYTES - before.len()) / open.len());
        let depth = (BYTES - before.len()) / (open.len() + close.len());
        let closed = before.to_owned() + &open.repeat(depth) + &close.repeat(depth);
        for css in [unclosed, closed] {
            std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn(move || {
                    let computed = resolve_css(&css, &[node("p", None)], &[None]);
                    if let Some(colour) = computed[0].get("color") {
                        assert_eq!(crate::colour::parse(colour), None);
                    }
                })
                .expect("a thread")
                .join()
                .expect("no panic");
        }
    }
}

#[test]
fn a_shorthand_is_split_between_its_components_and_not_inside_them() {
    for (property, value, longhand, expected) in [
        (
            "border",
            "1px solid rgb(1, 2, 3)",
            "border-color",
            "rgb(1, 2, 3)",
        ),
        (
            "border",
            "hsl(1 2% 3% / 4%) 1px",
            "border-color",
            "hsl(1 2% 3% / 4%)",
        ),
        (
            "border",
            "1px solid RGB(1, 2, 3)",
            "border-color",
            "RGB(1, 2, 3)",
        ),
        (
            "background",
            "no-repeat rgb(1 2 3)",
            "background-color",
            "rgb(1 2 3)",
        ),
        ("font", "min(1px, 2px) Arial, serif", "font-family", "Arial"),
        ("font", "12px \"A, (B\", serif", "font-family", "\"A, (B\""),
    ] {
        // A style attribute and a stylesheet reach this by different ways.
        let nodes = [node("p", None), node("p", None)];
        let c = resolve_css(
            &format!("p {{ {property}: {value} }}"),
            &nodes,
            &[None, Some(format!("{property}: {value}"))],
        );
        for style in c {
            assert_eq!(
                style.get(longhand).map(String::as_str),
                Some(expected),
                "{property}: {value}"
            );
        }
    }
    // A gradient's stops are not the background's colour.
    let c = expand_shorthand("background", "linear-gradient(red, #fff)");
    assert_eq!(c.len(), 1, "{c:?}");
}

#[test]
fn a_malformed_rule_is_skipped_and_the_stylesheet_continues() {
    // What an engine does. A stylesheet that stopped at the first bad rule would render
    // differently from the document beside it.
    let nodes = [node("p", None), node("b", Some(0))];
    let c = resolve_css("@ ; } b { color: blue } p { color: red }", &nodes, &[]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("red"));
    assert_eq!(c[1].get("color").map(String::as_str), Some("red"));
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

/// A [`Node`] that counts how often the matcher reads it.
struct Watched<'a> {
    node: &'a Node,
    reads: &'a Cell<usize>,
}

impl Watched<'_> {
    fn read(&self) -> &Node {
        self.reads.set(self.reads.get() + 1);
        self.node
    }
}

impl Element for Watched<'_> {
    fn tag(&self) -> &str {
        self.read().tag()
    }
    fn id(&self) -> Option<&str> {
        self.read().id()
    }
    fn classes(&self) -> &[String] {
        self.read().classes()
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.read().attribute(name)
    }
    fn parent(&self) -> Option<usize> {
        self.read().parent()
    }
}

#[test]
fn the_cascade_does_no_more_work_than_its_input_calls_for() {
    // R-9 doubts the cascade fits its share of NFR-41's 30 ms. This is not that measurement:
    // it is a tripwire for an order-of-magnitude regression, and it counts work rather than
    // reading a clock so that a busy machine cannot fail it.
    const RULES: usize = 400;
    const CLASSES: usize = 40;
    const GROUPS: usize = 200;

    // Ten rules name each class, so each span has candidates to order, and every third rule is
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
    let mut inline = vec![Some("font-family: Arial; color: #333".to_owned())];
    for group in 0..GROUPS {
        let at = nodes.len();
        nodes.push(with_class("div", &format!("c{}", group % CLASSES), Some(0)));
        nodes.push(node("p", Some(at)));
        nodes.push(node("span", Some(at + 1)));
        inline.extend([None, Some("text-align: left".to_owned()), None]);
    }
    let inline_bytes = inline.iter().flatten().map(String::len).sum::<usize>();
    let reads = Cell::new(0);
    let watched: Vec<Watched<'_>> = nodes
        .iter()
        .map(|node| Watched {
            node,
            reads: &reads,
        })
        .collect();

    let mut work = Vec::new();
    let sheet = Stylesheet::parse_tallied(&css, Viewport::default(), |w| work.push(w))
        .expect("within bounds");
    let computed = resolve_tallied(&sheet, &inline, &watched, Viewport::default(), |w| {
        work.push(w);
    });

    // The rules matched, so the counts below are not of nothing. For the second group's span the
    // last `!important` rule is 321, although 361 comes after it.
    let span = &computed[6];
    let value = |property: &str| span.get(property).map(String::as_str);
    assert_eq!(value("color"), Some("#112238"));
    assert_eq!(value("background-color"), Some("#fff"));
    assert_eq!(value("font-family"), Some("Arial"));
    assert_eq!(value("text-align"), Some("left"));

    // What the input calls for. A span is matched by ten rules of two declarations; its colour
    // sets one property and its background two. The style attributes hold two declarations on
    // the body and one on each paragraph.
    let styled = 2 + GROUPS;
    let candidates = GROUPS * 20 + styled;
    let called_for = [
        // No token is shorter than a byte.
        (Work::Token, css.len() + inline_bytes),
        (Work::Candidate, candidates),
        // A comparison sort of the 20 candidates a span has: 20 log2 20, rounded up.
        (Work::Order, candidates * 5),
        (Work::Set, GROUPS * 30 + styled),
        // Two properties reach the div and the paragraph, and three reach the span.
        (Work::Inherit, GROUPS * 7),
    ];
    let mut counted = vec![(
        "Element reads".to_owned(),
        reads.get(),
        // Each rule reads each element once for its subject, then up to seven more times to
        // walk from a span to the body.
        RULES * (nodes.len() + GROUPS * 7),
    )];
    for (kind, expected) in called_for {
        let done = work.iter().filter(|w| **w == kind).count();
        counted.push((format!("{kind:?}"), done, expected));
    }
    for (kind, done, expected) in counted {
        // Twice what is called for leaves room to change the code, and none for ten times.
        assert!(
            (1..=2 * expected).contains(&done),
            "the cascade did {done} units of {kind} where its input calls for about {expected}"
        );
    }
}
