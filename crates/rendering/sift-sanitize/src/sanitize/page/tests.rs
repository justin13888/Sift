use super::super::{Sanitized, check_parse_stability, sanitize, sanitize_without_page};
use crate::audit::audit;

/// Sanitize, and hold the output to what every output is held to.
fn clean(html: &str) -> Sanitized {
    let out = sanitize(html).expect("within bounds");
    assert_eq!(check_parse_stability(html), Ok(true), "{html}");
    let without = sanitize_without_page(html).expect("within bounds");
    for out in [&out, &without] {
        assert!(audit(&out.html).is_empty(), "{html}: {}", out.html);
        assert!(!out.html.contains("e.test"), "{html}: {}", out.html);
    }
    // What says whether there is anything to ask about is never wrong the unsafe way.
    assert!(!without.has_new_colours, "{html}");
    assert!(
        out.has_new_colours || out.html == without.html,
        "{html}: {} and {}",
        out.html,
        without.html
    );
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
        // Whether the text can be read without the ground is for the whole message to say.
        (
            "<body text=white link=red>x",
            "<body text=\"white\" link=\"red\">",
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
fn a_shorthand_of_the_pages_leaves_its_colour_and_nothing_more() {
    let out = clean(
        "<style>body{background:url(https://e.test/x.png) #123 !important;color:#fff}</style>\
         <body style='background:none'>x",
    );
    assert_eq!(
        out.html,
        "<style>body{background-color:#123 !important;color:#fff}</style>\
         <body style=\"background-color:transparent\">x</body>"
    );
    assert_eq!(out.removals.len(), 1, "{:?}", out.removals);
    assert_eq!(body_of("<body style='background:bogus'>x"), "");
    // The colour is held to what any value is.
    for colour in [
        "rgb(expression(1),0,0)",
        "color-mix(in srgb,url(x),red)",
        "rgb(1vw,0,0)",
    ] {
        let out = clean(&format!("<body style='background:{colour}'>x"));
        assert!(!out.html.contains("background"), "{}", out.html);
    }
}

#[test]
fn only_a_rule_for_the_page_alone_has_its_shorthand_read() {
    let is_read = |selectors: &str| {
        let out = clean(&format!("<style>{selectors}{{background:#123}}</style>x"));
        assert_eq!(out.has_new_colours, out.html.contains("#123"));
        out.has_new_colours
    };
    for selectors in ["body", " HTML , Body", ":root", "html > body", "html body"] {
        assert!(is_read(selectors), "{selectors}");
    }
    for selectors in [
        "p",
        "body,p",
        "body p",
        "p body",
        "*",
        "body *",
        ".body",
        "body.a",
        "tbody",
        "body>p",
        "body:hover",
        "body,",
    ] {
        assert!(!is_read(selectors), "{selectors}");
    }
    assert!(clean("<style>@media all{body{background:#123}}</style>x").has_new_colours);
}

/// A box can be moved over text that has nothing to do with it, and the page cannot (D-157).
#[test]
fn no_box_has_a_ground_that_it_did_not_always_have() {
    let html = "<html style='color:#fff'><body bgcolor=#000 text=#fff style='background:#000'>\
                <style>p{background:#000;color:#eee}td{background-color:#111}</style>\
                <table><thead bgcolor=#000><tr bgcolor=#000><td style='background:#000;color:#ddd'>x\
                </table>";
    let whole = clean(html);
    assert!(whole.has_new_colours);
    assert_eq!(whole.html.matches("#000").count(), 2, "{}", whole.html);
    let out = sanitize_without_page(html).expect("bounded").html;
    assert!(!out.contains("#000") && !out.contains("<body"), "{out}");
    // The text's own colours stay, and what is a ground by its own name.
    for out in [&out, &whole.html] {
        assert!(out.contains("p{color:#eee}td{background-color:#111}"));
        assert!(out.contains("style=\"color:#ddd\""), "{out}");
    }
}
