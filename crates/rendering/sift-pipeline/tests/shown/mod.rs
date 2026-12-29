//! What the body view shows a finished page in, resolved from the page itself.

use sift_css::cascade::{Stylesheet, Viewport, resolve};
use sift_css::colour::Rgb;
use sift_css::selector::Element;
use sift_css::work::Budget;
use sift_pipeline::Rendered;
use sift_sanitize::document;

/// An element of the finished page as an engine sees it, its `id` included.
struct Shown<'a>(&'a document::Element);

impl Element for Shown<'_> {
    fn tag(&self) -> &str {
        &self.0.tag
    }
    fn id(&self) -> Option<&str> {
        self.0.id.as_deref()
    }
    fn classes(&self) -> &[String] {
        &self.0.classes
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.0.attribute(name)
    }
    fn parent(&self) -> Option<usize> {
        self.0.parent
    }
}

const WHITE: Rgb = Rgb {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

/// The text and the ground that the finished page shows each of its elements in, in document
/// order, with `html`, `head` and `style` left out. Both are opaque: a translucent colour is
/// mixed over what is beneath it, and under everything is white. `None` for text that is fully
/// transparent.
///
/// Sift's cascade knows no layers. But all that a layer does here is put Sift's `!important`
/// above every `!important` of the sender's sheets, so those are read as ordinary ones, and one
/// in a `style` attribute still outranks everything.
pub(crate) fn shown(out: &Rendered) -> Vec<(Option<Rgb>, Rgb)> {
    let page = document::read(&out.html);
    let mut css = String::new();
    // One line for each `<style>`.
    for sheet in page.stylesheet.lines() {
        match sheet.split_once("@layer sift{") {
            Some((before, rules)) => {
                css.push_str(before);
                css.push_str(rules.strip_suffix('}').expect("the layer ends the sheet"));
            }
            None => css.push_str(&sheet.replace("!important", "")),
        }
    }
    let nodes: Vec<Shown<'_>> = page.elements.iter().map(Shown).collect();
    let inline: Vec<_> = page
        .elements
        .iter()
        .map(|e| e.inline_style.clone())
        .collect();
    let budget = &mut Budget::default();
    let sheet = Stylesheet::parse(&css, Viewport::default(), budget).expect("small");
    let styles = resolve(&sheet, &inline, &nodes, budget).expect("small");

    let mut grounds: Vec<Rgb> = Vec::new();
    let mut pairs = Vec::new();
    for (element, style) in std::iter::zip(&page.elements, &styles) {
        let behind = element.parent.map_or(WHITE, |parent| grounds[parent]);
        let ground = style.colour("background-color");
        let ground = ground.map_or(behind, |own| own.over(behind));
        grounds.push(ground);
        if !matches!(element.tag.as_str(), "html" | "head" | "style") {
            let ink = style
                .colour("color")
                .expect("an ink the page or the sender gave");
            pairs.push(((ink.a > 0.0).then(|| ink.over(ground)), ground));
        }
    }
    pairs
}
