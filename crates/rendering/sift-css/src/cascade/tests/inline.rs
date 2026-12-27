//! A style attribute is read by its tokens, as a stylesheet is (#447).

use super::*;

/// What one element computes to from its style attribute alone.
fn computed(style: &str) -> Computed {
    let nodes = [node("p", None)];
    resolve_css("", &nodes, &[Some(style.to_owned())]).remove(0)
}

/// What the one declaration in `style` is, and whether it is important.
fn only(style: &str) -> (String, String, bool) {
    let mut declarations = parse_inline(style, &mut |_| {});
    assert_eq!(declarations.len(), 1, "{style}: {declarations:?}");
    let d = declarations.remove(0);
    (d.property, d.value, d.important)
}

#[test]
fn a_comment_a_string_and_an_escape_are_read_as_an_engine_reads_them() {
    for (style, expected) in [
        ("color:/*;*/red", "red"),
        ("color:r\\65 d", "red"),
        ("c\\6flor:red", "red"),
        ("color/**/:/**/red/**/", "red"),
        ("COLOR : red ;", "red"),
        ("color:rgb(1;2)", "rgb(1;2)"),
        ("color:rgb(1, 2, 3)", "rgb(1, 2, 3)"),
        ("color:blue;;color:red", "red"),
    ] {
        let c = computed(style);
        assert_eq!(
            c.get("color").map(String::as_str),
            Some(expected),
            "{style}"
        );
        assert_eq!(c.len(), 1, "{style}: {c:?}");
    }
    let c = computed("font-family:\"a;color:blue;b\"");
    assert_eq!(
        c.get("font-family").map(String::as_str),
        Some("\"a;color:blue;b\"")
    );
    assert!(!c.contains_key("color"), "{c:?}");
}

#[test]
fn important_is_read_from_its_tokens() {
    for style in [
        "color:red!important",
        "color:red ! important",
        "color:red !/**/IMPORTANT ;",
        "color:red !\\69mportant",
        "color:red\n!\nimportant\n",
    ] {
        assert_eq!(
            only(style),
            ("color".into(), "red".into(), true),
            "{style:?}"
        );
    }
    for style in [
        "color:important",
        "color:red important",
        "color:red\\!important",
        "color:\"red !important\"",
        "color:red !important x",
        "color:red ! x important",
        "color:f(red !important)",
    ] {
        let (_, value, important) = only(style);
        assert!(!important, "{style:?}");
        assert_eq!(crate::colour::parse(&value), None, "{style:?}");
    }
    // The stylesheet's declarations are read by the same code.
    let nodes = [node("p", None)];
    let c = resolve_css("p{color:red ! important}p{color:blue}", &nodes, &[]);
    assert_eq!(c[0].get("color").map(String::as_str), Some("red"));
}

#[test]
fn something_that_belongs_in_no_value_does_not_leave_a_colour_behind() {
    // An engine drops each of these. Passed over in silence, the odd token would leave `red`.
    for style in [
        "color:red}",
        "color:red)",
        "color:red]",
        "color:red{}",
        "color:red-->",
        "color:red'\n'",
        "color:url(a b)red",
    ] {
        let c = computed(style);
        let colour = c.get("color").and_then(|v| crate::colour::parse(v));
        assert_eq!(colour, None, "{style:?}: {c:?}");
    }
    for style in ["}color:red", "{}color:red", ")color:red"] {
        assert!(!computed(style).contains_key("color"), "{style:?}");
    }
}

#[test]
fn nfr19_a_deeply_bracketed_style_does_not_exhaust_a_workers_stack() {
    // An overflow aborts the test binary, so returning at all is the assertion that there was
    // none. At this size a call per level has less than twenty bytes of stack.
    const BYTES: usize = 1024 * 1024;
    for (before, open, close) in [
        ("color:", "f(", ")"),
        ("color:", "(", ")"),
        ("color:", "[", "]"),
        ("color:", "{", "}"),
        ("color:rgb(", "(", ")"),
        ("", "(", ")"),
        ("", "{", "}"),
    ] {
        let depth = BYTES / (open.len() + close.len());
        let unclosed = before.to_owned() + &open.repeat(BYTES / open.len());
        let closed = before.to_owned() + &open.repeat(depth) + &close.repeat(depth);
        for style in [unclosed, closed] {
            std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn(move || {
                    if let Some(colour) = computed(&style).get("color") {
                        assert_eq!(crate::colour::parse(colour), None);
                    }
                })
                .expect("a thread")
                .join()
                .expect("no panic");
        }
    }
}
