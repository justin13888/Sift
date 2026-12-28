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
use sift_css::cascade::{COLOUR_ATTRIBUTES, Stylesheet, Viewport, resolve};
use sift_css::colour::{Rgb, contrast_ratio, contrast_threshold, parse};
use sift_css::selector::Element;
use sift_css::work::Budget;
use sift_pipeline::{Canvas, Context, Rendered, Selected, TransformOutcome, render};
use sift_sanitize::{allowlist, document};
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
        .split("}#sift-")
        .flat_map(|rest| rest.split("@layer sift{#sift-"))
        .filter_map(|rest| rest.split_once("{color:"))
        .filter(|(handle, _)| handle.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|(_, rest)| rest.split(" !important").next())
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

#[test]
fn a_fallback_an_engine_drops_does_not_hide_the_colour_it_shows() {
    // Mail gives old clients a value nothing else accepts. The view shows the one before it, so
    // that is the one to darken: left alone it would be dark text on the dark page (D-150).
    let readable = |body: &str, property: &str| {
        let out = rendered(&html(body), true, false);
        assert!(
            matches!(out.transform, TransformOutcome::Ran { overrides } if overrides > 0),
            "{body}: {:?}",
            out.transform
        );
        let Canvas::Dark {
            background,
            foreground,
        } = &out.canvas
        else {
            panic!("{body}: {:?}", out.canvas);
        };
        let written = out
            .html
            .rsplit_once(&format!("#sift-0{{{property}:"))
            .and_then(|(_, rest)| rest.split(" !important").next())
            .and_then(parse)
            .unwrap_or_else(|| panic!("{body}: nothing written: {}", out.html));
        let page = if property == "color" {
            background
        } else {
            foreground
        };
        let ratio = contrast_ratio(written, parse(page).expect("a colour"));
        assert!(ratio >= contrast_threshold(false), "{body}: {ratio}");
    };
    for invalid in [
        "black\\9",
        "bogus",
        "bogus!important",
        "black\\9 !important",
        "rgba(#000,.5)",
    ] {
        let ink = format!("color:#222222;color:{invalid}");
        readable(&format!("<style>p{{{ink}}}</style><p>x</p>"), "color");
        readable(&format!("<p style=\"{ink}\">x</p>"), "color");
        // The sanitizer lets no `background` shorthand through, so there is only the longhand.
        let ground = format!("background-color:#ffffff;background-color:{invalid}");
        for body in [
            format!("<style>p{{{ground}}}</style><p>x</p>"),
            format!("<p style=\"{ground}\">x</p>"),
        ] {
            readable(&body, "background-color");
        }
    }
}

/// An element of the finished page as an engine sees it, its `id` included.
struct Shown<'a>(&'a document::Element);

impl Element for Shown<'_> {
    fn tag(&self) -> &str {
        &self.0.tag
    }
    fn id(&self) -> Option<&str> {
        self.0.id.as_deref()
    }
    fn classes(&self) -> &[String] {
        &self.0.classes
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.0.attribute(name)
    }
    fn parent(&self) -> Option<usize> {
        self.0.parent
    }
}

/// The text and the ground that the finished page shows its last element in, resolved as the
/// view resolves it.
///
/// Sift's cascade knows no layers. But all that a layer does here is put Sift's `!important`
/// above every `!important` of the sender's sheets, so those are read as ordinary ones, and one
/// in a `style` attribute still outranks everything.
fn shown(out: &Rendered) -> (Rgb, Rgb) {
    let page = document::read(&out.html);
    let mut css = String::new();
    // One line for each `<style>`.
    for sheet in page.stylesheet.lines() {
        match sheet.split_once("@layer sift{") {
            Some((before, rules)) => {
                css.push_str(before);
                css.push_str(rules.strip_suffix('}').expect("the layer ends the sheet"));
            }
            None => css.push_str(&sheet.replace("!important", "")),
        }
    }
    let nodes: Vec<Shown<'_>> = page.elements.iter().map(Shown).collect();
    let inline: Vec<_> = page
        .elements
        .iter()
        .map(|e| e.inline_style.clone())
        .collect();
    let budget = &mut Budget::default();
    let sheet = Stylesheet::parse(&css, Viewport::default(), budget).expect("small");
    let styles = resolve(&sheet, &inline, &nodes, budget).expect("small");

    let last = page.elements.iter().rposition(|e| e.tag != "style");
    let ink = styles[last.expect("an element")].colour("color");
    let ground = std::iter::successors(last, |at| page.elements[*at].parent)
        .filter_map(|at| styles[at].colour("background-color"))
        .find(|ground| ground.a > 0.0);
    (ink.expect("an ink"), ground.expect("a ground"))
}

/// Render `body` dark, and hold what the finished page shows to the contrast threshold.
fn assert_dark_and_legible(body: &str) -> Rendered {
    let out = rendered(&html(body), true, false);
    assert!(
        matches!(out.transform, TransformOutcome::Ran { .. }),
        "{body}: {:?}",
        out.transform
    );
    let (ink, ground) = shown(&out);
    let ratio = contrast_ratio(ink, ground);
    assert!(
        ratio >= contrast_threshold(false) && ground.to_oklab().l < 0.5,
        "{body}: {ink:?} on {ground:?} is {ratio}: {}",
        out.html
    );
    out
}

#[test]
fn no_important_of_the_senders_outranks_the_dark_page_or_an_override() {
    // #459. The first five are the reported ones.
    for body in [
        "<p style=\"color:#222222 !important\">x</p>",
        "<style>p:not(#a):not(#b){color:#222222!important}p{color:#222222}</style><p>x</p>",
        "<style>body{color:#222222!important}</style>x",
        "<style>body{background-color:#ffffff!important}</style><p>x</p>",
        "<style>body{color:#222222!important;background-color:#ffffff!important}</style><p>x</p>",
        "<style>html{color:#222222!important;background-color:#fff!important}</style><p>x</p>",
        "<style>html:not(#a) body:not(#b){color:#222!important}</style><p>x</p>",
        "<body style=\"color:#222!important;background-color:#fff!important\"><p>x</p>",
        "<body dir=rtl style=\"color:#222!important\">x",
        "<p style=\"background-color:#ffffff!important\">x</p>",
        "<p style=\"color:#222!important;background-color:#fff ! IMPORTANT\">x</p>",
        "<style>p{background-color:#fff}</style>\
         <p style=\"background-color:transparent!important\">x</p>",
        // The repair writes an ink on the `div`, which had asked for its parent's.
        "<div style=\"background-color:#999999;color:inherit!important\"><p>x</p></div>",
    ] {
        assert_dark_and_legible(body);
    }
    for rule in ["div p[title]", "p[title][align]", "p", "#sift-1#sift-1"] {
        let body = format!(
            "<style>{rule}{{color:#222222!important}}p{{color:#222222}}</style>\
             <div><p title=t align=left>x</p></div>"
        );
        let out = assert_dark_and_legible(&body);
        let written = override_for(&out, "sift-1", "color").and_then(parse);
        assert_eq!(written, Some(shown(&out).0), "{rule}: {}", out.html);
    }
}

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
fn a_sender_can_neither_join_sifts_layer_nor_name_one_before_it() {
    const RULE: &str = "p{color:#222222!important}";
    for css in [
        format!("@layer sift{{{RULE}}}"),
        format!("@layer mine,sift;@layer mine{{{RULE}}}"),
        format!("@layer{{{RULE}}}"),
        format!("@LAYER sift{{{RULE}}}"),
        format!("@\\6c ayer sift{{{RULE}}}"),
        format!("@media screen{{@layer sift{{{RULE}}}}}"),
        format!("@supports (color:red){{@layer mine;@layer mine{{{RULE}}}}}"),
        format!("@import 'x' layer(sift);{RULE}"),
        format!("}}@layer sift{{{RULE}}}"),
    ] {
        let body = format!("<style>{css}p{{color:#222222}}</style><p>x</p>");
        let out = assert_dark_and_legible(&body);
        // The canvas's and the overrides', and the first thing in the page is the canvas.
        assert_eq!(out.html.to_lowercase().matches("layer").count(), 2, "{css}");
        assert!(out.html.starts_with(&out.canvas.stylesheet()), "{css}");
    }
}

#[test]
fn an_important_that_no_override_competes_with_is_left_as_it_was() {
    let loud = "margin:0!important;border:1px solid #ccc!important;color:#222!important";
    let body = format!("<p style=\"{loud}\">&lt;x&gt;</p>");
    let out = assert_dark_and_legible(&body);
    let quiet = loud.replace("#222!important", "#222");
    let expected = format!("<p style=\"{quiet}\" id=\"sift-0\">&lt;x&gt;</p>");
    assert!(out.html.contains(&expected), "{}", out.html);

    // Light, or withheld, and the sender's page is as they sent it.
    let withheld = format!("<div style=\"background-color:#555555\">{body}</div>");
    for (body, dark) in [(&body, false), (&withheld, true)] {
        let out = rendered(&html(body), dark, false);
        assert_eq!(out.canvas, Canvas::Light);
        assert!(out.html.contains(loud), "{}", out.html);
    }
}

#[test]
fn a_colour_sift_cannot_name_withholds_the_dark_page() {
    // The view may show it or the one before it, and either may be unreadable on the page.
    for value in ["var(--x)", "oklch(20% 0 0)", "rgb(from #222 r g b)"] {
        for property in ["color", "background-color"] {
            for before in ["", "#222222"] {
                let style = format!("{property}:{before};{property}:{value}");
                for body in [
                    format!("<style>p{{{style}}}</style><p>x</p>"),
                    format!("<p style=\"{style}\">x</p>"),
                    format!("<div style=\"{style}\"><p>x</p></div>"),
                ] {
                    let out = rendered(&html(&body), true, false);
                    assert!(
                        matches!(out.transform, TransformOutcome::Withheld { unrepaired } if unrepaired > 0),
                        "{body}: {:?}",
                        out.transform
                    );
                    assert_eq!(out.canvas, Canvas::Light, "{body}");
                }
            }
        }
    }
    // A border holds no text, and the page is the canvas's whatever the sender called it.
    for body in [
        "<p style=\"border:1px solid var(--x);color:#222\">x</p>",
        "<style>body{background-color:var(--x)}</style><p>x</p>",
    ] {
        let out = rendered(&html(body), true, false);
        assert!(
            matches!(out.transform, TransformOutcome::Ran { .. }),
            "{body}: {:?}",
            out.transform
        );
    }
}

#[test]
fn an_unknown_ink_of_the_page_is_the_canvas_and_only_there() {
    // The dark canvas gives `html` and `body` an ink of its own, above any `!important` of the
    // sender's, so what they were given is not what text under them inherits (D-153).
    let outcome = |body: &str| rendered(&html(body), true, false).transform;
    for body in [
        "<style>body{color:var(--x)}</style><p>x</p>",
        "<style>html{color:oklch(20% 0 0)}</style><div><p>x</p></div>",
        "<style>html,body{color:var(--x)}p{color:inherit}</style><p>x</p>",
        "<style>html{color:var(--x)!important}</style><p>x</p>",
        "<style>body{color:oklch(20% 0 0)!important}</style><p>x</p>",
        "<style>html{color:var(--x)}body{color:inherit!important}</style><p>x</p>",
        // A ground of the element's own is checked against the page's ink.
        "<style>body{color:var(--x)}p{background-color:#fff}</style><p>x</p>",
    ] {
        let outcome = outcome(body);
        assert!(
            matches!(outcome, TransformOutcome::Ran { .. }),
            "{body}: {outcome:?}"
        );
    }
    for body in [
        // Something between the page and the text gives it the colour, or the text itself does.
        "<style>div{color:var(--x)}</style><div><p>x</p></div>",
        "<style>body,p{color:var(--x)}</style><p>x</p>",
        "<style>body{color:var(--x)}</style><div style=\"color:var(--y)\"><p>x</p></div>",
        "<style>*{color:var(--x)}</style><p>x</p>",
        "<style>body{color:var(--x)}p{background-color:currentColor}</style><p>x</p>",
        // No ground can be legible with the page's ink and this one's.
        "<style>body{color:var(--x)}p{background-color:#555}</style><p>x</p>",
    ] {
        let outcome = outcome(body);
        assert!(
            matches!(outcome, TransformOutcome::Withheld { .. }),
            "{body}: {outcome:?}"
        );
    }
}

/// The value the appended override stylesheet gives one property of one element handle.
fn override_for<'a>(out: &'a Rendered, handle: &str, property: &str) -> Option<&'a str> {
    let selector = format!("#{handle}{{{property}:");
    let at = out.html.find(&selector)? + selector.len();
    out.html[at..].split(" !important").next()
}

#[test]
fn text_that_inherits_its_colour_is_checked_on_the_ancestor_ground_the_transform_darkened() {
    // The `<p>` sets no colour: it inherits the canvas's. Its ground is not the canvas but
    // the `<div>`'s background as the transform rewrote it. Where the canvas's light ink on
    // that ground falls short of the threshold, the pair is either repaired by a colour
    // written on the `<div>` — which the `<p>` then inherits — or the adaptation is withheld
    // and the reader gets the light original. Never a dark page with that pair on it
    // reported as met. `#555555` is the reported case: it transforms to a mid grey nothing
    // can be made legible on, so it withholds.
    let (mut ran, mut withheld) = (0, 0);
    for sender in [
        "#555555", "#606060", "#6a6a6a", "#777777", "#888888", "#999999",
    ] {
        for increased_contrast in [false, true] {
            check_inherited_pair(sender, increased_contrast, &mut ran, &mut withheld);
        }
    }
    let out = rendered(
        &html("<div style=\"background-color:#555555\"><p>x</p></div>"),
        true,
        false,
    );
    assert!(
        matches!(out.transform, TransformOutcome::Withheld { .. }),
        "the reported case: {:?}",
        out.transform
    );
    assert!(ran > 0, "no ground exercised the repair");
    assert!(withheld > 0, "no ground exercised the withhold");
}

fn check_inherited_pair(sender: &str, increased_contrast: bool, ran: &mut u32, withheld: &mut u32) {
    let threshold = contrast_threshold(increased_contrast);
    let body = format!("<div style=\"background-color:{sender}\"><p>x</p></div>");
    let out = rendered(&html(&body), true, increased_contrast);
    match out.transform {
        TransformOutcome::Withheld { unrepaired } => {
            *withheld += 1;
            assert!(unrepaired > 0);
            assert_eq!(out.canvas, Canvas::Light);
        }
        TransformOutcome::Ran { .. } => {
            let Canvas::Dark { foreground, .. } = &out.canvas else {
                panic!("{sender}: the transform ran on a light page");
            };
            let handle = out
                .html
                .split("<div ")
                .nth(1)
                .and_then(|rest| {
                    rest.split(&format!("{}=\"", sift_sanitize::sanitize::ELEMENT_HANDLE))
                        .nth(1)
                })
                .and_then(|rest| rest.split('"').next())
                .expect("the div's handle");
            let ground = override_for(&out, handle, "background-color")
                .and_then(parse)
                .expect("the transform darkened the div's background");
            let written = override_for(&out, handle, "color");
            let ink = parse(written.unwrap_or(foreground)).expect("an ink colour");
            assert!(
                contrast_ratio(ink, ground) >= threshold,
                "{sender}: {ink:?} on {ground:?} is below {threshold}: {}",
                out.html
            );
            // Counted as the repair only where the canvas's own ink fell short and a
            // colour had to be written.
            let canvas_ink = parse(foreground).expect("a canvas colour");
            if contrast_ratio(canvas_ink, ground) < threshold {
                assert!(written.is_some());
                *ran += 1;
            }
        }
        other => panic!("{sender}: {other:?}"),
    }
}
