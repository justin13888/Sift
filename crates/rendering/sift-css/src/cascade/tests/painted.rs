//! When text in one message is known to be shown as text in another is (D-157).

use super::*;
use crate::cascade::{Painted, painted};

/// What the last of a `p` in a `body`, both with `style` attributes, is shown in.
fn last(css: &str, body: &str, p: &str) -> Option<Painted> {
    let nodes = [node("body", None), node("p", Some(0))];
    let inline = [Some(body), Some(p)];
    let budget = &mut Budget::default();
    let sheet = Stylesheet::parse_to_compare([("", css)], Viewport::default(), budget);
    let sheet = sheet.expect("within bounds");
    let computed = resolve(&sheet, &inline, &nodes, budget).expect("within bounds");
    painted(&sheet, &nodes, &computed, false)?.pop()
}

fn is_same(a: [&str; 3], b: [&str; 3]) -> bool {
    let of = |[css, body, p]: [&str; 3]| last(css, body, p);
    let same = Option::zip(of(a), of(b)).is_some_and(|(a, b)| a.is_same(&b));
    let back = Option::zip(of(b), of(a)).is_some_and(|(b, a)| b.is_same(&a));
    assert_eq!(same, back, "{a:?} and {b:?}");
    same
}

#[test]
fn the_same_colours_are_the_same_wherever_they_come_from() {
    for (a, b) in [
        (["", "", ""], ["", "", ""]),
        (["p{color:#fff}", "", ""], ["", "", "color:white"]),
        (["body{color:#fff}", "", ""], ["", "", "color:#ffffff"]),
        (
            ["", "background:#000", ""],
            ["", "", "background-color:black"],
        ),
        // A colour that hides all that is under it hides an image too.
        (
            ["", "background:url(a.png)", "background:#000"],
            ["", "", "background:#000"],
        ),
        // What is not on this element, or is not of its colours.
        (["div:first-child{color:red}", "", ""], ["", "", ""]),
        (["p:first-child{margin:0}", "", ""], ["", "", ""]),
        // What is drawn where the tree has it.
        (
            ["i{position:fixed}", "", "position:relative;top:0"],
            ["", "transform:none", ""],
        ),
        // The same doubt, under the same condition.
        (
            ["@media (hover){p{color:red}}", "", ""],
            ["@media (hover){p{color:red}}i{color:red}", "", ""],
        ),
        (
            ["p:hover{color:red}", "", ""],
            ["p:hover{color:red}", "", ""],
        ),
        // A group for print is for no view.
        (["@media print{p{color:red}}", "", ""], ["", "", ""]),
    ] {
        assert!(is_same(a, b), "{a:?} and {b:?}");
    }
}

#[test]
fn what_differs_or_cannot_be_said_is_not_the_same() {
    for (a, b) in [
        (["p{color:#fff}", "", ""], ["", "", ""]),
        (["", "background:#000", ""], ["", "", ""]),
        (
            ["", "background:#000", "background:rgba(9,9,9,.5)"],
            ["", "background:#fff", "background:rgba(9,9,9,.5)"],
        ),
        // One that is not there, that is there otherwise, or that wins in one and not in the other.
        (["@media (hover){p{color:red}}", "", ""], ["", "", ""]),
        (
            ["@media (hover){p{color:red}}", "", ""],
            ["@media (pointer){p{color:red}}", "", ""],
        ),
        (
            ["@media (hover){p{color:red}}", "", ""],
            ["@media (hover){p{color:blue}}", "", ""],
        ),
        (
            ["p{color:#111}@media (hover){p{color:red}}", "", ""],
            ["@media (hover){p{color:red}}p{color:#111}", "", ""],
        ),
        (["p:hover{color:red}", "", ""], ["", "", ""]),
    ] {
        assert!(!is_same(a, b), "{a:?} and {b:?}");
    }
    // Not even to itself.
    for a in [
        ["", "", "color:var(--a)"],
        ["", "", "background:var(--a)"],
        ["", "", "background:url(a.png)"],
        ["", "background-image:linear-gradient(red,blue)", ""],
        ["", "", "-webkit-text-fill-color:red"],
        ["", "", "background:#fff text"],
        ["", "filter:invert(1)", ""],
        ["", "", "all:unset"],
        ["", "", "position:absolute"],
        ["", "transform:scale(2)", ""],
        ["p{position:relative;top:-40px}", "", ""],
        ["@media (hover){i{position:fixed}}", "", ""],
        ["i:first-child{position:fixed}", "", ""],
        ["", "color-scheme:dark", ""],
        ["p:first-child{color:red}", "", ""],
        ["p::first-line{color:red}", "", ""],
        ["@import 'a.css';", "", ""],
        ["@layer a{p{color:red}}", "", ""],
        ["p{b{color:red}}", "", ""],
        ["@media (hover){p{background:url(a.png)}}", "", ""],
    ] {
        assert!(!is_same(a, a), "{a:?}");
    }
}

#[test]
fn text_is_bare_where_nothing_is_painted_behind_it() {
    let is_bare = |css, body, p| last(css, body, p).expect("read").is_bare;
    assert!(is_bare("", "", "color:red"));
    assert!(is_bare("", "background:none", "background:rgba(0,0,0,0)"));
    assert!(!is_bare("", "background:#fff", ""));
    assert!(!is_bare("", "", "background:rgba(0,0,0,.1)"));
    assert!(!is_bare("", "background:url(a.png)", ""));
    assert!(!is_bare("@media (hover){p{background:#fff}}", "", ""));
}

#[test]
fn a_stylesheets_own_media_attribute_is_a_condition_on_all_of_it() {
    let nodes = [node("p", None)];
    let of = |sheets: &[(&str, &str)]| {
        let budget = &mut Budget::default();
        let sheets = sheets.iter().copied();
        let sheet = Stylesheet::parse_to_compare(sheets, Viewport::default(), budget);
        let sheet = sheet.expect("within bounds");
        let computed = resolve(&sheet, &[None::<&str>], &nodes, budget).expect("within bounds");
        painted(&sheet, &nodes, &computed, false).expect("read")[0]
    };
    let red = of(&[("", "p{color:red}")]);
    assert!(of(&[("screen", "p{color:red}")]).is_same(&red));
    // The first is left open, and that ends with it.
    assert!(of(&[("", "@media screen{"), ("", "p{color:red}")]).is_same(&red));
    assert!(!of(&[("print", "p{color:red}")]).is_same(&red));
    assert!(!of(&[("(hover)", "p{color:red}")]).is_same(&red));
    assert!(of(&[("print", "p{color:red}")]).is_same(&of(&[])));
}
