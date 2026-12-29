//! The page: what a sender gave `html` and `body` (D-157).
//!
//! `html` and `body` are the parser's own scaffolding, and the walk takes them out. Two things
//! they say are about all the text beneath them, and are kept. One is its direction and language
//! (NFR-50), on a `div`. The other is the page's colours, on a real `body`: the body view loads
//! the output inside a `body` of its own, and HTML gives that one the attributes of this.
//!
//! Whether a message can be shown with them is not asked here. It turns on what all of its colours
//! come to, and whoever shows it has [`super::sanitize_without_page`] where the answer is no.

use super::colours::{Filtered, join};
use super::style::filter_style;
use super::{Mode, State};
use crate::dom::{Handle, Node, NodeData};
use html5ever::{Attribute, LocalName, QualName, ns};
use std::cell::RefCell;
use std::rc::Rc;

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
    let style = |value: Option<String>| -> Filtered {
        filter_style(value.as_deref().unwrap_or_default(), Mode::Whole).colours_alone()
    };
    let style_of_body = style(own("style"));
    let style_of_html = style(attribute_of_html(body, "style"));

    // Every name but `transparent` is some colour to HTML.
    let bgcolor = own("bgcolor").filter(|c| !c.trim().eq_ignore_ascii_case("transparent"));
    let text = own("text");
    let mut declarations = style_of_body.kept.clone();
    for (property, value) in style_of_html.kept {
        // There is no `html` in the output, and `body` is where its colours show.
        let is_given = match &*property {
            "color" => text.is_some() || style_of_body.sets("color"),
            _ => bgcolor.is_some() || style_of_body.sets("background-color"),
        };
        if !is_given {
            declarations.push((property, value));
        }
    }
    state.removals.extend(style_of_body.dropped);
    state.removals.extend(style_of_html.dropped);

    let style = (!declarations.is_empty()).then(|| join(&declarations));
    let kept: Vec<Attribute> = [
        ("bgcolor", bgcolor),
        ("text", text),
        ("link", own("link")),
        ("style", style),
    ]
    .into_iter()
    .filter_map(|(name, value)| {
        Some(Attribute {
            name: QualName::new(None, ns!(), LocalName::from(name)),
            value: value?.into(),
        })
    })
    .collect();
    state.has_new_colours |= !kept.is_empty();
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
