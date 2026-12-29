//! The colours that no rule Sift can evaluate gives an element (D-154), and the page under
//! an `html` that has a background (D-155).

use super::*;
use sift_css::cascade::COLOUR_ATTRIBUTES;
use sift_css::transform::transform_colour;
use sift_sanitize::allowlist;

#[test]
fn every_colour_attribute_the_sanitizer_admits_is_read_by_the_cascade() {
    // Those that hold no colour, and `style`, which is read as declarations. One that is in
    // neither list has to be put in one before it is admitted.
    const NOT_COLOURS: &[&str] = &[
        "abbr",
        "align",
        "alt",
        "border",
        "cellpadding",
        "cellspacing",
        "cite",
        "colspan",
        "datetime",
        "dir",
        "face",
        "headers",
        "height",
        "href",
        "lang",
        "loading",
        "media",
        "name",
        "rel",
        "reversed",
        "rowspan",
        "scope",
        "size",
        "span",
        "src",
        "srcset",
        "start",
        "style",
        "summary",
        "title",
        "type",
        "valign",
        "value",
        "width",
    ];
    let of_one = allowlist::ELEMENT_ATTRIBUTES
        .iter()
        .flat_map(|(tag, names)| names.iter().map(move |name| (*tag, *name)));
    let of_all = allowlist::GLOBAL_ATTRIBUTES.iter().map(|name| ("*", *name));
    for (tag, name) in of_one.chain(of_all) {
        let read = COLOUR_ATTRIBUTES
            .iter()
            .any(|(on, attribute, _)| (*on, *attribute) == (tag, name));
        assert!(read != NOT_COLOURS.contains(&name), "{tag}@{name}");
    }
    for (tag, name, _) in COLOUR_ATTRIBUTES {
        assert!(allowlist::attribute_allowed(tag, name), "{tag}@{name}");
    }
}

#[test]
fn a_colour_of_an_attribute_or_of_the_engine_is_darkened_like_any_other() {
    let cell = |attributes: &str| format!("<table><tr><td {attributes}>x</td></tr></table>");
    for body in [
        // #467's, as reported.
        cell("bgcolor='#ffffff'"),
        cell("bgcolor='#ffffff' style='color:#222'"),
        "<font color='#222222'>x</font>".into(),
        cell("bgcolor=ffffff"),
        "<table bgcolor=white><tr><th>x</th></tr></table>".into(),
        "<table bgcolor=white><tr><th bgcolor=#eee><font color=black>x</font>".into(),
        // A `mark` in text of any colour, and a link on any ground.
        "<p style='color:#222'><mark>x</mark></p>".into(),
        "<mark>x</mark>".into(),
        cell("bgcolor='#ffffff'").replace("x", "<a href='https://e.test/'>x</a>"),
        "<p style='color:#222'><a href='https://e.test/'>x</a></p>".into(),
    ] {
        assert_dark_and_legible(&body);
    }
    // One that gives no colour paints nothing, and gets nothing written.
    let out = assert_dark_and_legible(&cell("bgcolor=transparent"));
    assert_eq!(out.transform, TransformOutcome::Ran { overrides: 0 });
}

#[test]
fn a_link_nobody_coloured_keeps_the_engines_dark_colour_where_that_reads_well() {
    let link = "<a href='https://e.test/'>x</a>";
    let cell = |ground: &str| {
        let row = format!("<tr><td bgcolor='{ground}'>{link}</td></tr>");
        (format!("<table>{row}</table>"), "sift-4")
    };
    let ink = |(body, handle): &(String, &str)| {
        let out = rendered(&html(body), true, false);
        assert!(matches!(out.transform, TransformOutcome::Ran { .. }));
        let (ink, ground) = shown(&out);
        assert!(contrast_ratio(ink, ground) >= contrast_threshold(false));
        override_for(&out, handle, "color").map(str::to_owned)
    };
    for message in [
        (link.to_owned(), "sift-0"),
        (format!("<p style='color:#222'>{link}</p>"), "sift-1"),
        cell("#ffffff"),
    ] {
        assert_eq!(ink(&message).as_deref(), Some("#9e9eff"), "{message:?}");
    }
    // It does not on a ground that is still light, and is repaired there. A sender's own blue is
    // darkened like any other colour.
    let own = "<a href='https://e.test/' style='color:#0000ee'>x</a>".to_owned();
    for message in [cell("#222222"), (own, "sift-0")] {
        let ink = ink(&message);
        assert!(ink.is_some() && ink.as_deref() != Some("#9e9eff"));
    }
}

#[test]
fn a_colour_behind_a_selector_sift_cannot_evaluate_is_overridden() {
    // The override outranks every rule of the sender's (D-153), so what is asked is that there
    // is one, with a legible colour, on each element the rule could match.
    let overridden = |css: &str, body: &str, handle: &str| {
        let body = format!("<style>{css}</style>{body}");
        let out = assert_dark_and_legible(&body);
        for (property, set) in [("color", "{color"), ("background-color", "background")] {
            let written = override_for(&out, handle, property);
            assert_eq!(written.is_some(), css.contains(set), "{body}: {}", out.html);
        }
        out
    };
    // The first two are #466's.
    overridden("p:first-child{color:#222}", "<div><p>x</p></div>", "sift-1");
    let link = "<a href='https://e.test/'>x</a>";
    overridden("a:link{color:#222}", link, "sift-0");
    overridden("p+p{color:#222!important}", "<p>w</p><p>x</p>", "sift-1");
    overridden(":root p{color:#222}", "<p>x</p>", "sift-0");
    overridden("p:not(.a){background-color:#fff}", "<p>x</p>", "sift-0");
    overridden("p:not(.a){color:var(--x)}", "<p>x</p>", "sift-0");
    // Text that only inherits keeps the ink it inherits, and transparent text stays hidden.
    let out = overridden(
        "b:first-child{color:#222}",
        "<p style='color:#800000'><b>x</b></p>",
        "sift-1",
    );
    let written = |handle| override_for(&out, handle, "color");
    assert_eq!(written("sift-1"), written("sift-0"));
    let hidden = "<style>p:hover{color:#222}</style><p style='color:transparent'>x</p>";
    let out = rendered(&html(hidden), true, false);
    let written = override_for(&out, "sift-0", "color").and_then(parse);
    assert_eq!(written.map(|ink| ink.a), Some(0.0), "{}", out.html);
    // Where nothing could be legible the message is light, as without the rule.
    let grey = "<style>p:hover{color:#fff}p{background-color:#555}</style><p>x</p>";
    let out = rendered(&html(grey), true, false);
    assert_eq!(out.canvas, Canvas::Light);
}

#[test]
fn a_rule_in_a_group_sift_cannot_evaluate_leaves_no_text_to_a_guess() {
    // The first three are #475's, and apply. The rest may or may not, so an override is written.
    for (group, applies) in [
        ("@media not print", true),
        ("@media print,(min-width:1px)", true),
        ("@media not all and (max-width:400px)", true),
        ("@media (min-resolution:1dpi)", false),
        ("@media not speech", false),
        ("@media (width>=1px)", false),
        ("@supports (color:red)", false),
        ("@supports not (x:y)", false),
        ("@media (min-resolution:1dpi){@supports (color:red)", false),
    ] {
        let close = "}".repeat(group.matches('{').count());
        for set in ["color:#222", "background-color:#fff!important"] {
            let body = format!("<style>{group}{{p{{{set}}}}}{close}</style><p>x</p>");
            let out = assert_dark_and_legible(&body);
            let (property, _) = set.split_once(':').expect("a declaration");
            let written = override_for(&out, "sift-0", property);
            assert!(written.is_some(), "{body}: {}", out.html);
            // What is not known to apply gives no colour, only an override of what was there.
            if !applies {
                let Canvas::Dark { foreground, .. } = &out.canvas else {
                    unreachable!("asserted above");
                };
                let without = if property == "color" {
                    foreground
                } else {
                    "transparent"
                };
                assert_eq!(written, Some(without), "{body}");
            }
        }
    }
    // One that never applies is nothing to the message.
    let out = assert_dark_and_legible("<style>@media print{p{color:#222}}</style><p>x</p>");
    assert_eq!(out.transform, TransformOutcome::Ran { overrides: 0 });
}

#[test]
fn a_part_of_an_element_loses_the_senders_colours() {
    // The third of #466's, and the other parts that text is found in. The ink of the element is
    // what the part then has, which is what is checked.
    for (selector, part) in [
        ("p::first-line", "::first-line"),
        ("p:first-letter", "::first-letter"),
        ("p:first-child::marker", "::marker"),
        ("q::before", "::before"),
    ] {
        let css = format!("{selector}{{color:#222!important}}");
        let out = assert_dark_and_legible(&format!("<style>{css}</style><p>x</p>"));
        let rule = format!(
            "<style>@layer sift{{{part}{{color:revert !important;\
             background-color:revert !important}}}}</style>"
        );
        assert!(out.html.ends_with(&rule), "{}", out.html);
        // Light, the sender's own stands.
        let light = rendered(
            &html(&format!("<style>{css}</style><p>x</p>")),
            false,
            false,
        );
        assert!(light.html.contains(&css) && !light.html.contains("revert"));
    }
    let selection = "<style>p::selection{color:#222;background-color:#060606}</style><p>x</p>";
    let out = assert_dark_and_legible(selection);
    let system =
        "::selection{color:HighlightText !important;background-color:Highlight !important}";
    assert!(out.html.contains(system), "{}", out.html);

    let unnamed = "<style>p::part(x){color:#222}</style><p>x</p>";
    let out = rendered(&html(unnamed), true, false);
    assert_eq!(out.transform, TransformOutcome::Withheld { unrepaired: 1 });
}

/// Render `body` dark on a page made from `ground`, and hold its last element's text legible there.
fn assert_dark_page_from(body: &str, ground: &str) -> Rendered {
    let out = rendered(&html(body), true, false);
    let Canvas::Dark { background, .. } = &out.canvas else {
        panic!("{body}: {:?}", out.transform);
    };
    let ground = transform_colour(parse(ground).expect("a colour"));
    assert_eq!(*background, ground.to_css(), "{body}");
    let (ink, shown_on) = shown(&out);
    let ratio = contrast_ratio(ink, shown_on);
    assert!(ratio >= contrast_threshold(false), "{body}: {ratio}");
    assert_light_is_white(body);
    out
}

#[test]
fn the_dark_page_is_made_from_bodys_background_whatever_html_has() {
    for (css, ground) in [
        // #470's, as reported, and the same page with its text coloured higher up.
        ("html{background-color:#000}p{color:#fff}", "#fff"),
        ("html{background-color:#000;color:#fff}", "#fff"),
        ("html{background-color:#000}body{color:#fff}", "#fff"),
        // Ordinary mail on a pale grey.
        ("html{background-color:#f5f5f5}", "#fff"),
        ("html{background-color:#f5f5f5}p{color:#222}", "#fff"),
        // One that paints little or nothing, or that Sift cannot name or be sure of.
        ("html{background-color:transparent}", "#fff"),
        ("html{background-color:initial}", "#fff"),
        ("html{background-color:inherit}", "#fff"),
        ("html{background-color:unset}", "#fff"),
        ("html{background-color:rgba(0,0,0,.05)}", "#fff"),
        ("html{background-color:var(--x)}p{color:#fff}", "#fff"),
        (":root{background-color:#000}p{color:#fff}", "#fff"),
        (
            "html{background-color:#000}p{color:#fff}@media tty{p{color:#000}}",
            "#fff",
        ),
        // `body` has one.
        ("body{background-color:#000;color:#fff}", "#000"),
        (
            "html{background-color:#fff}body{background-color:#000;color:#fff}",
            "#000",
        ),
        (
            "html{background-color:#000}body{background-color:#fff}p{color:#fff}",
            "#fff",
        ),
        // A fifth of black over white, and of white over it.
        ("body{background-color:rgba(0,0,0,.2)}", "#cccccc"),
        (
            "html{background-color:#000;color:#fff}body{background-color:rgba(255,255,255,.2)}",
            "#fff",
        ),
        // Or has none that Sift can name.
        (
            "html{background-color:#000;color:#fff}body{background-color:var(--x)}",
            "#fff",
        ),
    ] {
        assert_dark_page_from(&format!("<style>{css}</style><p>x</p>"), ground);
    }
}

#[test]
fn text_whose_white_ground_is_lost_or_does_not_cover_it_stays_readable_over_a_dark_html() {
    for (of_html, body) in [
        // `body` was white, and the sanitizer drops that (#473).
        ("#000", "<body bgcolor='#ffffff'><p>x</p></body>"),
        (
            "#222",
            "<body style='background-color:#fff;color:#222'><p>x</p></body>",
        ),
        // The box of what is behind the text in the tree does not cover it.
        (
            "#222",
            "<span style='background-color:#fff'><div>x</div></span>",
        ),
        (
            "#222",
            "<p>x</p><div style='background-color:#fff'><div style='float:left'>x</div></div>",
        ),
        (
            "#222",
            "<div style='background-color:#fff;width:300px'>\
             <table width=600><tr><td>x</td></tr></table></div>",
        ),
    ] {
        let body = format!("<style>html{{background-color:{of_html}}}</style>{body}");
        let out = assert_dark_page_from(&body, "#fff");
        // The white behind it is made the colour of the page, so it reads the same off the box.
        let Canvas::Dark { background, .. } = &out.canvas else {
            unreachable!("asserted above");
        };
        let (_, shown_on) = shown(&out);
        assert_eq!(shown_on.to_css(), *background, "{body}");
    }
}

/// With dark mode off, `body` renders on a page that is white on `body` as well as `html`, so
/// nothing a sender gave `html` is behind their text.
fn assert_light_is_white(body: &str) {
    let out = rendered(&html(body), false, false);
    let page = "<style>:root{color-scheme:light}\
                html,body{background-color:#ffffff;color:#000000}</style>";
    assert_eq!(out.canvas, Canvas::Light, "{body}");
    assert!(out.html.starts_with(page), "{body}: {}", out.html);
}
