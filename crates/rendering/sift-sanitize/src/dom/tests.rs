//! The tree the builder makes, and what making it costs.

use super::*;
use html5ever::driver::ParseOpts;
use html5ever::parse_document;
use html5ever::tendril::TendrilSink;

pub(super) fn parse(html: &str) -> Dom {
    parse_document(Dom::default(), ParseOpts::default()).one(html)
}

fn serialized(dom: &Dom) -> String {
    let mut out = Vec::new();
    let handle: SerializableHandle = dom.document.clone().into();
    html5ever::serialize(
        &mut out,
        &handle,
        html5ever::serialize::SerializeOpts::default(),
    )
    .unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn builds_and_writes_back_a_document() {
    let dom = parse("<!doctype html><p>a<b>b</p>c");
    assert_eq!(
        serialized(&dom),
        "<!DOCTYPE html><html><head></head><body><p>a<b>b</b></p><b>c</b></body></html>"
    );
}

#[test]
fn foster_parenting_and_adoption_agency_place_nodes_as_the_spec_does() {
    // Foster parenting goes through `append_before_sibling` and `append_based_on_parent_node`;
    // misnested formatting through `reparent_children` and `remove_from_parent`.
    let dom = parse("<table>x<tr><td>y</td></tr></table><a>1<p>2</a>3</p>");
    assert_eq!(
        serialized(&dom),
        "<html><head></head><body>x<table><tbody><tr><td>y</td></tr></tbody></table>\
         <a>1</a><p><a>2</a>3</p></body></html>"
    );
}

#[test]
fn a_node_is_found_from_the_end_however_many_children_come_before_it() {
    // Counted rather than timed. 400 KB of the first took 3 s, comparing up to 100,000
    // children for each new one. The third moves a block for every misnested tag.
    for unit in ["<br>", "<table><b>", "<b><p>x</b></p>", "x<tr>"] {
        let html = format!("<table>{}", unit.repeat(4_000));
        let farthest = parse(&html).farthest.get();
        assert_eq!(farthest, 1, "{unit}");
    }
}

/// Short runs of tags, for a test to repeat until whatever grows with a document shows.
pub(super) fn generated_units(count: usize) -> impl Iterator<Item = String> {
    const NAMES: &[&str] = &[
        "a",
        "b",
        "i",
        "nobr",
        "p",
        "div",
        "li",
        "h1",
        "table",
        "tbody",
        "tr",
        "td",
        "caption",
        "colgroup",
        "select",
        "option",
        "template",
        "object",
        "form",
        "button",
        "svg",
        "foreignObject",
        "math",
        "mi",
        "body",
        "html",
        "frameset",
        "br",
        "hr",
    ];
    // A fixed sequence, so a failure is the same failure on every run.
    let mut seed: u64 = 0x5eed_0434;
    let mut below = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    (0..count).map(move |_| {
        (0..=below(10))
            .map(|_| {
                let name = NAMES[below(NAMES.len())];
                match below(8) {
                    0..=4 => format!("<{name}>"),
                    5 | 6 => format!("</{name}>"),
                    _ => "x<!---->".to_owned(),
                }
            })
            .collect()
    })
}

#[test]
fn no_generated_markup_puts_a_node_the_builder_asks_about_far_from_the_end() {
    let mut searched = 0;
    for unit in generated_units(3_000) {
        let farthest = parse(&unit.repeat(60)).farthest.get();
        assert!(farthest <= 1, "{farthest} children compared: {unit}");
        searched += usize::from(farthest > 0);
    }
    assert!(searched > 300, "{searched}");
}

#[test]
fn template_contents_are_held_apart_from_children() {
    let dom = parse("<template><p>t</p></template>");
    let html = dom.document.children.borrow()[0].clone();
    let head = html.children.borrow()[0].clone();
    let template = head.children.borrow()[0].clone();
    assert!(template.children.borrow().is_empty());
    let NodeData::Element {
        template_contents, ..
    } = &template.data
    else {
        panic!("not an element");
    };
    assert_eq!(
        template_contents
            .borrow()
            .as_ref()
            .map(|c| c.children.borrow().len()),
        Some(1)
    );
}

#[test]
fn a_repeated_body_tag_adds_only_the_attributes_the_first_lacks() {
    // A second `<body>` goes through `add_attrs_if_missing`: the first value of a name
    // stands, and a new name is appended after the existing ones.
    let dom = parse("<body a=1><body b=2 a=3>x");
    assert_eq!(
        serialized(&dom),
        r#"<html><head></head><body a="1" b="2">x</body></html>"#
    );
}

#[test]
fn repeated_root_tags_keep_the_first_value_and_the_order_names_arrived_in() {
    // Several repeats of both elements, interleaved, so each keeps names of its own: a
    // name one has is still new to the other, a name an earlier repeat added is not new
    // to a later one, and a name written twice in one tag is added once. The names arrive
    // out of alphabetical order, which is the order the set beneath holds them in.
    let dom = parse(
        "<html z=1><body y=1><html b=2 z=0><body c=2 c=0 y=0><html><body>\
         <html a=3 b=0 y=3><body b=3 c=0 a=3><html a=0><body a=0 z=4>x",
    );
    assert_eq!(
        serialized(&dom),
        r#"<html z="1" b="2" a="3" y="3"><head></head><body y="1" c="2" b="3" a="3" z="4">x</body></html>"#
    );
    assert!(dom.gathered.borrow().is_empty());
}

#[test]
fn a_repeated_root_tag_costs_its_own_attributes_not_every_one_before_it() {
    // Each tag carries one new name, so rebuilding the names on every repeat reads about
    // half a million of them. The count is exact, not a ceiling, so that a rebuild which
    // does not report its reads fails too. The last case alternates the two elements,
    // which remembering only the latest one would not survive.
    let repeats = 1_000;
    for elements in [&["body"][..], &["html"], &["html", "body"]] {
        let html: String = (0..=repeats)
            .flat_map(|i| elements.iter().map(move |e| format!("<{e} a{i}=1>")))
            .collect();
        let dom = parse(&html);
        // The first repeat reads the first tag's one name, and every repeat its own.
        assert_eq!(
            dom.names_read.get(),
            elements.len() * (1 + repeats),
            "{elements:?}"
        );
    }
}

#[test]
fn a_meta_content_ending_in_a_bare_charset_token_does_not_panic() {
    // The input the fuzz target minimized for the 0.39 tree builder (NFR-19).
    let dom = parse(r#"<meta http-equiv="Content-Type"content="charset">"#);
    assert!(serialized(&dom).contains("<meta"));
}

#[test]
fn releasing_a_parent_leaves_a_still_referenced_child_whole() {
    let dom = parse("<div><p><i>kept</i></p></div>");
    let body = dom.document.children.borrow()[0].children.borrow()[1].clone();
    let div = body.children.borrow()[0].clone();
    let p = div.children.borrow()[0].clone();
    drop(dom);
    drop(body);
    drop(div);
    assert_eq!(p.children.borrow().len(), 1);
    assert_eq!(p.children.borrow()[0].children.borrow().len(), 1);
}

#[test]
fn a_deep_tree_is_released_and_written_without_recursion() {
    // Deep enough that a recursive walk would exhaust a test thread's stack, shallow
    // enough that the tree builder's scope checks, quadratic in depth, stay quick.
    let depth = 20_000;
    let mut html = "<div>".repeat(depth);
    html.push('x');
    let dom = parse(&html);
    assert!(serialized(&dom).ends_with("</html>"));
    drop(dom);
}
