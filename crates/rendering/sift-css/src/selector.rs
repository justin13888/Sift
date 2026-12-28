//! Selectors, and the specificity that orders them.
//!
//! # Why specificity cannot be skipped
//!
//! D-27 rejects "a colour-bearing subset" for a reason that is easy to miss: **specificity
//! and importance are properties of the cascade as a whole.** Deciding which `color`
//! declaration wins requires knowing which *selectors* matched and how specific each was,
//! and that is not a question a colour-only pass can answer — it would have to guess, and
//! it would guess differently from the engine rendering the same document beside it.
//!
//! # The subset, and why it is a subset
//!
//! Email CSS is written to survive a decade of mail clients, so it lives in a narrow band:
//! type, class, identifier and attribute selectors, joined by descendant and child
//! combinators. That band is implemented fully, with the pseudo-classes of links. What is
//! deliberately absent — `:nth-child()`, sibling combinators, `:has()` — is absent because a
//! selector this does not understand must **fail to match** rather than match approximately,
//! and an honest non-match is a declaration not applied rather than a wrong colour. The engine
//! may still apply it, so what it could match is asked apart, through [`Selector::reach`].
//!
//! A selector that is not CSS at all is a different case: an engine then drops the whole
//! rule, the selectors beside it included, and so does [`parse_list`].

use crate::work::{Budget, Work};
use cssparser::{BasicParseErrorKind, ParseError, Parser, Token};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;

mod pseudo;

pub use pseudo::{Link, PseudoElement};

/// One compound selector: a tag, and any number of qualifiers on it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Compound {
    /// `None` is the universal selector.
    pub tag: Option<String>,
    /// More than one is legal, and an element then has to have them all.
    pub ids: Vec<String>,
    pub classes: Vec<String>,
    pub attributes: Vec<Attribute>,
    pub links: Vec<Link>,
    /// The part of the element it is for, where that is not the element itself.
    pub pseudo_element: Option<PseudoElement>,
    /// Something this implementation does not model, such as most pseudo-classes.
    ///
    /// Recorded rather than dropped, because a selector carrying one must **fail to match**:
    /// dropping it would widen the selector to everything it would otherwise have narrowed.
    pub unsupported: bool,
}

/// An attribute selector: `[name]`, or `[name="value"]` with any of CSS's comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// In lower case, as HTML compares it.
    pub name: String,
    /// `None` asks only that the attribute is there.
    pub test: Option<(Comparison, String)>,
    /// Compare the value without regard to ASCII case. The value above is then in lower case.
    pub ignore_case: bool,
}

/// How an attribute selector compares its value with the element's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `=`
    Equals,
    /// `~=`: one of the words in the element's value.
    Word,
    /// `|=`: the whole value, or what it holds before a `-`.
    Dash,
    /// `^=`
    Prefix,
    /// `$=`
    Suffix,
    /// `*=`
    Substring,
}

/// The attributes whose values HTML has selectors compare without regard to case, unless the
/// selector says otherwise. Presentational mail relies on it: `[align="center"]` matches
/// `align="CENTER"`.
const VALUE_IGNORES_CASE: &[&str] = &[
    "accept",
    "accept-charset",
    "align",
    "alink",
    "axis",
    "bgcolor",
    "charset",
    "checked",
    "clear",
    "codetype",
    "color",
    "compact",
    "declare",
    "defer",
    "dir",
    "direction",
    "disabled",
    "enctype",
    "face",
    "frame",
    "hreflang",
    "http-equiv",
    "lang",
    "language",
    "link",
    "media",
    "method",
    "multiple",
    "nohref",
    "noresize",
    "noshade",
    "nowrap",
    "readonly",
    "rel",
    "rev",
    "rules",
    "scope",
    "scrolling",
    "selected",
    "shape",
    "target",
    "text",
    "type",
    "valign",
    "valuetype",
    "vlink",
];

/// How a compound joins to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    /// The first compound in a selector.
    Root,
    /// `A B`
    Descendant,
    /// `A > B`
    Child,
}

/// A full selector: compounds, right to left is how they are matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub parts: Vec<(Combinator, Compound)>,
}

/// CSS specificity: identifiers, then classes and attributes, then types.
///
/// Ordered so that `Ord` **is** the cascade's tie-break, rather than something a comparison
/// function has to remember to do in the right order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Specificity {
    pub ids: u32,
    pub classes: u32,
    pub types: u32,
}

impl Selector {
    #[must_use]
    pub fn specificity(&self) -> Specificity {
        let mut s = Specificity::default();
        for (_, c) in &self.parts {
            s.ids += u32::try_from(c.ids.len()).unwrap_or(0);
            s.classes +=
                u32::try_from(c.classes.len() + c.attributes.len() + c.links.len()).unwrap_or(0);
            if c.tag.is_some() {
                s.types += 1;
            }
        }
        s
    }

    /// Whether any compound uses something this implementation does not model.
    #[must_use]
    pub fn is_understood(&self) -> bool {
        !self
            .parts
            .iter()
            .any(|(_, c)| c.unsupported || c.pseudo_element.is_some())
    }

    /// What a rule with this selector may colour.
    ///
    /// Of one this does not model, all that is kept is what its last compound asks for and this
    /// does model. Every element the selector matches in an engine has that much.
    #[must_use]
    pub fn reach(mut self) -> Reach {
        let visited = |(_, c): &(_, Compound)| c.links.contains(&Link::Visited);
        if self.parts.iter().any(visited) {
            return Reach::Nothing;
        }
        if self.is_understood() {
            return Reach::Matches(self);
        }
        let Some((_, mut last)) = self.parts.pop() else {
            return Reach::Nothing;
        };
        if let Some(part) = last.pseudo_element {
            return Reach::Part(part);
        }
        last.unsupported = false;
        Reach::AtMost(Self {
            parts: vec![(Combinator::Root, last)],
        })
    }
}

/// What a rule may colour, as far as its selector tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The elements this selector matches.
    Matches(Selector),
    /// None but the elements this selector matches, and perhaps not all of those.
    AtMost(Selector),
    /// A part of an element.
    Part(PseudoElement),
    Nothing,
}

/// Why a rule is dropped. An engine gives no reason either.
type Invalid<'i> = ParseError<'i, ()>;

fn invalid<'i>(parser: &Parser<'i, '_>) -> Invalid<'i> {
    parser.new_error(BasicParseErrorKind::QualifiedRuleInvalid)
}

/// Parse a rule's selectors, which are everything left in `parser`.
///
/// A selector this does not model is kept as one that never matches, because the selectors
/// beside it still apply. Reading stops early where the budget runs out, and the caller then
/// refuses the whole stylesheet.
///
/// Read from the tokens rather than from text put back together from them: text cannot tell
/// a part this knows nothing of from one that was never there, and a selector missing a part
/// matches more than its author wrote.
///
/// # Errors
/// The list is not valid CSS, and an engine drops the rule.
pub(crate) fn parse_list<'i>(
    parser: &mut Parser<'i, '_>,
    budget: &mut Budget,
) -> Result<Vec<Selector>, Invalid<'i>> {
    let mut list = Vec::new();
    let mut selector = Unfinished::default();

    while let Ok(token) = parser.next_including_whitespace().cloned() {
        budget.took(Work::Token, 1);
        if budget.check().is_err() {
            return Err(invalid(parser));
        }
        match token {
            Token::WhiteSpace(_) => selector.space(),
            Token::Comma => list.push(
                std::mem::take(&mut selector)
                    .finish()
                    .ok_or_else(|| invalid(parser))?,
            ),
            Token::Delim('>') => {
                if !selector.join() {
                    return Err(invalid(parser));
                }
            }
            // Sibling combinators are not modelled. The whole selector must fail rather
            // than silently becoming a child selector, which would match other elements.
            Token::Delim('+' | '~') => {
                if !selector.join() {
                    return Err(invalid(parser));
                }
                selector.unsupported = true;
            }
            // A type can only come first in its compound.
            Token::Ident(_) | Token::Delim('*') if selector.open => {
                return Err(invalid(parser));
            }
            Token::Ident(tag) => selector.compound(budget).tag = Some(tag.to_ascii_lowercase()),
            Token::Delim('*') => {
                selector.compound(budget);
            }
            Token::Delim('&') => selector.compound(budget).unsupported = true,
            // A namespace, as in `svg|a`.
            Token::Delim('|') => {
                budget.took(Work::Token, 1);
                match parser.next_including_whitespace() {
                    Ok(Token::Ident(_) | Token::Delim('*')) => {}
                    _ => return Err(invalid(parser)),
                }
                selector.compound(budget).unsupported = true;
            }
            Token::Delim('.') => {
                budget.took(Work::Token, 1);
                let Ok(Token::Ident(class)) = parser.next_including_whitespace() else {
                    return Err(invalid(parser));
                };
                budget.took(Work::Part, 1);
                selector.compound(budget).classes.push(class.to_string());
            }
            Token::IDHash(id) => {
                budget.took(Work::Part, 1);
                selector.compound(budget).ids.push(id.to_string());
            }
            Token::SquareBracketBlock => {
                let mut attribute = None;
                parser.parse_nested_block(|p| {
                    attribute = parse_attribute(p, budget)?;
                    Ok(())
                })?;
                budget.took(Work::Part, 1);
                let compound = selector.compound(budget);
                match attribute {
                    Some(attribute) => compound.attributes.push(attribute),
                    None => compound.unsupported = true,
                }
            }
            Token::Colon => pseudo::parse(parser, selector.compound(budget), budget)?,
            _ => return Err(invalid(parser)),
        }
    }
    list.push(selector.finish().ok_or_else(|| invalid(parser))?);
    Ok(list)
}

/// Parse what is inside `[...]`, or `None` where it is a form this does not model.
fn parse_attribute<'i>(
    parser: &mut Parser<'i, '_>,
    budget: &mut Budget,
) -> Result<Option<Attribute>, Invalid<'i>> {
    let mut next = |parser: &mut Parser<'i, '_>| {
        budget.took(Work::Token, 1);
        parser.next().ok().cloned()
    };
    let name = match next(parser) {
        Some(Token::Ident(name)) => name.to_ascii_lowercase(),
        Some(Token::Delim('*' | '|')) => return namespaced(parser),
        _ => return Err(invalid(parser)),
    };
    let ignored = VALUE_IGNORES_CASE.contains(&name.as_str());
    let comparison = match next(parser) {
        None => {
            return Ok(Some(Attribute {
                name,
                test: None,
                ignore_case: ignored,
            }));
        }
        Some(Token::Delim('=')) => Comparison::Equals,
        Some(Token::IncludeMatch) => Comparison::Word,
        Some(Token::DashMatch) => Comparison::Dash,
        Some(Token::PrefixMatch) => Comparison::Prefix,
        Some(Token::SuffixMatch) => Comparison::Suffix,
        Some(Token::SubstringMatch) => Comparison::Substring,
        Some(Token::Delim('|')) => return namespaced(parser),
        _ => return Err(invalid(parser)),
    };
    let Some(Token::Ident(value) | Token::QuotedString(value)) = next(parser) else {
        return Err(invalid(parser));
    };
    let ignore_case = match next(parser) {
        None => ignored,
        Some(Token::Ident(flag)) if flag.eq_ignore_ascii_case("i") => true,
        Some(Token::Ident(flag)) if flag.eq_ignore_ascii_case("s") => false,
        _ => return Err(invalid(parser)),
    };
    let value = if ignore_case {
        value.to_ascii_lowercase()
    } else {
        value.to_string()
    };
    Ok(Some(Attribute {
        name,
        test: Some((comparison, value)),
        ignore_case,
    }))
}

/// An attribute name with a namespace, which is not modelled: read past the rest of it.
fn namespaced<'i>(parser: &mut Parser<'i, '_>) -> Result<Option<Attribute>, Invalid<'i>> {
    while parser.next().is_ok() {}
    Ok(None)
}

/// A selector while it is being read.
#[derive(Default)]
struct Unfinished {
    parts: Vec<(Combinator, Compound)>,
    /// The last compound can still be added to.
    open: bool,
    /// How the next compound joins. `None` before the first.
    next: Option<Combinator>,
    unsupported: bool,
}

impl Unfinished {
    /// The compound being read, started if there is none.
    fn compound(&mut self, budget: &mut Budget) -> &mut Compound {
        if !self.open {
            budget.took(Work::Part, 1);
            let combinator = self.next.unwrap_or(Combinator::Root);
            if self.parts.is_empty() {
                // Most selectors are one compound, and a list would otherwise start with room
                // for four, at a hundred bytes each.
                self.parts.reserve_exact(1);
            }
            self.parts.push((combinator, Compound::default()));
            self.open = true;
        }
        let last = self.parts.len() - 1;
        &mut self.parts[last].1
    }

    /// Whitespace joins two compounds, unless a combinator beside it does.
    fn space(&mut self) {
        if self.open {
            self.open = false;
            self.next = Some(Combinator::Descendant);
        }
    }

    /// A combinator other than whitespace. Returns whether one may be written here.
    fn join(&mut self) -> bool {
        let follows_a_compound = self.open || self.next == Some(Combinator::Descendant);
        self.open = false;
        self.next = Some(Combinator::Child);
        follows_a_compound
    }

    /// The selector, or `None` where it is empty or ends in a combinator.
    fn finish(mut self) -> Option<Selector> {
        if !self.open && self.next != Some(Combinator::Descendant) {
            return None;
        }
        if self.unsupported
            && let Some((_, compound)) = self.parts.last_mut()
        {
            compound.unsupported = true;
        }
        Some(Selector { parts: self.parts })
    }
}

impl Attribute {
    /// The looks worth of testing this against an element's value for it.
    ///
    /// Finding the attribute is a search of the element's, and the comparison may copy the
    /// value and read all of it.
    fn cost(&self, actual: Option<&str>) -> usize {
        let compared = match (&self.test, actual) {
            (Some((_, expected)), Some(actual)) => actual.len() + expected.len(),
            _ => 0,
        };
        8 + compared / 4
    }

    /// Whether the element's value for this attribute is the one asked for.
    fn accepts(&self, actual: &str) -> bool {
        let Some((comparison, expected)) = &self.test else {
            return true;
        };
        let actual = if self.ignore_case {
            Cow::Owned(actual.to_ascii_lowercase())
        } else {
            Cow::Borrowed(actual)
        };
        let expected = expected.as_str();
        match comparison {
            Comparison::Equals => actual == expected,
            Comparison::Dash => actual
                .strip_prefix(expected)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
            // Every string contains the empty one, and CSS has these match nothing instead.
            _ if expected.is_empty() => false,
            Comparison::Word => actual.split_ascii_whitespace().any(|word| word == expected),
            Comparison::Prefix => actual.starts_with(expected),
            Comparison::Suffix => actual.ends_with(expected),
            Comparison::Substring => actual.contains(expected),
        }
    }
}

/// A node, as the matcher needs to see it.
///
/// Deliberately not the DOM type: the cascade is tested against hand-built trees, and tying
/// it to one DOM would make every test build one.
pub trait Element {
    fn tag(&self) -> &str;
    fn id(&self) -> Option<&str>;
    fn classes(&self) -> &[String];
    fn attribute(&self, name: &str) -> Option<&str>;
    /// `None` at the root.
    fn parent(&self) -> Option<usize>;
}

impl Compound {
    /// Whether this compound matches an element.
    #[must_use]
    pub fn matches<E: Element>(&self, element: &E, budget: &mut Budget) -> bool {
        budget.took(Work::Look, 1);
        if self.unsupported || self.pseudo_element.is_some() {
            // An honest non-match. Matching approximately would apply declarations the
            // engine beside us will not, and the two documents would then differ.
            return false;
        }
        if let Some(tag) = &self.tag {
            budget.took(Work::Look, tag.len() / 64);
            if !element.tag().eq_ignore_ascii_case(tag) {
                return false;
            }
        }
        let ids = self.ids.iter().all(|id| {
            budget.took(Work::Look, comparing(id));
            element.id() == Some(id.as_str())
        });
        if !ids {
            return false;
        }
        let classes = self.classes.iter().all(|class| {
            budget.took(Work::Look, comparing(class) * element.classes().len());
            element.classes().iter().any(|k| k == class)
        });
        // Each looks for an attribute, as those below do.
        budget.took(Work::Look, 8 * self.links.len());
        if !classes || !self.links.iter().all(|link| link.matches(element)) {
            return false;
        }
        self.attributes.iter().all(|attribute| {
            let actual = element.attribute(&attribute.name);
            budget.took(Work::Look, attribute.cost(actual));
            actual.is_some_and(|actual| attribute.accepts(actual))
        })
    }
}

/// The looks worth of comparing a name with another, which reads on only while they agree.
const fn comparing(name: &str) -> usize {
    1 + name.len() / 64
}

/// The names some elements have, a bit for each: tags, classes and identifiers.
///
/// Different names can share a bit. So a name whose bit is missing is certainly not there, and
/// one whose bit is set still has to be looked for. The hash has no key, because a count towards
/// L-58 has to come out the same on every machine; a sender who makes names collide only gets
/// the search that would have been made anyway, and it is counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Names([u64; 4]);

impl Names {
    /// The names an element has itself.
    ///
    /// Counted by their length. That pays for looking each up in an [`Index`] as well, and a
    /// caller asks for them once for each element.
    pub(crate) fn of<E: Element>(element: &E, budget: &mut Budget) -> Self {
        let mut own = Self::default();
        let mut add = |kind, name: &str| {
            budget.took(Work::Name, 1 + name.len());
            own.add(kind, name);
        };
        add('t', element.tag());
        if let Some(id) = element.id() {
            add('#', id);
        }
        for class in element.classes() {
            add('.', class);
        }
        own
    }

    /// These and `others`.
    pub(crate) fn with(mut self, others: Self) -> Self {
        for (mine, theirs) in self.0.iter_mut().zip(others.0) {
            *mine |= theirs;
        }
        self
    }

    /// Add a name of one kind. A tag is the same in either case.
    fn add(&mut self, kind: char, name: &str) {
        // FNV-1a.
        let mut hash = 0xcbf2_9ce4_8422_2325_u64 ^ kind as u64;
        for byte in name.bytes() {
            let byte = if kind == 't' {
                byte.to_ascii_lowercase()
            } else {
                byte
            };
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        let bit = (hash ^ (hash >> 32)) % 256;
        self.0[(bit / 64) as usize] |= 1 << (bit % 64);
    }

    /// Whether every name in `needed` may be here.
    fn may_have(&self, needed: &Self) -> bool {
        self.0
            .iter()
            .zip(needed.0)
            .all(|(has, needs)| needs & !has == 0)
    }
}

/// Selectors, filed by what an element must have for the last compound to match it.
///
/// An element is then tested only against the selectors filed under what it has, as an engine
/// tests it. That leaves out most of a real stylesheet, and none of a hostile one, which is
/// what the budget is for.
#[derive(Debug, Default)]
pub(crate) struct Index {
    filed: Vec<Filed>,
    ids: HashMap<String, Vec<usize>>,
    classes: HashMap<String, Vec<usize>>,
    /// Under the tag in lower case.
    tags: HashMap<String, Vec<usize>>,
    /// Those that name none of these.
    any: Vec<usize>,
}

/// A selector in an [`Index`].
#[derive(Debug)]
pub(crate) struct Filed {
    selector: Selector,
    pub(crate) specificity: Specificity,
    /// The rule it belongs to, as whoever filed it numbers them.
    pub(crate) rule: usize,
    /// What it asks of the elements above the one it matches.
    above: Names,
}

impl Filed {
    /// Whether this matches the element `at`, which has the names `above` over it.
    ///
    /// Most selectors with more than one compound ask for something that is nowhere above, and
    /// the names say so without a climb to the root.
    pub(crate) fn matches<E: Element>(
        &self,
        elements: &[E],
        at: usize,
        above: &Names,
        budget: &mut Budget,
    ) -> bool {
        budget.took(Work::Look, 1);
        above.may_have(&self.above) && matches_selector(&self.selector, elements, at, budget)
    }
}

impl Index {
    /// File one of the selectors of `rule`. One that can never match is dropped.
    pub(crate) fn file(&mut self, selector: Selector, rule: usize) {
        let Some(((_, last), before)) = selector.parts.split_last() else {
            return;
        };
        if !selector.is_understood() {
            return;
        }
        let place = if let Some(id) = last.ids.first() {
            self.ids.entry(id.clone()).or_default()
        } else if let Some(class) = last.classes.first() {
            self.classes.entry(class.clone()).or_default()
        } else if let Some(tag) = &last.tag {
            self.tags.entry(tag.clone()).or_default()
        } else {
            &mut self.any
        };
        place.push(self.filed.len());
        let mut above = Names::default();
        for (_, compound) in before {
            if let Some(tag) = &compound.tag {
                above.add('t', tag);
            }
            for id in &compound.ids {
                above.add('#', id);
            }
            for class in &compound.classes {
                above.add('.', class);
            }
        }
        self.filed.push(Filed {
            specificity: selector.specificity(),
            selector,
            rule,
            above,
        });
    }

    /// The selectors that may match an element, those of later rules first in each place.
    ///
    /// Later rules win ties, so a caller that skips what can no longer win skips the most this
    /// way. One comes up twice where the element names a class twice.
    pub(crate) fn may_match<E: Element>(&self, element: &E) -> impl Iterator<Item = &Filed> {
        let classes = element.classes().iter();
        element
            .id()
            .and_then(|id| self.ids.get(id))
            .into_iter()
            .chain(classes.filter_map(|class| self.classes.get(class)))
            .chain(self.tags.get(&element.tag().to_ascii_lowercase()))
            .chain(std::iter::once(&self.any))
            .flat_map(|place| place.iter().rev())
            .map(|&at| &self.filed[at])
    }

    /// Every selector there is.
    #[cfg(test)]
    pub(crate) fn all(&self) -> &[Filed] {
        &self.filed
    }
}

#[cfg(test)]
impl Filed {
    pub(crate) const fn selector(&self) -> &Selector {
        &self.selector
    }
}

/// Match right to left, which is how a selector is evaluated and why it is cheap.
///
/// The selector is taken as chains of compounds joined by `>`, with a descendant combinator
/// between one chain and the next. The last chain ends at the element itself; each chain
/// before it is tried from the nearest ancestor upwards until it fits. **The nearest fit is
/// always enough**: a chain's length is fixed, so the nearest one leaves the most ancestors to
/// the chains before it. No choice is ever revisited, which bounds the work at the
/// element's depth times the selector's length.
///
/// Where the budget runs out part way the answer is no, and the caller is about to find out.
pub(crate) fn matches_selector<E: Element>(
    selector: &Selector,
    elements: &[E],
    index: usize,
    budget: &mut Budget,
) -> bool {
    let (mut parts, subject) = selector.parts.split_at(last_chain(&selector.parts));
    if subject.is_empty() {
        return false;
    }
    let Some(mut top) = chain_top(subject, elements, index, budget) else {
        return false;
    };
    while !parts.is_empty() {
        let (rest, chain) = parts.split_at(last_chain(parts));
        let mut bottom = elements[top].parent();
        top = loop {
            let Some(at) = bottom else { return false };
            if let Some(top) = chain_top(chain, elements, at, budget) {
                break top;
            }
            if budget.check().is_err() {
                return false;
            }
            bottom = elements[at].parent();
        };
        parts = rest;
    }
    true
}

/// Where a selector's last run of compounds joined by `>` begins.
fn last_chain(parts: &[(Combinator, Compound)]) -> usize {
    parts
        .iter()
        .rposition(|(combinator, _)| *combinator != Combinator::Child)
        .unwrap_or(0)
}

/// Where the first compound of `chain` matches, if its last one matches at `at` and each one
/// before that matches the parent of the one after it.
fn chain_top<E: Element>(
    chain: &[(Combinator, Compound)],
    elements: &[E],
    mut at: usize,
    budget: &mut Budget,
) -> Option<usize> {
    for (step, (_, compound)) in chain.iter().rev().enumerate() {
        if step > 0 {
            at = elements[at].parent()?;
        }
        if !compound.matches(&elements[at], budget) || budget.check().is_err() {
            return None;
        }
    }
    Some(at)
}
/// The order two declarations resolve in.
///
/// `!important` wins over specificity, and specificity wins over document order — which is
/// the cascade, in the only place it should be written down.
#[must_use]
pub fn cascade_order(a: (bool, Specificity, usize), b: (bool, Specificity, usize)) -> Ordering {
    let (a_important, a_spec, a_order) = a;
    let (b_important, b_spec, b_order) = b;
    a_important
        .cmp(&b_important)
        .then(a_spec.cmp(&b_spec))
        .then(a_order.cmp(&b_order))
}
