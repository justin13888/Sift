//! L-57: what the tree builder's own lists cost, counted as it uses them.
//!
//! The builder keeps two lists, the open elements and the formatting that is still in effect,
//! and searches one or both for most tags. A search reads nothing the message grows by, so
//! no limit on its size, depth or nodes bounds how many there are.
//!
//! Each look at an entry asks the sink for the element's name or whether it is a given one,
//! so [`Dom`] counts nearly all of the work exactly, by counting those questions. Two things
//! the builder does without asking are added here:
//!
//! - **It compares tags.** A formatting tag is compared with each entry of the list by name,
//!   and a start tag with each of the same name by every attribute, sorted for the purpose.
//! - **It steps over markers.** The list holds one for each cell, caption or embedded object,
//!   and they are never shown to the sink.

use html5ever::interface::tree_builder::Tracer;
use html5ever::tokenizer::{Tag, TagKind};
use html5ever::tree_builder::TreeBuilder;
use html5ever::{Attribute, QualName, ns};
use std::cell::Cell;

use super::{Dom, Handle, NodeData};

/// The markers that may be in the builder's list of formatting.
///
/// Ordinarily each belongs to an element that is still open, so L-6 bounds them and they are
/// not worth counting. But closing an element removes one marker only, whatever it held, so an
/// unclosed `object` in a cell leaves one behind for good. The builder does not say when, so
/// once an element that can do that is seen, every marker ever made counts as still there.
#[derive(Default)]
pub(super) struct Markers {
    made: Cell<u64>,
    can_stay: Cell<bool>,
}

impl Dom {
    /// The steps so far.
    #[cfg(test)]
    pub(crate) fn steps(&self) -> u64 {
        self.steps.get()
    }

    /// Count steps towards L-57. Whoever feeds the builder asks for the verdict.
    pub(super) fn took(&self, steps: u64) {
        self.steps.set(self.steps.get().saturating_add(steps));
    }

    /// Count the marker an element called `name` brings, and what the builder's searches for
    /// the element itself will cost in markers.
    pub(super) fn count_markers(&self, name: &QualName) {
        let markers = &self.markers;
        if name.ns == ns!(html) {
            let stays = matches!(&*name.local, "applet" | "marquee" | "object" | "template");
            if stays {
                markers.can_stay.set(true);
            }
            if stays || matches!(&*name.local, "caption" | "td" | "th") {
                markers.made.set(markers.made.get() + 1);
            }
        }
        self.pass_markers();
    }

    /// Count one search past every marker that may be in the list.
    fn pass_markers(&self) {
        if self.markers.can_stay.get() {
            self.took(self.markers.made.get());
        }
    }
}

/// Count what `tag` is about to cost the builder in comparisons with its list of formatting.
///
/// The builder shows its lists only together, so an entry whose element is also open is
/// counted twice, and an open element of another kind as an entry of another name.
pub(crate) fn count_formatting(builder: &TreeBuilder<Handle, Dom>, tag: &Tag) {
    if !matches!(
        &*tag.name,
        "a" | "b"
            | "big"
            | "code"
            | "em"
            | "font"
            | "i"
            | "nobr"
            | "s"
            | "small"
            | "strike"
            | "strong"
            | "tt"
            | "u"
    ) {
        return;
    }
    builder.sink.pass_markers();
    builder.trace_handles(&Entries {
        dom: &builder.sink,
        tag,
        own: (tag.kind == TagKind::StartTag).then(|| comparing(&tag.attrs)),
    });
}

/// The steps one side of a comparison between two tags' attributes is worth.
///
/// Both sides are copied, sorted and then compared by value. The weights are measured against
/// one look at an open element and rounded up, so a step here takes no longer than one there.
fn comparing(attrs: &[Attribute]) -> u64 {
    let count = attrs.len() as u64;
    let bytes: usize = attrs.iter().map(|a| a.value.len()).sum();
    8 + 8 * count * u64::from((count + 1).ilog2()) + bytes as u64 / 128
}

/// What the builder shows of its lists, as entries to compare a tag with.
struct Entries<'a> {
    dom: &'a Dom,
    tag: &'a Tag,
    /// The start tag's own side of each comparison. An end tag compares names alone.
    own: Option<u64>,
}

impl Tracer for Entries<'_> {
    type Handle = Handle;

    fn trace_handle(&self, entry: &Handle) {
        self.dom.took(1);
        if let Some(own) = self.own
            && let NodeData::Element { name, attrs, .. } = &entry.data
            && name.local == self.tag.name
        {
            self.dom.took(own + comparing(&attrs.borrow()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{generated_units, parse};
    use super::*;
    use crate::sanitize::SanitizeError;
    use sift_foundation::limits::L57_TREE_STEPS;

    #[test]
    fn the_bound_admits_exactly_its_own_number() {
        let dom = Dom::default();
        dom.took(L57_TREE_STEPS);
        assert_eq!(dom.within_bounds(), Ok(()));
        dom.took(1);
        assert_eq!(dom.within_bounds(), Err(SanitizeError::TooMuchWork));
        // Past what the counter can hold is still past the bound.
        dom.took(u64::MAX);
        assert_eq!(dom.within_bounds(), Err(SanitizeError::TooMuchWork));
    }

    #[test]
    fn every_marker_is_counted_once_one_can_stay() {
        let made = |html: &str| {
            let dom = parse(html);
            (dom.markers.made.get(), dom.markers.can_stay.get())
        };
        let cells = "<table><caption>c</caption><td>x</td><th>y</th></table>";
        assert_eq!(made(cells), (3, false));
        for name in ["applet", "marquee", "object", "template"] {
            assert_eq!(made(&format!("{cells}<{name}>")), (4, true), "{name}");
        }
        // Foreign elements of the same names bring none.
        assert_eq!(made("<svg><object><td>"), (0, false));
    }

    #[test]
    fn the_same_document_takes_the_same_steps_every_time() {
        for unit in generated_units(200) {
            let html = unit.repeat(20);
            assert_eq!(parse(&html).steps(), parse(&html).steps(), "{unit}");
        }
    }
}
