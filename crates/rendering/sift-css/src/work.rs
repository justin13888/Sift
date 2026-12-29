//! L-58 and L-9: what darkening one message may cost, counted as it is spent (D-150).
//!
//! The cascade tests selectors against elements, and each of the two is bounded on its own.
//! Their product is not, nor is what a selector's ancestors, an attribute's value or the repair
//! of a colour multiply it by. So one [`Budget`] is spent by everything from the first
//! token of the stylesheet to the last colour repaired, and nothing is estimated beforehand.
//!
//! **It is a count and never a clock**: a message is darkened on every machine or on none.

use crate::cascade::CssError;
use sift_foundation::limits::{L9_CSS_DECLARATIONS, L58_CASCADE_STEPS};

/// One unit of work, and what it is worth in steps.
///
/// A step is meant to take a few nanoseconds whatever it was spent on. Measured in a release
/// build it takes 1 to 5. Where a unit's memory matters more than its time, the weight is for
/// the memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    /// A token read, of the stylesheet or of a style attribute.
    Token,
    /// A piece of a selector kept: a compound, or a class, identifier or attribute it names.
    ///
    /// Weighted for memory. Two bytes of stylesheet can make one, and it holds over a hundred.
    Part,
    /// An element resolved, whatever applies to it.
    Element,
    /// A byte of an element's own tag, class or identifier, or one of those names begun.
    Name,
    /// A compound tested against an element, or a piece of one that has to be.
    Look,
    /// A rule's declaration compared with the one that is winning.
    Candidate,
    /// A colour an element ends up with, declared or inherited.
    ///
    /// Pays for what the transform makes of it as well: a colour converted, a declaration
    /// written, and the text of both held until the message is shown.
    Colour,
    /// One lightness tried while repairing a colour's contrast.
    Repair,
    /// A rule written to take the sender's colours off one kind of pseudo-element.
    ///
    /// Pays for the body view's engine, which files such rules under no element's name.
    PartRule,
    /// One of those rules for one element, because the engine tries each on every element.
    PartTried,
}

impl Work {
    const fn steps(self) -> u64 {
        match self {
            Self::Name | Self::Look | Self::Candidate => 1,
            Self::PartTried => 5,
            Self::Token => 10,
            Self::Element | Self::Repair => 20,
            Self::Colour => 100,
            Self::Part => 250,
            Self::PartRule => 20_000,
        }
    }
}

/// What has been spent on one message.
#[derive(Debug, Default)]
pub struct Budget {
    steps: u64,
    declarations: u64,
    /// How often each unit was counted, for a test to hold against its input.
    #[cfg(test)]
    counted: [usize; 10],
}

impl Budget {
    /// The steps spent so far, which L-58 bounds.
    #[must_use]
    pub const fn steps(&self) -> u64 {
        self.steps
    }

    /// Count `units` of `work`. Whoever is in a loop asks [`Self::check`] for the verdict.
    pub(crate) fn took(&mut self, work: Work, units: usize) {
        self.steps = self
            .steps
            .saturating_add(work.steps().saturating_mul(units as u64));
        #[cfg(test)]
        {
            self.counted[work as usize] += units;
        }
    }

    /// Go on to read the message once more, or in another form. L-9 is of what one reading finds.
    /// The steps go on from where they were.
    pub const fn read_again(&mut self) {
        self.declarations = 0;
    }

    /// Count a declaration towards L-9.
    pub(crate) const fn declared(&mut self) {
        self.declarations += 1;
    }

    /// Whether the message may still be darkened.
    ///
    /// # Errors
    /// [`CssError::TooManyDeclarations`] past L-9, and [`CssError::TooMuchWork`] past L-58.
    pub const fn check(&self) -> Result<(), CssError> {
        if self.declarations > L9_CSS_DECLARATIONS {
            return Err(CssError::TooManyDeclarations);
        }
        if self.steps > L58_CASCADE_STEPS {
            return Err(CssError::TooMuchWork);
        }
        Ok(())
    }

    /// One with only `left` steps to go, so that a test of the bound need not spend all of it.
    #[cfg(test)]
    pub(crate) fn nearly_spent(left: u64) -> Self {
        Self {
            steps: L58_CASCADE_STEPS - left,
            ..Self::default()
        }
    }

    /// How many units of `work` were counted.
    #[cfg(test)]
    pub(crate) const fn count(&self, work: Work) -> usize {
        self.counted[work as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_bound_admits_exactly_its_own_number() {
        let mut budget = Budget {
            steps: L58_CASCADE_STEPS,
            declarations: L9_CSS_DECLARATIONS,
            ..Budget::default()
        };
        assert_eq!(budget.check(), Ok(()));
        budget.took(Work::Look, 1);
        assert_eq!(budget.check(), Err(CssError::TooMuchWork));
        budget.read_again();
        assert_eq!(budget.check(), Err(CssError::TooMuchWork));
        budget.steps = 0;
        budget.declarations = L9_CSS_DECLARATIONS;
        budget.declared();
        assert_eq!(budget.check(), Err(CssError::TooManyDeclarations));
    }

    #[test]
    fn a_count_past_what_the_counter_holds_is_past_the_bound() {
        let mut budget = Budget {
            steps: u64::MAX - 1,
            ..Budget::default()
        };
        budget.took(Work::Colour, 1);
        assert_eq!(budget.check(), Err(CssError::TooMuchWork));
    }
}
