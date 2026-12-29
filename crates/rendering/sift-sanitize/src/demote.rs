//! Taking `!important` off the inline colours that Sift overrides (D-153).
//!
//! An `!important` declaration in a `style` attribute outranks every rule of a stylesheet,
//! whatever its selector and whatever its cascade layer. So where the dark transform wrote a
//! colour for an element, the sender's own must stop being `!important`, or the reader gets the
//! sender's dark text on the dark page. Its value is left as the sender wrote it.

use crate::css::{Brackets, Lexer};
use crate::dom::{Dom, Handle, Node, NodeData};
use crate::sanitize::{ELEMENT_HANDLE, restore_leading_newlines};
use crate::serialize::serialize;
use cssparser::Token;
use html5ever::driver::ParseOpts;
use html5ever::tendril::TendrilSink;
use html5ever::{ns, parse_document};
use std::collections::HashSet;

/// What stands for the page in [`demote`]'s list. It has no handle, and this is not the form of one.
pub const PAGE: &str = "body";

/// `html`, which [`crate::sanitize()`] wrote, with no `!important` on the inline declarations
/// that `overridden` names: each an element's handle, or [`PAGE`], and a property.
///
/// Nothing else changes. The output is one the sanitizer would write itself, so it holds to the
/// same invariants. It costs a parse, which the caller saves where `overridden` is empty.
#[must_use]
pub fn demote(html: &str, overridden: &HashSet<(&str, &str)>) -> String {
    let dom = parse_document(Dom::default(), ParseOpts::default()).one(html);
    // The sanitizer writes no `html` or `head`, and no `body` with nothing on it, so the parser has
    // just made them.
    let root = Node::new(NodeData::Document);
    take_contents(&dom.document, &mut root.children.borrow_mut());

    let mut pending: Vec<Handle> = root.children.borrow().clone();
    while let Some(node) = pending.pop() {
        demote_element(&node, overridden);
        pending.extend(node.children.borrow().iter().cloned());
    }
    restore_leading_newlines(&root);
    serialize(&root)
}

/// Move everything in `node` that is not the parser's own scaffolding to `out`.
fn take_contents(node: &Handle, out: &mut Vec<Handle>) {
    for child in core::mem::take(&mut *node.children.borrow_mut()) {
        let is_scaffolding = matches!(&child.data, NodeData::Element { name, attrs, .. }
        if name.ns == ns!(html)
            && match &*name.local {
                "html" | "head" => true,
                // One with the page's colours is the sender's (D-157).
                "body" => attrs.borrow().is_empty(),
                _ => false,
            });
        if is_scaffolding {
            take_contents(&child, out);
        } else {
            out.push(child);
        }
    }
}

fn demote_element(node: &Handle, overridden: &HashSet<(&str, &str)>) {
    let NodeData::Element { name, attrs, .. } = &node.data else {
        return;
    };
    let mut attrs = attrs.borrow_mut();
    let handle = attrs.iter().find(|a| &*a.name.local == ELEMENT_HANDLE);
    let handle = match handle.map(|a| a.value.clone()) {
        Some(handle) => handle,
        None if &*name.local == PAGE => PAGE.into(),
        None => return,
    };
    if let Some(style) = attrs.iter_mut().find(|a| &*a.name.local == "style") {
        let demoted = demote_style(&style.value, |property| {
            overridden.contains(&(&*handle, property))
        });
        style.value = demoted.into();
    }
}

/// A style attribute with no `!important` on the properties `is_overridden` picks.
fn demote_style(style: &str, is_overridden: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(style.len());
    let mut copied = 0;
    let mut open = Brackets::default();
    let mut declaration = Declaration::default();
    for lexeme in Lexer::new(style) {
        if open.is_empty() && matches!(lexeme.token, Token::Semicolon) {
            declaration.finish(style, &is_overridden, &mut copied, &mut out);
            declaration = Declaration::default();
            continue;
        }
        if lexeme.is_significant() {
            declaration.read(&lexeme.token, lexeme.end, open.is_empty());
        }
        open.track(&lexeme.token);
    }
    declaration.finish(style, &is_overridden, &mut copied, &mut out);
    out.push_str(&style[copied..]);
    out
}

/// What has been read of one declaration.
#[derive(Default)]
struct Declaration {
    /// In lower case, once its first token is read. Empty where that token is no name.
    property: Option<String>,
    /// Where the last token before the first `!` ends.
    value_end: usize,
    mark: Mark,
}

/// How far the `!important` that ends a declaration has been read.
#[derive(Default)]
enum Mark {
    #[default]
    None,
    /// The `!`.
    Begun,
    /// All of it, up to here.
    Whole(usize),
    /// Something follows it, or it is not `!important`. An engine drops the declaration, and it
    /// must not become one that an engine keeps.
    Invalid,
}

impl Declaration {
    /// Account for the next token that is neither whitespace nor a comment.
    fn read(&mut self, token: &Token<'_>, end: usize, outside_brackets: bool) {
        if self.property.is_none() {
            self.property = Some(match token {
                Token::Ident(name) => name.to_ascii_lowercase(),
                _ => String::new(),
            });
        }
        self.mark = match (&self.mark, token) {
            (Mark::None, Token::Delim('!')) if outside_brackets => Mark::Begun,
            (Mark::None, _) => {
                self.value_end = end;
                Mark::None
            }
            (Mark::Begun, Token::Ident(name)) if name.eq_ignore_ascii_case("important") => {
                Mark::Whole(end)
            }
            _ => Mark::Invalid,
        };
    }

    /// Copy the source up to the value's end and pass over the `!important`, where it goes.
    fn finish(
        &self,
        style: &str,
        is_overridden: impl Fn(&str) -> bool,
        copied: &mut usize,
        out: &mut String,
    ) {
        if let Mark::Whole(end) = self.mark
            && self.property.as_deref().is_some_and(is_overridden)
        {
            out.push_str(&style[*copied..self.value_end]);
            *copied = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::audit;
    use crate::sanitize::sanitize;

    fn colours(style: &str) -> String {
        demote_style(style, |p| matches!(p, "color" | "background-color"))
    }

    #[test]
    fn only_the_mark_of_a_picked_property_goes() {
        for (style, demoted) in [
            ("color:#222!important", "color:#222"),
            ("color:#222 !important", "color:#222"),
            ("color:#222/**/ ! /* ; */ IMPORTANT", "color:#222"),
            (r"c\6flor:#222!\69mportant", r"c\6flor:#222"),
            (r"color:black\9 !important", r"color:black\9 "),
            ("COLOR:red!important;margin:0", "COLOR:red;margin:0"),
            (
                "margin:0!important;color:rgb(1,2,3)!important;border:0!important",
                "margin:0!important;color:rgb(1,2,3);border:0!important",
            ),
            (
                "color:red!important;color:blue!important;background-color:#fff!important",
                "color:red;color:blue;background-color:#fff",
            ),
            (
                "font-family:'!important;color'",
                "font-family:'!important;color'",
            ),
            ("color:red", "color:red"),
            ("", ""),
        ] {
            assert_eq!(colours(style), demoted, "{style}");
        }
    }

    #[test]
    fn a_declaration_an_engine_drops_does_not_become_one_it_keeps() {
        for style in [
            "color:red!important!important",
            "color:red!important blue",
            "color:red!ie",
            "color:red!ie!important",
            "color:red!",
            "color:(!important)",
        ] {
            assert_eq!(colours(style), style);
        }
    }

    /// Every element's `color` and `background-color`, as if each had been overridden.
    fn demote_all(html: &str) -> String {
        let document = crate::document::read(html);
        let handles = document.elements.iter().filter_map(|e| e.attribute("id"));
        let handles = handles.chain([PAGE]);
        let all = handles.flat_map(|h| [(h, "color"), (h, "background-color")]);
        demote(html, &all.collect())
    }

    #[test]
    fn i6_i8_the_output_is_one_the_sanitizer_leaves_as_it_is() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures");
        let read = |path: &std::path::Path| std::fs::read_to_string(path).expect("a fixture");
        let mut sources: Vec<String> = std::fs::read_dir(format!("{fixtures}/messages"))
            .expect("the corpus")
            .map(|entry| read(&entry.expect("an entry").path()))
            .collect();
        sources.extend(
            read(format!("{fixtures}/mxss/vectors.txt").as_ref())
                .lines()
                .map(str::to_owned),
        );
        let loud = "color:#222!important;background-color:#fff ! important;margin:0!important";
        sources.extend([
            format!("<body dir=rtl><p style='{loud}'>x</p>"),
            format!("<style>p{{color:red}}</style>\n<body text=red style='{loud}'>\n x <p>y</p>"),
            format!("<html style='{loud}'><body dir=rtl bgcolor=red><p>x</p>"),
            format!("<style>p{{color:red!important}}</style> <style>a{{color:red}}</style>\n<p style='{loud}'>x"),
            format!("<pre style='{loud}'>\n\n\nx</pre>"),
            format!("<a style='{loud}'><table><a style='{loud}'>x"),
            format!("<p title='&quot; style=&quot;color:red!important&quot;' style='{loud}'>&lt;b&gt;&nbsp;&amp;"),
            format!("<p style=\"font-family:'&lt;&amp;&nbsp;';{loud}\">x"),
        ]);
        let mut changed = 0;
        for source in sources {
            // A vector past a bound has no output to demote.
            let Ok(sanitized) = sanitize(&source) else {
                continue;
            };
            assert_eq!(demote(&sanitized.html, &HashSet::new()), sanitized.html);

            let demoted = demote_all(&sanitized.html);
            let again = sanitize(&demoted).expect("still within the bounds");
            assert_eq!(again.html, demoted, "{source}");
            assert!(audit(&demoted).is_empty(), "{demoted}");
            // I9, and nothing but the marks is gone.
            assert_eq!(
                crate::document::read(&demoted).visible_text,
                crate::document::read(&sanitized.html).visible_text
            );
            changed += usize::from(demoted != sanitized.html);
        }
        assert!(changed >= 8, "{changed}");
    }

    #[test]
    fn the_page_keeps_its_colours_and_loses_their_marks() {
        let style = "background-color:#fff!important;color:#222!important";
        let source = format!("<body link=red style='{style}'><p style='color:red!important'>x");
        let html = sanitize(&source).expect("small").html;
        assert_eq!(
            demote(
                &html,
                &HashSet::from([(PAGE, "background-color"), (PAGE, "color")])
            ),
            "<body link=\"red\" style=\"background-color:#fff;color:#222\">\
             <p style=\"color:red!important\" id=\"sift-0\">x</p></body>"
        );
    }

    #[test]
    fn an_element_or_property_not_named_keeps_its_mark() {
        let style = "color:#222!important;background-color:#fff!important";
        let html = sanitize(&format!("<p style='{style}'>x</p><p style='{style}'>y</p>"))
            .expect("small")
            .html;
        let out = demote(&html, &HashSet::from([("sift-1", "color")]));
        assert_eq!(
            out,
            format!(
                "<p style=\"{style}\" id=\"sift-0\">x</p>\
                 <p style=\"color:#222;background-color:#fff!important\" id=\"sift-1\">y</p>"
            )
        );
    }
}
