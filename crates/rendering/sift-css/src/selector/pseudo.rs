//! What follows a `:` in a selector (D-154).
//!
//! Four pseudo-classes are modelled, because which elements are links and which is the root is
//! known from the message alone. No other is, and a selector that has one may match whatever the
//! rest of it does. A pseudo-element is not an element: a rule for one colours a part of what an
//! element holds.

use super::{Compound, Element, Invalid, invalid};
use crate::work::{Budget, Work};
use cssparser::{Parser, Token};

/// The pseudo-classes that the message alone settles: those of links, and the root's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Link {
    /// `:root`, which is what has nothing above it.
    Root,
    /// `:link` and `:any-link`: an `a` that has an `href`.
    Any,
    /// `:visited`, which is no element. The body view keeps no history (NFR-25).
    Visited,
}

impl Link {
    pub(super) fn matches<E: Element>(self, element: &E) -> bool {
        match self {
            Self::Root => element.parent().is_none(),
            Self::Any => {
                element.tag().eq_ignore_ascii_case("a") && element.attribute("href").is_some()
            }
            Self::Visited => false,
        }
    }
}

/// The pseudo-classes that a pointer, the keyboard or a followed link gives an element and takes
/// from it. Which elements may have one does not depend on what is around them.
const STATES: [&str; 6] = [
    "hover",
    "active",
    "focus",
    "focus-visible",
    "focus-within",
    "target",
];

/// The pseudo-elements that may be written with one colon.
const OLD_ELEMENTS: [&str; 4] = ["before", "after", "first-line", "first-letter"];

/// Read what follows a `:` into `compound`.
///
/// # Errors
/// It is not valid CSS, and an engine drops the rule.
pub(super) fn parse<'i>(
    parser: &mut Parser<'i, '_>,
    compound: &mut Compound,
    budget: &mut Budget,
) -> Result<(), Invalid<'i>> {
    budget.took(Work::Token, 1);
    budget.took(Work::Part, 1);
    let mut token = parser.next_including_whitespace().cloned();
    let doubled = matches!(token, Ok(Token::Colon));
    if doubled {
        budget.took(Work::Token, 1);
        token = parser.next_including_whitespace().cloned();
    }
    // The parser skips a function's arguments when it reads what follows them.
    let name = match token {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        Ok(Token::Function(_)) if doubled => {
            compound.pseudo_element = Some(PseudoElement::Unnamed);
            return Ok(());
        }
        Ok(Token::Function(_)) => {
            compound.unsupported = true;
            return Ok(());
        }
        _ => return Err(invalid(parser)),
    };
    if doubled || OLD_ELEMENTS.contains(&name.as_str()) {
        let before = compound.pseudo_element.take();
        compound.pseudo_element = Some(PseudoElement::of(before, &name));
        return Ok(());
    }
    match name.as_str() {
        "link" | "any-link" => compound.links.push(Link::Any),
        "visited" => compound.links.push(Link::Visited),
        "root" => compound.links.push(Link::Root),
        name => match STATES.iter().find(|state| **state == name) {
            Some(state) => compound.states.push(state),
            None => compound.unsupported = true,
        },
    }
    Ok(())
}

/// The part of an element that a rule is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    /// As a selector names it, `::before::marker` included. Its colons, and ASCII letters, digits
    /// and hyphens, so that it can be written into a stylesheet of Sift's own.
    Named(String),
    /// One that has arguments or another kind of name. Sift cannot write a rule for it.
    Unnamed,
}

impl PseudoElement {
    /// The part `name` of `outer`, or of the element itself.
    ///
    /// Added to the name there is, because a selector can go on for as long as the message.
    fn of(outer: Option<Self>, name: &str) -> Self {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        let mut whole = match outer {
            None => String::new(),
            Some(Self::Named(outer)) => outer,
            Some(Self::Unnamed) => return Self::Unnamed,
        };
        if name.is_empty() || !name.bytes().all(plain) {
            return Self::Unnamed;
        }
        whole.push_str("::");
        whole.push_str(name);
        Self::Named(whole)
    }
}
