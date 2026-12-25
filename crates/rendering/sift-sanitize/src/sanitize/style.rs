//! Style filtering: a `<style>` element's stylesheet and a `style` attribute's declarations.

use super::{Removal, State, Verdict};
use crate::allowlist;
use crate::dom::{Handle, Node, NodeData};
use sift_foundation::limits::L52_CSS_GROUP_DEPTH;
use std::cell::RefCell;

/// Rebuild a `<style>` element's contents, or drop the element.
///
/// # The serialization hazard, and why the text is regenerated rather than filtered
///
/// A `<style>` element's contents are **raw text**: the serializer writes them out
/// unescaped, because that is what the HTML specification requires. So a stylesheet
/// containing `</style>` closes the element on the way back in, and everything after it is
/// markup the sanitizer never examined. That is not a corner case — it is the shape of half
/// the published mutation-XSS corpus, and I8 exists for it.
///
/// The answer is not to escape, because there is nothing to escape *into*: raw text has no
/// entity syntax. It is to **regenerate**. The stylesheet that comes out is built from
/// property-value pairs that each passed the same allowlist a `style` attribute passes, and
/// from selector text that has been refused if it contains a `<` at all. Nothing the sender
/// wrote is copied through verbatim, so there is no path by which `</style>` reaches the
/// serializer.
///
/// A stylesheet containing `<` anywhere drops the whole element. Legitimate CSS does not
/// contain one, and the alternative is deciding character by character which `<` is safe.
pub(super) fn filter_style_element(node: &Handle, state: &RefCell<State>) -> Verdict {
    let mut source = String::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            source.push_str(&contents.borrow());
        }
    }

    if source.contains('<') {
        state.borrow_mut().removals.push(Removal {
            rule: "I8 parse stability — a stylesheet containing `<` cannot be raw text",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    }

    let Some((rebuilt, dropped)) = filter_stylesheet(&source) else {
        state.borrow_mut().removals.push(Removal {
            rule: "I7 bounded — conditional groups nested past L-52",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    };
    for d in dropped {
        state.borrow_mut().removals.push(d);
    }
    if rebuilt.trim().is_empty() {
        return Verdict::Drop;
    }
    // Replace the children with the regenerated text. Nothing of the sender's survives.
    let text = Node::new(NodeData::Text {
        contents: RefCell::new(rebuilt.into()),
    });
    *node.children.borrow_mut() = vec![text];
    Verdict::Keep
}

/// A conditional group [`filter_stylesheet`] is inside.
struct Group {
    /// Where its prelude begins in the output, to undo it if nothing inside survives.
    start: usize,
    /// Where its contents begin in the output.
    body: usize,
}

/// Rebuild a stylesheet, rule by rule, or `None` if its groups nest past L-52.
///
/// The structure a sender can write is: at-rules with a block, at-rules without, and
/// ordinary rules. Only two at-rules survive, and both are conditions D-27's cascade
/// evaluates rather than things that fetch: `@media` and `@supports`. `@import` and
/// `@font-face` are fetching positions and go, by name, so the reason is specific.
///
/// One pass over the text with the open groups on a list, **not a call per group**: a group
/// nests inside one text node, where L-6 does not see it, and a stack the sender can exhaust
/// aborts the process (NFR-19). Nor is a group's text copied or searched for its end first,
/// which would cost time in proportion to the square of the depth.
fn filter_stylesheet(css: &str) -> Option<(String, Vec<Removal>)> {
    let mut out = String::new();
    let mut dropped = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    // Where the prelude being read begins, and how far the search for its block has reached.
    let mut start = 0;
    let mut at = 0;

    while let Some(found) = css[at..].find(['{', '}']) {
        let brace = at + found;
        at = brace + 1;

        if css.as_bytes()[brace] == b'}' {
            // Outside every group it closes nothing, and stays part of the prelude.
            if let Some(group) = groups.pop() {
                close(&group, &mut out);
                start = at;
            }
            continue;
        }

        let prelude = css[start..brace].trim();
        let at_rule = prelude.strip_prefix('@').map(|at| {
            at.split(|c: char| c.is_whitespace() || c == '(')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        });

        // A conditional group. Its contents are ordinary rules, so the pass goes on into it;
        // the condition itself is what D-27 evaluates and FR-32 reads.
        if matches!(at_rule.as_deref(), Some("media" | "supports")) {
            if groups.len() as u64 >= L52_CSS_GROUP_DEPTH {
                return None;
            }
            let group_start = out.len();
            out.push_str(prelude);
            out.push('{');
            groups.push(Group {
                start: group_start,
                body: out.len(),
            });
            start = at;
            continue;
        }

        let (block, after) = take_block(&css[brace..]);
        at = css.len() - after.len();
        start = at;

        if let Some(name) = at_rule {
            dropped.push(Removal {
                rule: if matches!(name.as_str(), "import" | "font-face") {
                    "I2 no implicit egress — CSS fetching position"
                } else {
                    "not on the CSS at-rule allowlist"
                },
                what: format!("@{name}"),
            });
            continue;
        }

        if prelude.is_empty() {
            continue;
        }
        let (declarations, mut d) = filter_style(block);
        dropped.append(&mut d);
        if declarations.is_empty() {
            continue;
        }
        out.push_str(prelude);
        out.push('{');
        out.push_str(&declarations);
        out.push('}');
    }

    // Anything after the last block is a rule with no block. It declares nothing, so there
    // is nothing to keep. A group the sender never closed ends where the sheet does.
    while let Some(group) = groups.pop() {
        close(&group, &mut out);
    }
    Some((out, dropped))
}

/// End a group: close its block, or take back its prelude if nothing inside it survived.
fn close(group: &Group, out: &mut String) {
    if out.len() == group.body {
        out.truncate(group.start);
    } else {
        out.push('}');
    }
}

/// Split `{...}` from what follows, honouring nesting.
fn take_block(text: &str) -> (&str, &str) {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (&text[1..index], &text[index + 1..]);
                }
            }
            _ => {}
        }
    }
    // Unterminated. Everything left is the block, and there is nothing after it.
    (&text[1..], "")
}

/// Filter a `style` attribute's declarations.
pub(super) fn filter_style(value: &str) -> (String, Vec<Removal>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for declaration in value.split(';') {
        let Some((property, v)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let v_lower = v.trim().to_ascii_lowercase();

        if property.is_empty() {
            continue;
        }

        // A property that fetches, dropped by name rather than by not being on the
        // allowlist — so that the reason is specific and the debug view can say which.
        if allowlist::css_property_fetches(&property) {
            dropped.push(Removal {
                rule: "I2 no implicit egress — CSS fetching position",
                what: property,
            });
            continue;
        }

        if !allowlist::css_property_allowed(&property) {
            dropped.push(Removal {
                rule: "not on the CSS property allowlist",
                what: property,
            });
            continue;
        }

        // I1: no script-equivalent CSS construct. `expression()` executes, and `url()` in an
        // allowed property would be a fetching position the enumeration above missed.
        if v_lower.contains("expression(") || v_lower.contains("javascript:") {
            dropped.push(Removal {
                rule: "I1 no script",
                what: property,
            });
            continue;
        }
        if v_lower.contains("url(") {
            dropped.push(Removal {
                rule: "I2 no implicit egress — url() in an allowed property",
                what: property,
            });
            continue;
        }

        // I8: a brace is block structure, not a value. Kept, it lets the sender decide what
        // the regenerated stylesheet's blocks are: an unterminated `a{color:{{{{` swallows
        // the `}` the rebuild closes the rule with, so each pass adds one more and the output
        // settles only when the sender's count is balanced — a pass count the sender picks,
        // which L-35 cannot bound. Dropped, every block the rebuild emits is balanced by
        // construction, and a second pass reproduces it.
        if v.contains(['{', '}']) {
            dropped.push(Removal {
                rule: "I8 parse stability — a brace in a declaration value",
                what: property,
            });
            continue;
        }

        // I5: containment. Fixed and sticky positioning leave the flow; viewport units are
        // measured against the viewport rather than the body view's box. Either lets a
        // message draw outside the area the reader gave it.
        if allowlist::CONTAINMENT_ESCAPES
            .iter()
            .any(|e| v_lower.contains(e))
        {
            dropped.push(Removal {
                rule: "I5 containment",
                what: property,
            });
            continue;
        }

        kept.push(format!("{property}:{}", v.trim()));
    }
    (kept.join(";"), dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitize::{Sanitized, sanitize};
    use sift_foundation::limits::{L1_BODY_PART_BYTES, L6_DOM_DEPTH};

    const MEDIA: &str = "@media screen{";
    const SUPPORTS: &str = "@supports (color:red){";
    const PAST_L52: &str = "I7 bounded — conditional groups nested past L-52";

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
}
