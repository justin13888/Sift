//! What a rule may colour, as far as its selector tells (D-154).

use super::{Combinator, Compound, Link, PseudoElement, Selector, Specificity};
use std::hash::{DefaultHasher, Hash, Hasher};

/// What a rule may colour, as far as its selector tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The elements this selector matches.
    Matches(Selector),
    /// The elements this selector matches, while a pointer or the keyboard has them so.
    Sometimes(Selector, Rank),
    /// None but the elements this selector matches, and perhaps not all of those.
    AtMost(Selector),
    /// A part of an element.
    Part(PseudoElement),
    Nothing,
}

/// What of a selector as it was written the one that is matched in its place does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rank {
    pub specificity: Specificity,
    /// The same for two selectors that are written the same. `None` where the elements it matches
    /// depend on more than Sift reads, such as those beside them.
    pub written: Option<u64>,
}

impl Rank {
    pub(crate) fn of(selector: &Selector) -> Self {
        // It has no key, so that a message is judged alike on every machine.
        let mut hasher = DefaultHasher::new();
        selector.hash(&mut hasher);
        Self {
            specificity: selector.specificity(),
            written: Some(hasher.finish()),
        }
    }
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
            let rank = Rank::of(&self);
            for (_, compound) in &mut self.parts {
                compound.states.clear();
            }
            return Reach::Sometimes(self, rank);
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
}
