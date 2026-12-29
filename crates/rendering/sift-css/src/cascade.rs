//! D-27 — resolving the full cascade.
//!
//! # What this is for, which is not what it looks like
//!
//! It looks like a rendering component and it is not: the body view renders the document
//! itself. **Sift resolves the cascade because three of its own passes need computed
//! style**, and none of them can get it from the engine:
//!
//! 1. The dark transform needs **inherited** colours to build its colour graph. A `<td>`
//!    with no `color` of its own still has one, and inverting the document without knowing
//!    it produces text the same shade as its background.
//! 2. Procedural cosmetic filters match on computed style **by definition**.
//! 3. Enumerating CSS fetching positions correctly needs to know which declarations actually
//!    apply — a blocked-but-overridden background image is a false positive in the debug
//!    view, and a real one that was overridden the other way is a miss.
//!
//! # This is the largest single commitment in the pipeline
//!
//! D-27 says so plainly, and so does R-9: a cascade is a style system in miniature,
//! measured against a specification thousands of pages long, running inside NFR-41's 30 ms
//! **shared with the sanitizer and the blocker**. It should be budgeted as comparable in
//! size to the sanitizer rather than as a step in the transform pass.
//!
//! If NFR-41 is missed this is where the pressure lands first, and the retreat is
//! declarations-only with inheritance approximated for a fixed property list — which would
//! serve the transform poorly and procedural filters not at all.
//!
//! # The viewport, and the assumption this is built under
//!
//! Q-15 is the hole D-27 left: media queries key on viewport width, so the resolved cascade
//! is correct **only at the width it was computed at**, and resizing the reader moves the
//! sender's colours underneath Sift's overrides.
//!
//! This is built under the answer recorded in that issue — **the body view is pinned to a
//! fixed layout width** — which is also D-50's stated retreat if the non-script content-height
//! mechanism proves unavailable. One mechanism serves both, which is why that answer was
//! preferred over recomputing on a debounced resize (which puts 30 ms onto an interactive
//! drag no requirement bounds) or dropping media queries (which weakens D-27's own case).
//!
//! [`Viewport::width`] is therefore a constant of the render rather than a live value, and
//! `nothing recomputes` stays true.

mod beside;
mod hint;
mod media;
mod painted;
mod sheet;
mod value;

pub use hint::{COLOUR_ATTRIBUTES, LINK_ATTRIBUTE, legacy_colour};
pub use painted::{Painted, painted};
pub use sheet::Stylesheet;
pub use value::Value;

use crate::colour::Rgb;
use crate::selector::{Element, Names, Specificity, cascade_order};
use crate::work::{Budget, Work};
use hint::Defaults;
use sheet::{Declaration, parse_inline};
use std::rc::Rc;
use value::Meaning;

/// The width the cascade is resolved at. Fixed for the life of a render — see Q-15.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub width: u32,
}

impl Default for Viewport {
    /// The pinned width. A single value chosen once, so that two renders of one message
    /// agree and a snapshot taken for NFR-26 describes something reproducible.
    fn default() -> Self {
        Self { width: 800 }
    }
}

/// Why a message's styles were not resolved.
///
/// Either way the message is shown light, as its sender wrote it (D-150).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssError {
    /// L-9, over the stylesheets and the style attributes together.
    TooManyDeclarations,
    /// L-58: darkening the message would take too much work.
    TooMuchWork,
}

/// The properties the cascade keeps, which are the ones the dark transform rewrites.
///
/// Every selector, importance and media query is resolved whatever a rule declares, because
/// which declaration wins depends on them all (D-27). What is not kept is a property nothing
/// reads. A consumer that needs another adds it here, with whether it inherits.
pub const PROPERTIES: [&str; 8] = [
    INHERITED,
    "background-color",
    "border-color",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "outline-color",
];

/// The one of [`PROPERTIES`] that inherits, and the first of them.
///
/// That asymmetry is what makes a colour graph necessary rather than a per-element lookup.
const INHERITED: &str = "color";

/// Where `color` is in [`PROPERTIES`].
const INK: usize = 0;
/// Where `background-color` is in [`PROPERTIES`].
const GROUND: usize = 1;

/// The places past [`PROPERTIES`] of what else paints an element, which only a message as its
/// sender wrote it has (D-157): an image behind it; what takes the place of its colours; that it
/// asks for the engine's own dark ones; and that it is drawn elsewhere than the tree has it.
const PICTURE: usize = PROPERTIES.len();
const PAINT: usize = PICTURE + 1;
const SCHEME: usize = PICTURE + 2;
const MOVED: usize = PICTURE + 3;
const PLACES: usize = PICTURE + 4;

/// The computed style of one element: a value for each of [`PROPERTIES`] that has one, and
/// whether something of its own gave it its `color`, rather than its parent.
///
/// And whether its text and its background are contested: a rule that Sift cannot evaluate sets
/// that colour, and may match the element. What is computed is then what Sift has read, and what
/// an engine shows can be something else until it is overridden (D-154).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Computed {
    values: [Option<Rc<Value>>; PLACES],
    own_ink: bool,
    contested: [bool; 2],
    doubt: Doubt,
}

/// The rules that contest an element's colours.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Doubt {
    /// One of them is in doubt over more than a state such as `:hover`.
    lasts: bool,
    /// What those for the text and for the background come to, as a number: the same for the same
    /// rules in the same places of the cascade. Only where the messages are to be compared.
    signs: [u64; 2],
    /// One of them says what it does in a way that this number does not hold.
    is_unread: bool,
}

impl Computed {
    fn value(&self, property: &str) -> Option<&Value> {
        let at = PROPERTIES.iter().position(|p| *p == property)?;
        self.values[at].as_deref()
    }

    /// The value of a property, as its sender wrote it.
    #[must_use]
    pub fn get(&self, property: &str) -> Option<&str> {
        self.value(property).map(|v| &*v.text)
    }

    /// The colour a property has, where its value is one Sift can name.
    #[must_use]
    pub fn colour(&self, property: &str) -> Option<Rgb> {
        self.value(property)?.colour()
    }

    /// Whether a property has a value that an engine may show and Sift cannot name.
    #[must_use]
    pub fn is_unknown(&self, property: &str) -> bool {
        self.value(property).is_some_and(|v| v.colour().is_none())
    }

    /// Whether the text is in the colour the body view's engine gives a link that nothing
    /// coloured. On a dark page the engine has another for it.
    #[must_use]
    pub fn is_plain_link(&self) -> bool {
        self.values[INK]
            .as_ref()
            .is_some_and(|ink| ink.meaning == Meaning::Link)
    }

    /// Whether the element's `color` is its parent's, by inheritance or because it asks for it.
    #[must_use]
    pub const fn inherits_ink(&self) -> bool {
        !self.own_ink
    }

    /// Whether a rule that Sift cannot evaluate may give the element its `color`.
    #[must_use]
    pub const fn ink_is_contested(&self) -> bool {
        self.contested[INK]
    }

    /// Whether a rule that Sift cannot evaluate may give the element its `background-color`.
    #[must_use]
    pub const fn ground_is_contested(&self) -> bool {
        self.contested[GROUND]
    }

    /// Whether such a rule may give it either from when it is opened, and not only while a pointer
    /// is on it or it is otherwise in a state that comes and goes.
    #[must_use]
    pub const fn is_in_lasting_doubt(&self) -> bool {
        self.doubt.lasts
    }

    /// Every property whose value is a colour, with that colour, in the order of
    /// [`PROPERTIES`].
    pub fn colours(&self) -> impl Iterator<Item = (&'static str, Rgb)> {
        std::iter::zip(PROPERTIES, &self.values)
            .filter_map(|(property, value)| Some((property, value.as_ref()?.colour()?)))
    }

    /// How many properties have a value.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values[..PROPERTIES.len()].iter().flatten().count()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
impl<'a> FromIterator<(&'a str, &'a str)> for Computed {
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(pairs: I) -> Self {
        let mut style = Self::default();
        for (property, value) in pairs {
            let (at, value) = value::read(property, value).expect("a colour an engine accepts");
            style.values[at] = Some(Rc::new(value));
            style.own_ink |= at == INK;
        }
        style
    }
}

/// An inline style outranks every selector: a specificity beyond any selector's, and last in
/// document order.
const INLINE: (Specificity, usize) = (
    Specificity {
        ids: u32::MAX,
        classes: 0,
        types: 0,
    },
    usize::MAX,
);

/// Below every declaration, for a colour that none of them sets.
const LAST: (bool, Specificity, usize) = (
    false,
    Specificity {
        ids: 0,
        classes: 0,
        types: 0,
    },
    0,
);

/// The declaration winning each property of one element, with what it won by.
type Winners<'a> = [Option<(Place, &'a Rc<Value>)>; PLACES];

/// What one declaration beats another by: its importance, its specificity and its rule's order.
type Place = (bool, Specificity, usize);

/// Whether a rule's declaration of `rank` beats the one that is winning.
fn wins(winners: &Winners<'_>, d: &Declaration, rank: (Specificity, usize)) -> bool {
    winners[d.property].is_none_or(|(best, _)| beats(d, rank, best))
}

fn beats(d: &Declaration, (specificity, order): (Specificity, usize), best: Place) -> bool {
    cascade_order((d.important, specificity, order), best).is_gt()
}

/// Hold each of a rule's declarations against the one that is winning.
///
/// A rule more than one of whose selectors match arrives more than once. Its declarations then
/// win by the most specific of them, whichever comes first.
fn compete<'a>(
    winners: &mut Winners<'a>,
    declarations: &'a [Declaration],
    rank: (Specificity, usize),
) {
    for d in declarations {
        if wins(winners, d, rank) {
            winners[d.property] = Some(((d.important, rank.0, rank.1), &d.value));
        }
    }
}

/// The style of an element, from the declarations that won and its parent's style.
fn compute(winners: Winners<'_>, parent: Option<&Computed>) -> Computed {
    let mut style = Computed {
        values: winners.map(|w| w.map(|(_, value)| Rc::clone(value))),
        own_ink: true,
        contested: [false; 2],
        doubt: Doubt::default(),
    };
    let values = &mut style.values;
    let meaning = |value: &Option<Rc<Value>>| value.as_ref().map(|v| v.meaning);
    let inherited = |place: usize| parent.and_then(|parent| parent.values[place].clone());

    // `currentColor` is the inherited colour, where it is the value of `color` itself.
    if let None | Some(Meaning::Inherit | Meaning::Current) = meaning(&values[INK]) {
        values[INK] = inherited(INK);
        style.own_ink = false;
    }
    match meaning(&values[GROUND]) {
        Some(Meaning::Inherit) => values[GROUND] = inherited(GROUND),
        // Where no colour is set it is the page's, which is not known here.
        Some(Meaning::Current) if values[INK].is_some() => {
            values[GROUND] = values[INK].clone();
        }
        _ => {}
    }
    style
}

/// Whether a rule that Sift cannot evaluate may set the text and the background of an element,
/// which has the names `above` over it, and what those rules are. `won` is what the element's own
/// two were won by.
fn contested<E: Element>(
    sheet: &Stylesheet,
    elements: &[E],
    index: usize,
    above: &Names,
    won: [Option<Place>; 2],
    budget: &mut Budget,
) -> Result<([bool; 2], Doubt), CssError> {
    let mut contested = [false; 2];
    let mut doubt = Doubt::default();
    // Those of a state are last, so that one that stops the search has said whether it lasts.
    for (rules, lasts) in [(&sheet.contested, true), (&sheet.states, false)] {
        for selector in rules.may_match(&elements[index]) {
            if contested == [true; 2] && !sheet.is_compared {
                return Ok((contested, doubt));
            }
            let declarations = &sheet.rules[selector.rule];
            budget.took(Work::Candidate, declarations.len());
            // An image is of the background, and what takes the place of a colour is of both.
            let of = |place: usize| {
                let beside = if place == INK { PAINT } else { PICTURE };
                let is_of = |d: &&Declaration| [place, beside, PAINT].contains(&d.property);
                declarations.iter().find(is_of)
            };
            let sets = [INK, GROUND].map(of);
            let adds =
                |place: usize| sets[place].is_some() && (sheet.is_compared || !contested[place]);
            if (adds(INK) || adds(GROUND)) && selector.matches(elements, index, above, budget) {
                doubt.lasts |= lasts;
                budget.took(Work::Sign, usize::from(sheet.is_compared));
                let sign = Option::zip(sheet.signs[selector.rule], selector.written);
                doubt.is_unread |= sign.is_none();
                for place in [INK, GROUND] {
                    if let Some(d) = sets[place] {
                        contested[place] = true;
                        let rank = (selector.specificity, selector.rule);
                        let wins = won[place].is_none_or(|best| beats(d, rank, best));
                        // One a rule has twice is counted twice, whatever order they come in.
                        doubt.signs[place] =
                            doubt.signs[place].wrapping_add(sheet::sign((sign, wins)));
                    }
                }
            }
            budget.check()?;
        }
    }
    Ok((contested, doubt))
}

/// Resolve the cascade over a tree.
///
/// `elements` is in document order and each names its parent, so inheritance is one pass
/// rather than a walk per element. `inline` is in step with it: each one's style attribute.
/// `budget` is the one the stylesheet was parsed against.
///
/// # Errors
/// The message is past L-9 or L-58.
pub fn resolve<E: Element, S: AsRef<str>>(
    sheet: &Stylesheet,
    inline: &[Option<S>],
    elements: &[E],
    budget: &mut Budget,
) -> Result<Vec<Computed>, CssError> {
    let mut computed: Vec<Computed> = Vec::with_capacity(elements.len());
    // The names of each element and of those above it, in step with `computed`. Read once for
    // each element, however many are below it.
    let mut within: Vec<Names> = Vec::with_capacity(elements.len());
    let mut defaults = Defaults::new();

    for (index, element) in elements.iter().enumerate() {
        budget.took(Work::Element, 1);
        budget.took(Work::PartTried, sheet.coloured_parts().len());
        let own = match inline.get(index) {
            Some(Some(style)) => parse_inline(style.as_ref(), budget),
            _ => Vec::new(),
        };
        let unset = defaults.of(element, budget);

        let parent = element.parent().filter(|parent| *parent < index);
        let above = parent.map_or_else(Names::default, |parent| within[parent]);
        within.push(above.with(Names::of(element, budget)));

        let mut winners = Winners::default();
        compete(&mut winners, &own, INLINE);
        for selector in sheet.index.may_match(element) {
            let declarations = &sheet.rules[selector.rule];
            let rank = (selector.specificity, selector.rule);
            // Asked first, because it is cheaper than asking whether the selector matches.
            budget.took(Work::Candidate, declarations.len());
            if declarations.iter().any(|d| wins(&winners, d, rank))
                && selector.matches(elements, index, &above, budget)
            {
                compete(&mut winners, declarations, rank);
            }
            budget.check()?;
        }
        for (place, value) in &unset {
            if winners[*place].is_none() {
                winners[*place] = value.as_ref().map(|value| (LAST, value));
            }
        }
        // Document order guarantees the parent is resolved first, which is why inheritance is
        // one pass.
        let won = [INK, GROUND].map(|place| winners[place].map(|(rank, _)| rank));
        let mut style = compute(winners, parent.map(|parent| &computed[parent]));
        (style.contested, style.doubt) = contested(sheet, elements, index, &above, won, budget)?;

        // An override is written for each colour, and for one that is contested.
        let written = style.contested.iter().filter(|contested| **contested);
        budget.took(Work::Colour, style.len() + written.count());
        budget.check()?;
        computed.push(style);
    }
    Ok(computed)
}

#[cfg(test)]
mod tests;
