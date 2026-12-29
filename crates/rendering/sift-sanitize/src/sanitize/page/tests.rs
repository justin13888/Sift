use super::super::{Sanitized, check_parse_stability, sanitize};
use super::*;
use crate::audit::audit;

const WHOLE: Page = Page::Whole { has_ground: false };
const GROUNDED: Page = Page::Whole { has_ground: true };

/// Sanitize, and hold the output to what every output is held to.
fn clean(html: &str) -> Sanitized {
    let out = sanitize(html).expect("within bounds");
    assert_eq!(check_parse_stability(html), Ok(true), "{html}");
    assert!(audit(&out.html).is_empty(), "{html}: {}", out.html);
    assert!(!out.html.contains("e.test"), "{html}: {}", out.html);
    out
}

/// The start tag of the body that the output has, if it has one.
fn body_of(html: &str) -> String {
    let out = clean(html).html;
    let Some(start) = out.find("<body") else {
        return String::new();
    };
    let end = out[start..].find('>').expect("a tag");
    out[start..=start + end].to_owned()
}

#[test]
fn the_body_keeps_its_colours_and_nothing_else() {
    for (html, body) in [
        ("<body bgcolor='#fff'>x", "<body bgcolor=\"#fff\">"),
        (
            "<body bgcolor=red text=blue link=lime vlink=red alink=red class=a id=b onload=x() title=t>x",
            "<body bgcolor=\"red\" text=\"blue\" link=\"lime\">",
        ),
        (
            "<body style='margin:0;color:#111;background-color:#222;position:fixed;font-size:9px'>x",
            "<body style=\"color:#111;background-color:#222\">",
        ),
        (
            "<body style='background:#222 !important'>x",
            "<body style=\"background-color:#222 !important\">",
        ),
        (
            "<body bgcolor=red background=https://e.test/x.png>x",
            "<body bgcolor=\"red\">",
        ),
        // One that is not a page's colour is nothing to keep a body for.
        ("<body bgcolor=''>x", ""),
        ("<body bgcolor=transparent>x", ""),
        ("<body style='margin:0' class=a>x", ""),
        ("<p>x", ""),
    ] {
        assert_eq!(body_of(html), body, "{html}");
    }
}

#[test]
fn text_and_link_colours_are_kept_only_beside_a_ground() {
    for (html, body) in [
        ("<body text=white link=red>x", ""),
        (
            "<body text=white style='background-color:#000'>x",
            "<body text=\"white\" style=\"background-color:#000\">",
        ),
        // What is translucent is some ground, and the text was chosen for it.
        (
            "<body text=white style='background-color:rgba(0,0,0,.8)'>x",
            "<body text=\"white\" style=\"background-color:rgba(0,0,0,.8)\">",
        ),
        (
            "<html style='background:#000'><body text=white>x",
            "<body text=\"white\" style=\"background-color:#000\">",
        ),
        (
            "<style>body{background:#000}</style><body text=white>x",
            "<body text=\"white\">",
        ),
        (
            "<body text=white style='background:none'>x",
            "<body style=\"background-color:transparent\">",
        ),
    ] {
        assert_eq!(body_of(html), body, "{html}");
    }
    // The ground is known too late, or is not always there.
    for sheet in [
        "body{background:#000}",
        "@media (min-width:1px){body{background:#000}}",
    ] {
        let html = format!("<body text=white>x<style>{sheet}</style>");
        assert_eq!(clean(&html).page, Page::Partial, "{html}");
    }
}

#[test]
fn a_colour_of_html_goes_to_the_body_where_that_has_none() {
    for (html, body) in [
        (
            "<html style='background:#000;color:#fff'><body>x",
            "<body style=\"background-color:#000;color:#fff\">",
        ),
        (
            "<html style='background:#000;color:#fff'><body style='color:red'>x",
            "<body style=\"color:red;background-color:#000\">",
        ),
        (
            "<html style='background:#000;color:#fff'><body bgcolor=blue text=red>x",
            "<body bgcolor=\"blue\" text=\"red\">",
        ),
    ] {
        assert_eq!(body_of(html), body, "{html}");
    }
    // Over a ground that shows it, or a sheet's colour that it would outrank, it is not the same.
    for html in [
        "<html style='background:#000'><body style='background:rgba(1,1,1,.5)'>x",
        "<style>body{color:red}</style><html style='color:#fff'><body>x",
        "<style>*{color:red}</style><html style='color:#fff'><body>x",
    ] {
        assert_eq!(clean(html).page, Page::Partial, "{html}");
    }
}

#[test]
fn a_direction_is_inside_the_page_that_is_kept() {
    let out = clean("<html lang=he dir=rtl><body bgcolor=red>\n <p>x</p>");
    assert_eq!(
        out.html,
        "<body bgcolor=\"red\"><div dir=\"rtl\" lang=\"he\" id=\"sift-0\">\n \
         <p id=\"sift-1\">x</p></div></body>"
    );
}

#[test]
fn a_page_that_asked_for_an_image_loses_the_text_colours_chosen_for_it() {
    for html in [
        "<body background=https://e.test/x.png text=white style='color:#fff'>x",
        "<body style='background:url(https://e.test/x.png);color:#fff'>x",
        "<html style='background-image:url(https://e.test/x.png)'><body style='color:#fff'>x",
        "<style>body{background:url(https://e.test/x.png);color:#fff}</style><p>x",
        "<style>html{background:linear-gradient(#000,#111)}body{color:#fff}</style><p>x",
        "<style>:root{color:#fff!important}</style><body background=https://e.test/x.png>x",
    ] {
        let out = clean(html);
        assert_eq!(out.page, Page::Partial, "{html}");
        assert!(
            !out.html.contains("fff") && !out.html.contains("<body"),
            "{}",
            out.html
        );
    }
    // Only the page's. And a colour beside the image is a ground.
    let out = clean("<style>body{color:#fff}p{color:#eee}</style><body background=x><p>x");
    assert!(out.html.contains("p{color:#eee}"), "{}", out.html);
    let out = clean("<style>body{background:#000 url(x);color:#fff}</style><p>x");
    assert_eq!(out.page, GROUNDED);
    assert!(out.html.contains("body{background-color:#000;color:#fff}"));
}

#[test]
fn a_shorthand_leaves_its_colour_and_nothing_more() {
    let out = clean(
        "<style>p{background:url(https://e.test/x.png) #123 !important;color:#fff}</style>\
         <p style='background:none'>x</p><p style='background:bogus'>y</p>",
    );
    assert_eq!(
        out.html,
        "<style>p{background-color:#123 !important;color:#fff}</style>\
         <p style=\"background-color:transparent\" id=\"sift-0\">x</p><p id=\"sift-1\">y</p>"
    );
    assert_eq!(out.page, WHOLE);
    assert_eq!(out.removals.len(), 2, "{:?}", out.removals);
    // The colour is held to what any value is.
    for colour in [
        "rgb(expression(1),0,0)",
        "color-mix(in srgb,url(x),red)",
        "rgb(1vw,0,0)",
    ] {
        let out = clean(&format!("<p style='background:{colour}'>x"));
        assert!(!out.html.contains("background"), "{}", out.html);
    }
}

#[test]
fn a_rows_ground_is_kept_and_a_columns_is_not() {
    let out = clean("<table><thead bgcolor=red><tr bgcolor=blue><td>x</table>");
    assert!(
        out.html.contains("<thead bgcolor=\"red\"") && out.html.contains("<tr bgcolor=\"blue\"")
    );
    assert_eq!(out.page, WHOLE);
    let out = clean("<table><col bgcolor=red><tr bgcolor=blue><td>x</table>");
    assert!(!out.html.contains("bgcolor"), "{}", out.html);
}

#[test]
fn no_new_ground_is_kept_where_a_colour_of_the_senders_is_lost() {
    let page = "<body bgcolor=#000 style='background:#000'><table><tr bgcolor=#000><td style='background:#000'>x</table>";
    let partial = [
        // A rule for a name that an element has and does not keep.
        "<style>.a{color:#fff}</style><p class=a>x",
        "<style>.a td{color:#fff}</style><p class='b A'>x",
        "<style>#a{color:#fff}</style><p id=a>x",
        "<style>[data-x]{color:#fff}</style><p data-x>x",
        "<style>@media screen{.a{background:#000}}</style><p class=a>x",
        // A value that depends on something that goes, or an image that goes.
        "<style>p{color:var(--a)}</style>",
        "<p style='color:var(--a)'>x",
        "<p style='background:var(--a)'>x",
        "<p style='background:url(https://e.test/x)'>x",
        "<td><table background=https://e.test/x><tr><td>x</table>",
        "<p style='-webkit-text-fill-color:#fff'>x",
        "<p style='background-clip:text;color:transparent'>x",
        // An element that goes and its style with it, and a sheet that does.
        "<blink style='color:#fff'>x</blink>",
        "<style>p{color:red}/*<*/</style>",
        "<style>@layer a{p{color:#fff}}</style>",
        "<style>@import 'https://e.test/x.css';</style>",
        "<style media=print>p{color:#000}</style>",
        // The engine's own dark colours, which the message's rules for a dark system go with.
        "<meta name=color-scheme content='light dark'><style>@media(prefers-color-scheme:dark){p{color:#fff}}</style>",
    ];
    for loss in partial {
        let out = clean(&format!("{page}{loss}"));
        assert_eq!(out.page, Page::Partial, "{loss}: {}", out.html);
        assert!(!out.html.contains("#000\""), "{loss}: {}", out.html);
    }
    for whole in [
        "<p class=a id=b>x",
        "<style>.a{color:#fff}#c{color:#fff}</style><p class=b>x",
        "<style>.a{margin:0}</style><p class=a>x",
        "<style>@font-face{font-family:x;src:url(https://e.test/color)}</style>",
        "<style media=screen>p{color:#fff}</style>",
        "<p style='background:url(https://e.test/x) #111'>x",
        "<style>@media(prefers-color-scheme:dark){p{color:#fff}}</style>",
        "<meta name=color-scheme content='light dark'>",
        "<blink>x</blink>",
    ] {
        let out = clean(&format!("{page}{whole}"));
        assert_eq!(out.page, GROUNDED, "{whole}: {}", out.html);
        assert_eq!(out.html.matches("#000").count(), 4, "{whole}: {}", out.html);
    }
}

#[test]
fn a_selector_says_what_it_can_match() {
    let read = |prelude: &str| {
        let s = Selectors::read(prelude);
        (s.names.join(" "), s.is_page, s.is_only_page, s.may_be_body)
    };
    let expect = |names: &str, page, only, body| (names.to_owned(), page, only, body);
    for (prelude, expected) in [
        ("body", expect("", true, true, true)),
        ("HTML", expect("", true, true, false)),
        (":root", expect("", true, true, false)),
        ("html /**/ > body", expect("", true, false, true)),
        ("p, body", expect("", true, true, true)),
        ("body.a", expect(".a", true, false, true)),
        ("body p", expect("", false, false, false)),
        ("body .A #b", expect(".a #b", false, false, false)),
        ("*", expect("", false, false, true)),
        (":not(.a)", expect(".a", false, false, true)),
        ("[x] p , [ Y = 'body' ]", expect("[x", false, false, true)),
    ] {
        assert_eq!(read(prelude), expected, "{prelude}");
    }
}
