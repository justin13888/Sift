//! Reading a stylesheet, and a style attribute, into what the cascade resolves.

use super::media::{self, Truth};
use super::value::{self, Meaning, Value};
use super::{CssError, GROUND, INK, Viewport};
use crate::colour::Rgb;
use crate::selector::{Index, PseudoElement, Reach, Selector, parse_list};
use crate::work::{Budget, Work};
use cssparser::{Delimiter, ParseError, Parser, ParserInput, ToCss, Token, TokenSerializationType};
use std::collections::BTreeSet;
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
    /// Whether what a rule matches may turn on the attributes of `body` itself (D-157).
    asks_of_the_page: bool,
    /// Whether a rule may give `html` a border (D-157).
    borders_html: bool,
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
        let mut input = ParserInput::new(css);
        let mut state = State {
            viewport,
            sheet: Self::default(),
            certain: true,
            budget,
        };
        parse_rules(&mut Parser::new(&mut input), &mut state, 0);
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

    /// Whether what a rule matches may turn on the colours a sender gives `body` in its own
    /// attributes. Then two forms of a message that differ in those may differ anywhere.
    #[must_use]
    pub const fn asks_of_the_page(&self) -> bool {
        self.asks_of_the_page
    }

    /// Whether a rule may give `html` a border. A ground of `body`'s own covers one, and the same
    /// ground does not where it is the whole page's.
    #[must_use]
    pub const fn borders_html(&self) -> bool {
        self.borders_html
    }

    /// Every colour that a rule Sift cannot evaluate may give some element. `None` where one of
    /// them is a value Sift cannot name.
    ///
    /// Which elements each may be on is not asked: they are few, and most elements none.
    #[must_use]
    pub fn doubtful(&self) -> Option<Doubtful> {
        let mut all = Doubtful::default();
        let mut rules: Vec<usize> = self.contested.rules().chain(self.states.rules()).collect();
        // The selectors of one rule are filed one after another.
        rules.dedup();
        for declaration in rules.into_iter().flat_map(|rule| &self.rules[rule]) {
            let to = match declaration.property {
                INK => &mut all.inks,
                GROUND => &mut all.grounds,
                _ => continue,
            };
            match (declaration.property, declaration.value.meaning) {
                (_, Meaning::Colour(colour)) => to.push(colour),
                (INK, Meaning::Inherit | Meaning::Current) => all.inherits = true,
                _ => return None,
            }
        }
        Some(all)
    }

    /// File one of the selectors of the last rule by what it may colour. A rule that is not
    /// `certain` to apply competes with none, whatever its selector.
    fn file(&mut self, selector: Selector, certain: bool, budget: &mut Budget) {
        let rule = self.rules.len() - 1;
        match selector.reach() {
            Reach::Matches(selector) if certain => self.index.file(selector, rule),
            _ if !sets_a_pair(&self.rules[rule]) => {}
            Reach::Sometimes(selector) if certain => self.states.file(selector, rule),
            Reach::Matches(selector) | Reach::Sometimes(selector) | Reach::AtMost(selector) => {
                self.contested.file(selector, rule);
            }
            Reach::Part(PseudoElement::Named(part)) => {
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

/// See [`Stylesheet::doubtful`].
#[derive(Debug, Default)]
pub struct Doubtful {
    pub inks: Vec<Rgb>,
    pub grounds: Vec<Rgb>,
    /// One of them gives an element the text colour of what it is in.
    pub inherits: bool,
}

/// Whether any of `declarations` is of a colour that a reader's contrast depends on.
fn sets_a_pair(declarations: &[Declaration]) -> bool {
    declarations
        .iter()
        .any(|d| matches!(d.property, INK | GROUND))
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
    let truth = media::applies(name, parser, state.viewport, state.budget);
    state.budget.took(Work::Token, 1);
    let Ok(Token::CurlyBracketBlock) = parser.next() else {
        return;
    };
    let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<'_, ()>> {
        if truth != Truth::False {
            let outside = state.certain;
            state.certain &= truth == Truth::True;
            parse_rules(p, state, depth + 1);
            state.certain = outside;
        }
        Ok(())
    });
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
    let prelude = parser.position();
    let selectors = parser.parse_until_before(Delimiter::CurlyBracketBlock, |p| {
        parse_list(p, state.budget)
    });
    // Asked of every rule, because one that only moves elements changes what is behind their text.
    let has_attributes = parser.slice_from(prelude).contains('[');
    state.sheet.asks_of_the_page |= has_attributes
        && selectors
            .as_ref()
            .map_or(true, |all| all.iter().any(Selector::may_ask_of_the_page));
    // Where there is no block, what was read is not a rule.
    let Ok(Token::CurlyBracketBlock) = parser.next_including_whitespace() else {
        return;
    };
    state.budget.took(Work::Token, 1);

    let mut declarations = Vec::new();
    let block = parser.position();
    let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<'_, ()>> {
        declarations = parse_declarations(p, state.budget);
        Ok(())
    });
    let may_be_html = |all: &Vec<Selector>| all.iter().any(Selector::may_match_html);
    state.sheet.borders_html |=
        selectors.as_ref().map_or(true, may_be_html) && may_draw_a_border(parser.slice_from(block));
    if let Ok(selectors) = selectors
        && !declarations.is_empty()
    {
        state.sheet.rules.push(declarations);
        for selector in selectors {
            state.sheet.file(selector, state.certain, state.budget);
        }
    }
}

/// Whether a rule's block may give a border a style, without which none is drawn. A function, an
/// escape or a comment may hold one.
fn may_draw_a_border(block: &str) -> bool {
    const DRAWN: [&str; 11] = [
        "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset", "(", "\\", "/",
    ];
    let block = block.to_ascii_lowercase();
    let mut declarations = block.split(';').filter_map(|one| one.split_once(':'));
    declarations.any(|(property, value)| {
        property.contains("border") && DRAWN.iter().any(|part| value.contains(part))
    })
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
    let Some((property, value)) = value::read(property, value) else {
        return;
    };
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
