//! L-58 and D-150: what darkening a message may cost, and what the reader gets past it.
//!
//! The counting itself is tested beside it, in `sift-css`. These go through the whole pipeline.

use sift_block::origin::{Authentication, Origin};
use sift_broker::broker::Broker;
use sift_css::cascade::{CssError, Stylesheet, Viewport, resolve};
use sift_css::selector::Element;
use sift_css::transform;
use sift_css::work::Budget;
use sift_foundation::limits::L9_CSS_DECLARATIONS;
use sift_pipeline::{Canvas, Context, Rendered, Selected, TransformOutcome, render};
use sift_sanitize::document;
use std::time::Instant;

fn rendered(html: &str, dark: bool) -> Rendered {
    let selected = Selected {
        html: Some(html.to_owned()),
        text: None,
        reason: None,
    };
    let mut broker = Broker::new();
    let mut context = Context {
        origin: Origin::derive(&Authentication {
            signing_domain: Some("example.test".into()),
            envelope_domain: Some("example.test".into()),
            sender_policy_passed: true,
            from_domain: Some("example.test".into()),
        }),
        blocker: None,
        dark,
        increased_contrast: false,
        broker: &mut broker,
    };
    render(&selected, &mut context).expect("inside the parse limits")
}

/// `count` copies of `one`, each with its own number where it says `N`, joined by `between`.
fn numbered(count: usize, one: &str, between: &str) -> String {
    let all: Vec<String> = (0..count)
        .map(|i| one.replace('N', &i.to_string()))
        .collect();
    all.join(between)
}

#[test]
fn a_message_too_costly_to_darken_is_shown_light_and_whole() {
    for (name, html) in [
        (
            "L-58, over the stylesheet",
            format!(
                "<style>{}{{color:red}}</style><p>x</p>",
                numbered(1_000_000, "a", ",")
            ),
        ),
        (
            "L-58, over the rules for pseudo-elements",
            format!(
                "<style>{}{{color:red}}</style><p>x</p>",
                numbered(100_000, "::-webkit-aN", ",")
            ),
        ),
        (
            "L-58, over those rules and the elements",
            format!(
                "<style>{}{{color:red}}</style>{}",
                numbered(1_000, "::-webkit-aN", ","),
                "<p>x</p>".repeat(60_000)
            ),
        ),
        (
            "L-58, over the repairs",
            format!(
                "<style>*{{color:#000;background-color:#555}}</style>{}",
                "<p></p>".repeat(145_000) + "x"
            ),
        ),
        (
            "L-9, over the style attributes",
            "<p style='margin:0;padding:0'>x</p>".repeat(L9_CSS_DECLARATIONS as usize / 2 + 1),
        ),
    ] {
        let dark = rendered(&html, true);
        assert_eq!(dark.transform, TransformOutcome::CssRefused, "{name}");
        let is_light = matches!(dark.canvas, Canvas::Light | Canvas::White);
        assert!(is_light, "{name}: {:?}", dark.canvas);
        // The page is the one shown with dark off: no colour changed, and nothing cut short.
        let light = rendered(&html, false);
        assert!(dark.html == light.html, "{name}");
        assert!(dark.text == light.text && !dark.text.is_empty(), "{name}");
    }
}

/// The messages that cost the most to ask whether they may have their sender's page (D-157), with
/// one of every `share` of their elements. The one past the bound is whole.
fn on_a_page_of_their_own(share: usize) -> Vec<(String, String)> {
    let colour = |i: usize| format!("#{:06x}", i * 2_654_435 % 0x100_0000);
    let boxed = |count: usize, from: usize| -> String {
        (0..count)
            .map(|i| {
                let (ground, ink) = (colour(2 * i + from), colour(2 * i + from + 1));
                format!("<p style='background-color:{ground};color:{ink}'>x</p>")
            })
            .collect()
    };
    [
        // One value that Sift cannot name and that every element has.
        (
            "page: a long value, 40k",
            format!(
                "<body bgcolor=#f4f4f4><style>b{{color:foo({})}}</style>{}",
                "x".repeat(2_000_000),
                "<p><b>x</b></p>".repeat(40_000 / share)
            ),
        ),
        // The same where the page is kept, so that everything is asked.
        (
            "page: 100 selectors, 80k",
            format!(
                "<body bgcolor=#f4f4f4><style>{}</style>{}",
                numbered(100, "[title=aN]", ",") + "{color:#222}",
                "<p><b>x</b></p>".repeat(40_000 / share)
            ),
        ),
        // Past L-58, so without the page.
        (
            "page: past the bound",
            format!(
                "<body bgcolor=#222222 text=#eeeeee><style>{}</style>{}",
                "p{color:#eee}".repeat(20_000),
                "<p>x</p>".repeat(20_000)
            ),
        ),
        (
            "page: plain, 120k",
            "<body bgcolor=#222222 text=#eeeeee>".to_owned() + &"<p>x</p>".repeat(120_000 / share),
        ),
        // Every text and every ground another colour.
        (
            "page: 5k colours",
            "<body bgcolor=#ffffff>".to_owned() + &boxed(5_000 / share, 7),
        ),
        (
            "page: 45k colours",
            "<body bgcolor=#ffffff>".to_owned() + &boxed(45_000 / share, 7),
        ),
        (
            "page: html, 45k colours",
            "<style>html{background-color:#ffffff}</style>".to_owned() + &boxed(45_000 / share, 7),
        ),
    ]
    .map(|(name, html)| (name.to_owned(), html))
    .into()
}

#[test]
fn asking_about_a_page_takes_no_longer_than_the_bounds_allow() {
    // Returning is most of the assertion. A clock would be about the machine. A tenth is enough of
    // a build that is not optimised: what is read once for each element still shows.
    for (name, html) in on_a_page_of_their_own(10) {
        let light = rendered(&html, false);
        assert_eq!(light.transform, TransformOutcome::NotRequested, "{name}");
        assert!(!light.text.is_empty(), "{name}");
        // One with a value that Sift cannot name has the view's white, and one past a bound.
        let is_plain = name.contains("value") || name.contains("bound");
        assert_eq!(light.canvas == Canvas::White, is_plain, "{name}");
    }
}

/// Mail as marketing tools write it: rows of cells styled in place, under a stylesheet of
/// resets, link colours and media queries.
fn newsletter(bytes: usize) -> String {
    let rules = numbered(
        60,
        ".bN{color:#33333N;background-color:#ffffff}td.cN,td a.cN{color:#1a73e8}",
        "",
    );
    let head = format!(
        "<style>body,table,td,a{{margin:0;color:#222222}}table td{{border-collapse:collapse}}\
         a:hover{{color:#000}}h1,h2,h3{{color:#111111}}a[title]{{color:#0055aa}}{rules}\
         @media only screen and (max-width:600px){{td{{width:100%!important}}}}</style>"
    );
    let row = "<tr><td style=\"padding:10px 20px;background-color:#ffffff;color:#333333;\
               font-family:Arial,sans-serif;font-size:14px;line-height:20px\"><h2>Offer</h2>\
               <p>Some <b>text</b> about it, and more of the same to read.</p>\
               <a href=\"https://example.test/N\" style=\"color:#1a73e8;text-decoration:none\">\
               Read more</a></td></tr>";
    let rows = numbered((bytes - head.len()) / row.len(), row, "");
    format!("{head}<table style=\"background-color:#f4f4f4\">{rows}</table>")
}

/// A thread quoted by a desktop client, whose every reply brings its own stylesheet along.
fn quoted_thread(replies: usize, bytes: usize) -> String {
    let sheet = "<style>p.MsoNormal,li.MsoNormal,div.MsoNormal{margin:0;color:black}\
                 a:link,span.MsoHyperlink{color:#0563C1}p{color:#222}td,th{color:#333}\
                 blockquote p{color:#444}div blockquote p{color:#555}pre{color:#666}\
                 table td p{color:#777}div p,li p{color:#888}</style>";
    let paragraph = "<p>As I said <span>before</span>, this is what we agreed.</p>";
    let each = numbered(bytes / replies / paragraph.len(), paragraph, "");
    (0..replies)
        .map(|_| format!("{sheet}<div><blockquote>{each}"))
        .collect()
}

/// Cells pasted from a spreadsheet, which styles each one in place. The most declarations for
/// its size of the ordinary shapes.
fn spreadsheet(cells: usize) -> String {
    let cell = "<td style=\"padding:0 1px;color:black;font-size:11pt;font-weight:400;\
                vertical-align:bottom;border:1px solid #d4d4d4\">N</td>";
    let rows: Vec<String> = (0..cells / 10)
        .map(|_| format!("<tr>{}</tr>", numbered(10, cell, "")))
        .collect();
    format!("<table>{}</table>", rows.concat())
}

fn corpus() -> Vec<(String, String)> {
    let messages = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sift-sanitize/fixtures/messages"
    );
    let mut found: Vec<_> = std::fs::read_dir(messages)
        .expect("the corpus")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "html"))
        .map(|path| {
            let name = path
                .file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read_to_string(path).expect("text"))
        })
        .collect();
    found.sort();
    found
}

fn hostile() -> Vec<(String, String)> {
    let paragraphs = |count: usize| "<p>x</p>".repeat(count);
    let under = |css: String, body: String| format!("<style>{css}</style>{body}");
    [
        (
            "issue: .a x5k, 5k",
            under(".a{color:red}".repeat(5_000), paragraphs(5_000)),
        ),
        (
            "issue: .a x10k, 10k",
            under(".a{color:red}".repeat(10_000), paragraphs(10_000)),
        ),
        (
            "issue: .a x20k, 20k",
            under(".a{color:red}".repeat(20_000), paragraphs(20_000)),
        ),
        (
            "issue: 100k selectors, 10k",
            under(
                numbered(100_000, ".aN", ",") + "{color:red}",
                paragraphs(10_000),
            ),
        ),
        (
            "p x20k, 20k",
            under("p{color:red}".repeat(20_000), paragraphs(20_000)),
        ),
        ("p, 125k", under("p{color:red}".into(), paragraphs(124_000))),
        (
            "p x5k, 5k",
            under("p{color:red}".repeat(5_000), paragraphs(5_000)),
        ),
        (
            "climbs",
            under(
                numbered(1_000, "b i p", ",") + "{color:red}",
                "<div>".repeat(400) + &paragraphs(20_000),
            ),
        ),
        (
            "long attribute",
            under(
                numbered(10_000, "[title*=aN]", ",") + "{color:red}",
                format!("<p title='{}'>x</p>", "b".repeat(1_000_000)),
            ),
        ),
        (
            "long list",
            under("a,".repeat(3_900_000) + "a{color:red}", paragraphs(1)),
        ),
        (
            "long value",
            under(
                format!("p{{color:rgb({})}}", "1 ".repeat(3_000_000)),
                paragraphs(100_000),
            ),
        ),
        (
            "every property",
            under(
                "*{color:red;background-color:#fff;border-color:red;border-top-color:red;\
                 border-right-color:red;border-bottom-color:red;border-left-color:red}"
                    .into(),
                paragraphs(124_000),
            ),
        ),
        (
            "every property, 245k",
            under(
                "*{color:red;background-color:#fff;border-color:red;outline-color:red}".into(),
                "<p></p>".repeat(245_000),
            ),
        ),
        (
            "repairs, 130k",
            under(
                "p{color:#000;background-color:#555}".into(),
                "<p></p>".repeat(130_000),
            ),
        ),
        (
            "repairs, 100k",
            under(
                "p{color:#000;background-color:#555}".into(),
                paragraphs(100_000),
            ),
        ),
    ]
    .map(|(name, html)| (name.to_owned(), html))
    .into()
}

struct Node<'a>(&'a document::Element);

impl Element for Node<'_> {
    fn tag(&self) -> &str {
        &self.0.tag
    }
    // As the pipeline has it: the one there is the sanitizer's handle, which no rule names.
    fn id(&self) -> Option<&str> {
        None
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

/// What L-58 counts for a document, up to but not including the repairs against the page.
fn steps(document: &document::Document) -> (Result<(), CssError>, u64) {
    let nodes: Vec<Node<'_>> = document.elements.iter().map(Node).collect();
    let inline: Vec<Option<&str>> = document
        .elements
        .iter()
        .map(|e| e.inline_style.as_deref())
        .collect();
    let mut budget = Budget::default();
    let css = &document.stylesheet;
    let resolved = Stylesheet::parse(css, Viewport::default(), &mut budget)
        .and_then(|sheet| resolve(&sheet, &inline, &nodes, &mut budget));
    let verdict = resolved.and_then(|computed| {
        transform::run(css, true, false, &computed, &mut budget)
            .map(drop)
            .map_err(|_| CssError::TooMuchWork)
    });
    (verdict, budget.steps())
}

/// The figures D-150 records. `SHAPE` measures only the messages whose name it is part of, one of
/// which in a process under `/usr/bin/time -l` gives its peak memory.
#[test]
#[ignore = "a measurement: cargo test --release -p sift-pipeline --test cascade_bounds -- --ignored --nocapture"]
#[allow(clippy::print_stdout)]
fn what_darkening_costs() {
    let only = std::env::var("SHAPE").unwrap_or_default();
    let mut messages = corpus();
    // The largest of each is near L-7.
    for kb in [200, 1_000, 2_000, 6_000] {
        messages.push((format!("newsletter {kb} KB"), newsletter(kb * 1_000)));
    }
    for kb in [200, 1_000, 2_000, 2_800] {
        messages.push((format!("thread {kb} KB"), quoted_thread(40, kb * 1_000)));
    }
    for cells in [15_000, 16_600, 16_700, 20_000] {
        messages.push((format!("spreadsheet {cells} cells"), spreadsheet(cells)));
    }
    messages.extend(hostile());
    messages.extend(on_a_page_of_their_own(1));
    println!("message | bytes | elements | steps | stages 3-6, light | dark | css alone | outcome");
    for (name, html) in messages.iter().filter(|(name, _)| name.contains(&only)) {
        let fastest = |run: &mut dyn FnMut()| {
            (0..5)
                .map(|_| {
                    let start = Instant::now();
                    run();
                    start.elapsed().as_secs_f64() * 1e3
                })
                .fold(f64::INFINITY, f64::min)
        };
        let light = fastest(&mut || drop(rendered(html, false)));
        let mut outcome = None;
        let dark = fastest(&mut || outcome = Some(rendered(html, true).transform));
        let sanitized = sift_sanitize::sanitize::sanitize(html).expect("inside the parse limits");
        let document = document::read(&sanitized.html);
        let mut counted = (Ok(()), 0);
        let css = fastest(&mut || counted = steps(&document));
        println!(
            "{name} | {} | {} | {} | {light:.1} | {dark:.1} | {css:.1} | {outcome:?} {:?}",
            html.len(),
            document.elements.len(),
            counted.1,
            counted.0,
        );
    }
}
