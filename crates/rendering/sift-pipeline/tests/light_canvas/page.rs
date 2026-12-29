//! The page under a message: what an ordinary browser makes of `body` and `html` (D-157), and
//! white where the sanitizer had to drop one of the message's colours (D-155).

use super::*;
use sift_css::transform::transform_colour;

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
    // Nothing of the sender's outranks it (D-153). No `style` but the page's holds these.
    let body_tag = out.html.split("<body").nth(1).unwrap_or_default();
    let body_tag = body_tag.split('>').next().unwrap_or_default();
    assert!(!body_tag.contains('!'), "{}", out.html);
    out
}

/// The canvas of `body` with dark mode off, which is the first thing in the document.
fn light(body: &str) -> Canvas {
    let out = rendered(&html(body), false, false);
    assert!(out.html.starts_with(&out.canvas.stylesheet()));
    out.canvas
}

#[test]
fn the_page_is_bodys_ground_over_htmls_over_white() {
    for (body, ground) in [
        // #470's, and #473's.
        (
            "<style>html{background-color:#000}p{color:#fff}</style>",
            "#000",
        ),
        ("<style>html{background:#000;color:#fff}</style>", "#000"),
        (
            "<style>:root{background:#000}body{color:#fff}</style>",
            "#fff",
        ),
        ("<body bgcolor='#000000' text='#ffffff'>", "#000"),
        ("<body style='background:#000;color:#fff'>", "#000"),
        (
            "<body style='background:#000!important;color:#fff!important'>",
            "#000",
        ),
        ("<html style='background:#000;color:#fff'><body>", "#000"),
        // Ordinary mail on a pale grey.
        ("<body bgcolor=#f5f5f5>", "#f5f5f5"),
        (
            "<style>html{background-color:#f5f5f5}p{color:#222}</style>",
            "#f5f5f5",
        ),
        // `body` is over `html`.
        (
            "<style>html{background:#fff}body{background:#000;color:#fff}</style>",
            "#000",
        ),
        (
            "<style>html{background:#000}</style><body bgcolor=white>",
            "#fff",
        ),
        // One that paints little or nothing.
        ("<style>html{background:none}</style>", "#fff"),
        ("<style>html{background-color:initial}</style>", "#fff"),
        ("<style>html{background-color:inherit}</style>", "#fff"),
        (
            "<style>html{background-color:rgba(0,0,0,.2)}</style>",
            "#cccccc",
        ),
        ("<body style='background:rgba(0,0,0,.2)'>", "#cccccc"),
        (
            "<style>html{background:#000;color:#fff}body{background:rgba(255,255,255,.2)}</style>",
            "#333333",
        ),
        // One that is there under a condition Sift cannot evaluate is painted over.
        (
            "<style>@media (hover){html{background:#000}}</style>",
            "#fff",
        ),
    ] {
        assert_dark_page_from(&format!("{body}<p>x</p>"), ground);
        // Light, the view paints the same page from the same colours, over its own white.
        assert_eq!(light(&format!("{body}<p>x</p>")), Canvas::Light, "{body}");
    }
    let canvas = Canvas::Light.stylesheet();
    assert!(
        !canvas.contains("background"),
        "it is over the sender's: {canvas}"
    );
}

#[test]
fn a_page_that_lost_a_colour_is_made_from_bodys_ground_alone() {
    // Each has light text by a colour that does not survive, on a dark ground that would.
    for (body, ground) in [
        (
            "<style>html{background-color:#000}.a{color:#fff}</style><p class=a>x</p>",
            "#fff",
        ),
        (
            "<style>.a{color:#fff}</style><body bgcolor=#000><p class=a>x</p>",
            "#fff",
        ),
        (
            "<body style='background:url(x.png);color:#fff'><p>x</p>",
            "#fff",
        ),
        ("<body background=x.png text=white><p>x</p>", "#fff"),
        // What `body` always kept, it keeps.
        (
            "<style>body{background-color:#eee}.a{color:#fff}</style><p class=a>x</p>",
            "#eee",
        ),
    ] {
        assert_dark_page_from(body, ground);
        assert_eq!(light(body), Canvas::White, "{body}");
    }
    let canvas = Canvas::White.stylesheet();
    assert!(canvas.contains("html,body{background-color:#ffffff;color:#000000}"));
}

#[test]
fn a_dark_mode_of_the_senders_gets_a_browsers_page_where_they_always_give_one() {
    let dark = "@media (prefers-color-scheme:dark){p{color:#fff}}";
    for dark_mode in [false, true] {
        let canvas = |body: &str| {
            let body = format!("<style>{dark}</style>{body}");
            let out = rendered(&html(&body), dark_mode, false);
            assert!(!matches!(out.transform, TransformOutcome::Ran { .. }));
            out.canvas
        };
        assert_eq!(canvas("<p>x</p>"), Canvas::System);
        assert_eq!(canvas("<body bgcolor=white><p>x</p>"), Canvas::Light);
        // As it always was, where a colour is lost.
        let lost = "<style>.a{color:red}</style><body bgcolor=white><p class=a>x</p>";
        assert_eq!(canvas(lost), Canvas::System);
    }
}

#[test]
fn the_colours_of_a_row_and_of_a_link_are_darkened_like_any_other() {
    for body in [
        "<table><tr bgcolor=#ffffff><td style='color:#222'>x</td></tr></table>",
        "<table bgcolor=#eee><tbody bgcolor=white><tr><td>x</td></tr></tbody></table>",
        "<table><thead style='background:#fff'><tr><th>x</th></tr></thead></table>",
        "<body bgcolor=white link='#000080'><a href='https://e.test/'>x</a>",
        "<p style='background:#fff url(x.png) no-repeat'>x</p><p>y</p>",
    ] {
        assert_dark_and_legible(body);
    }
}

#[test]
fn a_dark_page_takes_no_ground_that_text_would_then_be_lost_on() {
    // The box has no height, so its text is outside it and over what is behind. As sent that text
    // is light on dark. Darkened for a box that goes dark, it would be on a page that goes light.
    let boxed =
        |ground: &str| format!("<div style='{ground}'><div style='float:left'>x</div></div>");
    for (before, ground) in [
        // The page is new to Sift, from each place it may be.
        (
            "<style>html{background-color:#222;color:#fff}</style>",
            "background-color:#fff",
        ),
        (
            "<body bgcolor=#222222 text=#ffffff>",
            "background-color:#fff",
        ),
        // The box is, on a page that is not, and in a box that is not.
        (
            "<style>body{background-color:#222;color:#fff}</style>",
            "background:#fff",
        ),
        (
            "<div style='background-color:#222;color:#fff'>",
            "background:#fff",
        ),
    ] {
        let body = format!("{before}{}<p>y</p>", boxed(ground));
        let out = rendered(&html(&body), true, false);
        assert!(
            matches!(out.transform, TransformOutcome::Ran { .. }),
            "{body}"
        );
        let plainer = sift_sanitize::sanitize::sanitize_without_page(&body).unwrap();
        assert_eq!(out.removals, plainer.removals, "{body}");
        assert!(!out.html.contains("<body"), "{}", out.html);
        // Light, it keeps every one of them.
        let removals = rendered(&html(&body), false, false).removals;
        assert_eq!(removals, sift_sanitize::sanitize(&body).unwrap().removals);
        assert_eq!(light(&body), Canvas::Light);
    }
    // A dark page or a dark button in an ordinary message is no reason for it.
    for body in [
        "<body bgcolor=#222222 text=#ffffff><p>x</p>",
        "<body bgcolor=#f4f4f4><table bgcolor=white><tr><td style='color:#333'>x</td></tr>\
         <tr><td><a style='background:#0b57d0;color:#fff' href='https://e.test/'>y</a></td></tr>",
    ] {
        assert!(
            rendered(&html(body), true, false).html.contains("<body"),
            "{body}"
        );
    }
}
