use super::*;
use crate::sanitize::{Sanitized, sanitize};
use sift_foundation::limits::{L1_BODY_PART_BYTES, L6_DOM_DEPTH};

const MEDIA: &str = "@media screen{";
const SUPPORTS: &str = "@supports (color:red){";
const PAST_L52: &str = "I7 bounded — conditional groups nested past L-52";

fn filter_style(value: &str) -> (String, Vec<Removal>) {
    let out = super::filter_style(value, Mode::Whole);
    (out.css(), out.dropped)
}

fn filter_stylesheet(css: &str) -> Option<(String, Vec<Removal>)> {
    super::filter_stylesheet(css, Mode::Whole).map(|out| (out.css, out.dropped))
}

/// Sanitize on the 2 MB stack a worker thread has. An overflow aborts the test binary, so
/// returning at all is the assertion that there was none.
fn on_a_worker_stack(html: String) -> Sanitized {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || sanitize(&html))
        .expect("a thread")
        .join()
        .expect("no panic")
        .expect("within bounds")
}

/// `depth` groups around one rule, taking the openers in turn.
fn nested(openers: &[&str], depth: u64) -> String {
    let depth = usize::try_from(depth).expect("small");
    let open: String = openers.iter().copied().cycle().take(depth).collect();
    format!("{open}p{{color:red}}{}", "}".repeat(depth))
}

#[test]
fn i7_groups_nested_to_l52_survive_and_one_more_drops_the_element() {
    for openers in [&[MEDIA][..], &[SUPPORTS], &[MEDIA, SUPPORTS]] {
        let within = nested(openers, L52_CSS_GROUP_DEPTH);
        let out = on_a_worker_stack(format!("<style>{within}</style><p>x</p>"));
        assert!(out.html.contains(&within), "{}", out.html);

        // Dropped whole: the rules beside the nesting go with it, and a stylesheet of
        // its own does not.
        let past = nested(openers, L52_CSS_GROUP_DEPTH + 1);
        let out = on_a_worker_stack(format!(
            "<style>a{{color:blue}}</style>\
             <style>b{{color:red}}{past}i{{color:red}}</style><p>x</p>"
        ));
        assert!(out.html.contains("a{color:blue}"), "{}", out.html);
        assert!(!out.html.contains("color:red"), "{}", out.html);
        assert!(out.html.contains(">x</p>"), "{}", out.html);
        assert!(out.removals.iter().any(|r| r.rule == PAST_L52));
    }
}

#[test]
fn i7_groups_beside_one_another_do_not_count_towards_l52() {
    let sheet = nested(&[MEDIA, SUPPORTS], 2).repeat(100);
    let out = on_a_worker_stack(format!("<style>{sheet}</style>"));
    assert!(out.html.contains(&sheet), "{}", out.html);
}

#[test]
fn a_group_ends_where_the_sender_ended_it() {
    for (css, rebuilt) in [
        // What follows a group stays outside it, a group left empty leaves nothing, and
        // one never closed holds only what followed it.
        (
            "@media print{p{color:red}}a{color:blue}",
            "@media print{p{color:red}}a{color:blue}",
        ),
        (
            "@media print{@supports (x:y){p{behavior:x}} }a{color:blue}",
            "a{color:blue}",
        ),
        (
            "a{color:blue}@media print{p{color:red}",
            "a{color:blue}@media print{p{color:red}}",
        ),
        (
            "@media print{p{color:red} stray }a{color:blue}",
            "@media print{p{color:red}}a{color:blue}",
        ),
        // A `}` outside every group stays in the prelude it precedes, so an engine still
        // drops the rule it would have dropped as sent.
        ("}p{color:red}", "}p{color:red}"),
        ("@media print{a{b:c}}}p{color:red}", "}p{color:red}"),
    ] {
        let (out, _) = filter_stylesheet(css).expect("within L-52");
        assert_eq!(out, rebuilt, "{css}");
    }
}

#[test]
fn nfr19_a_stylesheet_nested_to_l1_does_not_exhaust_a_workers_stack() {
    // #435: 42 KB of `@media{` aborted the process on this stack.
    let l1 = usize::try_from(L1_BODY_PART_BYTES).expect("small");
    for (opener, past) in [
        ("@media{", true),
        ("@supports{", true),
        ("@media{@supports{", true),
        // Blocks the rebuild does not go into.
        ("@layer{", false),
        ("p{", false),
    ] {
        for bytes in [42 * 1024, l1] {
            let depth = (bytes - "<style></style>".len()) / opener.len();
            let unclosed = opener.repeat(depth);
            let closes = opener.matches('{').count();
            let half = depth * opener.len() / (opener.len() + closes);
            let closed = opener.repeat(half) + &"}".repeat(half * closes);
            for css in [unclosed, closed] {
                let out = on_a_worker_stack(format!("<style>{css}</style>"));
                assert!(!out.html.contains("<style"), "{opener} at {bytes}");
                assert_eq!(
                    out.removals.iter().any(|r| r.rule == PAST_L52),
                    past,
                    "{opener} at {bytes}"
                );
            }
        }
    }
}

#[test]
fn nfr19_a_document_at_l6_is_walked_on_a_workers_stack() {
    // A bound helps only if the stack holds what it admits. The three levels are the
    // builder's `html` and `body`, and the text. Reading back walks what the reader is
    // sent.
    let depth = usize::try_from(L6_DOM_DEPTH).expect("small") - 3;
    let html = "<div>".repeat(depth) + "x";
    let text = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let out = sanitize(&html).expect("at the bound");
            assert!(crate::audit::audit(&out.html).is_empty());
            crate::document::read(&out.html).visible_text
        })
        .expect("a thread")
        .join()
        .expect("no panic");
    assert_eq!(text, "x");
}

/// Each stylesheet beside what is left of it.
fn assert_rebuilt(cases: &[(&str, &str)]) {
    for (css, rebuilt) in cases {
        let (out, _) = filter_stylesheet(css).expect("within L-52");
        assert_eq!(&out, rebuilt, "{css}");
    }
}

#[test]
fn i2_an_import_is_dropped_however_it_is_spelled() {
    const REST: &str = "p{color:red}";
    for import in [
        "@import url(https://e.test/x.css);",
        "/**/@import url(https://e.test/x.css);",
        "-->@import 'https://e.test/x.css';",
        "--> /* a */ -->@import 'https://e.test/x.css';",
        r"@\69mport 'https://e.test/x.css';",
        r"@imp\6f rt 'https://e.test/x.css';",
        "@IMPORT/**/url(https://e.test/x.css);",
        // Nothing is hidden here: the prelude the import is in began with `@media`.
        "@media screen;@import url(https://e.test/x.css);",
        "@supports (color:red);@import url(https://e.test/x.css);",
        "@charset 'utf-8';@import url(https://e.test/x.css);",
    ] {
        for (before, after) in [
            ("", ""),
            ("a{color:blue}", ""),
            ("", "@media all{b{color:red}}"),
        ] {
            let out = sanitize(&format!("<style>{before}{import}{after}{REST}</style>"))
                .expect("a small document");
            // What an engine applies beside it stays.
            let kept = format!("<style>{before}{after}{REST}</style>");
            assert_eq!(out.html, kept, "{import}");
            assert!(out.removals.iter().any(|r| r.what == "@import"), "{import}");
            assert!(crate::audit::audit(&out.html).is_empty());
        }
    }
}

#[test]
fn i2_no_at_keyword_but_a_groups_own_reaches_the_output() {
    assert_rebuilt(&[
        // In a selector, a condition or a value an engine acts on none of these. They go
        // so that this does not have to be right for `@import` to be gone.
        ("}@import 'x';p{color:red}a{color:blue}", "a{color:blue}"),
        (";@import 'x';p{color:red}a{color:blue}", "a{color:blue}"),
        (
            "@media a @import 'x' {p{color:red}}a{color:blue}",
            "a{color:blue}",
        ),
        (
            "@media print{-->@import 'x';p{color:red}a{color:blue}}",
            "@media print{a{color:blue}}",
        ),
        ("p{color:@import;width:1px}", "p{width:1px}"),
        // An import at the end of the sheet or of a group needs no `;`.
        ("a{color:blue}@import 'x'", "a{color:blue}"),
        (
            "@media print{a{color:blue}@import 'x'}b{color:red}",
            "@media print{a{color:blue}}b{color:red}",
        ),
    ]);
    let (_, dropped) = filter_stylesheet("@import 'x'").expect("within L-52");
    assert_eq!(dropped.len(), 1);
}

#[test]
fn a_rule_ends_where_an_engine_ends_it() {
    assert_rebuilt(&[
        ("@charset 'utf-8';p{color:red}", "p{color:red}"),
        // A brace in a string, a comment or brackets is not block structure.
        ("a[title='{']{color:red}", "a[title='{']{color:red}"),
        ("a/*{*/b{color:red}", "a/*{*/b{color:red}"),
        ("a:is({x:y}){color:red}", "a:is({x:y}){color:red}"),
        ("p{font-family:'}';color:red}", "p{color:red}"),
        (
            "p{color/**/:red;/* ; */width:1px/* } */}",
            "p{color:red;width:1px}",
        ),
        // Whitespace that an escape makes part of a name stays, and so does U+00A0, which
        // CSS takes for a letter.
        (".a\\ {color:red}", ".a\\ {color:red}"),
        (".a\u{a0}{color:red}", ".a\u{a0}{color:red}"),
        (".\\41  {color:red}", ".\\41 {color:red}"),
        (
            "@\\6d edia print{p{color:red}}",
            "@\\6d edia print{p{color:red}}",
        ),
        ("/* a */ p /* b */ {color:red}", "p{color:red}"),
    ]);
}

#[test]
fn a_declaration_is_judged_by_what_an_engine_reads() {
    for (style, fault) in [
        (r"color:u\72l(https://e.test/a)", Fault::Url),
        (r"color:u\72l('https://e.test/a')", Fault::Url),
        ("color:URL( https://e.test/a )", Fault::Url),
        (r"color:u\72l(a b)", Fault::Url),
        (r"width:e\78pression(alert(1))", Fault::Script),
        (r"color:java\73 cript:alert(1)", Fault::Script),
        (r"color:'java\73 cript:'", Fault::Script),
        (r"width:100v\77", Fault::Containment),
        (r"width:100\76 h", Fault::Containment),
        (r"display:f\69xed", Fault::Containment),
        ("width:calc(1px + (2 * 3VI))", Fault::Containment),
        ("width:attr(width vi)", Fault::Containment),
        ("color:@import", Fault::AtKeyword),
    ] {
        let (out, dropped) = filter_style(&format!("float:left;{style};clear:both"));
        assert_eq!(out, "float:left;clear:both", "{style}");
        assert_eq!(dropped.len(), 1, "{style}");
        assert_eq!(dropped[0].rule, fault.rule(), "{style}");
        let (out, _) = filter_stylesheet(&format!("p{{{style}}}")).expect("within L-52");
        assert_eq!(out, "", "{style}");
    }
    // A name is judged as an engine reads it, and written out plainly.
    let (out, _) = filter_style(r"po\73ition:absolute;c\6flor:red;back\67round:none");
    assert_eq!(out, "color:red;background-color:transparent");
}

#[test]
fn i5_every_viewport_unit_is_refused_and_no_ordinary_value_is() {
    for unit in allowlist::VIEWPORT_UNITS {
        let (head, tail) = unit.split_at(unit.len() - 1);
        let escaped = format!("{head}\\{:x}", tail.as_bytes()[0]);
        for unit in [(*unit).to_owned(), unit.to_uppercase(), escaped] {
            for style in [
                format!("width:100{unit}"),
                format!("height:calc(1px + 1e1{unit})"),
            ] {
                assert_eq!(filter_style(&style).0, "", "{style}");
                let html = format!("<style>p{{{style}}}</style><p style='{style}'>x</p>");
                let out = sanitize(&html).expect("a small document");
                assert!(
                    !out.html.contains("100") && !out.html.contains("1e1"),
                    "{}",
                    out.html
                );
            }
        }
    }
    for size in ["", "s", "l", "d"] {
        for axis in ["w", "h", "i", "b", "min", "max"] {
            assert!(allowlist::css_name_escapes_containment(&format!(
                "{size}v{axis}"
            )));
        }
    }
    for style in [
        "overflow:visible",
        "font-family:Avenir,'vi vb cqw'",
        "width:1em",
        "color:#1b1",
        "margin:0 1ch",
    ] {
        assert_eq!(filter_style(style).0, style);
    }
}

#[test]
fn i8_a_value_that_never_closes_is_dropped() {
    for open in [
        "rgb(1,2,3",
        "'a",
        "\"a\\",
        "a\\",
        "calc([1",
        "url(a",
        "'a\nb",
    ] {
        assert_eq!(
            filter_style(&format!("width:1px;color:{open}")).0,
            "width:1px",
            "{open}"
        );
        let sheet = format!("p{{width:1px;color:{open}");
        let (out, _) = filter_stylesheet(&sheet).expect("within L-52");
        assert_eq!(out, "p{width:1px}", "{open}");
    }
    // An open comment is not part of the value.
    assert_eq!(filter_style("color:red/* a").0, "color:red");
}

#[test]
fn i6_a_second_pass_changes_nothing() {
    // Every run of three of these, alone, in a rule and in a group.
    const PIECES: &[&str] = &[
        "p{color:red}",
        "@media print{",
        "@import 'x';",
        "@media print;",
        "}",
        "{",
        ";",
        "(",
        ")",
        "'",
        "/*",
        "\\",
        " ",
        "-->",
        "color:",
        "url(",
        "\n",
        "\\ ",
    ];
    for a in PIECES {
        for b in PIECES {
            for c in PIECES {
                let run = format!("{a}{b}{c}");
                for css in [
                    format!("{run}q{{color:blue}}"),
                    format!("q{run}{{color:blue}}b{{color:red}}"),
                    format!("p{{color:red;{run};width:2px}}q{{color:blue}}"),
                    format!("@media all{{{run}q{{color:blue}}}}q{{color:blue}}"),
                ] {
                    let (once, _) = filter_stylesheet(&css).expect("within L-52");
                    let (twice, dropped) = filter_stylesheet(&once).expect("within L-52");
                    assert_eq!(once, twice, "{css:?}");
                    assert!(dropped.is_empty(), "{css:?}");
                    assert!(
                        Lexer::new(&once)
                            .filter_map(|l| l.at_keyword())
                            .all(|name| name == "media" || name == "supports"),
                        "{css:?} -> {once:?}"
                    );
                }
                let (once, _) = filter_style(&run);
                assert_eq!(filter_style(&once).0, once, "{run:?}");
            }
        }
    }
}

#[test]
fn nfr19_nested_brackets_do_not_exhaust_a_workers_stack() {
    // Half a million of them on 2 MB, so a frame for each could be no more than 4 bytes.
    let depth = 500_000;
    for closes in [0, depth] {
        let nested = "calc(".repeat(depth) + &")".repeat(closes);
        for html in [
            format!("<style>p{{width:{nested}}}b{{color:red}}</style>"),
            format!("<style>a{nested}{{color:red}}</style>"),
            format!("<p style=\"color:red;width:{nested}\">x</p>"),
        ] {
            let is_attribute = html.starts_with("<p");
            let out = on_a_worker_stack(html);
            // Closed, it is a value like any other. Open, it takes the rest with it.
            let kept = closes > 0 || is_attribute;
            assert_eq!(out.html.contains("color:red"), kept);
        }
    }
}
