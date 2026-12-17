//! FR-31 as amended — the canvas a body is painted on (`docs/rendering/dark-mode.md`, "The
//! canvas").
//!
//! A body that declares no background of its own is shown on a light page by default, and
//! the page goes dark only where the reader asked for dark and every foreground the transform
//! produced stays legible on the ground it sits on. The two corpus messages this owns —
//! `no-background-unstyled.html` and `styled-text-no-background.html` — are the shapes the
//! defect was reported on: mail that sets no colours at all, and mail that sets dark text and
//! leaves the page to the client.

use sift_block::origin::{Authentication, Origin};
use sift_broker::broker::Broker;
use sift_css::colour::{contrast_ratio, contrast_threshold, parse};
use sift_pipeline::{Canvas, Context, Rendered, Selected, TransformOutcome, render};
use std::path::{Path, PathBuf};

fn origin() -> Origin {
    Origin::derive(&Authentication {
        signing_domain: Some("example.test".into()),
        envelope_domain: Some("example.test".into()),
        sender_policy_passed: true,
        from_domain: Some("example.test".into()),
    })
}

fn rendered(selected: &Selected, dark: bool, increased_contrast: bool) -> Rendered {
    let mut broker = Broker::new();
    let mut context = Context {
        origin: origin(),
        blocker: None,
        dark,
        increased_contrast,
        broker: &mut broker,
    };
    render(selected, &mut context).expect("the pipeline refused the message")
}

fn html(body: &str) -> Selected {
    Selected {
        html: Some(body.to_owned()),
        text: None,
        reason: None,
    }
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sift-sanitize/fixtures/messages")
}

/// Every message the corpus manifest admits, as stage 2 would hand it over.
fn messages() -> Vec<(String, Selected)> {
    let dir = corpus();
    let manifest = std::fs::read_to_string(dir.join("manifest.txt")).expect("the manifest");
    manifest
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            let fields: Vec<&str> = line.split('|').map(str::trim).collect();
            let body = std::fs::read_to_string(dir.join(fields[0])).expect("a corpus file");
            let selected = if fields[1] == "plain-text" {
                Selected {
                    html: None,
                    text: Some(body),
                    reason: None,
                }
            } else {
                html(&body)
            };
            (fields[0].to_owned(), selected)
        })
        .collect()
}

fn corpus_message(name: &str) -> Selected {
    messages()
        .into_iter()
        .find(|(file, _)| file == name)
        .unwrap_or_else(|| panic!("the corpus does not admit {name}"))
        .1
}

/// The `color` the appended override stylesheet gives each element, in document order.
fn foreground_overrides(out: &Rendered) -> Vec<String> {
    out.html
        .split("\"]{color:")
        .skip(1)
        .filter_map(|rest| rest.split(" !important").next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_corpus_message_is_on_a_light_page_when_dark_was_not_asked_for() {
    // The default. A sender's `#333` on a dark window is the defect; on the page the sender
    // wrote for, it is what they meant. The one exception is the sender who declared their
    // own dark mode, whose page follows the system.
    let mut light = 0;
    for (file, selected) in messages() {
        let declared = selected
            .html
            .as_deref()
            .is_some_and(|h| h.contains("prefers-color-scheme"));
        let out = rendered(&selected, false, false);
        let expected = if declared {
            Canvas::System
        } else {
            light += 1;
            Canvas::Light
        };
        assert!(
            out.html.starts_with(&expected.stylesheet()),
            "{file}: the canvas is not the first thing in the document"
        );
        assert_eq!(out.canvas, expected, "{file}");
    }
    assert!(light > 0, "no corpus message reached the light page");
}

#[test]
fn a_sender_who_declared_their_own_dark_mode_gets_the_systems_page_with_dark_off_too() {
    // The view evaluates their scheme query against the system whether or not the reader
    // asked Sift for dark, so their dark rules can apply either way.
    let out = rendered(
        &html("<style>@media (prefers-color-scheme: dark){p{color:#fff}}</style><p>x</p>"),
        false,
        false,
    );
    assert_eq!(out.transform, TransformOutcome::NotRequested);
    assert_eq!(out.canvas, Canvas::System);
}

#[test]
fn the_canvas_comes_before_the_senders_own_styles_so_a_declared_page_wins() {
    // The canvas is for bodies with no background of their own. One that declared its page
    // keeps it, because the sender's rule comes later at the same specificity.
    let out = rendered(
        &html("<style>body{background-color:#202020;color:#eeeeee}</style><p>x</p>"),
        false,
        false,
    );
    let canvas = out
        .html
        .find("background-color:#ffffff")
        .expect("the canvas");
    let sender = out
        .html
        .find("background-color:#202020")
        .expect("the sender's page");
    assert!(canvas < sender, "{}", out.html);
}

#[test]
fn a_sender_who_declared_their_own_dark_mode_gets_the_systems_page() {
    // FR-32: their dark rules expect a dark page under them, their light rules a light one.
    let out = rendered(
        &html("<style>@media (prefers-color-scheme: dark){p{color:#fff}}</style><p>x</p>"),
        true,
        false,
    );
    assert_eq!(out.transform, TransformOutcome::SenderDeclaredTheirOwn);
    assert_eq!(out.canvas, Canvas::System);
}

#[test]
fn dark_text_with_no_background_goes_dark_legibly_when_dark_was_asked_for() {
    for increased_contrast in [false, true] {
        let threshold = contrast_threshold(increased_contrast);
        for name in [
            "no-background-unstyled.html",
            "styled-text-no-background.html",
        ] {
            let out = rendered(&corpus_message(name), true, increased_contrast);
            assert!(
                matches!(out.transform, TransformOutcome::Ran { .. }),
                "{name}: {:?}",
                out.transform
            );
            let Canvas::Dark {
                background,
                foreground,
            } = &out.canvas
            else {
                panic!("{name}: the page did not go dark: {:?}", out.canvas);
            };
            let ground = parse(background).expect("a canvas colour");
            assert!(
                ground.to_oklab().l < 0.5,
                "{name}: {background} is not dark"
            );
            let mut inks = foreground_overrides(&out);
            inks.push(foreground.clone());
            for ink in inks {
                let ink = parse(&ink).expect("an override colour");
                assert!(
                    contrast_ratio(ink, ground) >= threshold,
                    "{name}: {ink:?} on {background} is below {threshold}"
                );
            }
        }
    }
}

#[test]
fn the_senders_dark_text_is_transformed_rather_than_left_on_the_dark_page() {
    // The reported case, through the transform: `#333` with no background of its own.
    let out = rendered(
        &corpus_message("styled-text-no-background.html"),
        true,
        false,
    );
    let inks = foreground_overrides(&out);
    assert!(!inks.is_empty(), "the transform wrote no foreground");
    for ink in inks {
        let ink = parse(&ink).expect("an override colour");
        assert!(ink.to_oklab().l > 0.5, "{ink:?} stayed dark");
    }
}

#[test]
fn a_foreground_illegible_on_its_ancestors_ground_withholds_the_dark_page() {
    // The contrast rule reads the ground a foreground actually sits on — here an ancestor's,
    // a mid grey that transforms to a mid grey nothing can be made legible on. One such pair
    // withholds the whole adaptation: the light original, rather than a dark page with an
    // unreadable line on it.
    let out = rendered(
        &html("<div style=\"background-color:#555555\"><p style=\"color:#000000\">x</p></div>"),
        true,
        false,
    );
    assert!(
        matches!(out.transform, TransformOutcome::Withheld { unrepaired } if unrepaired > 0),
        "{:?}",
        out.transform
    );
    assert_eq!(out.canvas, Canvas::Light);
    assert!(
        !out.html.contains("!important"),
        "a withheld transform still wrote overrides: {}",
        out.html
    );
}
