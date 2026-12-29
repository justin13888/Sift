//! The colours of attributes and the engine's own, which stand where no rule sets one (D-154).

use super::*;

fn attributed(tag: &str, attrs: &[(&str, &str)], parent: Option<usize>) -> Node {
    let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    Node {
        attrs: attrs.iter().map(owned).collect(),
        ..node(tag, parent)
    }
}

#[test]
fn an_attribute_gives_a_colour_by_htmls_rules() {
    // Each was read back from WebKit's computed style for `<font color>` on macOS 26.
    for (written, expected) in [
        ("#222222", Some("#222222")),
        (" #FFF\n", Some("#ffffff")),
        ("fff", Some("#0f0f0f")),
        ("Red", Some("#ff0000")),
        ("chucknorris", Some("#c00000")),
        ("#ff", Some("#0f0f00")),
        ("#ffff", Some("#ffff00")),
        ("#12345678", Some("#124578")),
        ("rgb(1,2,3)", Some("#001030")),
        ("windowtext", Some("#0d0e00")),
        ("#", Some("#000000")),
        ("  ", Some("#000000")),
        ("0000000001,0000000002,000000003", Some("#010230")),
        ("\u{1f600}1", Some("#000001")),
        ("", None),
        ("transparent", None),
        (" TRANSPARENT ", None),
    ] {
        let font = attributed("font", &[("color", written)], None);
        let c = resolve_css("", &[font], &[]);
        assert_eq!(c[0].get("color"), expected, "{written:?}");
        let cell = attributed("td", &[("bgcolor", written)], None);
        let c = resolve_css("", &[cell], &[]);
        assert_eq!(c[0].get("background-color"), expected, "{written:?}");
    }
}

#[test]
fn an_attribute_is_a_colour_only_on_the_elements_that_have_it() {
    for (tag, attribute, property) in COLOUR_ATTRIBUTES {
        let c = resolve_css("", &[attributed(tag, &[(attribute, "red")], None)], &[]);
        assert_eq!(c[0].get(property), Some("#ff0000"), "{tag}");
        assert_eq!(c[0].len(), 1, "{tag}");
    }
    for (tag, attribute) in [("p", "bgcolor"), ("p", "color"), ("td", "color")] {
        let c = resolve_css("", &[attributed(tag, &[(attribute, "red")], None)], &[]);
        assert!(c[0].is_empty(), "{tag} {attribute}");
    }
}

#[test]
fn any_declaration_outranks_an_attribute_and_an_attribute_an_inherited_colour() {
    let colour = |css: &str, style: Option<&str>| {
        let nodes = [
            node("p", None),
            attributed("font", &[("color", "red")], Some(0)),
            node("b", Some(1)),
        ];
        let inline = [Some("color:green".into()), style.map(str::to_owned), None];
        let c = resolve_css(css, &nodes, &inline);
        assert_eq!(c[1].get("color"), c[2].get("color"), "{css} {style:?}");
        c[1].get("color").map(str::to_owned)
    };
    for (css, style, expected) in [
        ("", None, "#ff0000"),
        ("font{color:bogus}", None, "#ff0000"),
        ("*{color:blue}", None, "blue"),
        ("", Some("color:blue"), "blue"),
        ("font{color:inherit}", None, "green"),
    ] {
        assert_eq!(colour(css, style).as_deref(), Some(expected), "{css}");
    }
}

#[test]
fn a_link_and_a_mark_have_the_engines_colours_unless_something_gives_them_others() {
    let nodes = [
        node("p", None),
        attributed("a", &[("href", "https://e.test/")], Some(0)),
        attributed("a", &[("name", "x")], Some(0)),
        node("mark", Some(0)),
        node("b", Some(3)),
    ];
    let c = resolve_css("p{color:green}", &nodes, &[]);
    let of = |at: usize| (c[at].get("color"), c[at].get("background-color"));
    assert_eq!(of(1), (Some("#0000ee"), None));
    assert_eq!(of(2), (Some("green"), None));
    assert_eq!(of(3), (Some("#000000"), Some("#ffff00")));
    assert_eq!(of(4), (Some("#000000"), None));
    assert!(!c[1].inherits_ink() && c[2].inherits_ink());
    assert!(c[1].is_plain_link() && !c[2].is_plain_link() && !c[3].is_plain_link());
    // The same blue from the sender is a colour of theirs.
    assert!(!resolve_css("a{color:#0000ee}", &nodes, &[])[1].is_plain_link());

    let c = resolve_css("*{color:red;background-color:blue}", &nodes, &[]);
    for style in &c {
        assert_eq!(style.get("color"), Some("red"));
        assert_eq!(style.get("background-color"), Some("blue"));
    }
}

#[test]
fn the_page_says_what_colour_a_link_is_where_nothing_else_does() {
    let of = |link: &str, css: &str| {
        let nodes = [
            attributed("body", &[("link", link)], None),
            attributed("a", &[("href", "/")], Some(0)),
            attributed("a", &[("name", "x")], Some(0)),
        ];
        let c = resolve_css(css, &nodes, &[]);
        assert!(c[0].is_empty() && (c[2].is_empty() || !css.is_empty()));
        (c[1].get("color").map(str::to_owned), c[1].is_plain_link())
    };
    assert_eq!(of("red", ""), (Some("#ff0000".into()), false));
    assert_eq!(of("red", "a{color:green}"), (Some("green".into()), false));
    // One that is no colour leaves the engine's.
    assert_eq!(of("", ""), (Some("#0000ee".into()), true));
}

#[test]
fn the_colour_of_an_attribute_costs_its_length() {
    let steps = |length: usize| {
        let mut budget = Budget::default();
        let font = attributed("font", &[("color", &"f".repeat(length))], None);
        let sheet = Stylesheet::default();
        resolve::<_, &str>(&sheet, &[], &[font], &mut budget).expect("small");
        budget.count(Work::Name)
    };
    assert_eq!(steps(100_000) - steps(0), 100_000);
}
