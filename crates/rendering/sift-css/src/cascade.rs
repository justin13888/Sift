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

use crate::selector::{
    Combinator, Compound, Element, Selector, Specificity, cascade_order, parse_list,
};
use cssparser::{Delimiter, Parser, ParserInput, ToCss, Token};
use sift_foundation::limits::L9_CSS_DECLARATIONS;
use std::collections::BTreeMap;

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

/// One declaration, before the cascade decides whether it applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub property: String,
    pub value: String,
    pub important: bool,
}

/// One rule: the selectors it applies to and what it declares.
#[derive(Debug, Clone)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    /// Document order, which is the cascade's last tie-break.
    pub order: usize,
}

/// Why parsing stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssError {
    /// L-9. The bound on this cascade, which is the pass most likely to miss NFR-41.
    ///
    /// Rejects rather than truncating, like every other parse limit: a stylesheet cut part
    /// way through is one whose surviving rules the sender chose.
    TooManyDeclarations,
}

/// One unit of the cascade's work, as a test counts it.
///
/// Selector matching is not here: it reads the tree through [`Element`], so a test counts it
/// from outside. Production reports these to a no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// A token the parser read, of the stylesheet or of a style attribute.
    Token,
    /// A declaration that applies to an element, from a rule or its style attribute.
    Candidate,
    /// Two candidates compared to decide which wins.
    Order,
    /// A property written to a computed style, longhands included.
    Set,
    /// A property of the parent's style considered for inheritance.
    Inherit,
}

/// A parsed stylesheet.
#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
}

impl Stylesheet {
    /// Parse, evaluating media queries against `viewport`.
    ///
    /// # Errors
    /// [`CssError::TooManyDeclarations`] past L-9.
    pub fn parse(css: &str, viewport: Viewport) -> Result<Self, CssError> {
        Self::parse_tallied(css, viewport, |_| {})
    }

    /// [`Self::parse`], reporting each unit of work so a test can bound it without a clock.
    fn parse_tallied(
        css: &str,
        viewport: Viewport,
        tally: impl FnMut(Work),
    ) -> Result<Self, CssError> {
        let mut input = ParserInput::new(css);
        let mut parser = Parser::new(&mut input);
        let mut state = State {
            viewport,
            rules: Vec::new(),
            declarations_seen: 0,
            tally,
        };
        parse_rules(&mut parser, &mut state, 0);
        if state.declarations_seen > L9_CSS_DECLARATIONS as usize {
            // Rejects rather than truncating, like every other parse limit: a stylesheet cut
            // part way through is one whose surviving rules the sender chose.
            return Err(CssError::TooManyDeclarations);
        }
        Ok(Self { rules: state.rules })
    }
}

struct State<T> {
    viewport: Viewport,
    rules: Vec<Rule>,
    /// Counted rather than returned as an error, because the nested-block API fixes the
    /// error type and threading a custom one through it would obscure the parse. The bound
    /// is checked once, at the end, and rejects the whole stylesheet.
    declarations_seen: usize,
    tally: T,
}

/// Walk the token stream, collecting rules.
///
/// Hand-walked rather than driven through the crate's rule-parser traits because the shape
/// wanted here is small and the error behaviour is specific: **a malformed rule is skipped
/// and the stylesheet continues**. That is what an engine does, and a stylesheet that
/// stopped at the first bad rule would render differently from the document beside it.
fn parse_rules<T: FnMut(Work)>(parser: &mut Parser<'_, '_>, state: &mut State<T>, depth: u32) {
    // Media queries nest; nothing legitimate nests deeply, and a bound here costs nothing.
    if depth > 8 || state.declarations_seen > L9_CSS_DECLARATIONS as usize {
        return;
    }
    loop {
        let start = parser.state();
        let Ok(token) = parser.next_including_whitespace().cloned() else {
            return;
        };
        match token {
            Token::WhiteSpace(_) => (state.tally)(Work::Token),
            // An HTML comment's marks, which CSS ignores between rules and nowhere else.
            Token::CDO | Token::CDC if depth == 0 => (state.tally)(Work::Token),
            Token::AtKeyword(name) => {
                (state.tally)(Work::Token);
                parse_at_rule(&name, parser, state, depth);
            }
            _ => {
                parser.reset(&start);
                parse_style_rule(parser, state);
            }
        }
    }
}

/// Read an at-rule after its name, and the rules inside it where they apply.
fn parse_at_rule<T: FnMut(Work)>(
    name: &str,
    parser: &mut Parser<'_, '_>,
    state: &mut State<T>,
    depth: u32,
) {
    let mut query = name.to_owned();
    while let Ok(token) = parser.next_including_whitespace().cloned() {
        (state.tally)(Work::Token);
        match token {
            Token::CurlyBracketBlock => {
                // D-27 resolves media queries rather than ignoring them, which is what
                // makes the resolved cascade correct at *a* width — and is the whole of
                // Q-15's problem.
                let enter = if query.starts_with("media") {
                    media_applies(query.trim(), state.viewport)
                } else {
                    // @supports is entered; @font-face, @keyframes and @import are not.
                    // @import in particular is a fetching position, and the sanitizer has
                    // already refused the element that could have carried one.
                    query.starts_with("supports")
                };
                let _ =
                    parser.parse_nested_block(|p| -> Result<(), cssparser::ParseError<'_, ()>> {
                        if enter {
                            parse_rules(p, state, depth + 1);
                        }
                        Ok(())
                    });
                return;
            }
            Token::Semicolon => return,
            // A parenthesised block is where a media condition lives, and a block token has
            // to be entered explicitly — skipping it silently drops the condition and makes
            // every query apply, which is the opposite of resolving them.
            Token::ParenthesisBlock => {
                query.push('(');
                let _ =
                    parser.parse_nested_block(|p| -> Result<(), cssparser::ParseError<'_, ()>> {
                        while let Ok(t) = p.next_including_whitespace().cloned() {
                            (state.tally)(Work::Token);
                            append(&mut query, &t);
                        }
                        Ok(())
                    });
                query.push(')');
            }
            ref other => append(&mut query, other),
        }
    }
}

/// Read a rule: its selectors, and the block of declarations after them.
///
/// Everything up to the block is the selectors. Something there that belongs in no selector,
/// a stray `;` or `}` included, costs the rule rather than being passed over: what is left
/// without it would match elements an engine leaves alone.
fn parse_style_rule<T: FnMut(Work)>(parser: &mut Parser<'_, '_>, state: &mut State<T>) {
    let selectors = parser.parse_until_before(Delimiter::CurlyBracketBlock, |p| {
        parse_list(p, &mut || (state.tally)(Work::Token))
    });
    // Where there is no block, what was read is not a rule.
    let Ok(Token::CurlyBracketBlock) = parser.next_including_whitespace() else {
        return;
    };
    (state.tally)(Work::Token);

    let mut declarations = Vec::new();
    let _ = parser.parse_nested_block(|p| -> Result<(), cssparser::ParseError<'_, ()>> {
        declarations = parse_declarations(p, &mut state.declarations_seen, &mut state.tally);
        Ok(())
    });
    if let Ok(selectors) = selectors
        && !declarations.is_empty()
    {
        state.rules.push(Rule {
            selectors,
            declarations,
            order: state.rules.len(),
        });
    }
}

/// Read declarations up to the end of `parser`: a rule's block, or a whole style attribute.
fn parse_declarations(
    parser: &mut Parser<'_, '_>,
    seen: &mut usize,
    tally: &mut impl FnMut(Work),
) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut property = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut importance = Importance::default();

    while let Ok(token) = parser.next_including_whitespace().cloned() {
        tally(Work::Token);
        if in_value {
            importance.read(&token, value.len());
        }
        let text = if in_value { &mut value } else { &mut property };
        match token {
            Token::Colon if !in_value => in_value = true,
            Token::Semicolon => {
                *seen += 1;
                finish_declaration(&mut property, &mut value, &mut importance, &mut out);
                in_value = false;
            }
            // A curly block inside a declaration is malformed. It is skipped rather than
            // stopping, and its mark is left so that what is around it is not taken for a value.
            Token::CurlyBracketBlock => {
                skip_nested(parser);
                text.push_str("{}");
            }
            // A function or bracket is kept as the sender wrote it, to its closing bracket. A
            // bracket the sender never closed takes everything after it, as it does in an
            // engine, and none is added here.
            Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock => {
                append(text, &token);
                let inside = parser.position();
                skip_nested(parser);
                text.push_str(parser.slice_from(inside));
            }
            ref other => append(text, other),
        }
    }
    *seen += 1;
    finish_declaration(&mut property, &mut value, &mut importance, &mut out);
    out
}

/// Pass over the block whose opening was just read.
///
/// The skip keeps its own list of what is open: a call per level would let a value nested to
/// L-1 exhaust the stack.
fn skip_nested(parser: &mut Parser<'_, '_>) {
    let _ = parser.parse_nested_block(|_| -> Result<(), cssparser::ParseError<'_, ()>> { Ok(()) });
}

/// Where a value's `!important` is, as its tokens are read.
///
/// Read from the tokens because CSS lets whitespace, comments and escapes stand inside it, and
/// because its letters can also be part of a name or a string.
#[derive(Default)]
struct Importance {
    /// Where in the value the last `!` is, while nothing but whitespace follows it.
    mark: Option<usize>,
    /// Where in the value `!important` begins, while nothing but whitespace follows it.
    from: Option<usize>,
}

impl Importance {
    /// Account for the next token of a value that is `at` bytes long so far.
    fn read(&mut self, token: &Token<'_>, at: usize) {
        match token {
            Token::WhiteSpace(_) | Token::Semicolon => {}
            Token::Delim('!') => {
                *self = Self {
                    mark: Some(at),
                    from: None,
                }
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("important") => {
                self.from = self.mark.take();
            }
            _ => *self = Self::default(),
        }
    }
}

/// Commit one `property: value` pair, if there is one.
fn finish_declaration(
    property: &mut String,
    value: &mut String,
    importance: &mut Importance,
    out: &mut Vec<Declaration>,
) {
    let from = std::mem::take(importance).from;
    if let Some(from) = from {
        value.truncate(from);
    }
    let p = property.trim();
    let v = value.trim();
    if !p.is_empty() && !v.is_empty() {
        out.push(Declaration {
            property: p.to_ascii_lowercase(),
            value: v.to_owned(),
            important: from.is_some(),
        });
    }
    property.clear();
    value.clear();
}

/// Re-serialize a token into text.
///
/// A name or a string is written so that it reads back as the same one, escapes included.
/// Anything not named here contributes its text, so that a value is never silently cut into a
/// *different valid value*, which is worse than being unparseable.
fn append(out: &mut String, token: &Token<'_>) {
    match token {
        Token::AtKeyword(s) => {
            out.push('@');
            out.push_str(s);
        }
        Token::Hash(s) | Token::IDHash(s) => {
            out.push('#');
            out.push_str(s);
        }
        Token::Number {
            int_value, value, ..
        } => match int_value {
            Some(i) => out.push_str(&i.to_string()),
            None => out.push_str(&value.to_string()),
        },
        Token::Percentage { unit_value, .. } => {
            out.push_str(&(unit_value * 100.0).to_string());
            out.push('%');
        }
        Token::Dimension { value, unit, .. } => {
            out.push_str(&value.to_string());
            out.push_str(unit);
        }
        Token::Function(name) => {
            out.push_str(name);
            out.push('(');
        }
        Token::WhiteSpace(_) => out.push(' '),
        Token::Comma => out.push(','),
        Token::Delim(c) => out.push(*c),
        Token::Colon => out.push(':'),
        Token::ParenthesisBlock => out.push('('),
        Token::SquareBracketBlock => out.push('['),
        Token::UnquotedUrl(u) => {
            out.push_str("url(");
            out.push_str(u);
            out.push(')');
        }
        // Writing to a string cannot fail.
        other => drop(other.to_css(out)),
    }
}

/// Evaluate a media query at the pinned width.
///
/// Handles the forms email actually uses: `min-width`, `max-width`, and the `screen` /
/// `print` media types. **Anything else does not apply** — the same rule as an unsupported
/// selector, and for the same reason: applying a query nobody evaluated would apply
/// declarations the engine beside us will not.
fn media_applies(query: &str, viewport: Viewport) -> bool {
    let q = query
        .trim_start_matches("media")
        .trim()
        .to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    // `print` is resolved rather than ignored — which is what scope's deferred printing item
    // means when it says "the machinery is present".
    if q.contains("print") && !q.contains("screen") {
        return false;
    }
    let mut applies = true;
    for condition in q.split(" and ") {
        let c = condition.trim().trim_matches(['(', ')']);
        if let Some(v) = c.strip_prefix("min-width:") {
            applies &= pixels(v).is_none_or(|px| viewport.width >= px);
        } else if let Some(v) = c.strip_prefix("max-width:") {
            applies &= pixels(v).is_none_or(|px| viewport.width <= px);
        }
    }
    applies
}

fn pixels(value: &str) -> Option<u32> {
    value.trim().trim_end_matches("px").trim().parse().ok()
}

/// Properties that inherit.
///
/// The list is short because inheritance is: what matters for the dark transform is that
/// `color` inherits and `background-color` does not, which is the asymmetry that makes a
/// colour graph necessary rather than a per-element lookup.
const INHERITED: &[&str] = &[
    "color",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "letter-spacing",
    "line-height",
    "text-align",
    "text-indent",
    "text-transform",
    "visibility",
    "white-space",
    "word-spacing",
    "direction",
    "list-style-type",
];

#[must_use]
pub fn inherits(property: &str) -> bool {
    INHERITED.contains(&property)
}

/// The computed style of one element.
pub type Computed = BTreeMap<String, String>;

/// Resolve the cascade over a tree.
///
/// `elements` is in document order and each names its parent, so inheritance is one pass
/// rather than a walk per element.
#[must_use]
pub fn resolve<E: Element>(
    sheet: &Stylesheet,
    inline: &[Option<String>],
    elements: &[E],
    viewport: Viewport,
) -> Vec<Computed> {
    resolve_tallied(sheet, inline, elements, viewport, |_| {})
}

/// [`resolve`], reporting each unit of work so a test can bound it without a clock.
fn resolve_tallied<E: Element>(
    sheet: &Stylesheet,
    inline: &[Option<String>],
    elements: &[E],
    viewport: Viewport,
    mut tally: impl FnMut(Work),
) -> Vec<Computed> {
    let mut computed: Vec<Computed> = Vec::with_capacity(elements.len());

    for (index, element) in elements.iter().enumerate() {
        // Every declaration that applies, with what decides which of them wins.
        let mut candidates: Vec<(bool, Specificity, usize, &Declaration)> = Vec::new();

        for rule in &sheet.rules {
            let Some(specificity) = best_match(rule, elements, index) else {
                continue;
            };
            for d in &rule.declarations {
                tally(Work::Candidate);
                candidates.push((d.important, specificity, rule.order, d));
            }
        }

        // An inline style outranks every selector — specificity beyond any selector's, and
        // last in document order.
        let inline_declarations = inline
            .get(index)
            .and_then(Option::as_ref)
            .map(|s| parse_inline(s, &mut tally))
            .unwrap_or_default();
        for d in &inline_declarations {
            tally(Work::Candidate);
            candidates.push((
                d.important,
                Specificity {
                    ids: u32::MAX,
                    classes: 0,
                    types: 0,
                },
                usize::MAX,
                d,
            ));
        }

        candidates.sort_by(|a, b| {
            tally(Work::Order);
            cascade_order((a.0, a.1, a.2), (b.0, b.1, b.2))
        });

        let mut style = Computed::new();
        for (_, _, _, d) in candidates {
            for (property, value) in expand_shorthand(&d.property, &d.value) {
                tally(Work::Set);
                style.insert(property, value);
            }
        }

        // Inheritance, from the parent's already-computed style. Document order guarantees
        // the parent is resolved first, which is why this is one pass.
        if let Some(parent) = element.parent()
            && let Some(parent_style) = computed.get(parent)
        {
            for (property, value) in parent_style {
                tally(Work::Inherit);
                if inherits(property) && !style.contains_key(property) {
                    style.insert(property.clone(), value.clone());
                }
            }
        }

        let _ = viewport;
        computed.push(style);
    }
    computed
}

/// The highest specificity with which any of a rule's selectors matches.
fn best_match<E: Element>(rule: &Rule, elements: &[E], index: usize) -> Option<Specificity> {
    rule.selectors
        .iter()
        .filter(|s| s.is_understood() && matches_selector(s, elements, index))
        .map(Selector::specificity)
        .max()
}

/// Match right to left, which is how a selector is evaluated and why it is cheap.
///
/// The selector is taken as chains of compounds joined by `>`, with a descendant combinator
/// between one chain and the next. The last chain ends at the element itself; each chain
/// before it is tried from the nearest ancestor upwards until it fits. **The nearest fit is
/// always enough**: a chain's length is fixed, so the nearest one leaves the most ancestors to
/// the chains before it. No choice is ever revisited, which bounds the work at the
/// element's depth times the selector's length.
fn matches_selector<E: Element>(selector: &Selector, elements: &[E], index: usize) -> bool {
    let (mut parts, subject) = selector.parts.split_at(last_chain(&selector.parts));
    if subject.is_empty() {
        return false;
    }
    let Some(mut top) = chain_top(subject, elements, index) else {
        return false;
    };
    while !parts.is_empty() {
        let (rest, chain) = parts.split_at(last_chain(parts));
        let mut bottom = elements[top].parent();
        top = loop {
            let Some(at) = bottom else { return false };
            if let Some(top) = chain_top(chain, elements, at) {
                break top;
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
) -> Option<usize> {
    for (step, (_, compound)) in chain.iter().rev().enumerate() {
        if step > 0 {
            at = elements[at].parent()?;
        }
        if !compound.matches(&elements[at]) {
            return None;
        }
    }
    Some(at)
}

/// Read a style attribute, which is declarations as a rule's block holds them.
fn parse_inline(style: &str, tally: &mut impl FnMut(Work)) -> Vec<Declaration> {
    let mut input = ParserInput::new(style);
    parse_declarations(&mut Parser::new(&mut input), &mut 0, tally)
}

/// Expand the shorthands whose longhands the colour graph reads.
///
/// D-27 lists shorthand expansion as part of what a real cascade does, and the reason it
/// cannot be skipped is narrow and concrete: `background: #fff` sets a background colour,
/// and a transform that only looked at `background-color` would invert the text and leave
/// the background alone.
#[must_use]
pub fn expand_shorthand(property: &str, value: &str) -> Vec<(String, String)> {
    let mut out = vec![(property.to_owned(), value.to_owned())];
    match property {
        "background" => {
            // The colour component, where the shorthand carries one.
            if let Some(colour) =
                components(value, char::is_whitespace).find(|t| looks_like_a_colour(t))
            {
                out.push(("background-color".to_owned(), colour.to_owned()));
            }
        }
        "font" => {
            if let Some(family) = components(value, |c| c == ',')
                .next()
                .and_then(|first| components(first, char::is_whitespace).last())
            {
                out.push(("font-family".to_owned(), family.to_owned()));
            }
        }
        "border" => {
            if let Some(colour) =
                components(value, char::is_whitespace).find(|t| looks_like_a_colour(t))
            {
                out.push(("border-color".to_owned(), colour.to_owned()));
            }
        }
        _ => {}
    }
    out
}

/// Split a value where `separates` holds, but not inside brackets or a quoted string.
///
/// `1px solid rgb(1, 2, 3)` has three components, although it has five spaces.
fn components(value: &str, separates: impl Fn(char) -> bool) -> impl Iterator<Item = &str> {
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    value
        .split(move |c| {
            if escaped {
                escaped = false;
                return false;
            }
            match (c, quote) {
                ('\\', _) => escaped = true,
                (_, Some(open)) => {
                    if c == open {
                        quote = None;
                    }
                }
                ('"' | '\'', None) => quote = Some(c),
                ('(' | '[', None) => depth += 1,
                (')' | ']', None) => depth = depth.saturating_sub(1),
                _ => return depth == 0 && separates(c),
            }
            false
        })
        .filter(|component| !component.is_empty())
}

fn looks_like_a_colour(token: &str) -> bool {
    let token = token.to_ascii_lowercase();
    token.starts_with('#')
        || token.starts_with("rgb")
        || token.starts_with("hsl")
        || crate::colour::named(&token).is_some()
}

#[cfg(test)]
mod tests;
