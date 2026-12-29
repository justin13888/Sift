//! The page: what a sender gave `html` and `body`, and whether it can be shown (D-157).
//!
//! `html` and `body` are the parser's own scaffolding, and the walk takes them out. Two things
//! they say are about all the text beneath them, and are kept. One is its direction and language
//! (NFR-50), on a `div`. The other is the page's colours, on a real `body`: the body view loads
//! the output inside a `body` of its own, and HTML gives that one the attributes of this.
//!
//! A ground is worth keeping only with the text colours that were chosen for it. Those can be on
//! a class, or in a stylesheet that has to be dropped, and then a dark page under text that is
//! black again would be unreadable where it was not before. So [`Evidence`] notes any colour a
//! pass could not keep, and where there is one no ground is kept that the sanitizer used not to.

use super::colours::{Filtered, GROUND, Ground, INK, join, may_hold_colour};
use super::style::filter_style;
use super::{Mode, State};
use crate::allowlist;
use crate::css::{Brackets, Lexer};
use crate::dom::{Handle, Node, NodeData};
use cssparser::Token;
use html5ever::{Attribute, LocalName, QualName, ns};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

/// Whether the output has every colour that the sender gave, so far as the sanitizer can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// It has. `has_ground` is whether one of them is a background for the page itself, whatever
    /// the screen or the system.
    Whole { has_ground: bool },
    /// It has not, so what is behind the sender's text may not be what they chose it for.
    Partial,
}

/// What one pass learnt about the sender's colours.
#[derive(Debug, Default)]
pub(super) struct Evidence {
    /// A colour the sender gave is not in the output.
    lost: bool,
    /// The page asked for an image, which it does not get.
    has_image: bool,
    /// The message asks for the engine's own dark colours, which it does not get, and has rules for
    /// a dark system. Each is right without the other.
    has_dark_scheme: bool,
    has_dark_rules: bool,
    /// `body` has an opaque ground of its own, from an attribute.
    own_ground: bool,
    /// A stylesheet gives the page an opaque ground, always or under some condition.
    sheet_ground: bool,
    conditional_ground: bool,
    /// An ink of `body`'s was left out for want of a ground.
    left_ink_out: bool,
    /// Which colours `body` got from the `style` of `html`, and which a stylesheet may give it.
    from_html: [bool; 2],
    from_sheets: [bool; 2],
    /// The names that rules with a colour ask for and no element keeps, and those that elements
    /// had: `.class`, `#id` and `[attribute`.
    asked: HashSet<String>,
    had: HashSet<String>,
}

impl Evidence {
    /// Note that a colour of the sender's is lost.
    pub(super) const fn lose(&mut self) {
        self.lost = true;
    }

    /// Note the condition of a group of rules.
    pub(super) fn note_condition(&mut self, prelude: &str) {
        self.has_dark_rules |= crate::transform_input_declares_dark_mode_in(prelude);
    }

    /// What the whole pass comes to: the page, and whether its text colours were chosen for an
    /// image that it does not get.
    pub(super) fn verdict(&self) -> (Page, bool) {
        let has_ground = self.own_ground || self.sheet_ground;
        let lost = self.lost
            || (self.has_image && !has_ground)
            || (self.has_dark_scheme && self.has_dark_rules)
            || (self.left_ink_out && (self.sheet_ground || self.conditional_ground))
            || std::iter::zip(self.from_html, self.from_sheets).any(|(html, sheet)| html && sheet)
            || !self.asked.is_disjoint(&self.had);
        let page = if lost {
            Page::Partial
        } else {
            Page::Whole { has_ground }
        };
        let on_image = self.has_image && !has_ground && !self.conditional_ground;
        (page, on_image)
    }

    /// Note the names an element has and does not keep.
    fn note_names(&mut self, tag: &str, attrs: &[Attribute]) {
        let is_page = matches!(tag, "html" | "body");
        for attr in attrs {
            let name = attr.name.local.to_ascii_lowercase();
            let mut had = |name: String| {
                self.had.insert(name);
            };
            match &*name {
                "class" => attr
                    .value
                    .split_ascii_whitespace()
                    .for_each(|class| had(format!(".{}", class.to_ascii_lowercase()))),
                "id" => had(format!("#{}", attr.value.to_ascii_lowercase())),
                _ => {}
            }
            if is_page || !allowlist::attribute_allowed(tag, &name) {
                self.had.insert(format!("[{name}"));
            }
        }
    }

    /// Note the colours of a stylesheet's rule: what its selectors are, whether a condition is
    /// around it, and what became of its declarations.
    pub(super) fn note_rule(&mut self, selectors: &Selectors, is_conditional: bool, of: &Filtered) {
        self.has_dark_scheme |= of.has_dark_scheme;
        let is_keyed = !selectors.names.is_empty();
        self.asked.extend(selectors.names.iter().cloned());
        if selectors.may_be_body {
            self.from_sheets[INK] |= of.sets[INK];
            self.from_sheets[GROUND] |= of.sets[GROUND];
        }
        if selectors.is_page {
            let is_always = selectors.is_only_page && !is_conditional;
            if is_always && of.ground == Ground::Opaque {
                self.sheet_ground = true;
            } else if of.ground != Ground::None {
                self.conditional_ground = true;
            }
            self.has_image |= of.shows_less();
            self.lost |= of.has_lost_colour;
        } else if !is_keyed {
            self.note_inline(of);
        }
    }

    /// Note the colours of an element's own style.
    pub(super) fn note_inline(&mut self, of: &Filtered) {
        self.lost |= of.has_lost_colour || of.shows_less();
    }

    /// Note what an element has that says something of colour and is not kept.
    fn note_attributes(&mut self, tag: &str, attrs: &[Attribute]) {
        self.note_names(tag, attrs);
        let has = |name: &str| {
            attrs
                .iter()
                .any(|a| &*a.name.local == name && !a.value.is_empty())
        };
        // What is `body`'s is for `colours` to say.
        if tag == "body" {
            return;
        }
        let keeps_ground = allowlist::attribute_allowed(tag, "bgcolor");
        self.lost |= match tag {
            "col" | "colgroup" | "marquee" => has("bgcolor") || has("background"),
            _ => keeps_ground && has("background") && !has("bgcolor"),
        };
        // A sheet that is not for the screen is read as one that is.
        self.lost |= tag == "style"
            && attrs.iter().any(|a| {
                let media = a.value.trim();
                &*a.name.local == "media"
                    && !["", "all", "screen"]
                        .iter()
                        .any(|kept| media.eq_ignore_ascii_case(kept))
            });
    }
}

/// Note what an element says of colour besides its style, before any of it is dropped.
pub(super) fn note_element(tag: &str, attrs: &[Attribute], state: &RefCell<State>) {
    let state = &mut *state.borrow_mut();
    if state.mode == Mode::Whole {
        state.evidence.note_attributes(tag, attrs);
    }
}

/// Note an element that goes while its text stays.
pub(super) fn note_unwrapped(attrs: &[Attribute], state: &RefCell<State>) {
    let has_colour = attrs
        .iter()
        .any(|a| &*a.name.local == "style" && may_hold_colour(&a.value));
    if has_colour {
        state.borrow_mut().evidence.lose();
    }
}

/// Note a `meta` that asks for the engine's own dark colours.
pub(super) fn note_meta(attrs: &[Attribute], state: &RefCell<State>) {
    let is = |wanted: &str, holds: &str| {
        attrs
            .iter()
            .any(|a| &*a.name.local == wanted && a.value.to_ascii_lowercase().contains(holds))
    };
    if is("name", "color-scheme") && is("content", "dark") {
        state.borrow_mut().evidence.has_dark_scheme = true;
    }
}

/// Put everything that is in `node` inside `wrapper`, and that in `node`.
pub(super) fn put_inside(node: &Handle, wrapper: &Handle) {
    let children = std::mem::take(&mut *node.children.borrow_mut());
    for child in &children {
        child.parent.set(Some(Rc::downgrade(wrapper)));
    }
    *wrapper.children.borrow_mut() = children;
    wrapper.parent.set(Some(Rc::downgrade(node)));
    node.children.borrow_mut().push(Rc::clone(wrapper));
}

/// What a rule's selectors say about which elements it can match.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Selectors {
    /// The classes, identifiers and attributes they name, as [`Evidence`] has them.
    names: Vec<String>,
    /// Whether one of them is for `html` or `body`.
    pub(super) is_page: bool,
    /// Whether one of them is `html`, `body` or `:root` and no more.
    is_only_page: bool,
    /// Whether one of them could match `body`.
    may_be_body: bool,
}

impl Selectors {
    /// Read the prelude of a rule. This need not follow a selector closely: what is mistaken for
    /// something of the page's costs the sender's page and nothing else.
    pub(super) fn read(prelude: &str) -> Self {
        let mut out = Self::default();
        let mut open = Brackets::default();
        // The first two tokens of the compound being read, how many it has, and how many
        // compounds this selector has.
        let mut compound: (Vec<Token<'_>>, usize) = Default::default();
        let mut compounds = 1;
        let mut is_after_gap = false;
        let mut before: Option<Token<'_>> = None;
        for lexeme in Lexer::new(prelude) {
            let token = lexeme.token;
            if matches!(token, Token::Comment(_)) {
                continue;
            }
            match (&before, &token) {
                (Some(Token::Delim('.')), Token::Ident(name)) => {
                    out.names.push(format!(".{}", name.to_ascii_lowercase()));
                }
                (_, Token::Hash(name) | Token::IDHash(name)) => {
                    out.names.push(format!("#{}", name.to_ascii_lowercase()));
                }
                (Some(Token::SquareBracketBlock), Token::Ident(name)) => {
                    out.names.push(format!("[{}", name.to_ascii_lowercase()));
                }
                _ => {}
            }
            if open.is_empty() {
                match token {
                    Token::Comma => {
                        out.end_selector(&compound, compounds);
                        compound = Default::default();
                        compounds = 1;
                        is_after_gap = false;
                    }
                    Token::WhiteSpace(_) | Token::Delim('>' | '+' | '~') => {
                        is_after_gap = compound.1 > 0;
                    }
                    ref token => {
                        if std::mem::take(&mut is_after_gap) {
                            compound = Default::default();
                            compounds += 1;
                        }
                        if compound.1 < 2 {
                            compound.0.push(token.clone());
                        }
                        compound.1 += 1;
                    }
                }
            }
            open.track(&token);
            before = Some(token);
        }
        out.end_selector(&compound, compounds);
        out
    }

    fn end_selector(&mut self, (first, length): &(Vec<Token<'_>>, usize), compounds: usize) {
        let is = |token: Option<&Token<'_>>, wanted: &str| {
            matches!(token,
            Some(Token::Ident(name)) if name.eq_ignore_ascii_case(wanted))
        };
        let is_root = matches!(first.first(), Some(Token::Colon)) && is(first.get(1), "root");
        let is_body = is(first.first(), "body");
        let is_page = is_root || is_body || is(first.first(), "html");
        self.is_page |= is_page;
        self.is_only_page |= is_page && compounds == 1 && *length == if is_root { 2 } else { 1 };
        // A compound that names no element and nothing an element loses could be any.
        let is_any = match first.first() {
            Some(Token::Ident(_) | Token::Hash(_) | Token::IDHash(_)) | None => false,
            Some(Token::Delim('.')) => false,
            Some(_) => !is_root,
        };
        self.may_be_body |= is_body || is_any;
    }
}

/// The attributes `body` keeps of its own and of `html`'s. Empty where it has none, and always
/// in [`Mode::Partial`].
pub(super) fn colours(
    body: &Handle,
    attrs: &RefCell<Vec<Attribute>>,
    state: &RefCell<State>,
) -> Vec<Attribute> {
    if state.borrow().mode != Mode::Whole {
        return Vec::new();
    }
    let state = &mut *state.borrow_mut();
    let attrs = attrs.borrow();
    let own = |name: &str| {
        let attr = attrs.iter().find(|a| &*a.name.local == name)?;
        (!attr.value.trim().is_empty()).then(|| attr.value.to_string())
    };
    let style = |value: Option<String>| {
        let filtered = filter_style(value.as_deref().unwrap_or_default(), Mode::Whole);
        filtered.colours_alone()
    };
    let style_of_body = style(own("style"));
    let style_of_html = style(attribute_of_html(body, "style"));

    // Every name but `transparent` is some colour to HTML.
    let bgcolor = own("bgcolor").filter(|c| !c.trim().eq_ignore_ascii_case("transparent"));
    let ground = if bgcolor.is_some() {
        Ground::Opaque
    } else {
        style_of_body.ground
    };
    state.evidence.has_dark_scheme |=
        style_of_body.has_dark_scheme || style_of_html.has_dark_scheme;
    let has_own = [
        own("text").is_some() || style_of_body.sets[INK],
        bgcolor.is_some() || style_of_body.sets[GROUND],
    ];

    let mut declarations = style_of_body.kept.clone();
    for (property, value) in &style_of_html.kept {
        let place = if property == "color" { INK } else { GROUND };
        if !has_own[place] {
            state.evidence.from_html[place] = true;
            declarations.push((property.clone(), value.clone()));
        }
    }
    let ground = if has_own[GROUND] {
        // What `html` has shows through a ground that is not opaque, and is not kept.
        state.evidence.lost |= style_of_html.sets[GROUND] && ground < Ground::Opaque;
        ground
    } else {
        style_of_html.ground
    };
    let is_opaque = ground == Ground::Opaque;
    state.evidence.own_ground = is_opaque;
    state.evidence.has_image |= !is_opaque
        && (own("background").is_some() || style_of_body.has_image || style_of_html.has_image);
    state.evidence.lost |= style_of_body.has_lost_colour || style_of_html.has_lost_colour;
    state.removals.extend(style_of_body.dropped);
    state.removals.extend(style_of_html.dropped);

    let mut kept = Vec::new();
    let mut keep = |name: &str, value: String| {
        kept.push(Attribute {
            name: QualName::new(None, ns!(), LocalName::from(name)),
            value: value.into(),
        });
    };
    if let Some(bgcolor) = bgcolor {
        keep("bgcolor", bgcolor);
    }
    // Text with no ground of its sender's beside it is text for one that nobody knows.
    let has_ground = ground != Ground::None || state.evidence.sheet_ground;
    for name in ["text", "link"] {
        if let Some(value) = own(name) {
            if has_ground {
                keep(name, value);
            } else {
                state.evidence.left_ink_out = true;
            }
        }
    }
    if !declarations.is_empty() {
        keep("style", join(&declarations));
    }
    kept
}

/// An attribute of the `html` that `body` is in.
fn attribute_of_html(body: &Handle, wanted: &str) -> Option<String> {
    let weak = body.parent.take();
    let parent = weak.as_ref().and_then(std::rc::Weak::upgrade);
    body.parent.set(weak);
    match &parent?.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "html" => {
            let attrs = attrs.borrow();
            let attr = attrs.iter().find(|a| &*a.name.local == wanted)?;
            Some(attr.value.to_string())
        }
        _ => None,
    }
}

/// The `div` that holds what the page says of the direction and the language of its text.
///
/// The value in effect at the body is the body's own where it declares one — even an empty
/// one, which the HTML specification reads as "unknown language" or "no direction" and which
/// overrides the root's — and the `html` element's otherwise.
///
/// `None` where neither element declares either, so a message with nothing to carry is
/// serialized exactly as it was before this existed. I6 holds either way: a second pass sees
/// the `div` as sender content, keeps it and its two attributes under the global allowlist, and
/// stamps it with the same handle because it is still the first element in document order.
pub(super) fn direction_and_language(
    body: &Handle,
    attrs: &RefCell<Vec<Attribute>>,
) -> Option<Handle> {
    let of_body = |name: &str| {
        let attrs = attrs.borrow();
        let attr = attrs.iter().find(|a| &*a.name.local == name)?;
        Some(attr.value.to_string())
    };
    let carried: Vec<Attribute> = ["dir", "lang"]
        .into_iter()
        .filter_map(|name| {
            let value = of_body(name).or_else(|| attribute_of_html(body, name))?;
            Some(Attribute {
                name: QualName::new(None, ns!(), LocalName::from(name)),
                value: value.into(),
            })
        })
        .collect();
    if carried.is_empty() {
        return None;
    }
    Some(Node::new(NodeData::Element {
        name: QualName::new(None, ns!(html), LocalName::from("div")),
        attrs: RefCell::new(carried),
        template_contents: RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    }))
}

#[cfg(test)]
mod tests;
