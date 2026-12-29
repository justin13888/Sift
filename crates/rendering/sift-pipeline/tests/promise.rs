//! D-157's promise: keeping more of a sender's grounds makes no text unreadable that could be read
//! without them, unless it could not be read as it was sent.
//!
//! Every message is shown to a small engine of the test's own, three times: as it was sent, as it
//! is shown, and as it would be with none of the grounds in question.

use sift_block::origin::Origin;
use sift_broker::broker::Broker;
use sift_css::colour::{Rgb, contrast_ratio};
use sift_pipeline::{Canvas, Context, Rendered, Selected, TransformOutcome, render};
use sift_sanitize::sanitize::sanitize_without_page;

#[path = "promise/engine.rs"]
mod engine;
use engine::{Glyph, View, glyphs};

fn rendered(body: &str, dark: bool) -> Rendered {
    let selected = Selected {
        html: Some(body.to_owned()),
        ..Selected::default()
    };
    let mut context = Context {
        origin: Origin::Null,
        blocker: None,
        dark,
        increased_contrast: false,
        broker: &mut Broker::new(),
    };
    render(&selected, &mut context).expect("within bounds")
}

/// `body` with no ground that needs the rest of the message's colours, on the page of such a one.
fn plain(body: &str) -> String {
    let html = sanitize_without_page(body).expect("within bounds").html;
    let canvas = match html.contains("prefers-color-scheme:dark") {
        true => Canvas::System,
        false => Canvas::White,
    };
    canvas.stylesheet() + &html
}

const VIEWS: [View; 4] = [
    View {
        unknown: false,
        dark: false,
    },
    View {
        unknown: true,
        dark: false,
    },
    View {
        unknown: false,
        dark: true,
    },
    View {
        unknown: true,
        dark: true,
    },
];

fn reads(glyph: &Glyph) -> bool {
    contrast_ratio(glyph.ink, glyph.ground) >= 4.499
}

fn is_near(a: Rgb, b: Rgb) -> bool {
    [a.r - b.r, a.g - b.g, a.b - b.b]
        .iter()
        .all(|d| d.abs() < 0.01)
}

/// Hold `body` to the promise, and say whether it is shown with its grounds.
fn keeps_the_promise(body: &str) -> bool {
    let without = plain(body);
    let light = rendered(body, false);
    // The page beneath it may be another, where there is no ground to have a question about.
    let is_plain = light.html.strip_prefix(&light.canvas.stylesheet())
        == without.split_once("</style>").map(|(_, html)| html);
    // Only these say anything of a dark system.
    let views = match body.contains("prefers-color-scheme") {
        true => &VIEWS[..],
        false => &VIEWS[..2],
    };
    // A stylesheet from elsewhere may give any colour, so with one no ground is kept.
    let other = format!("{body}<style>@import 'a.css';</style>");
    assert_eq!(rendered(&other, false).html, without, "{body}");
    let dark = [rendered(body, true), rendered(&other, true)];
    for (out, without) in [(&light, &without), (&dark[0], &dark[1].html)] {
        for &view in views {
            let (sent, shown) = (glyphs(body, view), glyphs(&out.html, view));
            let without = glyphs(without, view);
            let text = |glyphs: &[Glyph]| glyphs.iter().map(|g| g.text).collect::<String>();
            assert_eq!(text(&sent), text(&shown), "{body}");
            for (at, shown) in shown.iter().enumerate() {
                let could_be_read = reads(&sent[at]) && reads(&without[at]);
                assert!(
                    reads(shown) || !could_be_read,
                    "{body}\nin {view:?} is {:?}, {shown:?}: {}",
                    out.transform,
                    out.html
                );
                // As sent, or as it would be without. Never a third thing.
                if !matches!(out.transform, TransformOutcome::Ran { .. }) {
                    let is_as_sent =
                        is_near(sent[at].ink, shown.ink) && is_near(sent[at].ground, shown.ground);
                    assert!(is_plain || is_as_sent, "{body}\nin {view:?}: {}", out.html);
                }
            }
        }
    }
    !is_plain
}

#[test]
fn every_message_that_was_reported_keeps_it() {
    let on_black = [
        "<style>nobr{color:#fff}</style><nobr>x</nobr>",
        "<style>dfn{color:#fff}</style><dfn>x</dfn>",
        "<style>acronym{color:#fff}</style><acronym>x</acronym>",
        "<style>dir{color:#fff}</style><dir>x</dir>",
        "<style>o\\:p{color:#fff}</style><o:p>x</o:p>",
        "<style>nobr span{color:#fff}</style><nobr><span>x</span></nobr>",
        "<style>:root{--w:#fff}p[align]{color:var(--w)}</style><p align=left>x</p>",
        "<style>:root{--w:#fff}h1,.t{color:var(--w)}</style><h1>x</h1>",
    ];
    let mut messages: Vec<String> = on_black
        .iter()
        .map(|rest| format!("<body bgcolor=#000000>{rest}"))
        .collect();
    let black_box = "<table bgcolor=#000000><tr><td>x</td></tr></table>";
    // A page's text colour, chosen for an image, in a box that is as dark.
    for (page, sheet) in [
        ("", "body{background:url(stars.png);color:#fff}"),
        ("", "body{background:linear-gradient(#000,#111);color:#fff}"),
        ("background=stars.png", "body{color:#fff}"),
    ] {
        for after in ["", "<p>y"] {
            let body = format!("<body {page}><style>{sheet}</style>{black_box}{after}");
            keeps_the_promise(&body);
            assert!(reads(&glyphs(&rendered(&body, false).html, VIEWS[0])[0]));
        }
        let td = format!("<style>{sheet}td{{background-color:#000}}</style>");
        keeps_the_promise(&format!(
            "<body {page}>{td}<table><tr><td>x</td></tr></table>"
        ));
    }
    messages.extend([
        // A box that the sender drew behind text elsewhere, and that is no longer there.
        "<body bgcolor=#000000><div style='position:absolute;top:0;height:99px;width:99px;\
         background-color:#fff'></div><p style='position:relative'>x</p>"
            .to_owned(),
        // Sift's own changes to the tree.
        "<html lang=en><body bgcolor=#000000><style>body>table{color:#fff}</style>\
         <table><tr><td>x</td></tr></table>"
            .to_owned(),
        // The page's text colour with no ground beside it.
        "<body style='color:#fff'><p>x</p>".to_owned(),
        "<html style='color:#fff'><p>x</p>".to_owned(),
        "<body text=white><p>x</p>".to_owned(),
    ]);
    for first in ["p:first-child", "p:only-child", "body>p:nth-child(1)"] {
        messages.push(format!(
            "<html><head><style>{first}{{color:#fff}}</style></head>\
             <body bgcolor=#000000><p>x</p></body></html>"
        ));
    }
    for message in &messages {
        assert!(!keeps_the_promise(message), "{message}");
    }

    // A condition that Sift cannot evaluate, over a box that the text is not in.
    for page in ["#4a4a4a", "#333333", "#222222"] {
        for group in ["@media (min-width:20em)", "@supports (color:red)"] {
            let body = format!(
                "<body bgcolor={page}><style>{group}{{span{{color:#fff}}}}</style>\
                 <div style='background-color:#fff'><span style='float:left'>x</span></div>"
            );
            keeps_the_promise(&body);
        }
    }
}

/// Where the page gets its colours, as what is on `html`, on `body`, and in a sheet.
const PAGES: &[[&str; 3]] = &[
    ["", "", ""],
    ["", "bgcolor=#000000", ""],
    ["", "bgcolor=#000000 text=#ffffff", ""],
    ["", "style='background:#000;color:#fff'", ""],
    ["style='background:#000;color:#fff'", "", ""],
    ["", "", "body{background:#000;color:#fff}"],
    ["", "", ":root{background-color:#000}"],
    ["", "", "html{background:#000}body{color:#fff}"],
    ["", "", "body{background:url(a.png);color:#fff}"],
    ["", "background=a.png text=#ffffff", ""],
    ["", "style='color:#fff'", ""],
    ["", "text=#ffffff", ""],
    ["", "bgcolor=#4a4a4a", ""],
    ["lang=en", "bgcolor=#000000", ""],
    ["", "class=t bgcolor=#ffffff", ""],
];

/// What the text is in: what is before it, what is after, and a sheet. `INK` is where the element
/// that the text's own colour is for says so.
const BOXES: &[[&str; 3]] = &[
    ["", "", ""],
    ["<table bgcolor=#000000><tr><td>", "</table>", ""],
    ["<table><tr bgcolor=#000000><td>", "</table>", ""],
    ["<table><tr><td>", "</table>", "td{background:#000}"],
    [
        "<table class=b><tr><td>",
        "</table>",
        ".b{background-color:#000}",
    ],
    ["<div style='background:#fff'>", "</div>", ""],
    [
        "<div style='background-color:#fff;color:#000'>",
        "</div>",
        "",
    ],
    [
        "<div style='background:var(--w)'>",
        "</div>",
        ":root{--w:#000}",
    ],
    [
        "<div style='background-color:#fff'><div style='float:left'>",
        "</div></div>",
        "",
    ],
];

/// How the text gets its own colour: what is before it, what is after, and a sheet.
const INKS: &[[&str; 3]] = &[
    ["<p>", "</p>", ""],
    ["<p style='color:INK'>", "</p>", ""],
    ["<font color=INK>", "</font>", ""],
    ["<p>", "</p>", "p{color:INK}"],
    ["<p class=t>", "</p>", ".t{color:INK}"],
    ["<p id=t>", "</p>", "#t{color:INK}"],
    ["<p align=left>", "</p>", "p[align]{color:INK}"],
    ["<p data-t>", "</p>", "[data-t]{color:INK}"],
    ["<p>", "</p>", "p:first-child{color:INK}"],
    ["<p>", "</p>", "body>p{color:INK}"],
    ["<p>", "</p>", ":root{--i:INK}p{color:var(--i)}"],
    ["<nobr>", "</nobr>", "nobr{color:INK}"],
    ["<nobr style='color:INK'>", "</nobr>", ""],
    ["<nobr><span>", "</span></nobr>", "nobr span{color:INK}"],
    ["<p>", "</p>", "@media (min-width:20em){p{color:INK}}"],
    [
        "<p>",
        "</p>",
        "@media (prefers-color-scheme:dark){p{color:INK}}",
    ],
    ["<p>", "</p>", "p:hover{color:INK}"],
    ["<a href='https://a.test/'>", "</a>", ""],
];

#[test]
fn every_combination_of_a_page_a_box_and_an_ink_keeps_it() {
    let mut kept = 0;
    let mut all = 0;
    for page in PAGES {
        for around in BOXES {
            for own in INKS {
                for ink in ["#ffffff", "#000000"] {
                    let sheet = [page[2], around[2], own[2]].concat();
                    let style = match sheet.is_empty() {
                        true => sheet,
                        false => format!("<style>{sheet}</style>"),
                    };
                    // A stylesheet is before the page or in it, and other text after the message's.
                    let (head, first) = match all % 2 {
                        0 => (&*style, ""),
                        _ => ("", &*style),
                    };
                    let body = format!(
                        "<html {}><head>{head}</head><body {}>{first}{}{}x{}{}<p>y",
                        page[0], page[1], around[0], own[0], own[1], around[1],
                    )
                    .replace("INK", ink);
                    kept += usize::from(keeps_the_promise(&body));
                    all += 1;
                }
            }
        }
    }
    // It is not kept by never keeping a ground.
    assert!(kept * 4 > all, "{kept} of {all}");
}

#[test]
fn a_ground_is_kept_wherever_its_text_is_as_it_was() {
    for body in [
        "<body bgcolor=#000000 text=#ffffff><p>x</p>",
        "<body style='background:#000;color:#fff'><p class=t>x</p>",
        "<html lang=en style='background:#000;color:#fff'><p>x</p>",
        "<style>.none{color:#fff}p{color:#fff}</style><body bgcolor=#000000><p>x</p>",
        "<body bgcolor=#000000><nobr><font color=#ffffff>x</font></nobr>",
        "<body bgcolor=#000000 text=#ffffff><style>a:hover{color:red}</style>\
         <a href='https://a.test/'>x</a>",
        "<table><tr bgcolor=#000000><td style='color:#fff'>x</td></tr></table>",
        "<p style='background:url(a.png) #000;color:#fff'>x</p>",
        // The page's text colour is on nothing, and is all that this box has.
        "<body style='color:#fff'><table bgcolor=#000000><tr><td>x</td></tr></table>",
        // A sheet's own colours stay whether or not it is known that they win.
        "<body bgcolor=#ffffff><style>@media (min-width:20em){p{color:#333}}</style><p>x</p>",
    ] {
        assert!(keeps_the_promise(body), "{body}");
    }
}
