//! Style filtering: a `<style>` element's stylesheet and a `style` attribute's declarations.

use super::colours::{FETCHES, Filtered, may_hold_colour};
use super::page::{Evidence, Selectors};
use super::{Mode, Removal, State, Verdict};
use crate::allowlist;
use crate::css::{Brackets, Lexeme, Lexer, Stop, read_prelude, runs_on, skip_block};
use crate::dom::{Handle, Node, NodeData};
use cssparser::Token;
use sift_foundation::limits::L52_CSS_GROUP_DEPTH;
use std::cell::RefCell;

const AT_RULE: &str = "not on the CSS at-rule allowlist";

/// Rebuild a `<style>` element's contents, or drop the element.
///
/// # The serialization hazard, and why the text is regenerated rather than filtered
///
/// A `<style>` element's contents are **raw text**: the serializer writes them out
/// unescaped, because that is what the HTML specification requires. So a stylesheet
/// containing `</style>` closes the element on the way back in, and everything after it is
/// markup the sanitizer never examined. That is not a corner case — it is the shape of half
/// the published mutation-XSS corpus, and I8 exists for it.
///
/// The answer is not to escape, because there is nothing to escape *into*: raw text has no
/// entity syntax. It is to **regenerate**. The stylesheet that comes out is built from
/// property-value pairs that each passed the same allowlist a `style` attribute passes, and
/// from selector text that has been refused if it contains a `<` at all. Nothing the sender
/// wrote is copied through verbatim, so there is no path by which `</style>` reaches the
/// serializer.
///
/// A stylesheet containing `<` anywhere drops the whole element. Legitimate CSS does not
/// contain one, and the alternative is deciding character by character which `<` is safe.
pub(super) fn filter_style_element(node: &Handle, state: &RefCell<State>) -> Verdict {
    let mut source = String::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            source.push_str(&contents.borrow());
        }
    }

    let state = &mut *state.borrow_mut();
    if source.contains('<') {
        if may_hold_colour(&source) {
            state.evidence.lose();
        }
        state.removals.push(Removal {
            rule: "I8 parse stability — a stylesheet containing `<` cannot be raw text",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    }

    let Some((rebuilt, dropped)) = filter_stylesheet(&source, state.mode, &mut state.evidence)
    else {
        if may_hold_colour(&source) {
            state.evidence.lose();
        }
        state.removals.push(Removal {
            rule: "I7 bounded — conditional groups nested past L-52",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    };
    state.removals.extend(dropped);
    if rebuilt.trim().is_empty() {
        return Verdict::Drop;
    }
    // Replace the children with the regenerated text. Nothing of the sender's survives.
    let text = Node::new(NodeData::Text {
        contents: RefCell::new(rebuilt.into()),
    });
    *node.children.borrow_mut() = vec![text];
    Verdict::Keep
}

/// A conditional group [`filter_stylesheet`] is inside.
struct Group {
    /// Where its prelude begins in the output, to undo it if nothing inside survives.
    start: usize,
    /// Where its contents begin in the output.
    body: usize,
}

/// Rebuild a stylesheet, rule by rule, or `None` if its groups nest past L-52.
///
/// It is read as tokens, so what a rule is does not depend on how the sender spelled it. Only
/// two at-rules survive, and both are conditions D-27's cascade evaluates rather than things
/// that fetch: `@media` and `@supports`. `@import` and `@font-face` are fetching positions and
/// go, by name, so the reason is specific.
///
/// **No other at-keyword reaches the output**, not even inside a prelude that is copied out.
/// Where a prelude ends is then not something Sift and an engine can disagree about at the cost
/// of an `@import`.
///
/// One pass over the tokens with the open groups on a list, **not a call per group**: a group
/// nests inside one text node, where L-6 does not see it, and a stack the sender can exhaust
/// aborts the process (NFR-19). Nor is a group's text copied or searched for its end first,
/// which would cost time in proportion to the square of the depth.
///
/// `evidence` is told of every colour in it.
fn filter_stylesheet(
    css: &str,
    mode: Mode,
    evidence: &mut Evidence,
) -> Option<(String, Vec<Removal>)> {
    let mut out = String::new();
    let mut dropped = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut lexer = Lexer::new(css);

    while let Some(first) = lexer.next() {
        match first.token {
            Token::WhiteSpace(_) | Token::Comment(_) => continue,
            // CSS ignores an HTML comment mark between rules, and only outside every group.
            Token::CDO | Token::CDC if groups.is_empty() => continue,
            // Outside every group it closes nothing, and is part of a prelude.
            Token::CloseCurlyBracket => {
                if let Some(group) = groups.pop() {
                    close(&group, &mut out);
                    continue;
                }
            }
            _ => {}
        }

        let prelude = read_prelude(css, first, &mut lexer, !groups.is_empty());
        let is_group = matches!(prelude.at_rule.as_deref(), Some("media" | "supports"));
        // A rule is dropped for an at-keyword it may not hold, wherever in its prelude that is.
        let refused = match (prelude.at_rule, prelude.stray) {
            // Of the two, the one that fetches is the reason, whichever came first.
            (Some(name), Some(_)) if fetches(&name) => Some(name),
            (_, Some(stray)) => Some(stray),
            (Some(name), None) if !is_group || prelude.stop != Stop::Block => Some(name),
            _ => None,
        };
        let handle = super::handle::named_in(prelude.text);
        let is_refused = refused.is_some() || handle.is_some();
        dropped.extend(handle);
        // A sheet that is imported, and a block that is passed over, may hold any colour.
        let may_colour = !matches!(refused.as_deref(), Some("font-face" | "charset" | "page"));
        if refused.as_deref() == Some("import") {
            evidence.lose();
        }
        if let Some(name) = refused {
            dropped.push(Removal {
                rule: if fetches(&name) { FETCHES } else { AT_RULE },
                what: format!("@{name}"),
            });
        }

        match prelude.stop {
            Stop::Block if is_refused || prelude.text.is_empty() => {
                let skipped = skip_block(css, &mut lexer);
                if may_colour && may_hold_colour(skipped) {
                    evidence.lose();
                }
            }
            // A conditional group. Its contents are ordinary rules, so the pass goes on into it;
            // the condition itself is what D-27 evaluates and FR-32 reads.
            Stop::Block if is_group => {
                if groups.len() as u64 >= L52_CSS_GROUP_DEPTH {
                    return None;
                }
                evidence.note_condition(prelude.text);
                let start = out.len();
                out.push_str(prelude.text);
                out.push('{');
                groups.push(Group {
                    start,
                    body: out.len(),
                });
            }
            Stop::Block => {
                let mut filtered = filter_declarations(css, &mut lexer, true, mode);
                if filtered.is_about_colour() {
                    let selectors = Selectors::read(prelude.text);
                    evidence.note_rule(&selectors, !groups.is_empty(), &filtered);
                    // Chosen for an image that the page does not get.
                    if selectors.is_page && mode == Mode::PartialWithoutPageInk {
                        filtered.kept.retain(|(property, _)| property != "color");
                    }
                }
                dropped.append(&mut filtered.dropped);
                let declarations = filtered.css();
                if !declarations.is_empty() {
                    out.push_str(prelude.text);
                    out.push('{');
                    out.push_str(&declarations);
                    out.push('}');
                }
            }
            Stop::GroupEnd => {
                if let Some(group) = groups.pop() {
                    close(&group, &mut out);
                }
            }
            // A rule with no block declares nothing, so there is nothing to keep.
            Stop::Statement | Stop::End => {}
        }
    }

    // A group the sender never closed ends where the sheet does.
    while let Some(group) = groups.pop() {
        close(&group, &mut out);
    }
    Some((out, dropped))
}

/// Whether an at-rule of this name is a fetching position.
fn fetches(at_rule: &str) -> bool {
    matches!(at_rule, "import" | "font-face")
}

/// End a group: close its block, or take back its prelude if nothing inside it survived.
fn close(group: &Group, out: &mut String) {
    if out.len() == group.body {
        out.truncate(group.start);
    } else {
        out.push('}');
    }
}

/// Filter a `style` attribute's declarations.
pub(super) fn filter_style(value: &str, mode: Mode) -> Filtered {
    filter_declarations(value, &mut Lexer::new(value), false, mode)
}

/// Filter declarations to the end of the source, or `in_block` to the `}` that ends the block.
fn filter_declarations<'a>(
    css: &'a str,
    lexer: &mut Lexer<'a>,
    in_block: bool,
    mode: Mode,
) -> Filtered {
    let mut out = Filtered::default();
    loop {
        let (declaration, ended) = read_declaration(css, lexer, in_block);
        if let Some(Declaration {
            property,
            value,
            fault,
        }) = declaration
        {
            // The one property of those that fetch with something in it to keep. Only its colour
            // is written, so only that has to be sound.
            if property == "background" && mode == Mode::Whole {
                out.translate(property, value, |colour| fault_of(colour).map(Fault::rule));
                if ended {
                    return out;
                }
                continue;
            }
            // A property that fetches, dropped by name rather than by not being on the
            // allowlist — so that the reason is specific and the debug view can say which.
            let refused = if allowlist::css_property_fetches(&property) {
                Some(FETCHES)
            } else if !allowlist::css_property_allowed(&property) {
                Some("not on the CSS property allowlist")
            } else {
                worse(fault, raw_fault(value)).map(Fault::rule)
            };
            match refused {
                Some(rule) => out.refuse(property, value, rule),
                None => out.keep(property, value),
            }
        }
        if ended {
            return out;
        }
    }
}

/// What a whole value is refused for.
fn fault_of(value: &str) -> Option<Fault> {
    let mut fault = raw_fault(value);
    let mut before = None;
    for lexeme in Lexer::new(value).filter(Lexeme::is_significant) {
        fault = worse(fault, token_fault(&lexeme.token, before.as_ref()));
        before = Some(lexeme.token);
    }
    fault
}

struct Declaration<'a> {
    /// The property as an engine reads it, or the source text where that is not one name. Such
    /// text is on no list.
    property: String,
    /// The source from the first token of the value to the last.
    value: &'a str,
    /// What the tokens of the value are refused for.
    fault: Option<Fault>,
}

/// Read to the next `;` or the end of the declarations, and say whether it was the end.
fn read_declaration<'a>(
    css: &'a str,
    lexer: &mut Lexer<'a>,
    in_block: bool,
) -> (Option<Declaration<'a>>, bool) {
    let mut property = None;
    let mut fault = None;
    let mut open = Brackets::default();
    // Where the name begins and its last token, and past the `:` the same of the value.
    let mut start = None;
    let mut last: Option<Lexeme<'a>> = None;

    let ended = loop {
        let Some(lexeme) = lexer.next() else {
            let runs_on = |l: &Lexeme<'_>| l.end == css.len() && runs_on(&css[l.start..]);
            if !open.is_empty() || last.as_ref().is_some_and(runs_on) {
                fault = worse(fault, Some(Fault::Unclosed));
            }
            break true;
        };
        if open.is_empty() {
            match lexeme.token {
                Token::Semicolon => break false,
                Token::CloseCurlyBracket if in_block => break true,
                Token::Colon if property.is_none() => {
                    property = Some(match (start.take(), last.take()) {
                        (Some(start), Some(last)) => match last.token {
                            Token::Ident(name) if last.start == start => name.to_ascii_lowercase(),
                            _ => css[start..last.end].to_ascii_lowercase(),
                        },
                        _ => String::new(),
                    });
                    continue;
                }
                _ => {}
            }
        }
        if property.is_some() {
            let before = last.as_ref().map(|l| &l.token);
            fault = worse(fault, token_fault(&lexeme.token, before));
        }
        open.track(&lexeme.token);
        if lexeme.is_significant() {
            start.get_or_insert(lexeme.start);
            last = Some(lexeme);
        }
    };

    let value = match (start, &last) {
        (Some(start), Some(last)) => &css[start..last.end],
        _ => "",
    };
    let declaration = property
        .filter(|property| !property.is_empty())
        .map(|property| Declaration {
            property,
            value,
            fault,
        });
    (declaration, ended)
}

/// Why a value is refused. Where there is more than one reason, the first here is given.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fault {
    /// I1: no script-equivalent CSS construct. `expression()` executes.
    Script,
    /// I2: `url()` in an allowed property would be a fetching position the enumeration of
    /// fetching properties missed.
    Url,
    /// I8: a brace is block structure, not a value. Kept, it lets the sender decide what the
    /// regenerated stylesheet's blocks are: an unterminated `a{color:{{{{` swallows the `}` the
    /// rebuild closes the rule with, so each pass adds one more and the output settles only when
    /// the sender's count is balanced — a pass count the sender picks, which L-35 cannot bound.
    /// Dropped, every block the rebuild emits is balanced by construction, and a second pass
    /// reproduces it.
    Brace,
    /// I8: a bracket or string still open at the end, or a backslash with nothing to escape, would
    /// take in what the rebuild writes next.
    Unclosed,
    /// No property takes an at-keyword, and none that is not a group's own reaches the output.
    AtKeyword,
    /// I5: containment. Fixed and sticky positioning leave the flow; viewport units are measured
    /// against the viewport rather than the body view's box. Either lets a message draw outside
    /// the area the reader gave it.
    Containment,
}

impl Fault {
    const fn rule(self) -> &'static str {
        match self {
            Self::Script => "I1 no script",
            Self::Url => "I2 no implicit egress — url() in an allowed property",
            Self::Brace => "I8 parse stability — a brace in a declaration value",
            Self::Unclosed => "I8 parse stability — a declaration value that never closes",
            Self::AtKeyword => AT_RULE,
            Self::Containment => "I5 containment",
        }
    }
}

fn worse(a: Option<Fault>, b: Option<Fault>) -> Option<Fault> {
    a.into_iter().chain(b).min()
}

/// What one token of a value is refused for, as an engine reads it: escapes resolved, and
/// comments between tokens of no account. `before` is the last token that is not one.
fn token_fault(token: &Token<'_>, before: Option<&Token<'_>>) -> Option<Fault> {
    let holds_script = |text: &str| text.to_ascii_lowercase().contains("javascript:");
    match token {
        Token::Function(name) if name.eq_ignore_ascii_case("expression") => Some(Fault::Script),
        Token::QuotedString(text) | Token::UnquotedUrl(text) if holds_script(text) => {
            Some(Fault::Script)
        }
        Token::Colon => match before {
            Some(Token::Ident(name)) if name.eq_ignore_ascii_case("javascript") => {
                Some(Fault::Script)
            }
            _ => None,
        },
        Token::Function(name) if name.eq_ignore_ascii_case("url") => Some(Fault::Url),
        Token::UnquotedUrl(_) | Token::BadUrl(_) => Some(Fault::Url),
        // A backslash alone is one whose newline the rebuild does not keep.
        Token::BadString(_) | Token::Delim('\\') => Some(Fault::Unclosed),
        Token::AtKeyword(_) => Some(Fault::AtKeyword),
        // `attr()` takes a unit as a name of its own.
        Token::Ident(name) | Token::Dimension { unit: name, .. }
            if allowlist::css_name_escapes_containment(name) =>
        {
            Some(Fault::Containment)
        }
        _ => None,
    }
}

/// What the text of a value is refused for, read without regard to what it means.
///
/// The tokens are what an engine acts on, and [`token_fault`] judges those. This refuses more,
/// such as `fixed` within a longer name, and costs nothing to keep beside it.
fn raw_fault(value: &str) -> Option<Fault> {
    let lower = value.to_ascii_lowercase();
    if lower.contains("expression(") || lower.contains("javascript:") {
        Some(Fault::Script)
    } else if lower.contains("url(") {
        Some(Fault::Url)
    } else if lower.contains(['{', '}']) {
        Some(Fault::Brace)
    } else if allowlist::CONTAINMENT_ESCAPES
        .iter()
        .any(|e| lower.contains(e))
    {
        Some(Fault::Containment)
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
