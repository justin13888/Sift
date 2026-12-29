//! D-157's promise: keeping the page a sender gave a message makes no text unreadable that can be
//! read without it.
//!
//! The two forms are each read by a small engine of the test's own, and every text of the message is
//! held to it on every ground there is.

use sift_block::origin::Origin;
use sift_broker::broker::Broker;
use sift_css::colour::{Rgb, contrast_ratio};
use sift_pipeline::{Context, Rendered, Selected, render};

#[path = "promise/engine.rs"]
mod engine;
use engine::{View, painting};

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

/// `body` without its sender's page: a rule that asks for one of `body`'s own attributes is one that
/// the two forms may differ on.
fn plain(body: &str, dark: bool) -> Rendered {
    rendered(
        &format!("{body}<style>body[bgcolor]{{margin:0}}</style>"),
        dark,
    )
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

fn reads(ink: Rgb, ground: Rgb) -> bool {
    contrast_ratio(ink.over(ground), ground) >= 4.499
}

/// Hold `body` to the promise, and say whether it is shown on its sender's page.
fn keeps_the_promise(body: &str) -> bool {
    // Only these say anything of a dark system.
    let views = match body.contains("prefers-color-scheme") {
        true => &VIEWS[..],
        false => &VIEWS[..2],
    };
    let mut is_kept = false;
    for dark in [false, true] {
        let (without, out) = (plain(body, dark), rendered(body, dark));
        for &view in views {
            let before = painting(&without.html, view);
            let after = painting(&out.html, view);
            assert_eq!(before.inks.len(), after.inks.len(), "{body}");
            assert_eq!(before.grounds.len(), after.grounds.len(), "{body}");
            for (was, is) in before.inks.iter().zip(&after.inks) {
                for (under, beneath) in before.grounds.iter().zip(&after.grounds) {
                    assert!(
                        reads(*is, *beneath) || !reads(*was, *under),
                        "{body}\nin {view:?} is {:?}, {is:?} on {beneath:?}: {}",
                        out.transform,
                        out.html
                    );
                }
            }
        }
        if !dark {
            is_kept = out.canvas != without.canvas;
        }
    }
    is_kept
}

#[path = "promise/reported.rs"]
mod reported;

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

/// Colours between, which the dark page repairs one by one and each for its own ground.
#[test]
fn every_combination_of_four_colours_keeps_it() {
    let colours = [
        "#000000", "#444444", "#767676", "#ffffff", "#003366", "#ffcc00",
    ];
    let mut kept = 0;
    for page in colours {
        for text in colours {
            for ground in colours {
                for ink in colours {
                    let body = format!(
                        "<body bgcolor={page} text={text}><p>x</p>\
                         <p style='background-color:{ground};color:{ink}'>y</p>"
                    );
                    kept += usize::from(keeps_the_promise(&body));
                }
            }
        }
    }
    assert!(kept > 100, "{kept}");
}

#[test]
fn a_page_is_kept_wherever_its_text_can_be_read_on_it() {
    for body in [
        "<body bgcolor=#000000 text=#ffffff><p>x</p>",
        "<body style='background:#000;color:#fff'><p class=t>x</p>",
        "<html lang=en style='background:#000;color:#fff'><p>x</p>",
        "<style>.none{color:#fff}p{color:#fff}</style><body bgcolor=#000000><p>x</p>",
        "<body bgcolor=#000000><nobr><font color=#ffffff>x</font></nobr>",
        "<body bgcolor=#000000 text=#ffffff><style>a:hover{color:#ddd}</style>\
         <a href='https://a.test/' style='color:#aaf'>x</a>",
        "<style>html{background-color:#000}p{color:#fff}</style><p>x</p>",
        // Ordinary mail on a tint, with a white box and a button.
        "<body bgcolor=#f4f4f4><table bgcolor=white><tr><td style='color:#333'>x</td></tr>\
         <tr><td><a style='background-color:#0b57d0;color:#fff' href='https://a.test/'>y</a>",
        // A sheet's own colours stay whether or not it is known that they win.
        "<body bgcolor=#ffffff><style>@media (min-width:20em){p{color:#333}}</style><p>x</p>",
    ] {
        assert!(keeps_the_promise(body), "{body}");
    }
}
