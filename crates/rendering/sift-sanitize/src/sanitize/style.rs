//! Style filtering: a `<style>` element's stylesheet and a `style` attribute's declarations.

use super::{Removal, State, Verdict};
use crate::allowlist;
use crate::dom::{Handle, Node, NodeData};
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

    let (rebuilt, dropped) = filter_stylesheet(&source);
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

/// Rebuild a stylesheet, rule by rule.
///
/// The structure a sender can write is: at-rules with a block, at-rules without, and
/// ordinary rules. Only two at-rules survive, and both are conditions D-27's cascade
/// evaluates rather than things that fetch: `@media` and `@supports`. `@import` and
/// `@font-face` are fetching positions and go, by name, so the reason is specific.
fn filter_stylesheet(css: &str) -> (String, Vec<Removal>) {
    let mut out = String::new();
    let mut dropped = Vec::new();
    let mut rest = css;

    while let Some(open) = rest.find('{') {
        let prelude = rest[..open].trim().to_owned();
        let (block, after) = take_block(&rest[open..]);
        rest = after;

        if let Some(at) = prelude.strip_prefix('@') {
            let name = at
                .split(|c: char| c.is_whitespace() || c == '(')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            // A conditional group. Its contents are ordinary rules, so recurse; the
            // condition itself is what D-27 evaluates and FR-32 reads.
            if matches!(name.as_str(), "media" | "supports") {
                let (inner, mut inner_dropped) = filter_stylesheet(&block);
                dropped.append(&mut inner_dropped);
                if !inner.trim().is_empty() {
                    out.push_str(&prelude);
                    out.push('{');
                    out.push_str(&inner);
                    out.push('}');
                }
                continue;
            }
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
        let (declarations, mut d) = filter_style(&block);
        dropped.append(&mut d);
        if declarations.is_empty() {
            continue;
        }
        out.push_str(&prelude);
        out.push('{');
        out.push_str(&declarations);
        out.push('}');
    }

    // Anything after the last block is a rule with no block. It declares nothing, so there
    // is nothing to keep.
    (out, dropped)
}

/// Split `{...}` from what follows, honouring nesting.
fn take_block(text: &str) -> (String, &str) {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (text[1..index].to_owned(), &text[index + 1..]);
                }
            }
            _ => {}
        }
    }
    // Unterminated. Everything left is the block, and there is nothing after it.
    (text[1..].to_owned(), "")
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
