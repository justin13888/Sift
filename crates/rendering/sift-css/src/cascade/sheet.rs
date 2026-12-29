//! Reading a stylesheet, and a style attribute, into what the cascade resolves.

use super::media::{self, Truth};
use super::value::{self, Value};
use super::{CssError, GROUND, INK, MOVED, PAINT, PICTURE, SCHEME, Viewport, beside};
use crate::selector::{Index, PseudoElement, Rank, Reach, Selector, parse_list};
use crate::work::{Budget, Work};
use cssparser::{Delimiter, ParseError, Parser, ParserInput, ToCss, Token, TokenSerializationType};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// One declaration, before the cascade decides whether it applies.
#[derive(Debug)]
pub(super) struct Declaration {
    /// Its place in [`super::PROPERTIES`].
    pub(super) property: usize,
    pub(super) value: Rc<Value>,
    pub(super) important: bool,
}

/// A parsed stylesheet.
#[derive(Debug, Default)]
pub struct Stylesheet {
    /// What each rule declares, in document order, which is the cascade's last tie-break.
    pub(super) rules: Vec<Vec<Declaration>>,
    pub(super) index: Index,
    /// The rules whose selectors Sift does not model, and those in a group it cannot tell
    /// applies, filed by the elements they could match. Only those that set a text or a
    /// background colour (D-154).
    pub(super) contested: Index,
    /// Those of them that are only ever in doubt over a state, such as `:hover`, which an element is
    /// not in when a message is opened.
    pub(super) states: Index,
    /// What each rule says of how text is shown and when, for [`super::painted`] to hold two
    /// messages to each other by. `None` where that depends on something the rule does not hold.
    pub(super) signs: Vec<Option<u64>>,
    /// Whether two messages are to be compared, so that every contested rule is read and not only
    /// the first for each colour.
    pub(super) is_compared: bool,
    /// Whether something in it may give a colour in a way that is not read.
    pub(super) is_unread: bool,
    /// Whether a rule asks for the engine's own dark colours.
    pub(super) asks_for_dark: bool,
    parts: BTreeSet<String>,
    unnamed_part: bool,
}

impl Stylesheet {
    /// Parse, evaluating media queries against `viewport`.
    ///
    /// # Errors
    /// The stylesheet is past L-9 or L-58. It is refused rather than cut short, like anything
    /// past a limit: the rules that survived a cut would be the ones the sender chose.
    pub fn parse(css: &str, viewport: Viewport, budget: &mut Budget) -> Result<Self, CssError> {
        Self::default().with([("", css)], viewport, budget)
    }

    /// The same for all of a message's stylesheets, each with what its `media` attribute says, to be
    /// asked what the message is [`super::painted`] in.
    ///
    /// # Errors
    /// As [`Self::parse`]'s.
    pub fn parse_to_compare<'s>(
        sheets: impl IntoIterator<Item = (&'s str, &'s str)>,
        viewport: Viewport,
        budget: &mut Budget,
    ) -> Result<Self, CssError> {
        let sheet = Self {
            is_compared: true,
            ..Self::default()
        };
        sheet.with(sheets, viewport, budget)
    }

    fn with<'s>(
        self,
        sheets: impl IntoIterator<Item = (&'s str, &'s str)>,
        viewport: Viewport,
        budget: &mut Budget,
    ) -> Result<Self, CssError> {
        let mut state = State {
            viewport,
            sheet: self,
            certain: true,
            within: 0,
            budget,
        };
        for (media, css) in sheets {
            let mut input = ParserInput::new(media);
            let mut query = Parser::new(&mut input);
            let mut truth = media::applies("media", &mut query, viewport, state.budget);
            if !query.is_exhausted() {
                truth = Truth::Unknown;
            }
            if truth == Truth::False {
                continue;
            }
            state.certain = truth == Truth::True;
            state.within = if state.certain { 0 } else { sign(media) };
            // Each is closed where it ends, whatever it left open.
            let mut input = ParserInput::new(css);
            parse_rules(&mut Parser::new(&mut input), &mut state, 0);
        }
        state.budget.check()?;
        Ok(state.sheet)
    }

    /// The pseudo-elements that a rule gives a text or a background colour, each as a selector
    /// names it.
    pub fn coloured_parts(&self) -> impl ExactSizeIterator<Item = &str> {
        self.parts.iter().map(String::as_str)
    }

    /// Whether a rule gives one of those colours to a pseudo-element that Sift cannot name.
    #[must_use]
    pub const fn colours_an_unnamed_part(&self) -> bool {
        self.unnamed_part
    }

    /// File one of the selectors of the last rule by what it may colour. A rule that is not
    /// `certain` to apply competes with none, whatever its selector.
    fn file(&mut self, selector: Selector, certain: bool, budget: &mut Budget) {
        let rule = self.rules.len() - 1;
        let reach = selector.reach();
        // Which elements it moves, if any, is as unknown as which it colours.
        self.is_unread |= match &reach {
            Reach::Matches(_) => !certain,
            Reach::AtMost(_) => true,
            _ => false,
        } && self.rules[rule].iter().any(|d| d.property == MOVED);
        match reach {
            Reach::Matches(selector) if certain => self.index.file(selector, rule),
            _ if !sets_a_pair(&self.rules[rule]) => {}
            Reach::Matches(selector) => {
                let rank = Rank::of(&selector);
                self.contested.file_as(selector, rule, rank);
            }
            Reach::Sometimes(selector, rank) if certain => {
                self.states.file_as(selector, rule, rank);
            }
            Reach::Sometimes(selector, rank) => self.contested.file_as(selector, rule, rank),
            Reach::AtMost(selector) => self.contested.file(selector, rule),
            Reach::Part(PseudoElement::Named(part)) => {
                // These hold text of the message's. What another holds is not shown, or not yet.
                self.is_unread |= ["::first-l", "::marker"]
                    .iter()
                    .any(|holds| part.starts_with(holds));
                // One rule is written for each name, however often it is used.
                if self.parts.insert(part) {
                    budget.took(Work::PartRule, 1);
                }
            }
            Reach::Part(PseudoElement::Unnamed) => self.unnamed_part = true,
            Reach::Nothing => {}
        }
    }
}

/// Whether any of `declarations` is of a colour that a reader's contrast depends on, or of
/// something that takes the place of one.
fn sets_a_pair(declarations: &[Declaration]) -> bool {
    declarations
        .iter()
        .any(|d| matches!(d.property, INK | GROUND | PICTURE | PAINT))
}

/// What `declarations` give text, as a number. `None` where that is not in them.
fn sign_of(declarations: &[Declaration]) -> Option<u64> {
    let ground = declarations.iter().find(|d| d.property == GROUND);
    let is_covered = ground.is_some_and(|d| d.value.is_opaque());
    let mut all = 0;
    for d in declarations {
        match d.property {
            // An image over a colour is not asked for, and the colour is what shows.
            PICTURE if is_covered || d.value.colour().is_some() => {}
            PICTURE | PAINT => return None,
            INK | GROUND => {
                all = sign((all, d.property, d.important, d.value.sign()?));
            }
            _ => {}
        }
    }
    Some(all)
}

/// A number for `what`, by which it is told from anything else. It has no key, so that a message
/// is judged alike on every machine.
pub(super) fn sign(what: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    what.hash(&mut hasher);
    hasher.finish()
}

/// Read a style attribute, which is declarations as a rule's block holds them.
pub(super) fn parse_inline(style: &str, budget: &mut Budget) -> Vec<Declaration> {
    let mut input = ParserInput::new(style);
    parse_declarations(&mut Parser::new(&mut input), budget)
}

struct State<'b> {
    viewport: Viewport,
    sheet: Stylesheet,
    /// Whether every group that is open is known to apply.
    certain: bool,
    /// The conditions of all that are open, as a number.
    within: u64,
    /// Counted rather than returned as an error, because the nested-block API fixes the
    /// error type and threading a custom one through it would obscure the parse. Rules,
    /// selectors and declarations stop being read once it is spent, and the verdict at the end
    /// refuses the whole stylesheet.
    budget: &'b mut Budget,
}

/// Walk the token stream, collecting rules.
///
/// Hand-walked rather than driven through the crate's rule-parser traits because the shape
/// wanted here is small and the error behaviour is specific: **a malformed rule is skipped
/// and the stylesheet continues**. That is what an engine does, and a stylesheet that
/// stopped at the first bad rule would render differently from the document beside it.
fn parse_rules(parser: &mut Parser<'_, '_>, state: &mut State<'_>, depth: u32) {
    // Media queries nest; nothing legitimate nests deeply, and a bound here costs nothing.
    if depth > 8 {
        state.sheet.is_unread = true;
        return;
    }
    while state.budget.check().is_ok() {
        let start = parser.state();
        let Ok(token) = parser.next_including_whitespace().cloned() else {
            return;
        };
        match token {
            Token::WhiteSpace(_) => state.budget.took(Work::Token, 1),
            // An HTML comment's marks, which CSS ignores between rules and nowhere else.
            Token::CDO | Token::CDC if depth == 0 => state.budget.took(Work::Token, 1),
            Token::AtKeyword(name) => {
                state.budget.took(Work::Token, 1);
                parse_at_rule(&name, parser, state, depth);
            }
            _ => {
                parser.reset(&start);
                parse_style_rule(parser, state);
            }
        }
    }
}

/// Read an at-rule after its name, and the rules inside it unless they never apply.
///
/// D-27 resolves media queries rather than ignoring them, which is what makes the cascade
/// correct at *a* width, and is the whole of Q-15's problem. The rules of one that cannot be
/// resolved are contested (D-154).
fn parse_at_rule(name: &str, parser: &mut Parser<'_, '_>, state: &mut State<'_>, depth: u32) {
    let prelude = parser.position();
    let truth = media::applies(name, parser, state.viewport, state.budget);
    let condition = parser.slice_from(prelude).trim();
    state.budget.took(Work::Token, 1);
    let is_one_of = |names: &[&str]| names.iter().any(|one| name.eq_ignore_ascii_case(one));
    // What is imported is anything.
    state.sheet.is_unread |= is_one_of(&["import"]);
    let Ok(Token::CurlyBracketBlock) = parser.next() else {
        return;
    };
    let block = parser.position();
    let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<'_, ()>> {
        if truth != Truth::False {
            let outside = (state.certain, state.within);
            if truth == Truth::Unknown {
                state.certain = false;
                state.within = sign((outside.1, name.to_ascii_lowercase(), condition));
            }
            parse_rules(p, state, depth + 1);
            (state.certain, state.within) = outside;
        }
        Ok(())
    });
    // Of a group of another kind, an engine may read the rules, and they may be for any element.
    if state.sheet.is_compared && !is_one_of(&["media", "supports", "font-face", "page"]) {
        state.sheet.is_unread |= may_hold_colour(parser.slice_from(block));
    }
}

/// Whether CSS that is passed over may hold a colour.
fn may_hold_colour(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    // An escape could be any letter of either.
    css.contains("color") || css.contains("background") || css.contains('\\')
}

/// Read a rule: its selectors, and the block of declarations after them.
///
/// A rule that declares nothing the cascade keeps is dropped, so that it costs no element
/// anything. Its declarations still count towards L-9.
///
/// Everything up to the block is the selectors. Something there that belongs in no selector,
/// a stray `;` or `}` included, costs the rule rather than being passed over: what is left
/// without it would match elements an engine leaves alone.
fn parse_style_rule(parser: &mut Parser<'_, '_>, state: &mut State<'_>) {
    let selectors = parser.parse_until_before(Delimiter::CurlyBracketBlock, |p| {
        parse_list(p, state.budget)
    });
    // Where there is no block, what was read is not a rule.
    let Ok(Token::CurlyBracketBlock) = parser.next_including_whitespace() else {
        return;
    };
    state.budget.took(Work::Token, 1);

    let mut declarations = Vec::new();
    let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<'_, ()>> {
        declarations = parse_declarations(p, state.budget);
        Ok(())
    });
    if let Ok(selectors) = selectors
        && !declarations.is_empty()
    {
        let own = sign_of(&declarations);
        let sign = own.map(|own| sign((state.within, own)));
        state.sheet.signs.push(sign);
        state.sheet.asks_for_dark |= declarations.iter().any(|d| d.property == SCHEME);
        state.sheet.rules.push(declarations);
        for selector in selectors {
            state.sheet.file(selector, state.certain, state.budget);
        }
    }
}

/// Read declarations up to the end of `parser`: a rule's block, or a whole style attribute.
///
/// What comes back is what they amount to: at most one for each property the cascade keeps.
fn parse_declarations(parser: &mut Parser<'_, '_>, budget: &mut Budget) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut property = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut importance = Importance::default();
    let mut last = TokenSerializationType::Nothing;

    while let Ok(token) = parser.next_including_whitespace().cloned() {
        budget.took(Work::Token, 1);
        if budget.check().is_err() {
            return out;
        }
        if in_value {
            importance.read(&token, value.len());
        }
        let text = if in_value { &mut value } else { &mut property };
        // A comment between two tokens is not in the text, which would then read as one:
        // `r/**/ed` is no colour.
        let next = token.serialization_type();
        if last.needs_separator_when_before(next) {
            text.push_str("/**/");
        }
        last = next;
        match token {
            Token::Colon if !in_value => in_value = true,
            Token::Semicolon => {
                finish_declaration(&mut property, &mut value, &mut importance, &mut out, budget);
                in_value = false;
            }
            // A curly block inside a declaration is malformed. It is skipped rather than
            // stopping, and its mark is left so that what is around it is not taken for a value.
            Token::CurlyBracketBlock => {
                skip_nested(parser);
                text.push_str("{}");
                // Or it is a rule inside the rule, for the same element or one within it.
                add(&mut out, PAINT, Value::elsewhere(), true);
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
    finish_declaration(&mut property, &mut value, &mut importance, &mut out, budget);
    out
}

/// Pass over the block whose opening was just read.
///
/// The skip keeps its own list of what is open: a call per level would let a value nested to
/// L-1 exhaust the stack.
pub(super) fn skip_nested(parser: &mut Parser<'_, '_>) {
    let _ = parser.parse_nested_block(|_| -> Result<(), ParseError<'_, ()>> { Ok(()) });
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
    budget: &mut Budget,
) {
    let from = std::mem::take(importance).from;
    if let Some(from) = from {
        value.truncate(from);
    }
    let p = property.trim();
    let v = value.trim();
    if !p.is_empty() && !v.is_empty() {
        budget.declared();
        declare(out, &p.to_ascii_lowercase(), v, from.is_some());
    }
    property.clear();
    value.clear();
}

/// Add what `property: value` sets to what the declarations before it set. One an engine drops
/// sets nothing, important or not.
///
/// They share a specificity and a place in the document, so a later one wins unless only the
/// earlier is important. The one that loses can win nowhere and is not kept, which is what
/// bounds a rule at one declaration for each property whatever its length.
fn declare(out: &mut Vec<Declaration>, property: &str, value: &str, important: bool) {
    let read = value::read(property, value);
    let is_dropped = read.is_none() && property == "background";
    let beside = beside::read(property, value).filter(|_| !is_dropped);
    for (place, value) in read.into_iter().chain(beside) {
        add(out, place, value, important);
    }
}

fn add(out: &mut Vec<Declaration>, property: usize, value: Value, important: bool) {
    let declared = Declaration {
        property,
        value: Rc::new(value),
        important,
    };
    match out.iter_mut().find(|d| d.property == property) {
        Some(earlier) if earlier.important && !important => {}
        Some(earlier) => *earlier = declared,
        None => out.push(declared),
    }
}

/// Re-serialize a token into text that reads back as the same token, escapes included.
///
/// `#222\9` written without its escape would read back as a colour that no engine sees in it.
/// Every token contributes, so that a value is never silently cut into a *different valid
/// value*, which is worse than being unparseable.
fn append(out: &mut String, token: &Token<'_>) {
    match token {
        Token::WhiteSpace(_) => out.push(' '),
        // Writing to a string cannot fail.
        other => drop(other.to_css(out)),
    }
}
