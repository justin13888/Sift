//! The tree the sanitizer's policy walks, and the sink `html5ever` builds it through.
//!
//! D-26 makes the tree builder a dependency and the policy Sift's. The tree between them was
//! `markup5ever_rcdom`, a crate its upstream publishes for its own tests and calls
//! unsupported; it pinned the sanitizer to the `html5ever` line it was cut for, which is how
//! a parser panic fixed upstream stayed reachable here (NFR-19). This is the same shape —
//! reference-counted nodes, weak parent pointers, children in order — owned here, so the
//! tree builder can be taken at the version that carries its fixes.
//!
//! Four departures from that crate, each on purpose:
//!
//! - **No panics on a broken promise.** The tree-sink interface allows an implementation to
//!   panic where the builder calls it on the wrong kind of node. This one degrades instead —
//!   a placeholder name, a detached fragment, a no-op — because NFR-19 admits no crash on any
//!   input, whatever the builder's own guarantees.
//! - **No error log.** Parse errors are not collected. Nothing read them, and a list that
//!   grows by one entry per error is an allocation the sender controls.
//! - **Release does not empty survivors.** Dropping a node is iterative so a deep tree does
//!   not exhaust the stack, but it descends only into nodes it is the last owner of. A node
//!   still referenced elsewhere keeps its children.
//! - **The bounds are kept while the tree is built** (I7). The builder walks its open elements
//!   for most tags and copies unclosed formatting into every later paragraph, so a tree
//!   measured once it is finished has already cost what the bounds are there to prevent. The
//!   sink measures as it goes and says when to stop; [`Dom::within_bounds`] is the answer.
//!   What the building itself costs is counted with them: see [`work`].
//!
//! `selectedcontent` cloning is left at the interface's no-op default, which is what the
//! previous tree did in practice: its search for the element never matched.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io;
use std::rc::{Rc, Weak};

use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::serialize::TraversalScope::{ChildrenOnly, IncludeNode};
use html5ever::serialize::{Serialize, Serializer, TraversalScope};
use html5ever::tendril::StrTendril;
use html5ever::{Attribute, ExpandedName, LocalName, QualName, ns};
use sift_foundation::limits::{
    L6_DOM_DEPTH, L7_DOM_NODES, L8_ATTRS_PER_ELEMENT, L53_ATTRIBUTE_BYTES, L57_TREE_STEPS,
};

use crate::sanitize::SanitizeError;

/// What a node is.
#[derive(Debug)]
pub(crate) enum NodeData {
    /// The document, or a template's contents.
    Document,
    /// A `DOCTYPE`. Its public and system identifiers are not kept: the serializer writes
    /// the name alone, and nothing else reads them.
    Doctype {
        /// The doctype's name.
        name: StrTendril,
    },
    /// Text.
    Text {
        /// The text, which the builder extends as adjacent runs arrive.
        contents: RefCell<StrTendril>,
    },
    /// A comment.
    Comment {
        /// The comment's text.
        contents: StrTendril,
    },
    /// An element.
    Element {
        /// Its qualified name.
        name: QualName,
        /// Its attributes, in source order.
        attrs: RefCell<Vec<Attribute>>,
        /// A `template`'s contents, which are not its children.
        template_contents: RefCell<Option<Handle>>,
        /// Whether a MathML `annotation-xml` is an HTML integration point.
        mathml_annotation_xml_integration_point: bool,
    },
    /// A processing instruction, which HTML parsing produces only as a bogus comment.
    ProcessingInstruction {
        /// Its target.
        target: StrTendril,
        /// Its data.
        contents: StrTendril,
    },
}

/// One node of the tree.
pub(crate) struct Node {
    /// The parent, held weakly so the tree has no cycles.
    pub(crate) parent: Cell<Option<Weak<Node>>>,
    /// The children, in order.
    pub(crate) children: RefCell<Vec<Handle>>,
    /// How far below the root this is, or more: see [`Dom::place`].
    depth: Cell<u64>,
    /// What the node is.
    pub(crate) data: NodeData,
}

/// A shared reference to a node.
pub(crate) type Handle = Rc<Node>;

impl Node {
    /// A parentless node with no children.
    #[must_use]
    pub(crate) fn new(data: NodeData) -> Handle {
        Rc::new(Self {
            parent: Cell::new(None),
            children: RefCell::new(Vec::new()),
            depth: Cell::new(0),
            data,
        })
    }

    /// The parent, where it is set and still alive.
    fn parent_node(&self) -> Option<Handle> {
        let weak = self.parent.take();
        let parent = weak.as_ref().and_then(Weak::upgrade);
        self.parent.set(weak);
        parent
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // Iterative, so that releasing a deeply nested tree does not recurse once per level.
        // Only a node this walk holds the last reference to is emptied: its children are
        // then released here rather than by its own `drop`. A node referenced elsewhere is
        // left whole, because it is still somebody's tree.
        let mut pending = core::mem::take(self.children.get_mut());
        if let NodeData::Element {
            template_contents, ..
        } = &mut self.data
            && let Some(contents) = template_contents.get_mut().take()
        {
            pending.push(contents);
        }
        while let Some(node) = pending.pop() {
            if Rc::strong_count(&node) == 1 {
                pending.append(&mut node.children.borrow_mut());
                if let NodeData::Element {
                    template_contents, ..
                } = &node.data
                    && let Some(contents) = template_contents.borrow_mut().take()
                {
                    pending.push(contents);
                }
            }
        }
    }
}

impl core::fmt::Debug for Node {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Node")
            .field("data", &self.data)
            .field("children", &self.children.borrow().len())
            .finish()
    }
}

/// Extend `node` with `text` if it is a text node.
fn extend_text(node: &Handle, text: &str) -> bool {
    if let NodeData::Text { contents } = &node.data {
        contents.borrow_mut().push_slice(text);
        true
    } else {
        false
    }
}

/// Measure the depth of `node` by walking up to the root, and correct it and every node on
/// the way. Returns it.
fn measure_depth(node: &Handle) -> u64 {
    let mut path = vec![node.clone()];
    while let Some(parent) = path.last().and_then(|n| n.parent_node()) {
        path.push(parent);
    }
    for (depth, node) in path.iter().rev().enumerate() {
        node.depth.set(depth as u64);
    }
    node.depth.get()
}

/// The tree being built; the result of a parse.
pub(crate) struct Dom {
    /// The document node.
    pub(crate) document: Handle,
    /// What [`TreeSink::elem_name`] answers for a node that is not an element.
    placeholder: QualName,
    /// The attribute names of each element a repeated tag has added to, kept for the length
    /// of the parse so that a repeat costs its own attributes rather than every one gathered
    /// before it: how many times a sender writes `<body>` is the sender's choice.
    ///
    /// Searched in order, because the builder names only the root `html` and its `body`
    /// here, so it holds two entries at most. Neither level is hashed or keyed by an
    /// address: `std`'s hash keys and the allocator's addresses both differ between runs, and
    /// D-120 needs the same input to take the same path in every one. A fixed-key hash would
    /// repeat too, but the sender could then choose names that collide.
    gathered: RefCell<Vec<(Handle, BTreeSet<QualName>)>>,
    /// How many nodes have been made, the document among them. The builder unlinks a node for
    /// good only where a `frameset` replaces the body, so this is the size of the tree too.
    nodes: Cell<u64>,
    /// The bytes every element's attributes come to, as L-53 counts them.
    attribute_bytes: Cell<u64>,
    /// The steps the parser has taken, as L-57 counts them: see [`work`].
    steps: Cell<u64>,
    /// The different names written so far that the parser keeps in its table: see [`work`].
    /// Ordered rather than hashed for the reason `gathered` is.
    names: RefCell<BTreeSet<Box<str>>>,
    /// The markers that may be in the builder's list of formatting: see [`work`].
    markers: work::Markers,
    /// The first bound the tree passed. Nothing is measured after it.
    passed: Cell<Option<SanitizeError>>,
    /// How many names [`Dom::name_of`] has read.
    #[cfg(test)]
    names_read: Cell<usize>,
    /// The most children [`Dom::index_in`] has compared to find one.
    #[cfg(test)]
    farthest: Cell<usize>,
}

impl Default for Dom {
    fn default() -> Self {
        Self {
            document: Node::new(NodeData::Document),
            placeholder: QualName::new(None, ns!(), LocalName::from("")),
            gathered: RefCell::new(Vec::new()),
            nodes: Cell::new(1),
            attribute_bytes: Cell::new(0),
            steps: Cell::new(0),
            names: RefCell::new(BTreeSet::new()),
            markers: work::Markers::default(),
            passed: Cell::new(None),
            #[cfg(test)]
            names_read: Cell::new(0),
            #[cfg(test)]
            farthest: Cell::new(0),
        }
    }
}

impl Dom {
    /// Whether the tree has stayed within L-6, L-7, L-8, L-53 and L-57 so far.
    ///
    /// The builder has no way to stop, so whoever feeds it asks this between one piece of the
    /// input and the next. One piece can add no more than a copy of each formatting element
    /// still open, which L-6 bounds.
    pub(crate) fn within_bounds(&self) -> Result<(), SanitizeError> {
        if self.steps.get() > L57_TREE_STEPS {
            self.pass_bound(SanitizeError::TooMuchWork);
        }
        self.passed.get().map_or(Ok(()), Err)
    }

    fn pass_bound(&self, bound: SanitizeError) {
        if self.passed.get().is_none() {
            self.passed.set(Some(bound));
        }
    }

    /// Make a node, and count it towards L-7.
    fn node(&self, data: NodeData) -> Handle {
        self.nodes.set(self.nodes.get() + 1);
        if self.nodes.get() > L7_DOM_NODES {
            self.pass_bound(SanitizeError::TooManyNodes);
        }
        Node::new(data)
    }

    fn text_node(&self, text: StrTendril) -> Handle {
        self.node(NodeData::Text {
            contents: RefCell::new(text),
        })
    }

    /// Count attributes an element is about to hold towards L-53.
    fn count_attributes(&self, attrs: &[Attribute]) {
        let bytes: usize = attrs
            .iter()
            .map(|a| size_of::<Attribute>() + a.value.len())
            .sum();
        self.attribute_bytes
            .set(self.attribute_bytes.get() + bytes as u64);
        if self.attribute_bytes.get() > L53_ATTRIBUTE_BYTES {
            self.pass_bound(SanitizeError::TooManyAttributes);
        }
    }

    /// Record that `parent` now holds `child`, and hold what that makes of the depth to L-6.
    ///
    /// A node's recorded depth is always at least one more than its parent's, so it is never
    /// less than the real one and no tree past L-6 is missed. It can be more: moving a block
    /// out of misnested formatting brings everything in it nearer the root, and correcting all
    /// of that on every move would let a sender choose how often it is walked. So the real
    /// depth is measured only where the recorded one says L-6 is passed, and nothing is
    /// refused on the recorded one alone.
    fn place(&self, parent: &Handle, child: &Handle) {
        child.parent.set(Some(Rc::downgrade(parent)));
        if self.passed.get().is_some() {
            return;
        }
        child.depth.set(self.depth_below(parent));

        // The builder also assembles a chain of copied formatting around a block before it
        // attaches the chain, so what is under `child` may have been placed under a node with
        // no depth yet. Only what is now too shallow is visited.
        let mut raised = Vec::new();
        let mut next = Some(child.clone());
        while let Some(node) = next {
            let children = node.children.borrow();
            let contents = match &node.data {
                NodeData::Element {
                    template_contents, ..
                } => template_contents.borrow().clone(),
                _ => None,
            };
            let recorded = node.depth.get();
            self.took(children.len() as u64);
            for below in children.iter().chain(&contents) {
                if below.depth.get() <= recorded {
                    below.depth.set(self.depth_below(&node));
                    raised.push(below.clone());
                }
            }
            next = raised.pop();
        }
    }

    /// The depth of a child of `parent`, which passes L-6 if it really is past it.
    fn depth_below(&self, parent: &Handle) -> u64 {
        let depth = parent.depth.get() + 1;
        if depth <= L6_DOM_DEPTH {
            return depth;
        }
        let depth = measure_depth(parent) + 1;
        self.took(depth);
        if depth > L6_DOM_DEPTH {
            self.pass_bound(SanitizeError::TooDeep);
        }
        depth
    }

    /// The index of `target` among the children of `parent`.
    ///
    /// Searched from the end, because the builder's own rules make every node it asks about
    /// the last child, so the search does not grow with the number of children (NFR-41):
    ///
    /// - **A table, for what is moved in front of it.** It is open, and nothing is added
    ///   behind an open table: what is written inside it goes into it or before it, and an
    ///   end tag cannot reach an element opened outside it.
    /// - **A block, for what misnested formatting moves.** It is open, and so is the element
    ///   around it, which takes nothing more until the block closes.
    /// - **The body, where a `frameset` replaces it.** Comments can follow it, but this
    ///   happens once in a document.
    fn index_in(&self, parent: &Handle, target: &Handle) -> Option<usize> {
        let children = parent.children.borrow();
        let index = children.iter().rposition(|child| Rc::ptr_eq(child, target));
        #[cfg(test)]
        self.farthest.set(
            self.farthest
                .get()
                .max(children.len() - index.unwrap_or_default()),
        );
        index
    }

    /// Detach `target` from its parent, where it has one.
    fn detach(&self, target: &Handle) {
        if let Some(parent) = target.parent_node()
            && let Some(index) = self.index_in(&parent, target)
        {
            parent.children.borrow_mut().remove(index);
        }
        target.parent.set(None);
    }

    /// An attribute's name, for `gathered` to hold or be asked about.
    ///
    /// Tests count the calls, which is how one holds repeated tags to linear work without
    /// reading a clock. Every name `add_attrs_if_missing` reads has to come through here, or
    /// the test cannot see it.
    fn name_of(&self, attr: &Attribute) -> QualName {
        #[cfg(test)]
        self.names_read.set(self.names_read.get() + 1);
        attr.name.clone()
    }
}

impl TreeSink for Dom {
    type Handle = Handle;
    type Output = Self;
    type ElemName<'a>
        = ExpandedName<'a>
    where
        Self: 'a;

    fn finish(self) -> Self {
        // Nothing adds attributes or names after the parse, and the tree's nodes should have the
        // tree as their only owner.
        self.gathered.borrow_mut().clear();
        self.names.borrow_mut().clear();
        self
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Handle {
        self.document.clone()
    }

    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        self.took(1);
        match &target.data {
            NodeData::Element { name, .. } => name.expanded(),
            _ => self.placeholder.expanded(),
        }
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        self.count_attributes(&attrs);
        self.count_markers(&name);
        let contents = flags.template.then(|| self.node(NodeData::Document));
        let element = self.node(NodeData::Element {
            name,
            attrs: RefCell::new(attrs),
            template_contents: RefCell::new(contents.clone()),
            mathml_annotation_xml_integration_point: flags.mathml_annotation_xml_integration_point,
        });
        if let Some(contents) = contents {
            // Not one of its children, but nested in it all the same.
            self.place(&element, &contents);
        }
        element
    }

    fn create_comment(&self, text: StrTendril) -> Handle {
        self.node(NodeData::Comment { contents: text })
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Handle {
        self.node(NodeData::ProcessingInstruction {
            target,
            contents: data,
        })
    }

    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        let child = match child {
            NodeOrText::AppendText(text) => {
                if let Some(last) = parent.children.borrow().last()
                    && extend_text(last, &text)
                {
                    return;
                }
                self.text_node(text)
            }
            NodeOrText::AppendNode(node) => {
                self.detach(&node);
                node
            }
        };
        self.place(parent, &child);
        parent.children.borrow_mut().push(child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        prev_element: &Handle,
        child: NodeOrText<Handle>,
    ) {
        if element.parent_node().is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        self.append(
            &self.document,
            NodeOrText::AppendNode(self.node(NodeData::Doctype { name })),
        );
    }

    fn get_template_contents(&self, target: &Handle) -> Handle {
        if let NodeData::Element {
            template_contents, ..
        } = &target.data
            && let Some(contents) = template_contents.borrow().as_ref()
        {
            return contents.clone();
        }
        // The builder promises a template. Where that fails, what it inserts goes into a
        // fragment nothing holds, rather than into the document or a panic.
        Node::new(NodeData::Document)
    }

    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        self.took(1);
        Rc::ptr_eq(x, y)
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Handle, child: NodeOrText<Handle>) {
        let place = sibling
            .parent_node()
            .and_then(|parent| self.index_in(&parent, sibling).map(|index| (parent, index)));
        let Some((parent, index)) = place else {
            // The builder promises a sibling in the tree. Where it is not, the node is
            // dropped rather than placed somewhere the builder did not ask for.
            return;
        };
        let child = match child {
            NodeOrText::AppendText(text) => {
                if index > 0 && extend_text(&parent.children.borrow()[index - 1], &text) {
                    return;
                }
                self.text_node(text)
            }
            NodeOrText::AppendNode(node) => {
                self.detach(&node);
                node
            }
        };
        // Detaching may have removed an earlier sibling from this same parent, so the
        // sibling's index is read again rather than reused.
        let index = self.index_in(&parent, sibling).unwrap_or(index);
        self.place(&parent, &child);
        parent.children.borrow_mut().insert(index, child);
    }

    fn add_attrs_if_missing(&self, target: &Handle, attrs: Vec<Attribute>) {
        if attrs.is_empty() {
            return;
        }
        let NodeData::Element {
            attrs: existing, ..
        } = &target.data
        else {
            return;
        };
        let mut existing = existing.borrow_mut();
        let mut gathered = self.gathered.borrow_mut();
        let known = gathered
            .iter()
            .position(|(element, _)| Rc::ptr_eq(element, target));
        let index = known.unwrap_or_else(|| {
            let names = existing.iter().map(|a| self.name_of(a)).collect();
            gathered.push((target.clone(), names));
            gathered.len() - 1
        });
        let names = &mut gathered[index].1;
        let before = existing.len();
        existing.extend(attrs.into_iter().filter(|a| names.insert(self.name_of(a))));
        self.count_attributes(&existing[before..]);
        // One tag is held to L-8 before it is tokenized. This is the only place an element
        // gathers attributes from more than one.
        if existing.len() as u64 > L8_ATTRS_PER_ELEMENT {
            self.pass_bound(SanitizeError::TooManyAttributes);
        }
    }

    fn remove_from_parent(&self, target: &Handle) {
        self.detach(target);
    }

    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        if Rc::ptr_eq(node, new_parent) {
            return;
        }
        let moved = core::mem::take(&mut *node.children.borrow_mut());
        self.took(moved.len() as u64);
        for child in &moved {
            if child.depth.get() > new_parent.depth.get() {
                child.parent.set(Some(Rc::downgrade(new_parent)));
            } else {
                self.place(new_parent, child);
            }
        }
        new_parent.children.borrow_mut().extend(moved);
    }

    fn is_mathml_annotation_xml_integration_point(&self, target: &Handle) -> bool {
        matches!(
            target.data,
            NodeData::Element {
                mathml_annotation_xml_integration_point: true,
                ..
            }
        )
    }
}

/// A node the serializer can write.
pub(crate) struct SerializableHandle(Handle);

impl From<Handle> for SerializableHandle {
    fn from(handle: Handle) -> Self {
        Self(handle)
    }
}

enum Step {
    Open(Handle),
    Close(QualName),
}

impl Serialize for SerializableHandle {
    fn serialize<S: Serializer>(
        &self,
        serializer: &mut S,
        scope: TraversalScope,
    ) -> io::Result<()> {
        // An explicit stack rather than recursion, for the same reason as `Drop`.
        let mut stack: Vec<Step> = match scope {
            IncludeNode => vec![Step::Open(self.0.clone())],
            ChildrenOnly(_) => self
                .0
                .children
                .borrow()
                .iter()
                .rev()
                .map(|c| Step::Open(c.clone()))
                .collect(),
        };
        while let Some(step) = stack.pop() {
            let node = match step {
                Step::Close(name) => {
                    serializer.end_elem(name)?;
                    continue;
                }
                Step::Open(node) => node,
            };
            match &node.data {
                NodeData::Element { name, attrs, .. } => {
                    serializer.start_elem(
                        name.clone(),
                        attrs.borrow().iter().map(|a| (&a.name, &a.value[..])),
                    )?;
                    stack.push(Step::Close(name.clone()));
                }
                NodeData::Document => {}
                NodeData::Doctype { name, .. } => serializer.write_doctype(name)?,
                NodeData::Text { contents } => serializer.write_text(&contents.borrow())?,
                NodeData::Comment { contents } => serializer.write_comment(contents)?,
                NodeData::ProcessingInstruction { target, contents } => {
                    serializer.write_processing_instruction(target, contents)?;
                }
            }
            if matches!(node.data, NodeData::Element { .. } | NodeData::Document) {
                stack.extend(
                    node.children
                        .borrow()
                        .iter()
                        .rev()
                        .map(|c| Step::Open(c.clone())),
                );
            }
        }
        Ok(())
    }
}

pub(crate) mod work;

#[cfg(test)]
mod bounds;

#[cfg(test)]
mod tests;
