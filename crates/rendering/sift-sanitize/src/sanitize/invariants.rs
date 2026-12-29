//! I1 through I10, asserted.
//!
//! NFR-40 requires five complementary methods: grammar-based property generation at the
//! limit boundaries, **differential testing against the real engine** (the
//! highest-value test in the suite, and the one that needs a body view), dual-parser
//! divergence over the fidelity corpus, fuzzing, and **every published mutation-XSS
//! payload as a fixed regression vector**.
//!
//! Methods 1, 3 and 5 are here. Method 2 needs an engine and belongs with the P0 webview
//! spike, which builds the instrumentation it shares with FR-33 items 4, 5 and 9 —
//! "build it once, use it twice". Method 4 needs a fuzzing harness and the corpus.

use super::*;
use sift_foundation::limits::L7_DOM_NODES;

fn clean(html: &str) -> Sanitized {
    sanitize(html).expect("within bounds")
}

// ---- I1: no script ----

#[test]
fn i1_script_elements_are_removed_with_their_contents() {
    let out = clean("<p>before</p><script>alert(1)</script><p>after</p>");
    assert!(!out.html.contains("script"));
    assert!(!out.html.contains("alert"), "script text survived as text");
    assert!(out.html.contains("before") && out.html.contains("after"));
}

#[test]
fn i1_event_handler_attributes_are_removed_in_any_position() {
    for html in [
        r#"<img src="x" onerror="alert(1)">"#,
        r#"<p onclick="alert(1)">x</p>"#,
        r#"<a href="https://e.test" onmouseover="alert(1)">x</a>"#,
        r#"<div ONLOAD="alert(1)">x</div>"#,
    ] {
        let out = clean(html);
        assert!(!out.html.to_lowercase().contains("onerror"), "{html}");
        assert!(!out.html.to_lowercase().contains("onclick"), "{html}");
        assert!(!out.html.to_lowercase().contains("onmouseover"), "{html}");
        assert!(!out.html.to_lowercase().contains("onload"), "{html}");
        assert!(!out.html.contains("alert"), "{html}");
    }
}

#[test]
fn i1_script_bearing_url_schemes_are_refused_in_any_position() {
    for html in [
        r#"<a href="javascript:alert(1)">x</a>"#,
        r#"<a href="JaVaScRiPt:alert(1)">x</a>"#,
        r#"<a href="vbscript:msgbox(1)">x</a>"#,
        r#"<a href="data:text/html,<script>alert(1)</script>">x</a>"#,
    ] {
        let out = clean(html);
        assert!(!out.html.contains("javascript:"), "{html} -> {}", out.html);
        assert!(!out.html.to_lowercase().contains("vbscript"), "{html}");
        assert!(!out.html.contains("alert"), "{html} -> {}", out.html);
    }
}

#[test]
fn i1_foreign_content_cannot_reintroduce_script() {
    // `svg` and `math` switch the tree builder into foreign content, where the parsing
    // rules differ and script can re-enter. This is the ground mutation XSS is found on.
    for html in [
        "<svg><script>alert(1)</script></svg>",
        "<math><mtext><script>alert(1)</script></mtext></math>",
        "<svg><foreignObject><script>alert(1)</script></foreignObject></svg>",
    ] {
        let out = clean(html);
        assert!(!out.html.contains("alert"), "{html} -> {}", out.html);
        assert!(!out.html.contains("script"), "{html} -> {}", out.html);
    }
}

#[test]
fn i1_script_equivalent_css_is_refused() {
    let out = clean(r#"<p style="width:expression(alert(1))">x</p>"#);
    assert!(!out.html.contains("expression"), "{}", out.html);
    let out = clean(r#"<p style="background:url(javascript:alert(1))">x</p>"#);
    assert!(!out.html.contains("javascript"), "{}", out.html);
}

// ---- I2: no implicit egress ----

#[test]
fn i2_every_fetching_position_is_rewritten() {
    let out = clean(r#"<img src="https://tracker.test/pixel.gif" alt="">"#);
    assert!(
        !out.html.contains("tracker.test"),
        "an external URL survived: {}",
        out.html
    );
    assert!(out.html.contains("sift-resource:/0"), "{}", out.html);
    assert_eq!(out.positions.len(), 1);
    assert_eq!(out.positions[0].original, "https://tracker.test/pixel.gif");
}

#[test]
fn i2_a_condemned_url_is_rewritten_too() {
    // "Every fetching position is rewritten, **including one a filter rule has already
    // condemned**." Rewriting only what will be fetched falsifies I2 while every
    // blocking test still passes — and leaves N-1 as the only defence rather than the
    // second of two.
    let out =
        clean(r#"<img src="https://doubleclick.test/ad.gif"><img src="https://ok.test/logo.png">"#);
    assert_eq!(out.positions.len(), 2, "a condemned position was skipped");
    assert!(!out.html.contains("doubleclick.test"));
}

#[test]
fn i2_no_external_scheme_survives_in_a_fetching_position() {
    for html in [
        r#"<img src="http://a.test/x">"#,
        r#"<img src="//a.test/x">"#,
        r#"<img srcset="https://a.test/x 1x">"#,
        r#"<td background="https://a.test/x">y</td>"#,
    ] {
        let out = clean(html);
        assert!(!out.html.contains("a.test"), "{html} -> {}", out.html);
    }
}

#[test]
fn i2_css_fetching_properties_are_dropped_by_name() {
    for property in [
        "background-image",
        "list-style-image",
        "border-image",
        "cursor",
        "mask",
    ] {
        let html = format!(r#"<p style="{property}:url(https://a.test/x)">y</p>"#);
        let out = clean(&html);
        assert!(
            !out.html.contains("a.test"),
            "{property} leaked: {}",
            out.html
        );
        assert!(
            out.removals.iter().any(|r| r.what == property),
            "{property} was dropped without saying why"
        );
    }
}

#[test]
fn i2_a_url_in_an_allowed_property_is_still_refused() {
    // The gap the explicit enumeration would miss: a property on the allowlist whose
    // *value* happens to carry url().
    let out = clean(r#"<p style="color:red;border-color:url(https://a.test/x)">y</p>"#);
    assert!(!out.html.contains("a.test"), "{}", out.html);
    assert!(
        out.html.contains("color:red"),
        "an innocent declaration was lost"
    );
}

// ---- I3, I4, I5 ----

#[test]
fn i3_frames_plugins_and_forms_are_removed() {
    for tag in [
        "iframe", "object", "embed", "form", "input", "textarea", "button",
    ] {
        let out = clean(&format!("<{tag}></{tag}>"));
        assert!(!out.html.contains(tag), "<{tag}> survived: {}", out.html);
    }
}

#[test]
fn i4_document_control_is_removed() {
    // `base` is the sharpest: it rewrites every relative URL in the document, so leaving
    // it would let a sender redirect positions the rewrite already handled.
    for html in [
        r#"<base href="https://evil.test/">"#,
        r#"<meta http-equiv="refresh" content="0;url=https://evil.test">"#,
        r#"<link rel="stylesheet" href="https://evil.test/x.css">"#,
        "<title>not the sender's to set</title>",
    ] {
        let out = clean(html);
        assert!(!out.html.contains("evil.test"), "{html} -> {}", out.html);
    }
}

#[test]
fn i5_containment_escapes_are_refused() {
    for value in [
        "position:fixed",
        "position:sticky",
        "width:100vw",
        "height:50vh",
    ] {
        let out = clean(&format!(r#"<p style="{value}">x</p>"#));
        let kept = value.split(':').next().expect("property");
        assert!(
            !out.html.contains(kept) || !out.html.contains(value.split(':').nth(1).unwrap()),
            "{value} survived: {}",
            out.html
        );
    }
}

// ---- I6: idempotence ----

#[test]
fn i6_sanitizing_twice_changes_nothing() {
    for html in [
        "<p>plain</p>",
        r#"<img src="https://a.test/x" alt="a">"#,
        "<div><script>alert(1)</script><b>bold</b></div>",
        r#"<table><tr><td style="color:red">cell</td></tr></table>"#,
        "<svg><script>alert(1)</script></svg>",
        // The scaffolding's whitespace, which a reparse discards or moves into a head.
        "<html>\n<head>\n<style>p{color:red}</style>\n</head>\n<body>\n<p>x</p>\n</body></html>",
        "<html><head></head><body>\n<style>p{color:red}</style>\n<style>b{color:blue}</style>\n<p>x</p></body></html>",
        "\n\n<p>x</p>",
        // Found by NFR-40's fuzzing, minimized: an ignored NUL carries the tab past the
        // point where the tree builder discards leading whitespace, and a reparse does not.
        "\0\t<",
        "\0 x",
    ] {
        let once = clean(html);
        let twice = clean(&once.html);
        assert_eq!(once.html, twice.html, "not idempotent for {html}");
    }
}

#[test]
fn i8_a_leading_newline_in_pre_survives_the_round_trip() {
    // Found by NFR-40's fuzzing once a document that will not settle became a finding,
    // minimized to the first input: the tree builder drops one newline straight after
    // `<pre>`, so each pass that serializes the text without writing that newline back
    // loses one line — a blank line the reader would have seen, and four newlines outlast
    // L-35's passes.
    for (html, text) in [
        ("<pre>\n\n\n\n", "\n\n\n"),
        ("<pre>\n\nx</pre>", "\nx"),
        ("<div><pre>\n\n\n\n\n</pre></div>", "\n\n\n\n"),
    ] {
        let once = sanitize(html).unwrap_or_else(|e| panic!("{html:?} refused: {e:?}"));
        assert!(
            once.html.contains(&format!(">\n{text}<")),
            "{html:?} lost a line: {:?}",
            once.html
        );
    }
}

#[test]
fn i9_a_leading_unicode_space_is_content_not_scaffolding() {
    // A no-break or ideographic space is text to the tree builder, which renders it in
    // the body; only tab, LF, FF, CR and space are the scaffolding's to drop.
    for (html, kept) in [
        ("&nbsp;<p>x</p>", "&nbsp;"),
        ("\u{3000}<p>x</p>", "\u{3000}"),
        (
            "<html><head></head><body>&nbsp;<p>x</p></body></html>",
            "&nbsp;",
        ),
    ] {
        let once = clean(html);
        assert!(
            once.html.contains(kept),
            "leading {kept:?} was deleted from {html}: {}",
            once.html
        );
        let twice = clean(&once.html);
        assert_eq!(once.html, twice.html, "not idempotent for {html}");
    }
}

// ---- I7: bounded ----

#[test]
fn i7_a_document_over_the_depth_bound_is_rejected_rather_than_truncated() {
    let deep = "<div>".repeat((L6_DOM_DEPTH as usize) + 10);
    assert_eq!(sanitize(&deep), Err(SanitizeError::TooDeep));
}

#[test]
fn i7_a_document_over_the_node_bound_is_rejected() {
    let wide = "<p>x</p>".repeat((L7_DOM_NODES as usize / 2) + 10);
    assert_eq!(sanitize(&wide), Err(SanitizeError::TooManyNodes));
}

#[test]
fn i7_a_tag_over_the_attribute_bound_is_rejected_before_its_cost_is_paid() {
    // 256,000 attributes took `sanitize` 16.7 s on a `body` in a release build, and was then
    // accepted. Each of these would hang the suite if the count came after the tokenizer.
    let many: String = (0..256_000).map(|i| format!(" a{i}")).collect();
    for html in [
        format!("<body{many}>x"),
        format!("<div{many}>x</div>"),
        format!("<p>x</p{many}>"),
        format!("<style></style{many}>x"),
        format!("<p>x</p><div{many}"),
    ] {
        assert_eq!(sanitize(&html), Err(SanitizeError::TooManyAttributes));
    }
}

#[test]
fn i7_the_attribute_bound_admits_exactly_its_own_number() {
    // Whatever becomes of the element: kept, unwrapped as scaffolding, dropped, or unwrapped
    // because the allowlist does not name it.
    for tag in ["div", "html", "head", "body", "script", "blink"] {
        let with = |count: u64| -> String {
            let many: String = (0..count).map(|i| format!(" a{i}")).collect();
            format!("<{tag}{many}></{tag}><p>x")
        };
        let at = clean(&with(L8_ATTRS_PER_ELEMENT));
        assert!(at.html.contains('x'), "{tag}");
        let over = sanitize(&with(L8_ATTRS_PER_ELEMENT + 1));
        assert_eq!(over, Err(SanitizeError::TooManyAttributes), "{tag}");
    }
}

#[test]
fn i7_attributes_gathered_from_repeated_tags_count_together() {
    for tag in ["html", "body"] {
        // One new name to a tag, and one that repeats, which the element does not hold twice.
        let gathered = |count: u64| -> String {
            let tags: String = (1..count).map(|i| format!("<{tag} a0 a{i}>")).collect();
            format!("{tags}<p>x")
        };
        assert!(clean(&gathered(L8_ATTRS_PER_ELEMENT)).html.contains('x'));
        let over = sanitize(&gathered(L8_ATTRS_PER_ELEMENT + 1));
        assert_eq!(over, Err(SanitizeError::TooManyAttributes), "{tag}");
    }
}

#[test]
fn i7_rejection_is_not_truncation() {
    // The rule the limits register exists to state. A truncated document is one whose
    // structure the sender chose by choosing where the cap fell — a parse-differential
    // primitive of exactly the kind I8 closes.
    let deep = "<div>".repeat((L6_DOM_DEPTH as usize) + 10);
    assert!(
        sanitize(&deep).is_err(),
        "an over-deep document produced output"
    );
}

// ---- I8: parse stability ----

#[test]
fn i8_output_reparses_to_the_same_tree() {
    // "A sanitizer that satisfies I1 through I7 and fails I8 is exploitable."
    for html in [
        "<p>plain</p>",
        "<b><i>nested</i></b>",
        "<table><tr><td>cell</td></tr></table>",
        r#"<a href="https://e.test">link</a>"#,
        "<p>unclosed",
        "<div><p>improperly<div>nested</p></div>",
    ] {
        assert!(
            check_parse_stability(html).expect("bounded"),
            "unstable for {html}"
        );
    }
}

#[test]
fn i8_a_single_pass_that_does_not_settle_is_passed_again() {
    // Found by NFR-40's fuzzing, minimized. Each single pass serializes a tree no markup
    // reparses into: an `rp` moved into a `p` by unwrapping, and headings nested by the
    // adoption agency.
    for html in ["<ruby><p><r><rp>", "<a><h1><a><h6><a>"] {
        let (once, _) = pass(html, Mode::Whole).expect("bounded");
        let (twice, _) = pass(&once.html, Mode::Whole).expect("bounded");
        assert_ne!(once.html, twice.html, "{html} no longer needs a re-pass");
        assert!(
            check_parse_stability(html).expect("settles"),
            "unstable for {html}"
        );
    }
}

#[test]
fn i8_a_re_pass_reports_the_addresses_the_sender_wrote() {
    // The later pass reads `sift-resource:/0`, not the sender's address; the broker and
    // the debug view need the sender's.
    let html = r#"<img src="https://a.example.test/0.png"><a><h1><a><h6><a><img src="https://a.example.test/1.png">"#;
    let out = clean(html);
    let originals: Vec<&str> = out.positions.iter().map(|p| p.original.as_str()).collect();
    assert_eq!(
        originals,
        [
            "https://a.example.test/0.png",
            "https://a.example.test/1.png"
        ]
    );
    assert!(out.html.contains("sift-resource:/1"));
}

#[test]
fn i8_removals_from_every_pass_are_kept() {
    let out = clean("<ruby><p><r><rp>");
    assert!(
        out.removals.iter().any(|r| r.what == "<r>"),
        "the first pass's removal was lost: {:?}",
        out.removals
    );
}

#[test]
fn i8_published_mutation_xss_vectors() {
    // NFR-40 method 5: **every published mutation-XSS payload as a permanent regression
    // vector**. These are the shapes that defeated other sanitizers by surviving the
    // serialize-then-reparse round trip as something different from what was checked.
    let vectors = [
        r#"<noscript><p title="</noscript><img src=x onerror=alert(1)>">"#,
        r#"<svg></p><style><a id="</style><img src=1 onerror=alert(1)>">"#,
        r#"<math><mtext><table><mglyph><style><!--</style><img title="--&gt;&lt;/mglyph&gt;&lt;img&Tab;src=1&Tab;onerror=alert(1)&gt;">"#,
        r#"<form><math><mtext></form><form><mglyph><style></math><img src onerror=alert(1)>"#,
        r#"<style><style/><img src=x onerror=alert(1)>"#,
        r#"<xmp><p title="</xmp><img src=x onerror=alert(1)>">"#,
        r#"<listing><p title="</listing><img src=x onerror=alert(1)>">"#,
        r#"<table><caption><svg><foreignobject><desc><table><tr><td><style><!--</style><img title="--></style><img src=x onerror=alert(1)>">"#,
        r#"<a href="javascript&colon;alert(1)">x</a>"#,
        r#"<a href="java&#115;cript:alert(1)">x</a>"#,
        r#"<img src="x" alt="" onerror=alert(1) //>"#,
        r#"<p><svg><style><img src=x onerror=alert(1)></style></svg></p>"#,
    ];
    for v in vectors {
        let out = clean(v);

        // Audited against the **re-parsed tree**, not against the bytes. A vector the
        // sanitizer handled correctly often still contains the strings `onerror` and
        // `alert` — escaped, inside an attribute value, as characters the engine will
        // render rather than execute. Grepping the output would fail those and pass
        // nothing extra.
        let violations = crate::audit::audit(&out.html);
        assert!(
            violations.is_empty(),
            "vector survived into the tree:\n  {v}\n  -> {}\n  {violations:?}",
            out.html
        );

        assert!(
            check_parse_stability(v).expect("bounded"),
            "vector is not parse-stable:\n  {v}"
        );
    }
}

// ---- I9: no content invention ----

#[test]
fn i9_no_visible_text_is_invented() {
    // Removal is permitted; addition is not. A sanitizer that helpfully inserted a
    // placeholder would be putting words in the sender's mouth.
    let out = clean("<p>only this</p>");
    let text: String = out
        .html
        .chars()
        .filter(|c| !"<>/pbodyhtmlead".contains(*c))
        .collect();
    assert!(text.trim() == "only this" || out.html.contains("only this"));
    assert!(
        !out.html.contains("removed"),
        "the sanitizer narrated its own work"
    );
    assert!(!out.html.contains("blocked"));
}

#[test]
fn i9_text_inside_a_disallowed_element_survives() {
    // Discarding readable text is closer to inventing an empty message than removal is.
    let out = clean("<marquee>the sender wrote this</marquee>");
    assert!(out.html.contains("the sender wrote this"), "{}", out.html);
    assert!(!out.html.contains("marquee"));
}

// ---- I10: encoding determinism ----

#[test]
fn i10_output_is_valid_utf8_for_any_input() {
    for html in [
        "<p>café</p>",
        "<p>\u{FFFD}</p>",
        "<p>日本語のテキスト</p>",
        "<p>\u{202E}reversed</p>",
        "<p>&#x41;&#66;&amp;</p>",
    ] {
        let out = clean(html);
        assert!(out.html.is_char_boundary(0));
        let _: &str = &out.html;
    }
}

// ---- NFR-50: accessibility survives sanitization ----

#[test]
fn nfr50_alternative_text_survives() {
    // Its loss is an accessibility **defect**, not a cosmetic one — and FR-29's
    // tracking-pixel heuristic treats missing alt text as a signal, so stripping it
    // would also make every image look like a tracker.
    let out = clean(r#"<img src="https://a.test/x" alt="the quarterly chart">"#);
    assert!(out.html.contains("the quarterly chart"), "{}", out.html);
}

#[test]
fn nfr50_table_structure_and_heading_level_survive() {
    let out = clean(
        r#"<h2>Section</h2><table><caption>Sales</caption><thead><tr>
               <th scope="col">Region</th></tr></thead><tbody><tr>
               <td headers="r1">North</td></tr></tbody></table>"#,
    );
    for expected in ["h2", "caption", "thead", "th", "scope", "headers", "tbody"] {
        assert!(
            out.html.contains(expected),
            "{expected} was stripped: {}",
            out.html
        );
    }
}

#[test]
fn nfr50_reading_order_is_preserved() {
    let out = clean("<p>first</p><p>second</p><p>third</p>");
    let f = out.html.find("first").expect("first");
    let s = out.html.find("second").expect("second");
    let t = out.html.find("third").expect("third");
    assert!(f < s && s < t, "reading order changed: {}", out.html);
}

#[test]
fn nfr50_direction_and_language_survive() {
    let out = clean(r#"<p dir="rtl" lang="he">שלום</p>"#);
    assert!(
        out.html.contains("rtl") && out.html.contains("he"),
        "{}",
        out.html
    );
}

#[test]
fn nfr50_direction_and_language_on_the_root_reach_the_content() {
    let out = clean(r#"<html dir="rtl" lang="he"><body><p>שלום</p></body></html>"#);
    assert_eq!(
        out.html,
        r#"<div dir="rtl" lang="he" id="sift-0"><p id="sift-1">שלום</p></div>"#
    );
}

#[test]
fn nfr50_the_body_declaration_overrides_the_root_one_attribute_by_attribute() {
    // `dir` from the body, `lang` from the root; an empty `lang` on the body is a
    // declaration ("unknown") and still wins.
    let out = clean(r#"<html dir="rtl" lang="he"><body dir="auto"><p>x</p></body></html>"#);
    assert!(
        out.html.starts_with(r#"<div dir="auto" lang="he" "#),
        "{}",
        out.html
    );
    let out = clean(r#"<html lang="he"><body lang=""><p>x</p></body></html>"#);
    assert!(out.html.starts_with(r#"<div lang="" "#), "{}", out.html);
}

#[test]
fn nfr50_no_other_scaffolding_attribute_is_carried() {
    let out = clean(
        r#"<html dir="rtl" xmlns="http://www.w3.org/1999/xhtml" class="x"><body onload="alert(1)" bgcolor="red" style="color:red" background="https://t.example/p.gif"><p>x</p></body></html>"#,
    );
    assert_eq!(
        out.html,
        r#"<body bgcolor="red" style="color:red"><div dir="rtl" id="sift-0"><p id="sift-1">x</p></div></body>"#
    );
    assert!(out.positions.is_empty(), "{:?}", out.positions);
}

#[test]
fn a_root_with_nothing_to_carry_is_unwrapped_as_before() {
    let out = clean(r#"<html><body class="b"><p>x</p></body></html>"#);
    assert_eq!(out.html, r#"<p id="sift-0">x</p>"#);
}

#[test]
fn i6_the_carried_root_declarations_are_idempotent() {
    for html in [
        r#"<html dir="rtl" lang="he"><head><style>p{color:red}</style></head><body><p>a</p> <p>b</p></body></html>"#,
        r#"<html lang="ja"><body dir="auto">text before <b>bold</b></body></html>"#,
        r#"<body dir="rtl"></body>"#,
    ] {
        let once = clean(html);
        let twice = clean(&once.html);
        assert_eq!(once.html, twice.html, "not idempotent for {html}");
        assert!(
            once.html.starts_with("<style") || once.html.starts_with("<div dir"),
            "the root declaration was not carried: {}",
            once.html
        );
    }
}

// ---- The stripping that another decision depends on ----

#[test]
fn legacy_word_processor_markup_is_stripped_as_a_regression_vector() {
    // Asserted **directly** rather than left as an inference from three independent
    // allowlist rules, because the dark transform's input contract depends on it and a
    // future allowlist edit could reintroduce it silently.
    let out = clean(
        r#"<!--[if gte mso 9]><xml><o:OfficeDocumentSettings/></xml><![endif]-->
               <o:p>vendor namespaced</o:p>
               <p style="mso-line-height-rule:exactly;color:red">text</p>"#,
    );
    assert!(
        !out.html.contains("[if"),
        "conditional comment survived: {}",
        out.html
    );
    assert!(!out.html.contains("OfficeDocumentSettings"));
    assert!(
        !out.html.contains("mso-line-height-rule"),
        "vendor CSS survived"
    );
    assert!(
        out.html.contains("color:red"),
        "an innocent declaration was lost"
    );
}

// ---- FR-33: every removal names its rule ----

#[test]
fn every_removal_carries_a_rule_identifier() {
    // FR-33 item 4 requires "a rule identifier next to every removal". A diff that says
    // something went without saying why is a diff nobody can act on.
    let out = clean(r#"<script>x</script><p onclick="y" style="position:fixed">z</p>"#);
    assert!(!out.removals.is_empty());
    for r in &out.removals {
        assert!(!r.rule.is_empty() && !r.what.is_empty(), "{r:?}");
    }
}

#[test]
fn hostile_input_never_panics() {
    // NFR-19, over the shapes a tree builder finds hardest.
    for html in [
        "",
        "<",
        "<<<<<<",
        "</p></p></p>",
        "<a href=",
        "<p style=",
        "<!--",
        "<![CDATA[x]]>",
        "<p>\u{0000}</p>",
        &"<b>".repeat(200),
        &"&".repeat(10_000),
    ] {
        let _ = sanitize(html);
    }
}

// -----------------------------------------------------------------------
// Stylesheets. The element I4 never named, and the serialization hazard
// that is the reason its contents are rebuilt rather than filtered.
// -----------------------------------------------------------------------

#[test]
fn a_stylesheet_survives_because_the_cascade_needs_something_to_resolve() {
    // D-27's cascade is selector matching, specificity, media queries and inheritance.
    // None of those has meaning over inline attributes alone, and L-9 bounds
    // declarations "across all stylesheets and style attributes".
    let out = clean("<style>p { color: red }</style><p>x</p>");
    assert!(out.html.contains("<style>"), "{}", out.html);
    assert!(out.html.contains("color:red"), "{}", out.html);
}

#[test]
fn a_stylesheet_cannot_close_its_own_element() {
    // The shape of half the published mutation-XSS corpus. A `<style>` element is raw
    // text, so there is nothing to escape into — the answer is to regenerate.
    let out = clean("<style>p{color:red}</style ><img src=x onerror=alert(1)>");
    assert!(!out.html.contains("onerror"), "{}", out.html);
    let out = clean(r"<style>a{content:'</style><img src=x onerror=alert(1)>'}</style>");
    assert!(!out.html.contains("onerror"), "{}", out.html);
}

#[test]
fn a_stylesheet_containing_a_less_than_sign_is_dropped_whole() {
    // Legitimate CSS does not contain one, and the alternative is deciding character by
    // character which `<` is safe.
    let out = clean("<style>p{color:red}\n/* < */</style><p>x</p>");
    assert!(!out.html.contains("<style>"), "{}", out.html);
    assert!(out.html.contains("x"), "{}", out.html);
}

#[test]
fn nothing_the_sender_wrote_in_a_stylesheet_is_copied_through() {
    // The property that makes the breakout impossible rather than merely unlikely.
    let out = clean("<style>p{color:red;-sift-unknown:whatever the sender likes}</style>");
    assert!(!out.html.contains("whatever"), "{}", out.html);
}

#[test]
fn a_stylesheet_is_held_to_the_same_property_allowlist_as_an_attribute() {
    let out = clean("<style>p{color:red;position:fixed;behavior:url(x.htc)}</style>");
    assert!(out.html.contains("color:red"), "{}", out.html);
    assert!(!out.html.contains("position"), "{}", out.html);
    assert!(!out.html.contains("behavior"), "{}", out.html);
}

#[test]
fn a_stylesheet_cannot_carry_a_fetching_position() {
    // I2. The element allowlist does not see these, which is why they are enumerated by
    // name rather than left to fall off the end of a list.
    for css in [
        "@import url(https://evil.test/x.css);",
        "@font-face { src: url(https://evil.test/f.woff) }",
        "p { background-image: url(https://evil.test/p.gif) }",
    ] {
        let out = clean(&format!("<style>{css}</style><p>x</p>"));
        assert!(!out.html.contains("evil.test"), "{css} -> {}", out.html);
    }
}

#[test]
fn i2_a_dropped_rule_is_recorded_by_the_name_that_fetches() {
    for (css, what) in [
        ("@import 'x' @y;", "@import"),
        ("p @import 'x' {color:red}", "@import"),
        ("@font-face @y {src:url(x)}", "@font-face"),
    ] {
        let out = clean(&format!("<style>{css}</style>"));
        let [removal] = &out.removals[..] else {
            panic!("{css}: {:?}", out.removals)
        };
        assert_eq!(removal.what, what, "{css}");
        assert!(removal.rule.starts_with("I2 "), "{css}: {}", removal.rule);
    }
}

#[test]
fn a_media_query_survives_because_the_cascade_evaluates_it() {
    let out = clean("<style>@media (max-width: 600px) { p { color: red } }</style>");
    assert!(out.html.contains("@media"), "{}", out.html);
    assert!(out.html.contains("color:red"), "{}", out.html);
}

#[test]
fn a_senders_own_dark_mode_declaration_reaches_the_transform() {
    // FR-32 is read off the stylesheet. Dropping `<style>` made it unreachable, which is
    // the second thing the defect cost.
    let out = clean(
        "<style>@media (prefers-color-scheme: dark) { body { color: #ffffff } }</style><p>x</p>",
    );
    assert!(
        crate::transform_input_declares_dark_mode(&out.html),
        "{}",
        out.html
    );
}

#[test]
fn an_empty_stylesheet_leaves_no_empty_element_behind() {
    let out = clean("<style>@import url(x);</style><p>y</p>");
    assert!(!out.html.contains("<style>"), "{}", out.html);
}

#[test]
fn an_unterminated_stylesheet_does_not_hang_or_leak() {
    let out = clean("<style>p{color:red");
    assert!(!out.html.contains("<script"), "{}", out.html);
}

#[test]
fn an_unbalanced_brace_in_a_declaration_value_settles_within_l35() {
    // I8, D-121. Kept, each `{` in the value swallowed one `}` the rebuild appended, so
    // the pass count was the sender's to pick and no value of L-35 was enough. `clean`
    // fails on `SanitizeError::Unstable`, so reaching the assertions is the fixed point.
    for braces in 1..=16 {
        let opens = "{".repeat(braces);
        for html in [
            format!("<style>a{{color:{opens}</style>"),
            format!("<style>a{{color:red;background-color:{opens}</style><p>x</p>"),
            format!("<style>@media screen{{a{{color:{opens}</style>"),
            format!("<p style=\"color:{opens}\">x</p>"),
        ] {
            let out = clean(&html);
            // No brace the sender wrote in a value survives into the output.
            assert!(!out.html.contains(":{"), "{html} -> {}", out.html);
            assert!(!out.html.contains("{{"), "{html} -> {}", out.html);
        }
    }
    // The declarations beside the brace survive; only the one carrying it goes.
    let out = clean("<style>a{color:red;background-color:{{</style><p>x</p>");
    assert!(out.html.contains("a{color:red}"), "{}", out.html);
    assert!(!out.html.contains("background-color"), "{}", out.html);
    // A closing brace in an attribute's value is refused the same way.
    let out = clean("<p style=\"color:red;background-color:}\">x</p>");
    assert!(out.html.contains("color:red"), "{}", out.html);
    assert!(!out.html.contains('}'), "{}", out.html);
}
