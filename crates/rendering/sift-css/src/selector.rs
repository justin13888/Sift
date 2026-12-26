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
//! combinators. That band is implemented fully. What is deliberately absent —
//! `:nth-child()`, sibling combinators, `:has()` — is absent because a selector this does
//! not understand must **fail to match** rather than match approximately, and an honest
//! non-match is a declaration not applied rather than a wrong colour.
//!
//! A selector that is not CSS at all is a different case: an engine then drops the whole
//! rule, the selectors beside it included, and so does [`parse_list`].

use cssparser::{BasicParseErrorKind, ParseError, Parser, Token};
use std::borrow::Cow;
use std::cmp::Ordering;

/// One compound selector: a tag, and any number of qualifiers on it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Compound {
    /// `None` is the universal selector.
    pub tag: Option<String>,
    /// More than one is legal, and an element then has to have them all.
    pub ids: Vec<String>,
    pub classes: Vec<String>,
    pub attributes: Vec<Attribute>,
    /// Something this implementation does not model, such as a pseudo-class.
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
            s.classes += u32::try_from(c.classes.len() + c.attributes.len()).unwrap_or(0);
            if c.tag.is_some() {
                s.types += 1;
            }
        }
        s
    }

    /// Whether any compound uses something this implementation does not model.
    #[must_use]
    pub fn is_understood(&self) -> bool {
        !self.parts.iter().any(|(_, c)| c.unsupported)
    }
}

/// Why a rule is dropped. An engine gives no reason either.
type Invalid<'i> = ParseError<'i, ()>;

fn invalid<'i>(parser: &Parser<'i, '_>) -> Invalid<'i> {
    parser.new_error(BasicParseErrorKind::QualifiedRuleInvalid)
}

/// Parse a rule's selectors, which are everything left in `parser`.
///
/// A selector this does not model is kept as one that never matches, because the selectors
/// beside it still apply. `read` is called for each token.
///
/// Read from the tokens rather than from text put back together from them: text cannot tell
/// a part this knows nothing of from one that was never there, and a selector missing a part
/// matches more than its author wrote.
///
/// # Errors
/// The list is not valid CSS, and an engine drops the rule.
pub(crate) fn parse_list<'i>(
    parser: &mut Parser<'i, '_>,
    read: &mut impl FnMut(),
) -> Result<Vec<Selector>, Invalid<'i>> {
    let mut list = Vec::new();
    let mut selector = Unfinished::default();

    while let Ok(token) = parser.next_including_whitespace().cloned() {
        read();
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
            Token::Ident(tag) => selector.compound().tag = Some(tag.to_ascii_lowercase()),
            Token::Delim('*') => {
                selector.compound();
            }
            Token::Delim('&') => selector.compound().unsupported = true,
            // A namespace, as in `svg|a`.
            Token::Delim('|') => {
                read();
                match parser.next_including_whitespace() {
                    Ok(Token::Ident(_) | Token::Delim('*')) => {}
                    _ => return Err(invalid(parser)),
                }
                selector.compound().unsupported = true;
            }
            Token::Delim('.') => {
                read();
                let Ok(Token::Ident(class)) = parser.next_including_whitespace() else {
                    return Err(invalid(parser));
                };
                selector.compound().classes.push(class.to_string());
            }
            Token::IDHash(id) => selector.compound().ids.push(id.to_string()),
            Token::SquareBracketBlock => {
                let mut attribute = None;
                parser.parse_nested_block(|p| {
                    attribute = parse_attribute(p, read)?;
                    Ok(())
                })?;
                let compound = selector.compound();
                match attribute {
                    Some(attribute) => compound.attributes.push(attribute),
                    None => compound.unsupported = true,
                }
            }
            // `:hover`, `::before` and `:not(...)`. None is modelled, arguments or not.
            Token::Colon => {
                let mut name = parser.next_including_whitespace().cloned();
                read();
                if matches!(name, Ok(Token::Colon)) {
                    name = parser.next_including_whitespace().cloned();
                    read();
                }
                // The parser skips a function's arguments when it reads what follows them.
                if !matches!(name, Ok(Token::Ident(_) | Token::Function(_))) {
                    return Err(invalid(parser));
                }
                selector.compound().unsupported = true;
            }
            _ => return Err(invalid(parser)),
        }
    }
    list.push(selector.finish().ok_or_else(|| invalid(parser))?);
    Ok(list)
}

/// Parse what is inside `[...]`, or `None` where it is a form this does not model.
fn parse_attribute<'i>(
    parser: &mut Parser<'i, '_>,
    read: &mut impl FnMut(),
) -> Result<Option<Attribute>, Invalid<'i>> {
    let mut next = |parser: &mut Parser<'i, '_>| {
        read();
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
    fn compound(&mut self) -> &mut Compound {
        if !self.open {
            let combinator = self.next.unwrap_or(Combinator::Root);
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
    pub fn matches<E: Element>(&self, element: &E) -> bool {
        if self.unsupported {
            // An honest non-match. Matching approximately would apply declarations the
            // engine beside us will not, and the two documents would then differ.
            return false;
        }
        if let Some(tag) = &self.tag
            && !element.tag().eq_ignore_ascii_case(tag)
        {
            return false;
        }
        if !self.ids.iter().all(|id| element.id() == Some(id.as_str())) {
            return false;
        }
        if !self
            .classes
            .iter()
            .all(|c| element.classes().iter().any(|k| k == c))
        {
            return false;
        }
        self.attributes.iter().all(|attribute| {
            element
                .attribute(&attribute.name)
                .is_some_and(|actual| attribute.accepts(actual))
        })
    }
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
