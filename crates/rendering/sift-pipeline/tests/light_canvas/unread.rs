//! The colours that no rule Sift can evaluate gives an element (D-154), and the page that `html` and
//! `body` make together (D-155).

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

#[test]
fn the_dark_page_is_made_from_what_html_and_body_show_together() {
    let page = |css: &str| {
        let out = legible_under(css);
        let Canvas::Dark { background, .. } = out.canvas else {
            panic!("{css}: {:?}", out.transform);
        };
        background
    };
    let of = |colour: &str| transform_colour(parse(colour).expect("a colour")).to_css();
    for (css, ground) in [
        // #470's, as reported.
        ("html{background-color:#000}p{color:#fff}", "#000"),
        ("html{background-color:#000;color:#fff}", "#000"),
        ("html{background-color:#000}body{color:#fff}", "#000"),
        ("body{background-color:#000;color:#fff}", "#000"),
        (
            "html{background-color:#fff}body{background-color:#000;color:#fff}",
            "#000",
        ),
        (
            "html{background-color:#000}body{background-color:#fff}",
            "#fff",
        ),
        // A fifth of black over white, and of white over black.
        ("html{background-color:rgba(0,0,0,.2)}", "#cccccc"),
        (
            "html{background-color:#000;color:#fff}body{background-color:rgba(255,255,255,.2)}",
            "#333333",
        ),
        // Nothing, or a colour Sift cannot name, is what lies beneath.
        (
            "html{background-color:#000;color:#fff}body{background-color:transparent}",
            "#000",
        ),
        ("html{background-color:var(--x)}", "#fff"),
        ("p{color:#222}", "#fff"),
        // An `html` that does not show on the light page is no part of this one.
        ("html{background-color:#000}", "#fff"),
        (
            "html{background-color:#000;color:#fff}body{background-color:var(--x)}",
            "#fff",
        ),
    ] {
        assert_eq!(page(css), of(ground), "{css}");
    }
}

/// Render `body` with dark mode off: the page it is given, and the contrast of its last element.
fn light(body: &str) -> (Canvas, f64) {
    let out = rendered(&html(body), false, false);
    let (ink, ground) = shown(&out);
    (out.canvas, contrast_ratio(ink, ground))
}

#[test]
fn an_html_that_would_make_text_unreadable_does_not_show_on_the_light_page() {
    // On each of these the text is legible with the page's white on `body`, and the sender's
    // `html` is of another colour. What they gave `body` is lost to the sanitizer in most (#473).
    for body in [
        // The two that were reported: 1.00 and 1.32 with `html` showing.
        "<style>html{background-color:#000}</style><body bgcolor='#ffffff'><p>x</p></body>",
        "<style>html{background-color:#222}</style>\
         <body style='background-color:#fff;color:#222'><p>x</p></body>",
        "<style>html{background-color:#000}body{background:#fff url(x.png)}</style><p>x</p>",
        "<style>html{background-color:#000}.b{background-color:#fff}</style><body class=b><p>x</p>",
        // Here it is the background of `html` that is lost, and its white text that is left.
        "<style>html{background:#000;color:#fff}</style><p>x</p>",
        "<style>html{color:#fff}</style><p>x</p>",
        "<style>html{background-color:#000}</style><p>x</p>",
        // One text of several, and one that Sift cannot be sure of.
        "<style>html{background-color:#000}b{color:#fff}</style><b>w</b><p>x</p>",
        "<style>html{background-color:#000}p{color:#fff}</style><p>w</p>\
         <a href='https://e.test/'>x</a>",
        "<style>html{background-color:#000}p{color:#fff}p:first-child{color:#000}</style>\
         <div><p style='color:#000'>x</p></div>",
    ] {
        let (canvas, ratio) = light(body);
        assert_eq!(canvas, Canvas::Light, "{body}");
        assert!(ratio >= contrast_threshold(false), "{body}: {ratio}");
        // Nor is the dark page made from it.
        let out = assert_dark_and_legible(body);
        let Canvas::Dark { background, .. } = &out.canvas else {
            panic!("{body}: {:?}", out.canvas);
        };
        let white = transform_colour(parse("#fff").expect("a colour"));
        assert_eq!(*background, white.to_css(), "{body}");
    }
}

#[test]
fn an_html_that_every_text_can_be_read_on_shows_on_the_light_page() {
    for css in [
        // #470's, whose text was white on Sift's white.
        "html{background-color:#000}p{color:#fff}",
        "html{background-color:#000;color:#fff}",
        "html{background-color:#000}body{color:#fff}",
        "html{background-color:#ffc}",
    ] {
        let (canvas, ratio) = light(&format!("<style>{css}</style><p>x</p>"));
        assert_eq!(canvas, Canvas::Html, "{css}");
        assert!(ratio >= contrast_threshold(false), "{css}: {ratio}");
    }
    // Text that is hard to read either way is no reason against it, where it is no harder.
    let faint = "<style>html{background-color:#000}p{color:#fff}b{color:#777}</style>";
    assert_eq!(light(&format!("{faint}<p><b>x</b>x</p>")).0, Canvas::Html);
    // Nor does it show where Sift cannot tell what applies, or what a colour is.
    for css in [
        "@media tty{p{color:#000}}",
        "p::first-line{color:#000}",
        "p:hover{color:#000}",
        "b{color:var(--x)}",
    ] {
        let css = format!("html{{background-color:#000}}p{{color:#fff}}{css}");
        let body = html(&format!("<style>{css}</style><p>x<b>x</b></p>"));
        assert_eq!(rendered(&body, false, false).canvas, Canvas::Light, "{css}");
    }
}

#[test]
fn a_message_too_costly_to_judge_keeps_the_light_page() {
    let list = "p,".repeat(1_000_000);
    let css = format!("html{{background-color:#000}}{list}p{{color:#fff}}");
    let body = html(&format!("<style>{css}</style><p>x</p>"));
    for dark in [false, true] {
        assert_eq!(rendered(&body, dark, false).canvas, Canvas::Light);
    }
}

/// Render a paragraph under `css` dark, and hold it legible on the page it is given.
fn legible_under(css: &str) -> Rendered {
    let out = rendered(&html(&format!("<style>{css}</style><p>x</p>")), true, false);
    let (ink, ground) = shown(&out);
    let ratio = contrast_ratio(ink, ground);
    assert!(
        ratio >= contrast_threshold(false),
        "{css}: {ratio}: {}",
        out.html
    );
    out
}
