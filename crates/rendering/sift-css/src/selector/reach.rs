//! What a rule may colour, as far as its selector tells (D-154).

use super::{Combinator, Compound, Link, PseudoElement, Selector};

/// What a rule may colour, as far as its selector tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The elements this selector matches.
    Matches(Selector),
    /// The elements this selector matches, while a pointer or the keyboard has them so.
    Sometimes(Selector),
    /// None but the elements this selector matches, and perhaps not all of those.
    AtMost(Selector),
    /// A part of an element.
    Part(PseudoElement),
    Nothing,
}

impl Selector {
    /// What a rule with this selector may colour.
    ///
    /// Of one this does not model, all that is kept is what its last compound asks for and this
    /// does model. Every element the selector matches in an engine has that much. Of one that only
    /// asks for a state besides, such as `:hover`, all the rest is.
    #[must_use]
    pub fn reach(mut self) -> Reach {
        let visited = |(_, c): &(_, Compound)| c.links.contains(&Link::Visited);
        if self.parts.iter().any(visited) {
            return Reach::Nothing;
        }
        if self.is_understood() {
            return Reach::Matches(self);
        }
        let is_a_state = |(_, c): &(_, Compound)| !c.unsupported && c.pseudo_element.is_none();
        if self.parts.iter().all(is_a_state) {
            for (_, compound) in &mut self.parts {
                compound.states.clear();
            }
            return Reach::Sometimes(self);
        }
        let Some((_, mut last)) = self.parts.pop() else {
            return Reach::Nothing;
        };
        if let Some(part) = last.pseudo_element {
            return Reach::Part(part);
        }
        last.unsupported = false;
        last.states.clear();
        Reach::AtMost(Self {
            parts: vec![(Combinator::Root, last)],
        })
    }

    /// Whether what this matches may turn on what a sender gives `body` itself, whose attributes
    /// are the one thing that differs between two forms of a message (D-157).
    ///
    /// Asked of a selector from a rule that names some attribute. One that this does not model may
    /// then ask for it, of any element.
    pub(crate) fn may_ask_of_the_page(&self) -> bool {
        self.parts.iter().any(|(_, compound)| {
            let may_be_body = compound.tag.as_ref().is_none_or(|tag| tag == "body");
            compound.unsupported
                || (may_be_body && compound.attributes.iter().any(|a| a.is_the_pages()))
        })
    }

    /// Whether this may match `html`, which is in nothing and beside nothing, and in a message has
    /// neither a class nor a name.
    pub(crate) fn may_match_html(&self) -> bool {
        matches!(&*self.parts, [(_, only)] if only.tag.as_ref().is_none_or(|tag| tag == "html")
            && only.classes.is_empty()
            && only.ids.is_empty()
            && only.pseudo_element.is_none())
    }
}

impl super::Attribute {
    fn is_the_pages(&self) -> bool {
        ["bgcolor", "text", "link", "style"].contains(&self.name.as_str())
    }
}
