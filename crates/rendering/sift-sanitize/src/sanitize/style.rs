//! Style filtering: a `<style>` element's stylesheet and a `style` attribute's declarations.

use super::{Removal, State, Verdict};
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

    if source.contains('<') {
        state.borrow_mut().removals.push(Removal {
            rule: "I8 parse stability — a stylesheet containing `<` cannot be raw text",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    }

    let Some((rebuilt, dropped)) = filter_stylesheet(&source) else {
        state.borrow_mut().removals.push(Removal {
            rule: "I7 bounded — conditional groups nested past L-52",
            what: "<style>".to_owned(),
        });
        return Verdict::Drop;
    };
    for d in dropped {
        state.borrow_mut().removals.push(d);
    }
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
fn filter_stylesheet(css: &str) -> Option<(String, Vec<Removal>)> {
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
        if let Some(name) = refused {
            dropped.push(Removal {
                rule: if fetches(&name) {
                    "I2 no implicit egress — CSS fetching position"
                } else {
                    AT_RULE
                },
                what: format!("@{name}"),
            });
        }

        match prelude.stop {
            Stop::Block if is_refused || prelude.text.is_empty() => skip_block(&mut lexer),
            // A conditional group. Its contents are ordinary rules, so the pass goes on into it;
            // the condition itself is what D-27 evaluates and FR-32 reads.
            Stop::Block if is_group => {
                if groups.len() as u64 >= L52_CSS_GROUP_DEPTH {
                    return None;
                }
                let start = out.len();
                out.push_str(prelude.text);
                out.push('{');
                groups.push(Group {
                    start,
                    body: out.len(),
                });
            }
            Stop::Block => {
                let (declarations, mut d) = filter_declarations(css, &mut lexer, true);
                dropped.append(&mut d);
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
pub(super) fn filter_style(value: &str) -> (String, Vec<Removal>) {
    filter_declarations(value, &mut Lexer::new(value), false)
}

/// Filter declarations to the end of the source, or `in_block` to the `}` that ends the block.
fn filter_declarations<'a>(
    css: &'a str,
    lexer: &mut Lexer<'a>,
    in_block: bool,
) -> (String, Vec<Removal>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    loop {
        let (declaration, ended) = read_declaration(css, lexer, in_block);
        if let Some(Declaration {
            property,
            value,
            fault,
        }) = declaration
        {
            // A property that fetches, dropped by name rather than by not being on the
            // allowlist — so that the reason is specific and the debug view can say which.
            let refused = if allowlist::css_property_fetches(&property) {
                Some("I2 no implicit egress — CSS fetching position")
            } else if !allowlist::css_property_allowed(&property) {
                Some("not on the CSS property allowlist")
            } else {
                worse(fault, raw_fault(value)).map(Fault::rule)
            };
            match refused {
                Some(rule) => dropped.push(Removal {
                    rule,
                    what: property,
                }),
                None => kept.push(format!("{property}:{value}")),
            }
        }
        if ended {
            return (kept.join(";"), dropped);
        }
    }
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
mod tests {
    use super::*;
    use crate::sanitize::{Sanitized, sanitize};
    use sift_foundation::limits::{L1_BODY_PART_BYTES, L6_DOM_DEPTH};

    const MEDIA: &str = "@media screen{";
    const SUPPORTS: &str = "@supports (color:red){";
    const PAST_L52: &str = "I7 bounded — conditional groups nested past L-52";

    /// Sanitize on the 2 MB stack a worker thread has. An overflow aborts the test binary, so
    /// returning at all is the assertion that there was none.
    fn on_a_worker_stack(html: String) -> Sanitized {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || sanitize(&html))
            .expect("a thread")
            .join()
            .expect("no panic")
            .expect("within bounds")
    }

    /// `depth` groups around one rule, taking the openers in turn.
    fn nested(openers: &[&str], depth: u64) -> String {
        let depth = usize::try_from(depth).expect("small");
        let open: String = openers.iter().copied().cycle().take(depth).collect();
        format!("{open}p{{color:red}}{}", "}".repeat(depth))
    }

    #[test]
    fn i7_groups_nested_to_l52_survive_and_one_more_drops_the_element() {
        for openers in [&[MEDIA][..], &[SUPPORTS], &[MEDIA, SUPPORTS]] {
            let within = nested(openers, L52_CSS_GROUP_DEPTH);
            let out = on_a_worker_stack(format!("<style>{within}</style><p>x</p>"));
            assert!(out.html.contains(&within), "{}", out.html);

            // Dropped whole: the rules beside the nesting go with it, and a stylesheet of
            // its own does not.
            let past = nested(openers, L52_CSS_GROUP_DEPTH + 1);
            let out = on_a_worker_stack(format!(
                "<style>a{{color:blue}}</style>\
                 <style>b{{color:red}}{past}i{{color:red}}</style><p>x</p>"
            ));
            assert!(out.html.contains("a{color:blue}"), "{}", out.html);
            assert!(!out.html.contains("color:red"), "{}", out.html);
            assert!(out.html.contains(">x</p>"), "{}", out.html);
            assert!(out.removals.iter().any(|r| r.rule == PAST_L52));
        }
    }

    #[test]
    fn i7_groups_beside_one_another_do_not_count_towards_l52() {
        let sheet = nested(&[MEDIA, SUPPORTS], 2).repeat(100);
        let out = on_a_worker_stack(format!("<style>{sheet}</style>"));
        assert!(out.html.contains(&sheet), "{}", out.html);
    }

    #[test]
    fn a_group_ends_where_the_sender_ended_it() {
        for (css, rebuilt) in [
            // What follows a group stays outside it, a group left empty leaves nothing, and
            // one never closed holds only what followed it.
            (
                "@media print{p{color:red}}a{color:blue}",
                "@media print{p{color:red}}a{color:blue}",
            ),
            (
                "@media print{@supports (x:y){p{behavior:x}} }a{color:blue}",
                "a{color:blue}",
            ),
            (
                "a{color:blue}@media print{p{color:red}",
                "a{color:blue}@media print{p{color:red}}",
            ),
            (
                "@media print{p{color:red} stray }a{color:blue}",
                "@media print{p{color:red}}a{color:blue}",
            ),
            // A `}` outside every group stays in the prelude it precedes, so an engine still
            // drops the rule it would have dropped as sent.
            ("}p{color:red}", "}p{color:red}"),
            ("@media print{a{b:c}}}p{color:red}", "}p{color:red}"),
        ] {
            let (out, _) = filter_stylesheet(css).expect("within L-52");
            assert_eq!(out, rebuilt, "{css}");
        }
    }

    #[test]
    fn nfr19_a_stylesheet_nested_to_l1_does_not_exhaust_a_workers_stack() {
        // #435: 42 KB of `@media{` aborted the process on this stack.
        let l1 = usize::try_from(L1_BODY_PART_BYTES).expect("small");
        for (opener, past) in [
            ("@media{", true),
            ("@supports{", true),
            ("@media{@supports{", true),
            // Blocks the rebuild does not go into.
            ("@layer{", false),
            ("p{", false),
        ] {
            for bytes in [42 * 1024, l1] {
                let depth = (bytes - "<style></style>".len()) / opener.len();
                let unclosed = opener.repeat(depth);
                let closes = opener.matches('{').count();
                let half = depth * opener.len() / (opener.len() + closes);
                let closed = opener.repeat(half) + &"}".repeat(half * closes);
                for css in [unclosed, closed] {
                    let out = on_a_worker_stack(format!("<style>{css}</style>"));
                    assert!(!out.html.contains("<style"), "{opener} at {bytes}");
                    assert_eq!(
                        out.removals.iter().any(|r| r.rule == PAST_L52),
                        past,
                        "{opener} at {bytes}"
                    );
                }
            }
        }
    }

    #[test]
    fn nfr19_a_document_at_l6_is_walked_on_a_workers_stack() {
        // A bound helps only if the stack holds what it admits. The three levels are the
        // builder's `html` and `body`, and the text. Reading back walks what the reader is
        // sent.
        let depth = usize::try_from(L6_DOM_DEPTH).expect("small") - 3;
        let html = "<div>".repeat(depth) + "x";
        let text = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let out = sanitize(&html).expect("at the bound");
                assert!(crate::audit::audit(&out.html).is_empty());
                crate::document::read(&out.html).visible_text
            })
            .expect("a thread")
            .join()
            .expect("no panic");
        assert_eq!(text, "x");
    }

    /// Each stylesheet beside what is left of it.
    fn assert_rebuilt(cases: &[(&str, &str)]) {
        for (css, rebuilt) in cases {
            let (out, _) = filter_stylesheet(css).expect("within L-52");
            assert_eq!(&out, rebuilt, "{css}");
        }
    }

    #[test]
    fn i2_an_import_is_dropped_however_it_is_spelled() {
        const REST: &str = "p{color:red}";
        for import in [
            "@import url(https://e.test/x.css);",
            "/**/@import url(https://e.test/x.css);",
            "-->@import 'https://e.test/x.css';",
            "--> /* a */ -->@import 'https://e.test/x.css';",
            r"@\69mport 'https://e.test/x.css';",
            r"@imp\6f rt 'https://e.test/x.css';",
            "@IMPORT/**/url(https://e.test/x.css);",
            // Nothing is hidden here: the prelude the import is in began with `@media`.
            "@media screen;@import url(https://e.test/x.css);",
            "@supports (color:red);@import url(https://e.test/x.css);",
            "@charset 'utf-8';@import url(https://e.test/x.css);",
        ] {
            for (before, after) in [
                ("", ""),
                ("a{color:blue}", ""),
                ("", "@media all{b{color:red}}"),
            ] {
                let out = sanitize(&format!("<style>{before}{import}{after}{REST}</style>"))
                    .expect("a small document");
                // What an engine applies beside it stays.
                let kept = format!("<style>{before}{after}{REST}</style>");
                assert_eq!(out.html, kept, "{import}");
                assert!(out.removals.iter().any(|r| r.what == "@import"), "{import}");
                assert!(crate::audit::audit(&out.html).is_empty());
            }
        }
    }

    #[test]
    fn i2_no_at_keyword_but_a_groups_own_reaches_the_output() {
        assert_rebuilt(&[
            // In a selector, a condition or a value an engine acts on none of these. They go
            // so that this does not have to be right for `@import` to be gone.
            ("}@import 'x';p{color:red}a{color:blue}", "a{color:blue}"),
            (";@import 'x';p{color:red}a{color:blue}", "a{color:blue}"),
            (
                "@media a @import 'x' {p{color:red}}a{color:blue}",
                "a{color:blue}",
            ),
            (
                "@media print{-->@import 'x';p{color:red}a{color:blue}}",
                "@media print{a{color:blue}}",
            ),
            ("p{color:@import;width:1px}", "p{width:1px}"),
            // An import at the end of the sheet or of a group needs no `;`.
            ("a{color:blue}@import 'x'", "a{color:blue}"),
            (
                "@media print{a{color:blue}@import 'x'}b{color:red}",
                "@media print{a{color:blue}}b{color:red}",
            ),
        ]);
        let (_, dropped) = filter_stylesheet("@import 'x'").expect("within L-52");
        assert_eq!(dropped.len(), 1);
    }

    #[test]
    fn a_rule_ends_where_an_engine_ends_it() {
        assert_rebuilt(&[
            ("@charset 'utf-8';p{color:red}", "p{color:red}"),
            // A brace in a string, a comment or brackets is not block structure.
            ("a[title='{']{color:red}", "a[title='{']{color:red}"),
            ("a/*{*/b{color:red}", "a/*{*/b{color:red}"),
            ("a:is({x:y}){color:red}", "a:is({x:y}){color:red}"),
            ("p{font-family:'}';color:red}", "p{color:red}"),
            (
                "p{color/**/:red;/* ; */width:1px/* } */}",
                "p{color:red;width:1px}",
            ),
            // Whitespace that an escape makes part of a name stays, and so does U+00A0, which
            // CSS takes for a letter.
            (".a\\ {color:red}", ".a\\ {color:red}"),
            (".a\u{a0}{color:red}", ".a\u{a0}{color:red}"),
            (".\\41  {color:red}", ".\\41 {color:red}"),
            (
                "@\\6d edia print{p{color:red}}",
                "@\\6d edia print{p{color:red}}",
            ),
            ("/* a */ p /* b */ {color:red}", "p{color:red}"),
        ]);
    }

    #[test]
    fn a_declaration_is_judged_by_what_an_engine_reads() {
        for (style, fault) in [
            (r"color:u\72l(https://e.test/a)", Fault::Url),
            (r"color:u\72l('https://e.test/a')", Fault::Url),
            ("color:URL( https://e.test/a )", Fault::Url),
            (r"color:u\72l(a b)", Fault::Url),
            (r"width:e\78pression(alert(1))", Fault::Script),
            (r"color:java\73 cript:alert(1)", Fault::Script),
            (r"color:'java\73 cript:'", Fault::Script),
            (r"width:100v\77", Fault::Containment),
            (r"width:100\76 h", Fault::Containment),
            (r"display:f\69xed", Fault::Containment),
            ("width:calc(1px + (2 * 3VI))", Fault::Containment),
            ("width:attr(width vi)", Fault::Containment),
            ("color:@import", Fault::AtKeyword),
        ] {
            let (out, dropped) = filter_style(&format!("float:left;{style};clear:both"));
            assert_eq!(out, "float:left;clear:both", "{style}");
            assert_eq!(dropped.len(), 1, "{style}");
            assert_eq!(dropped[0].rule, fault.rule(), "{style}");
            let (out, _) = filter_stylesheet(&format!("p{{{style}}}")).expect("within L-52");
            assert_eq!(out, "", "{style}");
        }
        // A name is judged as an engine reads it, and written out plainly.
        let (out, _) = filter_style(r"po\73ition:absolute;c\6flor:red;back\67round:none");
        assert_eq!(out, "color:red");
    }

    #[test]
    fn i5_every_viewport_unit_is_refused_and_no_ordinary_value_is() {
        for unit in allowlist::VIEWPORT_UNITS {
            let (head, tail) = unit.split_at(unit.len() - 1);
            let escaped = format!("{head}\\{:x}", tail.as_bytes()[0]);
            for unit in [(*unit).to_owned(), unit.to_uppercase(), escaped] {
                for style in [
                    format!("width:100{unit}"),
                    format!("height:calc(1px + 1e1{unit})"),
                ] {
                    assert_eq!(filter_style(&style).0, "", "{style}");
                    let html = format!("<style>p{{{style}}}</style><p style='{style}'>x</p>");
                    let out = sanitize(&html).expect("a small document");
                    assert!(
                        !out.html.contains("100") && !out.html.contains("1e1"),
                        "{}",
                        out.html
                    );
                }
            }
        }
        for size in ["", "s", "l", "d"] {
            for axis in ["w", "h", "i", "b", "min", "max"] {
                assert!(allowlist::css_name_escapes_containment(&format!(
                    "{size}v{axis}"
                )));
            }
        }
        for style in [
            "overflow:visible",
            "font-family:Avenir,'vi vb cqw'",
            "width:1em",
            "color:#1b1",
            "margin:0 1ch",
        ] {
            assert_eq!(filter_style(style).0, style);
        }
    }

    #[test]
    fn i8_a_value_that_never_closes_is_dropped() {
        for open in [
            "rgb(1,2,3",
            "'a",
            "\"a\\",
            "a\\",
            "calc([1",
            "url(a",
            "'a\nb",
        ] {
            assert_eq!(
                filter_style(&format!("width:1px;color:{open}")).0,
                "width:1px",
                "{open}"
            );
            let sheet = format!("p{{width:1px;color:{open}");
            let (out, _) = filter_stylesheet(&sheet).expect("within L-52");
            assert_eq!(out, "p{width:1px}", "{open}");
        }
        // An open comment is not part of the value.
        assert_eq!(filter_style("color:red/* a").0, "color:red");
    }

    #[test]
    fn i6_a_second_pass_changes_nothing() {
        // Every run of three of these, alone, in a rule and in a group.
        const PIECES: &[&str] = &[
            "p{color:red}",
            "@media print{",
            "@import 'x';",
            "@media print;",
            "}",
            "{",
            ";",
            "(",
            ")",
            "'",
            "/*",
            "\\",
            " ",
            "-->",
            "color:",
            "url(",
            "\n",
            "\\ ",
        ];
        for a in PIECES {
            for b in PIECES {
                for c in PIECES {
                    let run = format!("{a}{b}{c}");
                    for css in [
                        format!("{run}q{{color:blue}}"),
                        format!("q{run}{{color:blue}}b{{color:red}}"),
                        format!("p{{color:red;{run};width:2px}}q{{color:blue}}"),
                        format!("@media all{{{run}q{{color:blue}}}}q{{color:blue}}"),
                    ] {
                        let (once, _) = filter_stylesheet(&css).expect("within L-52");
                        let (twice, dropped) = filter_stylesheet(&once).expect("within L-52");
                        assert_eq!(once, twice, "{css:?}");
                        assert!(dropped.is_empty(), "{css:?}");
                        assert!(
                            Lexer::new(&once)
                                .filter_map(|l| l.at_keyword())
                                .all(|name| name == "media" || name == "supports"),
                            "{css:?} -> {once:?}"
                        );
                    }
                    let (once, _) = filter_style(&run);
                    assert_eq!(filter_style(&once).0, once, "{run:?}");
                }
            }
        }
    }

    #[test]
    fn nfr19_nested_brackets_do_not_exhaust_a_workers_stack() {
        // Half a million of them on 2 MB, so a frame for each could be no more than 4 bytes.
        let depth = 500_000;
        for closes in [0, depth] {
            let nested = "calc(".repeat(depth) + &")".repeat(closes);
            for html in [
                format!("<style>p{{width:{nested}}}b{{color:red}}</style>"),
                format!("<style>a{nested}{{color:red}}</style>"),
                format!("<p style=\"color:red;width:{nested}\">x</p>"),
            ] {
                let is_attribute = html.starts_with("<p");
                let out = on_a_worker_stack(html);
                // Closed, it is a value like any other. Open, it takes the rest with it.
                let kept = closes > 0 || is_attribute;
                assert_eq!(out.html.contains("color:red"), kept);
            }
        }
    }
}
