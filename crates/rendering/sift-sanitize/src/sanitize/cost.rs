//! I7 as a bound on time: what sanitizing costs, counted rather than timed.

use super::tags::{fed_before_refusal, steps};
use super::*;
use sift_foundation::limits::{L1_BODY_PART_BYTES, L57_TREE_STEPS};
use std::cell::Cell;

thread_local! {
    /// How many children [`remove_text_before`] has gone through. Everything that takes a
    /// child out of the leading run has to go through it, or the test below cannot see it.
    pub(super) static CHILDREN_MOVED: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn a_leading_run_of_whitespace_is_removed_in_one_go() {
    // The comments are dropped first, which leaves 60,000 separate nodes of whitespace.
    let repeats = 60_000;
    let run = " <!---->".repeat(repeats);
    let style = "<style>p{color:red}</style>";
    CHILDREN_MOVED.set(0);
    let out = sanitize(&format!("<head>{run}{style}{run}{style}\t x ")).expect("within bounds");
    let sheets = out.html.matches("<style>").count();
    assert_eq!((sheets, out.html.ends_with("</style>x ")), (2, true));
    // Once through the first pass's list, where the tab and the space are a node of their own,
    // and once through the short one it leaves.
    let children = 2 * repeats + 4;
    assert_eq!(CHILDREN_MOVED.get(), children + 3);
}

#[test]
fn a_document_whose_tags_cost_too_many_steps_is_refused() {
    let numbered = |count: usize, tag: &str| -> String {
        (0..count)
            .map(|i| tag.replace('N', &i.to_string()))
            .collect()
    };
    let attributes: String = (0..250).rev().map(|i| format!(" a{i}")).collect();
    for (name, html) in [
        // 6 KB, whose output of 5 MB is what costs too much to parse again.
        (
            "copies",
            format!("<p>{}{}", numbered(310, "<b id=N>"), "<p>x".repeat(800)),
        ),
        // Each tag's attributes are sorted again for every entry it is compared with.
        (
            "attributes",
            format!(
                "<p>{}{}",
                numbered(100, &format!("<b{attributes} id=N>")),
                numbered(300, &format!("<b{attributes} id=yN></b>"))
            ),
        ),
        // Each closed cell leaves a marker behind for every later tag to step over.
        (
            "markers",
            format!(
                "<table>{}{}",
                "<td><object></td>".repeat(20_000),
                "<b></b>".repeat(20_000)
            ),
        ),
        // The table keeps the `b` out of scope, so it stays open, and each end tag copies it.
        (
            "end tags",
            format!("<b{attributes}><table>{}", "</b>".repeat(150_000)),
        ),
    ] {
        assert_eq!(sanitize(&html), Err(SanitizeError::TooMuchWork), "{name}");
    }
}

#[test]
fn an_end_tag_that_matches_nothing_costs_steps_for_each_open_element() {
    for depth in [50, 100, 500] {
        let with = |end: usize| steps(&format!("{}{}", "<span>".repeat(depth), "</q>".repeat(end)));
        let each = (with(200) - with(100)) / 100;
        // Asked for its name and whether it is special, as is `body` above them.
        let least = 2 * depth as u64;
        assert!((least..least + 10).contains(&each), "{each} at {depth}");
        // 1 MB of them under 500 elements is refused, and so all the more are 8 MB.
        assert!(depth < 500 || each * 250_000 > L57_TREE_STEPS, "{each}");
    }
}

#[test]
fn looking_for_one_element_and_moving_a_block_cost_steps_too() {
    let added = |open: &str, tag: &str| steps(&format!("{open}{tag}")) - steps(open);
    // Before each line break, whether the `b` is still open is asked of every element after it.
    let under = |depth: usize| added(&format!("<b>{}", "<span>".repeat(depth)), "<br>");
    assert!((400..410).contains(&(under(450) - under(50))));
    // Closing the `b` moves the block, and then what is in it, 1,000 children each time.
    let block = format!("<b><p>{}", "<br>".repeat(1_000));
    assert!(added(&block, "</b>") >= 2_000);
}

#[test]
fn a_formatting_tag_costs_steps_for_each_entry_it_is_compared_with() {
    let list = |name: &str, count: usize| -> String {
        (0..count).map(|i| format!("<{name} id={i}>")).collect()
    };
    let added = |open: &str, tag: &str| steps(&format!("{open}{tag}")) - steps(open);
    let (short, long) = (list("b", 100), list("b", 200));
    let same = added(&short, "<b id=x>");
    assert!(added(&long, "<b id=x>") > same * 19 / 10);
    assert!(same > 10 * added(&list("i", 100), "<b id=x>"));
    // The attributes on either side count, and what their values hold.
    let many: String = (0..100).map(|i| format!(" a{i}")).collect();
    assert!(added(&short, &format!("<b{many}>")) > 10 * same);
    assert!(added(&short, &format!("<b id={}>", "x".repeat(100_000))) > 10 * same);
    // An end tag is compared by name alone, which the open elements above it do not show.
    let closed = format!("<div>{}</div>", list("b", 100));
    assert!(added(&format!("{closed}<p>"), "</u>") >= 100);
}

#[test]
fn a_tag_that_copies_an_entry_costs_steps_for_each_of_its_attributes() {
    let added = |open: &str, tag: &str| steps(&format!("{open}{tag}")) - steps(open);
    let attributes: String = (0..200).map(|i| format!(" a{i}")).collect();
    let copied = |open: &str, tag: &str| {
        added(&format!("<{open}{attributes}><table>"), tag)
            - added(&format!("<{open}><table>"), tag)
    };
    // The entry is copied before the builder looks at whether it is in scope, and an end tag
    // that finds it is not leaves everything as it was, for the next one to copy again.
    for (open, tag) in [("b", "</b>"), ("a", "</a>"), ("nobr", "</nobr>")] {
        assert!(copied(open, tag) >= 8 * 200, "{tag}");
        assert_eq!(copied(open, tag), copied(open, &tag.repeat(2)) / 2, "{tag}");
    }
    // Two start tags close an open element of their own name in the same way. Each is also
    // compared with the entry, as every formatting start tag is, `b` among them.
    for name in ["a", "nobr"] {
        let start = format!("<{name}>");
        assert!(
            copied(name, &start) >= copied("b", "<b>") + 8 * 200,
            "{start}"
        );
    }
    // An entry of another name is not copied.
    assert_eq!(copied("b", "</i>"), 0);
}

#[test]
fn many_different_names_are_refused_long_before_the_message_ends() {
    let numbered = |count: usize, tag: &str| -> String {
        (0..count)
            .map(|i| tag.replace('N', &format!("z{i:07}")))
            .collect()
    };
    let tags = 250_000;
    let attributes: String = (0..3_200)
        .map(|t| {
            let names = (0..256).map(|i| format!(" z{:07}", t * 256 + i));
            format!("<p{}>", names.collect::<String>())
        })
        .collect();
    // The parse stops where the sum of the names so far passes the bound: about 11,180 of them.
    for (name, html, most) in [
        ("attributes", attributes, 11_300 * 10),
        ("start tags", numbered(tags, "<N></N>"), 8_000 * 21),
        ("end tags", numbered(tags, "</N>"), 11_300 * 11),
        ("end tags' own", numbered(tags, "</p N>"), 11_300 * 14),
    ] {
        let (fed, refusal) = fed_before_refusal(&html);
        assert_eq!(refusal, SanitizeError::TooMuchWork, "{name}");
        assert!(fed < most, "{fed} bytes of {name}");
    }
}

#[test]
fn a_long_name_costs_steps_for_each_different_one_whenever_it_is_written() {
    let names = |count: usize| -> String {
        (0..count)
            .map(|i| format!("<p long-name-{i}></p>"))
            .collect()
    };
    let added = |open: &str, tag: &str| steps(&format!("{open}{tag}")) - steps(open);
    let extra = |count: usize, tag: &str| {
        added(&names(count), &format!("<p {tag}></p>")) - added(&names(count), "<p></p>")
    };
    for count in [10, 1_000] {
        // One that is there already, the first of all included, costs as much as the rest.
        for old in ["long-name-0", "LONG-NAME-0=x", "long-name-9"] {
            assert_eq!(extra(count, old), 4 * count as u64, "{old}");
        }
        assert_eq!(extra(count, "long-name-x"), 4 * (count as u64 + 1));
        // Held in place, or known to the parser from the start.
        for free in ["short-n", "cellpadding", "title='long-name-0'"] {
            assert_eq!(extra(count, free), 0, "{free}");
        }
    }
    // Three bytes each once read, so this one is too long to be held in place.
    assert_eq!(extra(10, "\0\0\0"), 4 * 11);
}

#[test]
fn mail_with_many_names_of_its_own_stays_well_inside() {
    // Fifty names no parser knows, one in every tag: more of both than templates write.
    let html: String = (0..3_000)
        .map(|i| {
            let name = i % 50;
            format!("<p data-template-{name}=\"{i}\">a line of text to go with it</p>\n")
        })
        .collect();
    let most = steps(&html) * L1_BODY_PART_BYTES / html.len() as u64;
    assert!(most < L57_TREE_STEPS / 3, "{most}");
}

#[test]
fn large_mail_with_hundreds_of_names_of_its_own_is_accepted() {
    // A megabyte, as a page builder writes it: each component's own name on every element
    // in it, or a field's on every row.
    let lines = |line: &dyn Fn(usize) -> String| -> String {
        let mut html = String::new();
        let mut written = 0;
        while html.len() < 1_000_000 {
            html.push_str(&line(written));
            written += 1;
        }
        html
    };
    for names in [200, 400, 800] {
        let scoped = lines(&|i| {
            let scope = 1_000_000_000 + i % names;
            format!("<p _nghost-ng-c{scope} _ngcontent-ng-c{scope}>a line of text</p>\n")
        });
        let data = lines(&|i| {
            let fields = (0..10).map(|k| format!(" data-field-{}=\"{i}\"", (i * 10 + k) % names));
            format!("<p{}>a line of text</p>\n", fields.collect::<String>())
        });
        for (shape, html) in [("scoped", scoped), ("data", data)] {
            assert!(sanitize(&html).is_ok(), "{names} {shape}");
        }
    }
}

#[test]
fn mail_deeper_than_a_real_chain_stays_well_inside() {
    // Everything below 120 quotes of two elements each: of the shapes measured for D-149, the
    // one that costs the most. The steps grow with the length, so a short message says what
    // one as long as L-1 comes to.
    let block = "<div><font color=blue><span>some quoted text</span></font></div><p>and more of \
                 it, to the length of a line that somebody wrote in reply to it, and then a \
                 little further</p>";
    let html = format!("{}{}", "<blockquote><div>".repeat(120), block.repeat(300));
    let most = steps(&html) * L1_BODY_PART_BYTES / html.len() as u64;
    assert!(most < L57_TREE_STEPS / 3, "{most}");
}
