//! Writing a tree back as HTML, in time proportional to what is written.
//!
//! The bytes are exactly the ones `html5ever`'s own serializer writes, which the tests hold it
//! to. The difference is the cost: to find the next character to escape, that one searches the
//! rest of the text for `<`, `>` or `"` first and only then for `&` before it, so text holding
//! none of the three is searched to its end once for every `&` in it. A sender chooses how
//! many there are (NFR-41).

use std::io;

use html5ever::serialize::TraversalScope::ChildrenOnly;
use html5ever::serialize::{AttrRef, Serialize, Serializer};
use html5ever::{QualName, local_name, ns};

use crate::dom::{Handle, SerializableHandle};

/// The markup of everything beneath `node`.
pub(crate) fn serialize(node: &Handle) -> String {
    let mut writer = Writer::default();
    // Writing to a string does not fail.
    let _ = SerializableHandle::from(node.clone()).serialize(&mut writer, ChildrenOnly(None));
    writer.out
}

/// What an open element says about what is written inside it.
#[derive(Clone, Copy, Default)]
struct Open {
    /// Its text is written as it is, because a parser reads no references there.
    raw: bool,
    /// It can hold no element and has no end tag. True of everything inside it as well.
    void: bool,
}

#[derive(Default)]
struct Writer {
    out: String,
    open: Vec<Open>,
}

impl Writer {
    fn parent(&self) -> Open {
        self.open.last().copied().unwrap_or_default()
    }

    /// Append `text` with the characters HTML escapes written as references, reading each
    /// character once.
    fn escaped(&mut self, text: &str, in_attribute: bool) {
        let mut written = 0;
        for (at, c) in text.char_indices() {
            let reference = match c {
                '&' => "&amp;",
                '<' => "&lt;",
                '>' => "&gt;",
                '\u{a0}' => "&nbsp;",
                '"' if in_attribute => "&quot;",
                _ => continue,
            };
            self.out.push_str(&text[written..at]);
            self.out.push_str(reference);
            written = at + c.len_utf8();
        }
        self.out.push_str(&text[written..]);
    }
}

impl Serializer for Writer {
    fn start_elem<'a, AttrIter>(&mut self, name: QualName, attrs: AttrIter) -> io::Result<()>
    where
        AttrIter: Iterator<Item = AttrRef<'a>>,
    {
        let html = name.ns == ns!(html);
        let raw = html && is_raw_text(&name);
        if self.parent().void {
            self.open.push(Open { raw, void: true });
            return Ok(());
        }
        self.out.push('<');
        self.out.push_str(&name.local);
        for (name, value) in attrs {
            self.out.push(' ');
            self.out.push_str(match name.ns {
                ns!() => "",
                ns!(xml) => "xml:",
                ns!(xmlns) if name.local == local_name!("xmlns") => "",
                ns!(xmlns) => "xmlns:",
                ns!(xlink) => "xlink:",
                _ => "unknown_namespace:",
            });
            self.out.push_str(&name.local);
            self.out.push_str("=\"");
            self.escaped(value, true);
            self.out.push('"');
        }
        self.out.push('>');
        let void = html && is_void(&name);
        self.open.push(Open { raw, void });
        Ok(())
    }

    fn end_elem(&mut self, name: QualName) -> io::Result<()> {
        if self.open.pop().is_some_and(|open| !open.void) {
            self.out.push_str("</");
            self.out.push_str(&name.local);
            self.out.push('>');
        }
        Ok(())
    }

    fn write_text(&mut self, text: &str) -> io::Result<()> {
        if self.parent().raw {
            self.out.push_str(text);
        } else {
            self.escaped(text, false);
        }
        Ok(())
    }

    fn write_comment(&mut self, text: &str) -> io::Result<()> {
        self.out.extend(["<!--", text, "-->"]);
        Ok(())
    }

    fn write_doctype(&mut self, name: &str) -> io::Result<()> {
        self.out.extend(["<!DOCTYPE ", name, ">"]);
        Ok(())
    }

    fn write_processing_instruction(&mut self, target: &str, data: &str) -> io::Result<()> {
        self.out.extend(["<?", target, " ", data, ">"]);
        Ok(())
    }
}

/// `noscript` is one of these because Sift's parser, like a browser, reads it as raw text.
fn is_raw_text(name: &QualName) -> bool {
    matches!(
        &*name.local,
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript"
    )
}

fn is_void(name: &QualName) -> bool {
    matches!(
        &*name.local,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{Dom, Node, NodeData};
    use html5ever::driver::ParseOpts;
    use html5ever::parse_document;
    use html5ever::tendril::TendrilSink;
    use html5ever::{Attribute, LocalName, Namespace};
    use std::cell::RefCell;

    /// What html5ever writes for the same tree.
    fn reference(node: &Handle) -> String {
        let mut out = Vec::new();
        let handle = SerializableHandle::from(node.clone());
        html5ever::serialize(&mut out, &handle, Default::default()).expect("serializes");
        String::from_utf8(out).expect("UTF-8")
    }

    fn parse(html: &str) -> Handle {
        let dom = parse_document(Dom::default(), ParseOpts::default()).one(html);
        dom.document.clone()
    }

    /// Hold the two to the same bytes for `html` as parsed, and return them.
    fn agrees(html: &str) -> String {
        let document = parse(html);
        let ours = serialize(&document);
        assert_eq!(ours, reference(&document), "{html:?}");
        ours
    }

    #[test]
    fn the_corpus_and_the_vectors_are_written_as_html5ever_writes_them() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures");
        let read = |path: &std::path::Path| std::fs::read_to_string(path).expect("a fixture");
        let mut messages = 0;
        for entry in std::fs::read_dir(format!("{fixtures}/messages")).expect("the corpus") {
            agrees(&read(&entry.expect("an entry").path()));
            messages += 1;
        }
        assert!(messages > 5, "{messages}");
        for line in read(format!("{fixtures}/mxss/vectors.txt").as_ref()).lines() {
            agrees(line);
        }
    }

    #[test]
    fn generated_trees_are_written_as_html5ever_writes_them() {
        const PIECES: &[&str] = &[
            "x",
            "é",
            "日",
            // Its first byte is a no-break space's.
            "Â",
            "\u{a0}",
            "&nbsp;",
            "&amp;",
            "&lt;",
            "&gt;",
            "&quot;",
            "\"",
            "'",
            ">",
            "\n",
            "<p title='&amp;&lt;&gt;&quot;&nbsp;Â'>",
            "<a href=\"?a=1&b=2\">",
            "</a>",
            "<br>",
            "<hr>",
            "<img alt='<'>",
            "<pre>",
            "</pre>",
            "<table>",
            "<td>",
            "<style>",
            "</style>",
            "<title>",
            "</title>",
            "<textarea>",
            "</textarea>",
            "<script>",
            "</script>",
            "<noscript>",
            "</noscript>",
            "<xmp>",
            "</xmp>",
            "<iframe>",
            "</iframe>",
            "<noembed>",
            "</noembed>",
            "<template>",
            "<frameset>",
            "<svg xmlns='&' xmlns:xlink=b xlink:href='&amp;' xml:lang=c>",
            "<style/>",
            "<br/>",
            "</svg>",
            "<math>",
            "<!--&<>-->",
            "<!doctype html>",
            "<?pi &>",
            "<plaintext>",
        ];
        // A fixed sequence, so a failure is the same failure on every run.
        let mut seed: u64 = 0x5eed_0431;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut escapes = 0;
        for _ in 0..20_000 {
            let html: String = (0..=below(24))
                .map(|_| PIECES[below(PIECES.len())])
                .collect();
            escapes += usize::from(agrees(&html).contains("&nbsp;"));
        }
        assert!(escapes > 2_000, "{escapes}");
    }

    #[test]
    fn a_tree_no_parser_builds_is_written_the_same_way() {
        let element = |namespace: Namespace, name: &str, children: Vec<Handle>| {
            let attr = |ns: Namespace| Attribute {
                name: QualName::new(None, ns, LocalName::from("a")),
                value: "\"&\"".into(),
            };
            let node = Node::new(NodeData::Element {
                name: QualName::new(None, namespace, LocalName::from(name)),
                attrs: RefCell::new(vec![attr(ns!()), attr(ns!(xmlns)), attr(ns!(svg))]),
                template_contents: RefCell::new(None),
                mathml_annotation_xml_integration_point: false,
            });
            *node.children.borrow_mut() = children;
            node
        };
        let text = || {
            Node::new(NodeData::Text {
                contents: RefCell::new("a&b".into()),
            })
        };
        let instruction = Node::new(NodeData::ProcessingInstruction {
            target: "t".into(),
            contents: "d".into(),
        });
        // Text and elements inside a void element, one that is raw text among them.
        let style = element(ns!(html), "style", vec![text()]);
        let foreign = element(ns!(svg), "style", vec![text(), instruction]);
        let void = element(
            ns!(html),
            "br",
            vec![text(), style, foreign.clone(), text()],
        );
        let root = element(ns!(html), "div", vec![void, foreign]);
        assert_eq!(serialize(&root), reference(&root));
    }

    #[test]
    fn many_characters_to_escape_are_written_in_one_reading() {
        // At this size html5ever's serializer takes seconds in a release build for each of
        // these, and minutes in this one. Ours has no search in it to repeat.
        const COUNT: usize = 1_000_000;
        for (c, reference) in [("&", "&amp;"), ("\u{a0}", "&nbsp;"), ("Â", "Â")] {
            let long = c.repeat(COUNT);
            let written = serialize(&parse(&format!("<p title='{long}'>{long}")));
            let expected = reference.repeat(COUNT);
            assert_eq!(
                written,
                format!(
                    "<html><head></head><body><p title=\"{expected}\">{expected}</p></body></html>"
                )
            );
        }
    }
}
