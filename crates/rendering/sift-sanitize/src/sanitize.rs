//! The policy pass.

use crate::allowlist;
use crate::dom::{Handle, Node, NodeData, SerializableHandle};
use html5ever::serialize;
use html5ever::tendril::StrTendril;
use sift_foundation::limits::{L6_DOM_DEPTH, L8_ATTRS_PER_ELEMENT, L35_SANITIZE_PASSES};
use std::cell::RefCell;
use std::rc::Rc;

mod style;
mod tags;

use style::{filter_style, filter_style_element};

/// Why a document was refused.
///
/// Every variant **rejects the message to FR-9's raw source view**. None truncates: a
/// document cut mid-tree is one whose structure the sender chose by choosing where the cap
/// fell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SanitizeError {
    /// L-6.
    TooDeep,
    /// L-7 — "the cap NFR-41's 30 ms budget is actually a function of".
    TooManyNodes,
    /// L-8, on a tag as written or on an element of the tree; or L-53, on the tree as a whole.
    TooManyAttributes,
    /// L-35. I8 could not be established: after [`STABILITY_PASSES`] passes the output still
    /// reparsed into a different document. Refused rather than rendered, because the tree the
    /// engine would build is then one the policy never inspected.
    Unstable,
}

/// How many policy passes [`sanitize`] may make before it refuses a document whose output
/// will not settle — L-35, from the limits register like every other bound this pass
/// enforces.
///
/// A document that settles costs two passes; one that never does costs this many and is
/// refused.
pub const STABILITY_PASSES: usize = L35_SANITIZE_PASSES as usize;

/// One rewritten fetching position.
///
/// Recorded so that FR-33 item 5 can show "every candidate URL, its verdict, the matching
/// rule, the first-party determination" — and so the broker has something to resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchingPosition {
    /// The index the internal-scheme address carries. View-independent by construction:
    /// D-28's capability token is minted per *document*, and stage 5 binds these to it.
    pub index: usize,
    /// Where it appeared — the element and attribute, for the debug view.
    pub element: String,
    pub attribute: String,
    /// The address as the sender wrote it. **Never fetched from here**; it exists so the
    /// broker can decide and the debug view can show what was asked for.
    pub original: String,
    /// The fetching element's own `width` and `height`, as the sender declared them — FR-29's
    /// tracking-pixel dimensions. `None` where the attribute is absent or does not begin with
    /// a non-negative integer, so an unparseable value is never read as small.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The element's `style` and `alt` as the sender wrote them, before `filter_style` saw
    /// the style: a declaration that hides the element is evidence whether or not the
    /// filtered sheet keeps it. Bounded as every attribute value is, by the input's own size.
    pub style: Option<String>,
    pub alt: Option<String>,
}

/// The leading non-negative integer of a dimension attribute — `"1"`, `" 1px"` and `"1.5"`
/// all declare one, as the HTML dimension parser reads them. A value that overflows is
/// absent rather than clamped: an enormous declaration is not a pixel.
fn dimension(value: &str) -> Option<u32> {
    let value = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let end = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

/// The result of the pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanitized {
    pub html: String,
    /// Every fetching position, in document order. **Including ones a filter rule would
    /// condemn** — I2 is asserted over this output, and a condemned URL left unrewritten
    /// would falsify it while every blocking test still passed.
    pub positions: Vec<FetchingPosition>,
    /// Navigation targets, which are *not* fetching positions: a link is followed only on
    /// an explicit confirmation, and never in place.
    pub links: Vec<String>,
    /// What was removed, and under which rule. FR-33 item 4 requires "a rule identifier next
    /// to every removal".
    pub removals: Vec<Removal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub rule: &'static str,
    pub what: String,
}

/// The internal scheme addresses are rewritten to — D-28.
///
/// Registered with the web engine and nowhere else. It carries an index rather than a
/// content hash or a message identifier: a hash would be a stable global identifier and
/// therefore a correlation channel between messages, and a message-and-part identifier is
/// guessable and stable across views, so revoking it would mean nothing.
fn internal_address(index: usize) -> String {
    format!("{}:/{index}", sift_foundation::identifiers::INTERNAL_SCHEME)
}

/// Sanitize a document.
///
/// # I8 by construction
///
/// The output is a **fixed point** of the policy pass: sanitizing it again changes nothing,
/// so the tree the engine builds from it is the tree the policy inspected. A single pass does
/// not guarantee that. The tree builder produces trees no markup reparses into — foster
/// parenting nests an anchor inside an anchor, a formatting element's adoption places a
/// heading inside a heading — and the policy's own unwrapping moves children into parents they
/// were never parsed beside. Each of those serializes to bytes the engine builds a
/// *different* document from, which is the mutation-XSS primitive I8 exists to close. NFR-40's
/// fuzzing found them faster than they could be enumerated, so rather than chase each shape,
/// the pass runs again over its own output until the output stops changing, and a document
/// that has not settled within [`STABILITY_PASSES`] is refused.
///
/// A later pass sees the earlier pass's internal addresses in place of the sender's; the
/// positions it reports are mapped back to the addresses the sender wrote, and the removals of
/// every pass are kept, so the result describes the message rather than the previous pass.
///
/// # Errors
///
/// On any bound in the limits register, or when the output will not settle, so the message
/// degrades to the raw view.
pub fn sanitize(html: &str) -> Result<Sanitized, SanitizeError> {
    let mut out = pass(html)?;
    for _ in 1..STABILITY_PASSES {
        let again = pass(&out.html)?;
        if again.html == out.html {
            return Ok(out);
        }
        out = settle(again, out);
    }
    Err(SanitizeError::Unstable)
}

/// Carry what the earlier pass knew into the later pass's result.
fn settle(mut later: Sanitized, earlier: Sanitized) -> Sanitized {
    let prefix = format!("{}:/", sift_foundation::identifiers::INTERNAL_SCHEME);
    for position in &mut later.positions {
        let sender = position
            .original
            .strip_prefix(&prefix)
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| earlier.positions.get(i));
        if let Some(sender) = sender {
            position.original.clone_from(&sender.original);
        }
    }
    let mut removals = earlier.removals;
    removals.append(&mut later.removals);
    later.removals = removals;
    later
}

/// One policy pass: parse, walk, serialize.
fn pass(html: &str) -> Result<Sanitized, SanitizeError> {
    // I10: the tree builder consumes bytes under the HTML encoding rules and yields UTF-8
    // regardless of what the document declared, including where declarations contradict.
    // I7: a tag over L-8 is refused before it is tokenized, not once it is in the tree, and a
    // tree over any of its own bounds while it is built, not once it is finished.
    let dom = tags::parse(html, L8_ATTRS_PER_ELEMENT)?;

    let state = RefCell::new(State {
        positions: Vec::new(),
        links: Vec::new(),
        removals: Vec::new(),
        elements: 0,
    });

    walk(&dom.document, 0, false, &state)?;
    drop_leading_whitespace(&dom.document);
    restore_leading_newlines(&dom.document);

    let mut serialized = Vec::new();
    let handle: SerializableHandle = dom.document.clone().into();
    // Serialization failure would mean the tree contains something unrepresentable, which
    // after the walk it cannot. Treated as an empty document rather than a panic, because
    // NFR-19 admits no crash on any input.
    let _ = serialize(
        &mut serialized,
        &handle,
        serialize::SerializeOpts::default(),
    );

    let state = state.into_inner();
    Ok(Sanitized {
        // I10: valid UTF-8 out, for any input bytes and any declared charset.
        html: String::from_utf8_lossy(&serialized).into_owned(),
        positions: state.positions,
        links: state.links,
        removals: state.removals,
    })
}

struct State {
    positions: Vec<FetchingPosition>,
    links: Vec<String>,
    removals: Vec<Removal>,
    /// How many elements have been kept, which is the next one's handle.
    elements: usize,
}

/// `in_anchor` is whether a kept `a` encloses `node` — the one piece of ancestry the policy
/// needs, for [`classify`]'s nested-anchor rule.
fn walk(
    node: &Handle,
    depth: u64,
    in_anchor: bool,
    state: &RefCell<State>,
) -> Result<(), SanitizeError> {
    // The parse has already held the tree to this. It is asked again because this descends once
    // per level, and running out of stack would end the process (NFR-19).
    if depth > L6_DOM_DEPTH {
        return Err(SanitizeError::TooDeep);
    }

    // Comments are dropped entirely. This is what strips legacy word-processor conditional
    // content, which parses as a comment — asserted directly as a regression vector rather
    // than left as an inference, because the dark transform's input contract depends on it.
    let children: Vec<Handle> = node.children.borrow().clone();
    let mut keep: Vec<Handle> = Vec::new();

    for child in children {
        let verdict = classify(&child, in_anchor, state);
        match verdict {
            Verdict::Drop => {}
            Verdict::Unwrap => {
                // The element goes; its children stay. Used where the element itself is
                // forbidden but the text inside it is the user's mail — I9 permits removal
                // and forbids invention, and discarding readable text is closer to
                // invention of an empty message than removal is.
                walk(&child, depth + 1, in_anchor, state)?;

                // `mem::take` rather than `clone`: the discarded element keeps no second
                // reference to what moved out of it. The previous DOM's release emptied the
                // children of every node it walked, alive or not, and an unwrapped element
                // cloned from here silently emptied its descendants. Sift's own DOM releases
                // only what it last owns (`crate::dom`), so the take is no longer what keeps
                // the text; it stays because a tree with one owner per node is the one that
                // cannot reintroduce the defect.
                let grandchildren: Vec<Handle> = core::mem::take(&mut child.children.borrow_mut());
                for g in grandchildren {
                    g.parent.set(Some(Rc::downgrade(node)));
                    keep.push(g);
                }
            }
            Verdict::Keep => {
                let anchor = in_anchor || is_element(&child, "a");
                walk(&child, depth + 1, anchor, state)?;
                keep.push(child);
            }
            Verdict::Replace(wrapper) => {
                // The element goes and a node the pass built stands in its place, holding
                // its children. Taken rather than cloned for the same reason as above: the
                // discarded element must hold nothing when it is released.
                let grandchildren: Vec<Handle> = core::mem::take(&mut child.children.borrow_mut());
                for g in &grandchildren {
                    g.parent.set(Some(Rc::downgrade(&wrapper)));
                }
                *wrapper.children.borrow_mut() = grandchildren;
                walk(&wrapper, depth + 1, in_anchor, state)?;
                wrapper.parent.set(Some(Rc::downgrade(node)));
                keep.push(wrapper);
            }
        }
    }

    *node.children.borrow_mut() = keep;
    Ok(())
}

/// I6 and I8 over the scaffolding the walk unwrapped.
///
/// Unwrapping `html`, `head` and `body` flattens their children into one list, which
/// carries the whitespace text that sat between head elements and before the body's first
/// child. On the way back in, the tree builder **discards** whitespace before the document's
/// first element and moves a leading `<style>`, with the whitespace after it, into a head it
/// creates — so a second pass sees a different tree and writes different bytes. Every real
/// message with a `<head>` did this; the fidelity corpus is what showed it.
///
/// So whitespace-only text is dropped from the leading run of the top-level list that holds
/// nothing but stylesheets and whitespace — exactly the run a reparse places in the head.
/// Whitespace there is never rendered, so I9 loses nothing a reader sees.
///
/// "Whitespace" is the HTML parser's — tab, LF, FF, CR and space — not Unicode's. A
/// no-break space or an ideographic space is text to the tree builder: a reparse puts it in
/// the body and the engine renders it, so a node holding one is content and stays.
///
/// The same holds for the whitespace **prefix** of the first text that is content. The tree
/// builder discards whitespace before the document's first element whatever follows it, so
/// the leading tab of `"\t<"` is gone on a reparse even though the node is not whitespace
/// alone. The first pass keeps it only when something invisible preceded it — a NUL, which
/// the builder ignores in the body but which still moved it past the point where whitespace
/// is discarded — and the two passes then write different bytes (found by NFR-40's fuzzing).
/// A leading run of whitespace at the start of the body is collapsed by layout and never
/// rendered, so trimming it loses nothing I9 protects.
///
/// The run is measured before anything is taken out of it, and then taken out in one go: the
/// sender chooses how many whitespace nodes it holds, and taking each one out on its own
/// moves every child behind it each time (NFR-41).
fn drop_leading_whitespace(document: &Handle) {
    let mut children = document.children.borrow_mut();
    let mut run = 0;
    for child in children.iter() {
        match &child.data {
            NodeData::Text { contents } => {
                let mut text = contents.borrow_mut();
                let content = text.trim_start_matches(is_html_whitespace_char).len();
                let prefix = text.len() - content;
                if content > 0 {
                    if prefix > 0 {
                        // Whole characters, all of them one byte, so the cut is on a boundary.
                        *text = StrTendril::from_slice(&text[prefix..]);
                    }
                    break;
                }
            }
            NodeData::Element { name, .. } if name.local.eq_str_ignore_ascii_case("style") => {}
            _ => break,
        }
        run += 1;
    }
    remove_text_before(&mut children, run);
}

/// Remove the text among the first `end` children, moving each child that stays once.
fn remove_text_before(children: &mut Vec<Handle>, end: usize) {
    #[cfg(test)]
    cost::CHILDREN_MOVED.with(|moved| moved.set(moved.get() + children.len()));
    let mut index = 0;
    children.retain(|child| {
        index += 1;
        index > end || !matches!(child.data, NodeData::Text { .. })
    });
}

/// I8 and I9 over the newline the tree builder eats.
///
/// The tree builder drops a single LF straight after the start tag of `pre`, `listing` and
/// `textarea`, and the HTML serialization algorithm writes one back where the element's text
/// begins with LF; the serializer this crate uses does not. Without it every pass loses one
/// leading line of preformatted text — a blank line the reader sees — and a `pre` opening on
/// more newlines than L-35 allows passes never settles (found by NFR-40's fuzzing). So the
/// LF is written back into the tree before it is serialized, where a reparse removes it again.
fn restore_leading_newlines(node: &Handle) {
    let children = node.children.borrow();
    if let NodeData::Element { name, .. } = &node.data
        && name.ns == html5ever::ns!(html)
        && matches!(&*name.local, "pre" | "listing" | "textarea")
        && let Some(first) = children.first()
        && let NodeData::Text { contents } = &first.data
    {
        let mut text = contents.borrow_mut();
        if text.starts_with('\n') {
            let mut restored = StrTendril::from_slice("\n");
            restored.push_tendril(&text);
            *text = restored;
        }
    }
    for child in children.iter() {
        restore_leading_newlines(child);
    }
}

/// The tree builder's whitespace: tab, LF, FF, CR and space.
fn is_html_whitespace_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

enum Verdict {
    Keep,
    Drop,
    Unwrap,
    /// Replace the element with this one, which takes over its children.
    Replace(Handle),
}

fn is_element(node: &Handle, tag: &str) -> bool {
    matches!(&node.data, NodeData::Element { name, .. } if name.local.eq_str_ignore_ascii_case(tag))
}

fn classify(node: &Handle, in_anchor: bool, state: &RefCell<State>) -> Verdict {
    match &node.data {
        NodeData::Text { .. } => Verdict::Keep,
        // I4: no document control. A comment additionally carries the legacy conditional
        // markup the dark transform must never meet.
        NodeData::Comment { .. }
        | NodeData::Doctype { .. }
        | NodeData::ProcessingInstruction { .. } => {
            state.borrow_mut().removals.push(Removal {
                rule: "I4 no document control",
                what: "comment, doctype or processing instruction".to_owned(),
            });
            Verdict::Drop
        }
        NodeData::Document => Verdict::Keep,
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.to_string().to_ascii_lowercase();

            // `html`, `head` and `body` are the tree builder's own scaffolding rather than
            // sender content: unwrap them so their children survive.
            //
            // Except for what they say about the text beneath them. NFR-50: a message that
            // declares its direction or language only on the root — `<html dir="rtl"
            // lang="he">`, `<body dir="auto">` — is otherwise read in the wrong order and
            // shaped with whatever font the platform picks for an untagged run. So the body
            // is replaced by a `div` carrying the `dir` and `lang` in effect at the body, and
            // no other scaffolding attribute.
            if tag == "body"
                && let Some(wrapper) = root_direction_and_language(node, attrs)
            {
                if let NodeData::Element { attrs, .. } = &wrapper.data {
                    filter_attributes("div", attrs, state);
                    stamp("div", attrs, state);
                }
                return Verdict::Replace(wrapper);
            }
            if matches!(tag.as_str(), "html" | "head" | "body") {
                return Verdict::Unwrap;
            }

            if let Some(rule) = forbidden_outright(&tag) {
                state.borrow_mut().removals.push(Removal {
                    rule,
                    what: format!("<{tag}>"),
                });
                return Verdict::Drop;
            }

            if !allowlist::element_allowed(&tag) {
                state.borrow_mut().removals.push(Removal {
                    rule: "not on the element allowlist",
                    what: format!("<{tag}>"),
                });
                // Unwrap rather than drop: the text inside an unknown element is still the
                // user's mail.
                return Verdict::Unwrap;
            }

            // I8: an anchor inside an anchor has no markup that reparses into it. The tree
            // builder can produce one — foster parenting moves an `a` out of a table and into
            // the `a` enclosing that table — but the serialized `<a><a>` meets the adoption
            // agency on the way back in, which closes the outer anchor and yields a different
            // tree (found by NFR-40's fuzzing, from `<a><table><a>`). The inner one is
            // unwrapped: its text stays, and a click on it follows the enclosing link, which
            // is what the reader already saw it inside.
            if tag == "a" && in_anchor {
                state.borrow_mut().removals.push(Removal {
                    rule: "I8 no anchor inside an anchor",
                    what: "<a>".to_owned(),
                });
                return Verdict::Unwrap;
            }

            filter_attributes(&tag, attrs, state);
            stamp(&tag, attrs, state);
            if tag == "style" {
                return filter_style_element(node, state);
            }
            Verdict::Keep
        }
    }
}

/// The `div` that stands in for `body` when the root declares a direction or a language.
///
/// The value in effect at the body is the body's own where it declares one — even an empty
/// one, which the HTML specification reads as "unknown language" or "no direction" and which
/// overrides the root's — and the `html` element's otherwise. Only `dir` and `lang` are
/// read: every other attribute on the scaffolding is still discarded.
///
/// `None` where neither element declares either, so a message with nothing to carry is
/// serialized exactly as it was before this existed. I6 holds either way: a second pass sees
/// the `div` as sender content under a bare body, keeps it and its two attributes under the
/// global allowlist, and stamps it with the same handle because it is still the first
/// element in document order.
fn root_direction_and_language(
    body: &Handle,
    body_attrs: &RefCell<Vec<html5ever::Attribute>>,
) -> Option<Handle> {
    let parent = {
        let weak = body.parent.take();
        let strong = weak.as_ref().and_then(std::rc::Weak::upgrade);
        body.parent.set(weak);
        strong
    };
    let read = |attrs: &RefCell<Vec<html5ever::Attribute>>, name: &str| -> Option<String> {
        attrs
            .borrow()
            .iter()
            .find(|a| a.name.local.eq_str_ignore_ascii_case(name))
            .map(|a| a.value.to_string())
    };
    let from_root = |name: &str| -> Option<String> {
        let parent = parent.as_ref()?;
        match &parent.data {
            NodeData::Element {
                name: tag, attrs, ..
            } if tag.local.eq_str_ignore_ascii_case("html") => read(attrs, name),
            _ => None,
        }
    };

    let carried: Vec<html5ever::Attribute> = ["dir", "lang"]
        .into_iter()
        .filter_map(|name| {
            let value = read(body_attrs, name).or_else(|| from_root(name))?;
            Some(html5ever::Attribute {
                name: html5ever::QualName::new(
                    None,
                    html5ever::ns!(),
                    html5ever::LocalName::from(name),
                ),
                value: value.into(),
            })
        })
        .collect();
    if carried.is_empty() {
        return None;
    }
    Some(Node::new(NodeData::Element {
        name: html5ever::QualName::new(
            None,
            html5ever::ns!(html),
            html5ever::LocalName::from("div"),
        ),
        attrs: RefCell::new(carried),
        template_contents: RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    }))
}

/// Elements removed with their contents, because their contents are not text a reader wants.
fn forbidden_outright(tag: &str) -> Option<&'static str> {
    Some(match tag {
        // I1: no script element, and no script embedded via foreign content. `svg` and
        // `math` switch the tree builder into foreign content, where the parsing rules
        // differ and script can re-enter — which is exactly the ground mutation XSS is
        // found on.
        "script" | "noscript" | "svg" | "math" | "template" => "I1 no script",
        // I3: no frames, plugins, or forms.
        "iframe" | "frame" | "frameset" | "object" | "embed" | "applet" | "form" | "input"
        | "button" | "select" | "option" | "optgroup" | "textarea" | "label" | "fieldset"
        | "legend" | "datalist" | "output" | "progress" | "meter" => {
            "I3 no frames, plugins, or forms"
        }
        // I4: no document control. A `base` rewrites every relative URL in the document, a
        // `meta http-equiv` can navigate, a `link` fetches, and a `title` is chrome the
        // sender does not own.
        //
        // **`style` is deliberately not in this list**, and its absence is the fix for a
        // defect rather than a relaxation. I4 names four elements and a stylesheet is not
        // one of them; dropping `<style>` outright left D-27's cascade — selector matching,
        // specificity, media queries, inheritance — with nothing to resolve, and made L-9's
        // "across all stylesheets" a bound on a set that was always empty. It is kept, and
        // then rebuilt declaration by declaration in `filter_stylesheet`.
        "base" | "meta" | "link" | "title" => "I4 no document control",
        // Media elements carry fetching positions and playback surfaces neither the
        // allowlist nor the broker is built for.
        "audio" | "video" | "track" | "canvas" | "map" | "area" | "portal" => {
            "not on the element allowlist"
        }
        _ => return None,
    })
}

fn filter_attributes(
    tag: &str,
    attrs: &RefCell<Vec<html5ever::Attribute>>,
    state: &RefCell<State>,
) {
    let mut attrs = attrs.borrow_mut();

    // FR-29's heuristics read the fetching element's declared size, style and alt, which may
    // stand before or after its fetching attribute — so they are read off the whole element,
    // and only for an element that has a fetching position.
    let declared = |wanted: &str| {
        attrs
            .iter()
            .find(|a| str::eq_ignore_ascii_case(&a.name.local, wanted))
            .map(|a| a.value.to_string())
    };

    let mut kept: Vec<html5ever::Attribute> = Vec::new();
    for attr in attrs.iter() {
        let name = attr.name.local.to_string().to_ascii_lowercase();
        let value = attr.value.to_string();

        // I1: no event-handler attribute, in any position. Checked before the allowlist so
        // that an `on*` attribute can never be admitted by a future allowlist edit.
        if name.starts_with("on") {
            state.borrow_mut().removals.push(Removal {
                rule: "I1 no script",
                what: format!("{tag}@{name}"),
            });
            continue;
        }

        if !allowlist::attribute_allowed(tag, &name) {
            state.borrow_mut().removals.push(Removal {
                rule: "not on the attribute allowlist",
                what: format!("{tag}@{name}"),
            });
            continue;
        }

        let rewritten = if allowlist::is_fetching_attribute(&name) {
            // I2. **Every** fetching position is rewritten, including one a filter rule
            // would condemn — the verdict is the broker's at request time, because FR-8's
            // allowlist and the network tier change without the message changing.
            let mut s = state.borrow_mut();
            let index = s.positions.len();
            s.positions.push(FetchingPosition {
                index,
                element: tag.to_owned(),
                attribute: name.clone(),
                original: value.clone(),
                width: declared("width").as_deref().and_then(dimension),
                height: declared("height").as_deref().and_then(dimension),
                style: declared("style"),
                alt: declared("alt"),
            });
            internal_address(index)
        } else if name == "href" {
            match navigation_scheme(&value) {
                Some(_) => {
                    state.borrow_mut().links.push(value.clone());
                    value.clone()
                }
                None => {
                    // I1: no script-bearing URL scheme **in any position**.
                    state.borrow_mut().removals.push(Removal {
                        rule: "I1 no script",
                        what: format!("{tag}@href with a refused scheme"),
                    });
                    continue;
                }
            }
        } else if name == "style" {
            let (filtered, dropped) = filter_style(&value);
            for d in dropped {
                state.borrow_mut().removals.push(d);
            }
            if filtered.is_empty() {
                continue;
            }
            filtered
        } else {
            value.clone()
        };

        let mut a = attr.clone();
        a.value = rewritten.into();
        kept.push(a);
    }
    *attrs = kept;
}

/// Give every kept element the handle the rest of the pipeline addresses it by.
///
/// Stage 6's transform produces per-element overrides and stage 7 has to attach them to
/// something. A selector guessed from the element's tag and classes would apply to elements
/// the transform never examined, which is how a dark mode ends up inverting half a document
/// — so the handle is assigned here, once, in the pass that decides which elements exist at
/// all.
///
/// FR-33 item 4 wants the same handle for a different reason: "a rule identifier next to
/// every removal" is only useful if a reader can find the element it happened to.
///
/// It is an attribute rather than visible text, so I9 is untouched — that invariant forbids
/// *introducing visible text*, and an attribute is neither. I6 is untouched because a second
/// pass over the same tree assigns the same indices; a value the sender wrote is overwritten
/// rather than kept, which is what makes that true.
fn stamp(tag: &str, attrs: &RefCell<Vec<html5ever::Attribute>>, state: &RefCell<State>) {
    // A stylesheet is not addressable and carries no appearance of its own.
    if tag == "style" {
        return;
    }
    let index = {
        let mut s = state.borrow_mut();
        s.elements += 1;
        s.elements - 1
    };
    let mut attrs = attrs.borrow_mut();
    attrs.retain(|a| a.name.local.to_string() != ELEMENT_HANDLE);
    attrs.push(html5ever::Attribute {
        name: html5ever::QualName::new(
            None,
            html5ever::ns!(),
            html5ever::LocalName::from(ELEMENT_HANDLE),
        ),
        value: index.to_string().into(),
    });
}

/// The attribute every kept element carries, naming its index in document order.
pub const ELEMENT_HANDLE: &str = "data-sift-element";

/// The scheme of a navigation target, if it is one Sift will show.
fn navigation_scheme(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_ascii_lowercase();
    // A relative URL has no scheme and cannot execute. It is resolved against a document
    // with no base — I4 removes `<base>` precisely so a sender cannot supply one — so it
    // resolves to nothing and is answered as unavailable rather than fetched.
    if !lowered.contains(':') {
        return Some("relative");
    }
    allowlist::NAVIGATION_SCHEMES
        .iter()
        .find(|s| lowered.starts_with(&format!("{s}:")))
        .copied()
}

/// I8 — parse stability. `P(W(S(x)))` is DOM-isomorphic to `S(x)`.
///
/// Mutation XSS lives in exactly this round trip: a document that serializes to markup which
/// **reparses into a different tree** is one where the attacker chose the difference. A
/// sanitizer satisfying I1 through I7 and failing this is exploitable.
///
/// # Errors
/// Propagates any bound the second pass exceeds.
pub fn check_parse_stability(html: &str) -> Result<bool, SanitizeError> {
    let once = sanitize(html)?;
    let twice = sanitize(&once.html)?;
    Ok(once.html == twice.html)
}

#[cfg(test)]
mod cost;

#[cfg(test)]
mod invariants;

#[cfg(test)]
mod declared {
    use super::*;

    #[test]
    fn a_fetching_position_carries_its_elements_declared_size_style_and_alt() {
        // The size and style stand on either side of the fetching attribute.
        let out = sanitize(
            "<img width=\" 1px\" src=\"https://t.test/p.gif\" height=\"1\" \
             style=\"display: none\" alt=\"\"><img src=\"https://t.test/q.gif\" width=\"wide\">",
        )
        .expect("within bounds");
        let (pixel, other) = (&out.positions[0], &out.positions[1]);
        assert_eq!((pixel.width, pixel.height), (Some(1), Some(1)));
        assert_eq!(pixel.style.as_deref(), Some("display: none"));
        assert_eq!(pixel.alt.as_deref(), Some(""));
        assert_eq!(
            (other.width, other.height),
            (None, None),
            "unparseable is absent"
        );
        assert_eq!((other.style.as_deref(), other.alt.as_deref()), (None, None));
    }

    #[test]
    fn a_dimension_is_its_leading_integer_and_an_overflow_is_absent() {
        assert_eq!(dimension("600"), Some(600));
        assert_eq!(dimension("1.5"), Some(1));
        assert_eq!(dimension("-1"), None);
        assert_eq!(dimension("99999999999"), None);
    }
}
