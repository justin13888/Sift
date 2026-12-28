//! The handle the sanitizer gives every element it keeps.
//!
//! It is an `id` because the dark transform writes a rule for each element, and WebKit's time for
//! rules that name an attribute of Sift's own grew with the square of the message. For rules that
//! name an `id` it does not (D-150).
//!
//! No `id` of the sender's survives, so nothing of theirs can be taken for a handle, and no rule
//! of theirs may name one ([`named_in`]).

use super::{Removal, State};
use crate::css::Lexer;
use cssparser::Token;
use std::cell::RefCell;

/// The attribute every kept element carries: [`HANDLE_PREFIX`], then its index in document order.
pub const ELEMENT_HANDLE: &str = "id";

/// What a handle's value begins with. The rest is digits.
pub const HANDLE_PREFIX: &str = "sift-";

/// Whether this is the value of a handle.
#[must_use]
pub fn is_handle(value: &str) -> bool {
    value.starts_with(HANDLE_PREFIX) && is_handle_in_any_case(value)
}

/// Whether this is the value of a handle once the case of its letters is ignored.
fn is_handle_in_any_case(value: &str) -> bool {
    value
        .split_at_checked(HANDLE_PREFIX.len())
        .is_some_and(|(prefix, index)| {
            // It becomes a selector, so nothing but digits.
            prefix.eq_ignore_ascii_case(HANDLE_PREFIX)
                && !index.is_empty()
                && index.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Give every kept element the handle the rest of the pipeline addresses it by.
///
/// Stage 6's transform produces per-element overrides and stage 7 has to attach them to
/// something. A selector guessed from the element's tag and classes would apply to elements
/// the transform never examined, which is how a dark mode ends up inverting half a document
/// — so the handle is assigned here, once, in the pass that decides which elements exist at
/// all.
///
/// FR-33 item 4 wants the same handle for a different reason: "a rule identifier next to
/// every removal" is only useful if a reader can find the element it happened to.
///
/// It is an attribute rather than visible text, so I9 is untouched — that invariant forbids
/// *introducing visible text*, and an attribute is neither. I6 is untouched because a second
/// pass over the same tree assigns the same indices, after the filter has dropped whatever
/// `id` was there.
pub(super) fn stamp(tag: &str, attrs: &RefCell<Vec<html5ever::Attribute>>, state: &RefCell<State>) {
    // A stylesheet is not addressable and carries no appearance of its own.
    if tag == "style" {
        return;
    }
    let index = {
        let mut s = state.borrow_mut();
        s.elements += 1;
        s.elements - 1
    };
    attrs.borrow_mut().push(html5ever::Attribute {
        // One of the parser's built-in names, so this does not search the table of names that
        // the sender fills ([`crate::dom::work`]).
        name: html5ever::QualName::new(
            None,
            html5ever::ns!(),
            html5ever::LocalName::from(ELEMENT_HANDLE),
        ),
        value: format!("{HANDLE_PREFIX}{index}").into(),
    });
}

/// The removal of a rule whose selectors name a handle.
///
/// The handle is Sift's, so no rule of a sender's may aim at an element by it. An override would
/// outrank such a rule anyway (D-153). The case of the name is ignored, which is stricter than the
/// body view needs: its page is in standards mode, where `#SIFT-1` matches no handle. It keeps the
/// rule from depending on that mode, and costs only what is listed beside such a name.
pub(super) fn named_in(selectors: &str) -> Option<Removal> {
    // Every token that names one starts with this, whatever is escaped after it.
    if !selectors.contains('#') {
        return None;
    }
    let names_one = Lexer::new(selectors).any(|lexeme| match lexeme.token {
        Token::IDHash(name) | Token::Hash(name) => is_handle_in_any_case(&name),
        _ => false,
    });
    names_one.then(|| Removal {
        rule: "the sanitizer's own element handles are not the sender's to name",
        what: format!("#{HANDLE_PREFIX}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitize::sanitize;

    fn clean(html: &str) -> String {
        let once = sanitize(html).expect("within bounds");
        let twice = sanitize(&once.html).expect("within bounds");
        assert_eq!(once.html, twice.html, "I6: {html}");
        // The second pass drops the first one's handles, which is nothing the sender lost.
        assert_eq!(twice.removals, [], "{html}");
        once.html
    }

    #[test]
    fn no_id_of_the_senders_survives() {
        for id in ["a", "sift-1", "sift-0", "SIFT-1", "sift-", ""] {
            assert_eq!(
                clean(&format!(
                    "<style id=\"{id}\">p{{color:red}}</style><div ID=\"{id}\">x</div>\
                     <p id=\"{id}\" title=t>y</p>"
                )),
                "<style>p{color:red}</style><div id=\"sift-0\">x</div>\
                 <p title=\"t\" id=\"sift-1\">y</p>",
            );
        }
        // Nor from what the parser makes of the root.
        assert_eq!(
            clean("<html id=sift-1 lang=he><body id=sift-1><p>x</p></body></html>"),
            "<div lang=\"he\" id=\"sift-0\"><p id=\"sift-1\">x</p></div>"
        );
        let dropped = sanitize("<p id=a>x</p>").expect("within bounds").removals;
        assert_eq!(dropped[0].what, "p@id");
    }

    #[test]
    fn a_rule_that_names_a_handle_is_dropped() {
        for selector in [
            "#sift-0",
            "#sift-0#sift-0",
            "#sift-1",
            "#SIFT-1",
            "p#SIFT-0",
            "#\\73 ift-0",
            "#\\73 ift-1",
            "#s\\69 ft-0",
            "div > #sift-0 a",
            "p:not(#sift-1)",
            ":is(#sift-0,#sift-1)",
            "a,#sift-0",
            "/*#*/#sift-0",
        ] {
            let css = format!("{selector}{{color:red!important}}b{{color:blue}}");
            for css in [css.clone(), format!("@media all{{{css}}}")] {
                let out = clean(&format!("<style>{css}</style><p>x</p>"));
                assert!(!out.contains("red"), "{css}: {out}");
                assert!(out.contains("b{color:blue}"), "{css}: {out}");
            }
        }
        for selector in [
            "#outlook a",
            "#sif",
            "#sift-",
            "#sift-1a",
            "#sift-é",
            "p,#sift-footer",
            "#x-sift-0",
            "p[title=\"#sift-0\"]",
            "[id^=\"sift-\"]",
        ] {
            let css = format!("{selector}{{color:red}}");
            let out = clean(&format!("<style>{css}</style><p>x</p>"));
            assert!(out.contains(&css), "{css}: {out}");
        }
    }

    #[test]
    fn a_handle_is_the_prefix_and_digits() {
        for value in ["sift-0", "sift-249999"] {
            assert!(is_handle(value), "{value}");
        }
        for value in [
            "", "0", "sift-", "sift-1a", "sift--1", "SIFT-1", "sift-1 ", "sift-٣",
        ] {
            assert!(!is_handle(value), "{value}");
        }
    }
}
