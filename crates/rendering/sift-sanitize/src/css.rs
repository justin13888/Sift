//! CSS as the flat run of tokens an engine reads, for the filter and the audit to judge.
//!
//! CSS can put a comment between any two tokens and an escape inside any name, so
//! `u\72l(` is `url(` and `/**/@import` is `@import`. A check on the text sees neither.

use cssparser::{Parser, ParserInput, Token};

/// One token, and where it lies in the source.
pub(crate) struct Lexeme<'a> {
    pub(crate) token: Token<'a>,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Lexeme<'_> {
    /// Whether this is neither whitespace nor a comment.
    pub(crate) fn is_significant(&self) -> bool {
        !matches!(self.token, Token::WhiteSpace(_) | Token::Comment(_))
    }

    /// The name of an at-keyword as an engine reads it: unescaped, and in lower case.
    pub(crate) fn at_keyword(&self) -> Option<String> {
        match &self.token {
            Token::AtKeyword(name) => Some(name.to_ascii_lowercase()),
            _ => None,
        }
    }
}

/// Every token of a source, comments and whitespace included, one after another.
///
/// A `cssparser::Parser` passes over what is inside a bracket unless it is entered with a
/// call, and a sender who nests brackets then chooses the depth of the stack. The parser is what
/// remembers the bracket, and the input what remembers the place. So each token is read by a
/// parser of its own over the one input, and nothing is passed over or read again.
pub(crate) struct Lexer<'a>(ParserInput<'a>);

impl<'a> Lexer<'a> {
    pub(crate) fn new(css: &'a str) -> Self {
        Self(ParserInput::new(css))
    }
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Lexeme<'a>;

    fn next(&mut self) -> Option<Lexeme<'a>> {
        let mut parser = Parser::new(&mut self.0);
        let start = parser.position().byte_index();
        let token = parser
            .next_including_whitespace_and_comments()
            .ok()?
            .clone();
        Some(Lexeme {
            token,
            start,
            end: parser.position().byte_index(),
        })
    }
}

/// The brackets open at a point in a source, on the heap because the sender picks how many.
#[derive(Default)]
pub(crate) struct Brackets(Vec<Bracket>);

#[derive(PartialEq, Eq)]
enum Bracket {
    Round,
    Square,
    Curly,
}

impl Brackets {
    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Account for `token`. A closing bracket that does not match the innermost open one closes
    /// nothing, as in an engine.
    pub(crate) fn track(&mut self, token: &Token<'_>) {
        let closed = match token {
            Token::Function(_) | Token::ParenthesisBlock => return self.0.push(Bracket::Round),
            Token::SquareBracketBlock => return self.0.push(Bracket::Square),
            Token::CurlyBracketBlock => return self.0.push(Bracket::Curly),
            Token::CloseParenthesis => Bracket::Round,
            Token::CloseSquareBracket => Bracket::Square,
            Token::CloseCurlyBracket => Bracket::Curly,
            _ => return,
        };
        if self.0.last() == Some(&closed) {
            self.0.pop();
        }
    }
}

/// What a rule is, up to its block.
pub(crate) struct Prelude<'a> {
    /// The rule's own at-keyword, if it is an at-rule.
    pub(crate) at_rule: Option<String>,
    /// The first at-keyword after the start. No selector, media query or supports condition
    /// has one.
    pub(crate) stray: Option<String>,
    /// The source from the first token to the last, less any whitespace or comment after it.
    /// Never `trim`, which knows nothing of escapes: in `.a\ {` the space is part of the name,
    /// and the backslash left behind would escape the `{`.
    pub(crate) text: &'a str,
    pub(crate) stop: Stop,
}

/// What ended a [`Prelude`].
#[derive(PartialEq, Eq)]
pub(crate) enum Stop {
    /// A `{`, now read.
    Block,
    /// The `;` that ends an at-rule with no block.
    Statement,
    /// The `}` of the group around it.
    GroupEnd,
    /// The end of the sheet.
    End,
}

/// Read a rule from its `first` token to its block, or to where it ends without one.
pub(crate) fn read_prelude<'a>(
    css: &'a str,
    first: Lexeme<'a>,
    lexer: &mut Lexer<'a>,
    in_group: bool,
) -> Prelude<'a> {
    let start = first.start;
    let at_rule = first.at_keyword();
    let mut stray = None;
    let mut end = start;
    let mut open = Brackets::default();
    let mut needs_newline = false;
    let mut next = Some(first);
    let stop = loop {
        let Some(lexeme) = next else { break Stop::End };
        if open.is_empty() {
            match lexeme.token {
                Token::CurlyBracketBlock => break Stop::Block,
                Token::Semicolon if at_rule.is_some() => break Stop::Statement,
                Token::CloseCurlyBracket if in_group => break Stop::GroupEnd,
                _ => {}
            }
        }
        if stray.is_none() && lexeme.start > start {
            stray = lexeme.at_keyword();
        }
        open.track(&lexeme.token);
        // A backslash is a token of its own, and a string is a broken one, only before a newline.
        // The newline stays, or either would take in what is written after it.
        if lexeme.is_significant() || needs_newline {
            end = lexeme.end;
        }
        needs_newline = matches!(lexeme.token, Token::Delim('\\') | Token::BadString(_));
        next = lexer.next();
    };
    Prelude {
        at_rule,
        stray,
        text: &css[start..end],
        stop,
    }
}

/// Read past the block whose `{` was just read, and return what was in it.
pub(crate) fn skip_block<'a>(css: &'a str, lexer: &mut Lexer<'a>) -> &'a str {
    let mut open = Brackets::default();
    open.track(&Token::CurlyBracketBlock);
    let mut start = None;
    let mut end = css.len();
    for lexeme in lexer {
        start.get_or_insert(lexeme.start);
        open.track(&lexeme.token);
        if open.is_empty() {
            end = lexeme.start;
            break;
        }
    }
    start.map_or("", |start| &css[start..end])
}

/// Whether `token`, the text of the last token of a source, ended only because the source did:
/// an open string, comment or `url(`, or a backslash with nothing after it.
///
/// Such a token would take in whatever is written after it.
pub(crate) fn runs_on(token: &str) -> bool {
    let followed = format!("{token};");
    Lexer::new(&followed)
        .next()
        .is_some_and(|first| first.end > token.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_starts_where_the_last_one_ended() {
        // No byte is read into two tokens, and each token has at least one, so the whole costs one
        // pass at any length and whatever is left open. Each of these is open to the end, or
        // repeats the opening of something that could be.
        for unit in [
            "/*", "/* */", "\"", "'\n", "url(", "url( \"", "u\\72l(", "calc(", "{", "\\", "@a",
            "-->", "1e", "é", "a ", "\u{0}",
        ] {
            let css = unit.repeat(1000);
            let mut at = 0;
            for lexeme in Lexer::new(&css) {
                assert_eq!(lexeme.start, at, "{unit:?}");
                assert!(lexeme.end > at, "{unit:?}");
                at = lexeme.end;
            }
            assert_eq!(at, css.len(), "{unit:?}");
        }
    }

    #[test]
    fn a_token_the_source_cut_short_is_known() {
        for open in ["\"a", "'a\\", "'", "/* a", "url(a", "url(a b", "a\\", "\\"] {
            assert!(runs_on(open), "{open}");
        }
        for whole in [
            "\"a\"", "'\\''", "/**/", "url(a)", "a", "a\\3b", "1px", "calc(", ")",
        ] {
            assert!(!runs_on(whole), "{whole}");
        }
    }
}
