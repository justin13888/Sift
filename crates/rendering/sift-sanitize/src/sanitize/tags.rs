//! L-8 over each tag as it is written, before the tokenizer pays for it.
//!
//! html5ever compares every new attribute of a tag with all the ones the tag already has, so
//! one tag's cost grows with the square of its attribute count. The tag reaches the tree only
//! once it is complete, which is after that cost is paid, and nothing it reports on the way
//! says how many attributes it holds. So the count is taken here, from the text of each tag,
//! before that text is handed over.
//!
//! # One reader, not two
//!
//! A second parser that guessed where tags are would disagree with the first somewhere: in a
//! comment, a stylesheet, a quoted value, foreign content. So this does not guess. It feeds
//! html5ever the document one construct at a time and learns from the tokens that come back
//! which state the tokenizer is in: whether a comment has ended, whether the tree builder
//! switched to raw text, whether `</script ` closed the script or was text inside it. The
//! only grammar repeated here is that of a tag's own attributes, in [`tag_end`].
//!
//! Where the two still disagree, the document is refused. A tag expected and not reported is
//! never read as ordinary mail, so the error falls on the side of the raw view.
//!
//! # Where the tree's own bounds stop the parse
//!
//! Feeding a construct at a time also means the parse can stop between any two. The tree
//! counts its depth, nodes and attributes as the builder adds to it ([`crate::dom`]), and the
//! builder's own steps as it takes them ([`crate::dom::work`]). The first piece that goes past
//! L-6, L-7, L-8, L-53 or L-57 is the last one fed. Long text is fed in pieces too, so that
//! no run of it is one step between two checks. What a tag's names cost the tokenizer is
//! counted towards L-57 before the tag is fed, for the reason its attributes are.
//!
//! The builder walks its open elements for most tags, so stopping there is what keeps the cost
//! of a refused document to the bounds rather than to the square of its size.
//!
//! The reading here is linear: every byte is searched or counted once and fed once.

use super::SanitizeError;
use crate::dom::{Dom, Handle, work};
use html5ever::driver::ParseOpts;
use html5ever::interface::tree_builder::TreeSink;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::TreeBuilder;
#[cfg(test)]
use sift_foundation::limits::L8_ATTRS_PER_ELEMENT;
use std::cell::Cell;

/// Parse a document, refusing it at the first tag that writes more than `limit` attributes,
/// or as soon as the tree passes one of its own bounds.
///
/// Every attribute written counts, a duplicate included: the tree builder drops a duplicate,
/// but only after comparing it with the rest. A tag the input ends inside counts too.
pub(super) fn parse(html: &str, limit: u64) -> Result<Dom, SanitizeError> {
    let mut feeder = Feeder::new(html);
    feeder.feed_all(limit)?;
    feeder.finish()
}

/// The most that is fed between one check of the bounds and the next.
const PIECE: usize = 4096;

/// The steps the builder takes over a document that is within every bound.
#[cfg(test)]
pub(super) fn steps(html: &str) -> u64 {
    parse(html, L8_ATTRS_PER_ELEMENT)
        .expect("within bounds")
        .steps()
}

/// How much of a document is fed before it is refused, and with what.
#[cfg(test)]
pub(super) fn fed_before_refusal(html: &str) -> (usize, SanitizeError) {
    let mut feeder = Feeder::new(html);
    let refusal = feeder.feed_all(L8_ATTRS_PER_ELEMENT);
    (feeder.fed, refusal.expect_err("past a bound"))
}

/// What the tokenizer is reading between constructs, as the tree builder last set it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    /// Ordinary content, where `<` can open anything.
    Markup,
    /// The contents of a `style`, `script`, `title` or the like, which only its own end tag
    /// closes.
    Raw,
    /// After `plaintext`, which nothing closes.
    Plain,
}

/// The last token reported for a piece of input. Parse errors are not tokens here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    Nothing,
    Characters,
    /// A comment or a doctype.
    Declaration,
    Tag,
}

/// The tree builder, with a note taken of each token on its way in.
struct Watch {
    builder: TreeBuilder<Handle, Dom>,
    seen: Cell<Seen>,
    text: Cell<Text>,
}

impl TokenSink for Watch {
    type Handle = Handle;

    fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<Handle> {
        let seen = match &token {
            Token::TagToken(_) => Seen::Tag,
            Token::CommentToken(_) | Token::DoctypeToken(_) => Seen::Declaration,
            Token::CharacterTokens(_) | Token::NullCharacterToken => Seen::Characters,
            Token::EOFToken | Token::ParseError(_) => self.seen.get(),
        };
        self.seen.set(seen);
        let is_tag = matches!(token, Token::TagToken(_));
        if let Token::TagToken(tag) = &token {
            work::count_formatting(&self.builder, tag);
        }
        let result = self.builder.process_token(token, line_number);
        if is_tag {
            // The tokenizer leaves a tag for the data state unless the answer says otherwise.
            self.text.set(match result {
                TokenSinkResult::RawData(_) => Text::Raw,
                TokenSinkResult::Plaintext => Text::Plain,
                _ => Text::Markup,
            });
        }
        result
    }

    fn end(&self) {
        self.builder.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.builder
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// html5ever, fed a piece at a time.
struct Feeder<'a> {
    html: &'a str,
    /// The same text, shared with the tree rather than copied into it piece by piece.
    input: StrTendril,
    /// Everything before this has been handed over.
    fed: usize,
    queue: BufferQueue,
    tokenizer: Tokenizer<Watch>,
}

impl<'a> Feeder<'a> {
    fn new(html: &'a str) -> Self {
        // The tokenizer would drop a byte order mark at the start of *every* piece it is fed,
        // so it is told to drop none and the document's own is dropped here.
        let html = html.strip_prefix('\u{feff}').unwrap_or(html);
        let watch = Watch {
            builder: TreeBuilder::new(Dom::default(), ParseOpts::default().tree_builder),
            seen: Cell::new(Seen::Nothing),
            text: Cell::new(Text::Markup),
        };
        Self {
            html,
            input: StrTendril::from_slice(html),
            fed: 0,
            queue: BufferQueue::default(),
            tokenizer: Tokenizer::new(
                watch,
                TokenizerOpts {
                    discard_bom: false,
                    ..TokenizerOpts::default()
                },
            ),
        }
    }

    fn feed_all(&mut self, limit: u64) -> Result<(), SanitizeError> {
        let mut from = 0;
        while let Some(open) = find(self.html, from, "<") {
            let next = match self.tokenizer.sink.text.get() {
                Text::Markup => self.markup(open, limit)?,
                Text::Raw => self.raw(open, limit)?,
                Text::Plain => None,
            };
            // Nothing after an unfinished construct can be a tag.
            let Some(next) = next else { break };
            from = next;
        }
        self.feed_to(self.html.len()).map(|_| ())
    }

    /// Hand over everything up to `end`, and say what the last token of it was. Refused where
    /// that takes the tree past a bound.
    fn feed_to(&mut self, end: usize) -> Result<Seen, SanitizeError> {
        self.tokenizer.sink.seen.set(Seen::Nothing);
        while end > self.fed {
            let to = self.piece_end(end);
            // L-1 bounds a body at 8 MB, far inside the 32 bits a tendril addresses.
            let piece = self
                .input
                .subtendril(self.fed as u32, (to - self.fed) as u32);
            self.queue.push_back(piece);
            // It takes in everything it is fed, but pauses at a script or an encoding
            // declaration, so it is resumed until nothing is left.
            while !self.queue.is_empty() {
                let _ = self.tokenizer.feed(&self.queue);
            }
            self.fed = to;
            self.tokenizer.sink.builder.sink.within_bounds()?;
        }
        Ok(self.tokenizer.sink.seen.get())
    }

    /// Where the next piece ends on the way to `end`: at most [`PIECE`] bytes on, so that the
    /// bounds are asked about within a long run of text and not only after it.
    fn piece_end(&self, end: usize) -> usize {
        let mut to = end.min(self.fed + PIECE);
        while !self.html.is_char_boundary(to) {
            to -= 1;
        }
        to
    }

    fn finish(self) -> Result<Dom, SanitizeError> {
        self.tokenizer.end();
        let dom = self.tokenizer.sink.builder.sink.finish();
        // The end of the input can add nodes too.
        dom.within_bounds()?;
        Ok(dom)
    }

    /// The `<` at `open` is in ordinary content. Returns where to look for the next one, or
    /// `None` where the input ends first.
    fn markup(&mut self, open: usize, limit: u64) -> Result<Option<usize>, SanitizeError> {
        let bytes = self.html.as_bytes();
        match (bytes.get(open + 1), bytes.get(open + 2)) {
            (Some(b'/'), Some(b'>')) => Ok(Some(open + 3)),
            (Some(b'/'), Some(c)) if c.is_ascii_alphabetic() => self.tag(open + 2, limit),
            (Some(c), _) if c.is_ascii_alphabetic() => self.tag(open + 1, limit),
            (Some(b'!' | b'?'), _) | (Some(b'/'), Some(_)) => self.declaration(open),
            (None, _) | (Some(b'/'), None) => Ok(None),
            // A `<` that opens nothing is text.
            (Some(_), _) => Ok(Some(open + 1)),
        }
    }

    /// The tokenizer is inside a tag at `at`, in its name or straight after it.
    fn tag(&mut self, at: usize, limit: u64) -> Result<Option<usize>, SanitizeError> {
        let dom = &self.tokenizer.sink.builder.sink;
        let end = tag_end(self.html, at, limit, |name| dom.count_name(name))?;
        dom.within_bounds()?;
        let Some(end) = end else {
            return Ok(None);
        };
        if self.feed_to(end)? != Seen::Tag {
            return Err(SanitizeError::TooManyAttributes);
        }
        Ok(Some(end))
    }

    /// A comment, a doctype, or a CDATA section. The first two end at a `>`, and the
    /// tokenizer says which one by reporting the token there.
    fn declaration(&mut self, open: usize) -> Result<Option<usize>, SanitizeError> {
        const CDATA: &str = "<![CDATA[";
        if self.html[open..].starts_with(CDATA) {
            self.feed_to(open + 1)?;
            // Anywhere but in foreign content it is a comment like any other.
            if self
                .tokenizer
                .sink
                .adjusted_current_node_present_but_not_in_html_namespace()
            {
                return Ok(find(self.html, open + CDATA.len(), "]]>").map(|i| i + 3));
            }
        }
        let mut from = open;
        while let Some(close) = find(self.html, from, ">") {
            from = close + 1;
            if self.feed_to(from)? == Seen::Declaration {
                return Ok(Some(from));
            }
        }
        Ok(None)
    }

    /// The `<` at `open` is in raw text, where only an end tag can be a tag and only the
    /// tokenizer knows whether this is one: it reports the characters back where it is not.
    fn raw(&mut self, open: usize, limit: u64) -> Result<Option<usize>, SanitizeError> {
        let bytes = self.html.as_bytes();
        let name = open + 2;
        if bytes.get(open + 1) != Some(&b'/')
            || !bytes.get(name).is_some_and(u8::is_ascii_alphabetic)
        {
            return Ok(Some(open + 1));
        }
        let Some(length) = bytes[name..].iter().position(|b| !b.is_ascii_alphabetic()) else {
            return Ok(None);
        };
        let after = name + length;
        if !matches!(bytes[after], b'/' | b'>') && !is_space(bytes[after]) {
            return Ok(Some(after));
        }
        // Up to the `<` on its own first, so that text still pending before it, such as an
        // unfinished character reference, is not taken for the answer.
        self.feed_to(open + 1)?;
        match self.feed_to(after + 1)? {
            Seen::Characters | Seen::Tag => Ok(Some(after + 1)),
            Seen::Nothing => self.tag(after, limit),
            Seen::Declaration => Err(SanitizeError::TooManyAttributes),
        }
    }
}

/// Where the tag being read at `at` ends, past its `>`; `None` where the input ends first.
///
/// `at` is at the start of the tag's name or on the byte after it. These are the HTML
/// tokenizer's states from the tag name on, less what does not change where a name starts or
/// ends. `named` is given each name as it ends, the tag's and then its attributes'; the tag's is
/// empty where `at` is past it.
fn tag_end(
    html: &str,
    at: usize,
    limit: u64,
    mut named: impl FnMut(&str),
) -> Result<Option<usize>, SanitizeError> {
    enum In {
        TagName,
        BeforeName,
        Name,
        AfterName,
        BeforeValue,
        Quoted(u8),
        Unquoted,
    }
    let mut state = In::TagName;
    let mut count = 0;
    let mut name = at;
    for (i, &b) in html.as_bytes().iter().enumerate().skip(at) {
        let ends_a_name = match state {
            In::TagName => is_space(b) || matches!(b, b'/' | b'>'),
            In::Name => is_space(b) || matches!(b, b'/' | b'>' | b'='),
            _ => false,
        };
        if ends_a_name {
            named(&html[name..i]);
        }
        if b == b'>' && !matches!(state, In::Quoted(_)) {
            return Ok(Some(i + 1));
        }
        state = match state {
            In::Quoted(quote) if b == quote => In::BeforeName,
            In::TagName | In::Name | In::Unquoted | In::BeforeName | In::AfterName
                if b == b'/' && !matches!(state, In::Unquoted) =>
            {
                In::BeforeName
            }
            In::TagName | In::Unquoted if is_space(b) => In::BeforeName,
            In::Name if is_space(b) => In::AfterName,
            In::Name | In::AfterName if b == b'=' => In::BeforeValue,
            In::BeforeName | In::AfterName if !is_space(b) => {
                count += 1;
                if count > limit {
                    return Err(SanitizeError::TooManyAttributes);
                }
                name = i;
                In::Name
            }
            In::BeforeValue if matches!(b, b'"' | b'\'') => In::Quoted(b),
            In::BeforeValue if !is_space(b) => In::Unquoted,
            unchanged => unchanged,
        };
    }
    Ok(None)
}

/// The tokenizer's whitespace, with the CR it reads as a line feed.
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ')
}

fn find(html: &str, from: usize, what: &str) -> Option<usize> {
    html[from..].find(what).map(|i| from + i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::SerializableHandle;
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    /// html5ever on its own, fed the document whole, counting what it is given.
    struct Reference {
        builder: TreeBuilder<Handle, Dom>,
        /// Duplicates reported since the last tag.
        duplicates: Cell<u64>,
        /// The most attributes any one tag wrote.
        most: Cell<u64>,
        ended_in_a_tag: Cell<bool>,
        /// The names given that are in the parser's table.
        names: RefCell<BTreeSet<Box<str>>>,
    }

    impl TokenSink for Reference {
        type Handle = Handle;

        fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<Handle> {
            match &token {
                Token::TagToken(tag) => {
                    let written = tag.attrs.len() as u64 + self.duplicates.take();
                    self.most.set(self.most.get().max(written));
                    let names = tag.attrs.iter().map(|a| &a.name.local).chain([&tag.name]);
                    let kept = names.filter(|n| n.is_dynamic()).map(|n| Box::from(&**n));
                    self.names.borrow_mut().extend(kept);
                }
                Token::ParseError(e) if e == "Duplicate attribute" => {
                    self.duplicates.set(self.duplicates.get() + 1);
                }
                Token::ParseError(e) if e.starts_with("Saw EOF in state") => {
                    let tag = ["TagName", "Attribute", "SelfClosing"];
                    self.ended_in_a_tag.set(tag.iter().any(|s| e.contains(s)));
                }
                _ => {}
            }
            self.builder.process_token(token, line_number)
        }

        fn end(&self) {
            self.builder.end();
        }

        fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
            self.builder
                .adjusted_current_node_present_but_not_in_html_namespace()
        }
    }

    fn written(dom: &Dom) -> String {
        let mut out = Vec::new();
        let handle: SerializableHandle = dom.document.clone().into();
        html5ever::serialize(&mut out, &handle, Default::default()).expect("serializes");
        String::from_utf8(out).expect("UTF-8")
    }

    /// Hold `parse` to html5ever at `limit`: the same tree and the same names in the table where
    /// every tag is within it, and a refusal exactly where one is not. Returns whether it was
    /// refused.
    fn agrees(html: &str, limit: u64) -> bool {
        let reference = Tokenizer::new(
            Reference {
                builder: TreeBuilder::new(Dom::default(), ParseOpts::default().tree_builder),
                duplicates: Cell::new(0),
                most: Cell::new(0),
                ended_in_a_tag: Cell::new(false),
                names: RefCell::default(),
            },
            TokenizerOpts::default(),
        );
        let queue = BufferQueue::default();
        queue.push_back(StrTendril::from_slice(html));
        while !queue.is_empty() {
            let _ = reference.feed(&queue);
        }
        reference.end();
        let reference = reference.sink;

        let mut feeder = Feeder::new(html);
        match feeder.feed_all(limit) {
            Ok(()) => {
                let counted = feeder.tokenizer.sink.builder.sink.names();
                let given = reference.names.take();
                // The names of a tag the input ends inside are made, and never reported.
                let unreported = reference.ended_in_a_tag.get() && counted.is_superset(&given);
                assert!(counted == given || unreported, "{counted:?} in {html:?}");
                let dom = feeder.finish().expect("within bounds");
                assert!(reference.most.get() <= limit, "missed a tag in {html:?}");
                assert_eq!(
                    written(&dom),
                    written(&reference.builder.sink.finish()),
                    "a different tree from {html:?}"
                );
                false
            }
            Err(e) => {
                assert_eq!(e, SanitizeError::TooManyAttributes);
                // A tag the input ends inside is never reported, so its count is not known.
                assert!(
                    reference.most.get() > limit || reference.ended_in_a_tag.get(),
                    "refused {html:?}"
                );
                true
            }
        }
    }

    #[test]
    fn a_tag_is_counted_wherever_the_tokenizer_finds_one() {
        for html in [
            "<p a b c>",
            "<P A=1 B='2' C=\"3\">",
            "<p a/b/c>",
            "<p/a/b/c/>",
            "<p a='>'b=\">\"c>",
            "<p a=x/y b c>",
            "<p =a==b =c d>",
            "<p a = 1 b\r\n=\r\n2 c>",
            "<p a a a>",
            "<p a\0 \0 c>",
            "<p a=&gt; b=&quot; c>",
            "</p a b c>",
            "<!-- > --><p a b c>",
            "<!--><p a b c>",
            "<!---><p a b c>",
            "<!-- --!><p a b c>",
            "<!doctype html \"><p a b c>",
            "<?x a><p a b c>",
            "</ x><p a b c>",
            "</><p a b c>",
            "<![CDATA[ > ]]><p a b c>",
            "<svg><![CDATA[ > ]]]><p a b c>",
            "<svg><style><p a b c>",
            "<style></style a b c>",
            "<style></b></STYLE/a b c>",
            "<title>&am</title a b c>",
            "<title>&am</title\ra b c>",
            "<textarea><</textarea a b c>",
            "<script><!--<script></script x='</script a b c>",
            "<script><!-- </script a b c>",
            "a < b <p a b c>",
            "<p a b c",
            "<Unknown-Tag Long-Name=1 long-name \0\0\0>",
            "</unknown-tag/=long-name\rcellpadding\nééééé='long-value'>",
            "<title></title long-name Long-Nam\0=x>long-text</title a b c>",
        ] {
            assert!(agrees(html, 2), "accepted {html:?}");
            assert!(!agrees(html, 3), "refused {html:?}");
        }
    }

    #[test]
    fn what_is_not_a_tag_is_not_counted() {
        for html in [
            "<!-- <p a b c> -->",
            "<!-- <p a b c --><p>",
            "<!doctype html <p a b c>",
            "<? <p a b c>",
            "<![CDATA[ <p a b c>",
            "<svg><![CDATA[ > <p a b c> ]]></svg>",
            "<p title='<p a b c>'>",
            "<p title=\"<p a b c>\" b>",
            "<p title=<p/a/b/c>",
            "<style><p a b c></style>",
            "<style></b a b c></style>",
            "<style></stylex a b c></style>",
            "<textarea><p a b c></textarea>",
            "<title><p a b c></title>",
            "<script><!--<script></script a b c>--></script>",
            "<script>if(a<b && c && d){}</script>",
            "<plaintext><p a b c></plaintext a b c>",
            "a < b c d e",
        ] {
            assert!(!agrees(html, 2), "refused {html:?}");
        }
    }

    #[test]
    fn generated_markup_is_read_as_html5ever_reads_it() {
        const PIECES: &[&str] = &[
            "<",
            ">",
            "/",
            "=",
            "\"",
            "'",
            " ",
            "\n",
            "\r",
            "\r\n",
            "\0",
            "-",
            "--",
            "!",
            "?",
            "]",
            "&",
            "&am",
            "&lt",
            "&#60",
            ";",
            "a",
            "b",
            "é",
            "a=1 ",
            "LongName",
            "long\0r ",
            "b='",
            "c=\"",
            "<!--",
            "-->",
            "--!>",
            "<!",
            "<!doctype ",
            "<![CDATA[",
            "]]>",
            "<p ",
            "</p",
            "</p ",
            "<a href=x>",
            "<svg>",
            "</svg>",
            "<math>",
            "<mi>",
            "<table>",
            "<td>",
            "<select>",
            "<template>",
            "<body ",
            "<pre>",
            "<style>",
            "</style",
            "</style ",
            "<title>",
            "</title>",
            "</title ",
            "<textarea>",
            "</textarea ",
            "<script>",
            "<script",
            "</script",
            "</script>",
            "</script ",
            "<noscript>",
            "<iframe>",
            "</iframe ",
            "<plaintext>",
            "<meta charset=x>",
        ];
        // A fixed sequence, so a failure is the same failure on every run.
        let mut seed: u64 = 0x5eed_0425;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let (mut refused, mut accepted) = (0, 0);
        for _ in 0..20_000 {
            let html: String = (0..=below(24))
                .map(|_| PIECES[below(PIECES.len())])
                .collect();
            if agrees(&html, below(4) as u64) {
                refused += 1;
            } else {
                accepted += 1;
            }
        }
        // Both outcomes were reached often enough to mean something.
        assert!(refused > 2_000 && accepted > 2_000, "{refused} {accepted}");
    }

    #[test]
    fn the_corpus_and_the_vectors_build_the_tree_they_did() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures");
        let read = |path: &std::path::Path| std::fs::read_to_string(path).expect("a fixture");
        let mut messages = 0;
        for entry in std::fs::read_dir(format!("{fixtures}/messages")).expect("the corpus") {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|e| e == "html") {
                assert!(
                    !agrees(&read(&path), L8_ATTRS_PER_ELEMENT),
                    "refused {path:?}"
                );
                messages += 1;
            }
        }
        assert!(messages > 0, "no message was read");
        for line in read(format!("{fixtures}/mxss/vectors.txt").as_ref()).lines() {
            assert!(!agrees(line, L8_ATTRS_PER_ELEMENT), "refused {line:?}");
        }
    }

    #[test]
    fn a_tree_past_a_bound_is_refused_before_the_rest_is_parsed() {
        // Each took seconds at this size, or did not finish. What is fed is counted rather
        // than timed: it is the same however much follows.
        const SIZE: usize = 400 * 1024;
        let repeated = |unit: &str| unit.repeat(SIZE / unit.len());
        let numbered = |before: &str| -> String {
            (0..SIZE / 14)
                .map(|i| format!("{before}<b id={i}>"))
                .collect()
        };
        for (html, most) in [
            (repeated("<div>"), 3_000),
            (repeated("<a><div>"), 5_000),
            (repeated("<b><div></b>"), 7_000),
            (repeated("<ul><li>"), 3_000),
            (repeated("<blockquote>"), 7_000),
            (numbered(""), 6_000),
            (format!("{}{}", repeated("<span>"), repeated("</i>")), 4_000),
            (numbered("<p>"), 8_000),
            // What the policy drops is parsed like anything else.
            (format!("<svg>{}", repeated("<g>")), 2_000),
            (repeated("<template>"), 3_000),
        ] {
            let (fed, refusal) = fed_before_refusal(&html);
            assert_eq!(refusal, SanitizeError::TooDeep, "{}", &html[..40]);
            assert!(fed <= most, "{fed} bytes of {}", &html[..40]);
        }
    }

    #[test]
    fn attributes_gathered_past_the_bound_stop_the_parse() {
        for tag in ["html", "body"] {
            let html: String = (0..20_000).map(|i| format!("<{tag} a{i}>")).collect();
            let (fed, refusal) = fed_before_refusal(&html);
            assert_eq!(refusal, SanitizeError::TooManyAttributes, "{tag}");
            assert!(fed < 3_000, "{fed} bytes of {tag}");
        }
    }

    #[test]
    fn copied_formatting_stops_at_the_node_and_attribute_bounds() {
        // A few kilobytes each, building millions of nodes or gigabytes of attributes. At a
        // refusal the tree holds at most one more copy of the open formatting than it may.
        let open: String = (0..400).map(|i| format!("<b id={i}>")).collect();
        let (fed, refusal) = fed_before_refusal(&format!("<p>{open}{}", "<p>x".repeat(5_000)));
        assert_eq!(refusal, SanitizeError::TooManyNodes);
        assert!(fed < 8_000, "{fed}");

        let many: String = (0..L8_ATTRS_PER_ELEMENT)
            .map(|i| format!(" a{i}"))
            .collect();
        let (fed, refusal) = fed_before_refusal(&format!("<p><b{many}>{}", "<p>x".repeat(80_000)));
        assert_eq!(refusal, SanitizeError::TooManyAttributes);
        assert!(fed < 20_000, "{fed}");

        // The value is shared in the tree and written out once for each copy.
        let long = "x".repeat(100_000);
        let html = format!("<p><b title={long}>{}", "<p>x".repeat(10_000));
        let (fed, refusal) = fed_before_refusal(&html);
        assert_eq!(refusal, SanitizeError::TooManyAttributes);
        assert!(fed < 103_000, "{fed}");
    }

    #[test]
    fn where_a_piece_ends_changes_nothing() {
        // Whatever the end of the first piece falls inside or beside.
        for unit in [
            "\r\n",
            "日本",
            "&notin;",
            "&#x1F600;",
            "\0 ",
            " \u{feff}",
            "<b title='a&amp;b'>",
            "</p >",
            "<!-- - -->",
            "<![CDATA[]]>",
            "<style></b></style>",
        ] {
            for before in ["", "<pre>", "<table>", "<svg>", "<frameset>", "<textarea>"] {
                let short = PIECE - before.len() - unit.len();
                for text in ["x", " "] {
                    for start in short..=PIECE - before.len() {
                        let html = format!("{before}{}{unit}y {unit}", text.repeat(start));
                        assert!(!agrees(&html, 1), "refused {unit:?} at {start}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_the_documents_own_byte_order_mark_is_dropped() {
        let dom = parse("\u{feff}<p>\u{feff}a</p>\u{feff}<p>b</p>", 0).expect("within bounds");
        let out = written(&dom);
        assert!(out.contains("<body><p>\u{feff}a</p>\u{feff}<p>"), "{out:?}");
    }
}
