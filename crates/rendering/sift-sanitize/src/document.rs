//! Reading a sanitized document back as a flat element list.
//!
//! # Why this exists at all
//!
//! D-27's cascade needs three things the sanitizer's *output string* does not carry: the
//! elements in document order, each one's parent, and the stylesheets. The cascade is
//! deliberately generic over an element trait so that it depends on no particular DOM — and
//! this is where the sanitizer supplies one.
//!
//! **It re-parses the sanitizer's own output rather than exposing the tree it built.** That
//! is the same discipline the mutation-XSS audit follows and it is not an accident: what the
//! engine will render is the serialized string, so anything reasoning about "the document"
//! must reason about what a parser makes of *that*. A view of the pre-serialization tree
//! would be a view of a document nobody displays, and the gap between the two is exactly
//! where I8's parse differentials live.

use crate::dom::{Dom, Handle, NodeData};
use crate::sanitize::{forbidden_outright, tags};
use html5ever::driver::ParseOpts;
use html5ever::tendril::TendrilSink;
use html5ever::{Attribute, ns, parse_document};
use sift_foundation::limits::L8_ATTRS_PER_ELEMENT;
use std::ops::Range;

/// One element, flat, with its parent's index.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Element {
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attributes: Vec<(String, String)>,
    /// `None` at the root of the list.
    pub parent: Option<usize>,
    /// The `style` attribute, which the cascade treats as its own origin.
    pub inline_style: Option<String>,
    /// Whether anything is written in this element's own colour: text directly in it, and not in
    /// an element inside it, or a list's marker, or what stands for an image that is not shown.
    pub has_text: bool,
}

impl Element {
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A document, read back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Document {
    pub elements: Vec<Element>,
    /// The contents of every `<style>` element, in document order and joined.
    ///
    /// Order matters: the cascade breaks a specificity tie on document order, so
    /// concatenating them in the order they appeared is what makes the tie-break correct.
    pub stylesheet: String,
    /// The text a reader would see. I9's operational definition, written against the parsed
    /// tree rather than against a regular expression over the markup.
    pub visible_text: String,
    /// The same text with a line break wherever a block begins or ends — what D-81 indexes.
    ///
    /// Separate from `visible_text` because the two answer different questions. I9's text is
    /// the text nodes exactly as the tree holds them; a search index needs to know that
    /// `<p>one</p><p>two</p>` is two words a reader sees on two lines, not the one word
    /// `onetwo` that concatenating the nodes produces.
    pub searchable_text: String,
    /// What is written in the message, in order: the element it is in, and where in `visible_text`
    /// it is. Nothing is there for what is no text and is shown in the element's own colours, such
    /// as a list's marker, what stands for an image, or the ground of a table's column.
    pub runs: Vec<(usize, Range<usize>)>,
}

/// A message as its sender wrote it, read only to be compared with what the sanitizer makes of it
/// (D-157). **Nothing in it is ever shown.**
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sent {
    /// Without what the sanitizer takes out with its text, and with no stylesheet.
    pub document: Document,
    /// Each stylesheet, with what its `media` attribute says.
    pub sheets: Vec<(String, String)>,
    /// It asks for the engine's own dark colours.
    pub asks_for_dark: bool,
    /// It asks for a stylesheet from elsewhere, or for one of several, so what is in `sheets` is not
    /// known to be what colours it.
    pub is_styled_elsewhere: bool,
}

/// Elements whose text content is not text a reader sees.
const NOT_VISIBLE: &[&str] = &["style", "script", "template", "head", "title"];

/// Elements that show something in their own colours whatever is in them.
const MARKED: &[&str] = &["li", "img", "col", "colgroup"];

/// Elements a reader sees as a break between the text either side of them.
const BREAKS_TEXT: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "caption",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "td",
    "th",
    "tr",
    "ul",
];

/// End the current line of searchable text, once.
fn break_line(out: &mut Document) {
    if !out.searchable_text.is_empty() && !out.searchable_text.ends_with('\n') {
        out.searchable_text.push('\n');
    }
}

/// Read a sanitized document back.
#[must_use]
pub fn read(html: &str) -> Document {
    let dom = parse_document(Dom::default(), ParseOpts::default()).one(html);
    let mut document = Document::default();
    walk(&dom.document, None, &mut document, &mut None, true);
    document
}

/// Read a message as its sender wrote it. `None` where it is past a bound that the sanitizer holds
/// it to.
#[must_use]
pub fn read_as_sent(html: &str) -> Option<Sent> {
    let dom = tags::parse(html, L8_ATTRS_PER_ELEMENT).ok()?;
    let mut sent = Sent::default();
    let mut document = Document::default();
    walk(
        &dom.document,
        None,
        &mut document,
        &mut Some(&mut sent),
        true,
    );
    sent.document = document;
    Some(sent)
}

impl Sent {
    /// Take in what an element says of the whole message, whatever becomes of the element.
    fn read(&mut self, tag: &str, handle: &Handle, attrs: &[Attribute]) {
        let of = |name: &str| {
            let attr = attrs.iter().find(|a| &*a.name.local == name);
            attr.map(|a| a.value.trim().to_ascii_lowercase())
        };
        let holds = |name: &str, what: &str| of(name).is_some_and(|value| value.contains(what));
        match tag {
            "meta" => {
                self.asks_for_dark |= holds("name", "color-scheme") && holds("content", "dark");
            }
            "link" => self.is_styled_elsewhere |= holds("rel", "stylesheet"),
            "style" => {
                // Of those with titles, an engine takes the ones that share the first.
                self.is_styled_elsewhere |= of("title").is_some_and(|title| !title.is_empty());
                let kind = of("type").unwrap_or_default();
                if !kind.is_empty() && kind != "text/css" {
                    return;
                }
                let mut css = String::new();
                for child in handle.children.borrow().iter() {
                    if let NodeData::Text { contents } = &child.data {
                        css.push_str(&contents.borrow());
                    }
                }
                self.sheets.push((of("media").unwrap_or_default(), css));
            }
            _ => {}
        }
    }
}

/// Read `handle` and what is in it. Where the message is read as it was `sent`, what is in none of
/// its elements goes there.
fn walk(
    handle: &Handle,
    parent: Option<usize>,
    out: &mut Document,
    sent: &mut Option<&mut Sent>,
    visible: bool,
) {
    let mut here = parent;
    let mut children_visible = visible;
    let mut breaks = false;

    if let NodeData::Element { name, attrs, .. } = &handle.data {
        let tag = name.local.to_string();
        if let Some(sent) = sent {
            sent.read(&tag, handle, &attrs.borrow());
            // A stylesheet in one of these is the whole message's all the same.
            if visible && forbidden_outright(&tag.to_ascii_lowercase()).is_some() {
                let (unused, sent) = (&mut Document::default(), &mut Some(&mut **sent));
                for child in handle.children.borrow().iter() {
                    walk(child, None, unused, sent, false);
                }
                return;
            }
        }
        // Only the HTML namespace. A foreign element's attributes do not mean what the
        // cascade would take them to mean, and the sanitizer's allowlist already decided
        // what may be here.
        if name.ns == ns!(html) {
            let attributes: Vec<(String, String)> = attrs
                .borrow()
                .iter()
                .map(|a| (a.name.local.to_string(), a.value.to_string()))
                .collect();
            let element = Element {
                id: attributes
                    .iter()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.clone()),
                classes: attributes
                    .iter()
                    .find(|(k, _)| k == "class")
                    .map(|(_, v)| v.split_ascii_whitespace().map(str::to_owned).collect())
                    .unwrap_or_default(),
                inline_style: attributes
                    .iter()
                    .find(|(k, _)| k == "style")
                    .map(|(_, v)| v.clone()),
                attributes,
                parent,
                has_text: matches!(tag.as_str(), "li" | "img"),
                tag: tag.clone(),
            };
            out.elements.push(element);
            let at = out.elements.len() - 1;
            here = Some(at);
            if visible && MARKED.contains(&tag.as_str()) {
                let end = out.visible_text.len();
                out.runs.push((at, end..end));
            }
            if NOT_VISIBLE.contains(&tag.as_str()) {
                children_visible = false;
            }
            breaks = visible && BREAKS_TEXT.contains(&tag.as_str());
            if breaks {
                break_line(out);
            }
            if tag == "style" && sent.is_none() {
                for child in handle.children.borrow().iter() {
                    if let NodeData::Text { contents } = &child.data {
                        out.stylesheet.push_str(&contents.borrow());
                        out.stylesheet.push('\n');
                    }
                }
            }
        }
    }

    if let NodeData::Text { contents } = &handle.data
        && visible
    {
        let text = contents.borrow();
        let start = out.visible_text.len();
        out.visible_text.push_str(&text);
        out.searchable_text.push_str(&text);
        if let Some(at) = here
            && !text.trim().is_empty()
        {
            out.elements[at].has_text = true;
            out.runs.push((at, start..out.visible_text.len()));
        }
    }

    for child in handle.children.borrow().iter() {
        walk(child, here, out, sent, children_visible);
    }
    if breaks {
        break_line(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_arrive_in_document_order_with_their_parents() {
        // The cascade needs both: descendant combinators walk parents, and a specificity tie
        // breaks on document order.
        let d = read("<html><body><div id='a'><p class='x y'>hi</p></div></body></html>");
        let tags: Vec<&str> = d.elements.iter().map(|e| e.tag.as_str()).collect();
        assert_eq!(tags, ["html", "head", "body", "div", "p"]);
        let p = d.elements.last().unwrap();
        assert_eq!(p.classes, ["x".to_owned(), "y".to_owned()]);
        assert_eq!(d.elements[p.parent.unwrap()].id.as_deref(), Some("a"));
    }

    #[test]
    fn a_run_is_the_text_of_one_element_and_a_mark_has_none() {
        let d = read("<style>p{}</style><p>a <b>b</b> \n<ul><li>c<img></ul>");
        let runs: Vec<(&str, &str)> = d
            .runs
            .iter()
            .map(|(at, range)| (&*d.elements[*at].tag, &d.visible_text[range.clone()]))
            .collect();
        assert_eq!(
            runs,
            [
                ("p", "a "),
                ("b", "b"),
                ("li", ""),
                ("li", "c"),
                ("img", "")
            ]
        );
    }

    #[test]
    fn as_sent_a_message_says_what_colours_it() {
        let sent = |html: &str| read_as_sent(html).expect("within bounds");
        let d = sent(
            "<STYLE media=Print>p{}</STYLE><style type='text/css'>b{}</style><style type=x>i{}\
             </style><p id=a class='x y'>t<script>s</script><svg><style>u{}</style>v</svg>",
        );
        // A stylesheet in what the sanitizer takes out colours the rest all the same.
        assert_eq!(
            d.sheets,
            [("print", "p{}"), ("", "b{}"), ("", "u{}")].map(|(a, b)| (a.into(), b.into()))
        );
        assert_eq!(d.document.visible_text.trim(), "t");
        assert!(d.document.stylesheet.is_empty());
        assert!(!d.is_styled_elsewhere && !d.asks_for_dark);
        assert!(sent("<link rel='stylesheet' href=a>").is_styled_elsewhere);
        assert!(sent("<style title=a>p{}</style>").is_styled_elsewhere);
        assert!(sent("<meta name=color-scheme content='light dark'>").asks_for_dark);
        assert_eq!(read_as_sent(&"<div>".repeat(600)), None);
    }

    #[test]
    fn stylesheets_are_collected_in_the_order_they_appeared() {
        // Concatenating them out of order would break the cascade's own tie-break.
        let d = read("<style>a{color:red}</style><p>x</p><style>a{color:blue}</style>");
        let red = d.stylesheet.find("red").expect("no first sheet");
        let blue = d.stylesheet.find("blue").expect("no second sheet");
        assert!(red < blue);
    }

    #[test]
    fn an_inline_style_is_carried_separately_from_the_other_attributes() {
        // The cascade treats it as its own origin, which is why it is not just another
        // attribute here.
        let d = read("<p style='color:red' title='t'>x</p>");
        let p = d.elements.iter().find(|e| e.tag == "p").unwrap();
        assert_eq!(p.inline_style.as_deref(), Some("color:red"));
        assert_eq!(p.attribute("title"), Some("t"));
    }

    #[test]
    fn visible_text_is_what_a_reader_sees_and_not_what_a_stylesheet_says() {
        // I9's operational definition, written against the parsed tree. A regular expression
        // over the markup would either include this stylesheet or exclude text that happens
        // to look like markup.
        let d = read("<style>p{content:'not text'}</style><p>the text</p>");
        assert!(d.visible_text.contains("the text"));
        assert!(!d.visible_text.contains("not text"), "{:?}", d.visible_text);
    }

    #[test]
    fn searchable_text_keeps_blocks_apart_and_inline_runs_together() {
        let d = read(
            "<style>p{content:'not text'}</style><p>one</p><p>two<br>three</p>\
             <p>fo<b>ur</b></p><table><tr><td>five</td><td>six</td></tr></table>",
        );
        let words: Vec<&str> = d.searchable_text.split_whitespace().collect();
        assert_eq!(words, ["one", "two", "three", "four", "five", "six"]);
        // I9's text is untouched by it.
        assert!(d.visible_text.contains("onetwo"));
    }

    #[test]
    fn a_document_the_parser_repairs_is_read_as_the_parser_repaired_it() {
        // The whole reason this re-parses rather than exposing the tree the sanitizer built:
        // what the engine renders is what a parser makes of the *string*.
        let d = read("<p>one<p>two");
        let paragraphs = d.elements.iter().filter(|e| e.tag == "p").count();
        assert_eq!(paragraphs, 2, "the parser's own repair was not observed");
    }

    #[test]
    fn an_empty_document_reads_as_the_structure_a_parser_invents_for_it() {
        let d = read("");
        assert_eq!(
            d.elements
                .iter()
                .map(|e| e.tag.as_str())
                .collect::<Vec<_>>(),
            ["html", "head", "body"]
        );
        assert!(d.stylesheet.is_empty());
    }
}
