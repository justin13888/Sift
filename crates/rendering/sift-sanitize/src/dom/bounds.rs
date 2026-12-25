//! L-6, L-7 and L-53 as the tree is built, against the finished tree measured afterwards.

use super::tests::{generated_units, parse};
use super::*;

/// Every node of the tree with its real depth, template contents included.
fn measured(dom: &Dom) -> Vec<(Handle, u64)> {
    let mut found = vec![(dom.document.clone(), 0)];
    let mut next = 0;
    while next < found.len() {
        let (node, depth) = found[next].clone();
        found.extend(
            node.children
                .borrow()
                .iter()
                .map(|c| (c.clone(), depth + 1)),
        );
        if let NodeData::Element {
            template_contents, ..
        } = &node.data
        {
            found.extend(
                template_contents
                    .borrow()
                    .iter()
                    .map(|c| (c.clone(), depth + 1)),
            );
        }
        next += 1;
    }
    found
}

#[test]
fn the_recorded_depth_is_never_less_than_the_real_one() {
    // The first two move blocks through formatting that is copied before it is attached.
    let written = ["<b><i><u><p>x</b></p>", "<a><b><div>x</a>", "<template><p>"].map(String::from);
    let (mut refused, mut accepted) = (0, 0);
    for unit in generated_units(1_500).chain(written) {
        let dom = parse(&unit.repeat(120));
        let nodes = measured(&dom);
        let deepest = nodes.iter().map(|(_, depth)| *depth).max().unwrap_or(0);
        match dom.within_bounds() {
            Ok(()) => {
                assert!(deepest <= L6_DOM_DEPTH, "missed {deepest} levels of {unit}");
                for (node, depth) in &nodes {
                    assert!(node.depth.get() >= *depth, "{node:?} in {unit}");
                }
                accepted += 1;
            }
            Err(e) => {
                assert_eq!(e, SanitizeError::TooDeep, "{unit}");
                refused += 1;
            }
        }
        // A `frameset` is the one thing that takes nodes out of the tree.
        if !unit.contains("<frameset>") {
            assert_eq!(dom.nodes.get(), nodes.len() as u64, "{unit}");
        }
    }
    assert!(refused > 50 && accepted > 500, "{refused} {accepted}");
}

#[test]
fn a_block_moved_nearer_the_root_is_not_refused_for_where_it_was() {
    // The `</b>` lifts 100 nested blocks out of 400 spans, to a depth of about 100. The 300
    // that follow are inside L-6 where they are, and past it where they were recorded.
    let html = format!(
        "<b>{}{}</b>{}x",
        "<span>".repeat(400),
        "<div>".repeat(100),
        "<div>".repeat(300)
    );
    let dom = parse(&html);
    let deepest = measured(&dom).iter().map(|(_, depth)| *depth).max();
    assert!(deepest.is_some_and(|d| (400..=L6_DOM_DEPTH).contains(&d)));
    assert_eq!(dom.within_bounds(), Ok(()));
}

#[test]
fn each_bound_admits_exactly_its_own_number() {
    // Below `html` and `body`, with one text node inside the innermost element.
    let deep = |n: u64| parse(&format!("{}x", "<div>".repeat(n as usize - 3)));
    assert_eq!(deep(L6_DOM_DEPTH).within_bounds(), Ok(()));
    assert_eq!(
        deep(L6_DOM_DEPTH + 1).within_bounds(),
        Err(SanitizeError::TooDeep)
    );

    // Beside the document, `html`, `head` and `body`.
    let wide = |n: u64| parse(&format!("<body>{}", "<br>".repeat(n as usize - 4)));
    assert_eq!(wide(L7_DOM_NODES).within_bounds(), Ok(()));
    assert_eq!(
        wide(L7_DOM_NODES + 1).within_bounds(),
        Err(SanitizeError::TooManyNodes)
    );

    let one = size_of::<Attribute>() as u64;
    let held = |n: u64| parse(&format!("<p title={}>", "x".repeat((n - one) as usize)));
    assert_eq!(held(L53_ATTRIBUTE_BYTES).within_bounds(), Ok(()));
    assert_eq!(
        held(L53_ATTRIBUTE_BYTES + 1).within_bounds(),
        Err(SanitizeError::TooManyAttributes)
    );
}
