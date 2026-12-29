//! A small engine to hold the pipeline to, which shares none of Sift's own cascade.
//!
//! It evaluates what Sift does not: a sibling's position, a custom property, and a condition that
//! it is told holds or does not. It knows only what these messages are written in, and panics on a
//! selector it does not.

use sift_css::cascade::legacy_colour;
use sift_css::colour::{Rgb, parse};
use sift_sanitize::document::{self, Document};
use std::collections::HashMap;

/// What a message is opened in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct View {
    /// Whether a condition holds that Sift cannot evaluate.
    pub unknown: bool,
    /// Whether the system is dark.
    pub dark: bool,
}

/// What a message is painted with, in document order.
///
/// Where anything is, is not said: a float, a margin or a height may put any text over any box.
#[derive(Debug)]
pub(crate) struct Painting {
    /// The colour of each element that has text of its own.
    pub inks: Vec<Rgb>,
    /// What each element makes over what is behind it, and what is behind them all. Opaque.
    pub grounds: Vec<Rgb>,
}

const fn grey(level: f64) -> Rgb {
    Rgb {
        r: level,
        g: level,
        b: level,
        a: 1.0,
    }
}

const CLEAR: Rgb = Rgb {
    a: 0.0,
    ..grey(0.0)
};

/// Importance; a `style` attribute; the layer that is Sift's; the names, attributes and types of a
/// selector; and the order.
type Place = (bool, bool, bool, [usize; 3], usize);

struct Rule {
    selector: Selector,
    is_layered: bool,
    declarations: String,
}

/// Compounds from the last to the first, each with whether the one before is its parent.
type Selector = Vec<(Vec<Simple>, bool)>;

#[derive(Debug, PartialEq)]
enum Simple {
    Type(String),
    Class(String),
    Id(String),
    Attribute(String),
    /// By its place among its siblings: the first, and if so the last too.
    First(bool),
    Root,
    Never,
}

/// Read `css` into `rules`, taking in only what is under conditions that hold.
fn read_rules(css: &str, view: View, is_layered: bool, rules: &mut Vec<Rule>) {
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let mut depth = 0;
        let close = rest[open..].find(|c| {
            depth += i32::from(c == '{') - i32::from(c == '}');
            depth == 0
        });
        let close = open + close.expect("a block is closed");
        let (prelude, block) = (rest[..open].trim(), &rest[open + 1..close]);
        rest = &rest[close + 1..];
        if prelude == "@layer sift" {
            read_rules(block, view, true, rules);
        } else if prelude.starts_with('@') {
            let holds = match prelude {
                _ if prelude.contains("prefers-color-scheme") => view.dark,
                _ => view.unknown,
            };
            if holds {
                read_rules(block, view, is_layered, rules);
            }
        } else if !prelude.contains("::") && !prelude.contains(":after") {
            rules.extend(prelude.split(',').map(|selector| Rule {
                selector: read_selector(selector),
                is_layered,
                declarations: block.to_owned(),
            }));
        }
    }
}

fn read_selector(text: &str) -> Selector {
    let mut out: Selector = Vec::new();
    let mut is_child = false;
    for part in text.replace('>', " > ").split_whitespace() {
        if part == ">" {
            is_child = true;
            continue;
        }
        let mut simple = Vec::new();
        let mut start = 0;
        while start < part.len() {
            let after = |c: usize| part[start + c..].find(['.', '#', '[', ':']);
            // An escaped colon is a letter of a name.
            let mut end = after(1).map_or(part.len(), |at| start + 1 + at);
            if part[..end].ends_with('\\') {
                end = part.len();
            }
            let one = &part[start..end];
            simple.push(match one.as_bytes()[0] {
                b'.' => Simple::Class(one[1..].to_owned()),
                b'#' => Simple::Id(one[1..].to_owned()),
                b'[' => Simple::Attribute(one.trim_matches(['[', ']']).to_owned()),
                b':' => match one {
                    ":first-child" | ":nth-child(1)" => Simple::First(false),
                    ":only-child" => Simple::First(true),
                    ":root" => Simple::Root,
                    ":hover" => Simple::Never,
                    _ => panic!("{one}"),
                },
                _ => Simple::Type(one.replace('\\', "").to_ascii_lowercase()),
            });
            start = end;
        }
        out.insert(0, (simple, std::mem::take(&mut is_child)));
    }
    out
}

/// The elements of a document, and where each is among its siblings.
struct Tree {
    document: Document,
    /// How many are before it, and how many are after.
    siblings: Vec<(usize, usize)>,
}

impl Tree {
    fn read(html: &str) -> Self {
        let document = document::read(html);
        let parents: Vec<_> = document.elements.iter().map(|e| e.parent).collect();
        let count =
            |range: &[Option<usize>], parent| range.iter().filter(|p| **p == parent).count();
        let of = |(at, parent): (usize, &Option<usize>)| {
            (
                count(&parents[..at], *parent),
                count(&parents[at + 1..], *parent),
            )
        };
        Self {
            siblings: parents.iter().enumerate().map(of).collect(),
            document,
        }
    }

    fn matches(&self, at: usize, selector: &[(Vec<Simple>, bool)]) -> bool {
        let Some(((simple, is_child), rest)) = selector.split_first() else {
            return true;
        };
        let element = &self.document.elements[at];
        let is_one = simple.iter().all(|one| match one {
            Simple::Type(name) => name == "*" || *name == element.tag,
            Simple::Class(name) => element.classes.contains(name),
            Simple::Id(name) => element.id.as_ref() == Some(name),
            Simple::Attribute(name) => element.attribute(name).is_some(),
            Simple::First(alone) => {
                let (before, after) = self.siblings[at];
                before == 0 && (after == 0 || !alone)
            }
            Simple::Root => element.parent.is_none(),
            Simple::Never => false,
        });
        if !is_one || rest.is_empty() {
            return is_one;
        }
        let mut above = element.parent;
        while let Some(parent) = above {
            if self.matches(parent, rest) {
                return true;
            }
            if *is_child {
                return false;
            }
            above = self.document.elements[parent].parent;
        }
        false
    }
}

fn specificity(selector: &Selector) -> [usize; 3] {
    let mut out = [0; 3];
    for simple in selector.iter().flat_map(|(simple, _)| simple) {
        out[match simple {
            Simple::Id(_) => 0,
            Simple::Type(_) => 2,
            _ => 1,
        }] += 1;
    }
    out
}

/// The colour in a `background`, which is clear where it has none.
fn colour_of(shorthand: &str) -> String {
    let mut parts = shorthand.split_whitespace();
    let colour = parts.rfind(|part| parse(part).is_some());
    colour.unwrap_or("transparent").to_owned()
}

/// What of each element's is won by which declaration, with what it won by.
type Won = HashMap<String, (Place, String)>;

fn declare(won: &mut Won, declarations: &str, place: Place) {
    for declaration in declarations.split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let (value, important) = match value.split_once('!') {
            Some((value, _)) => (value.trim(), true),
            None => (value.trim(), false),
        };
        let place = (important, place.1, place.2, place.3, place.4);
        let (property, value) = match property.trim() {
            "background" => ("background-color", colour_of(value)),
            property => (property, value.to_owned()),
        };
        if won.get(property).is_none_or(|(best, _)| place >= *best) {
            won.insert(property.to_owned(), (place, value));
        }
    }
}

/// What `html` is painted with over white, as `view` shows it.
pub(crate) fn painting(html: &str, view: View) -> Painting {
    let tree = Tree::read(html);
    let mut rules = Vec::new();
    read_rules(&tree.document.stylesheet, view, false, &mut rules);

    let mut customs: Vec<HashMap<String, String>> = Vec::new();
    let mut inks: Vec<Rgb> = Vec::new();
    let mut grounds: Vec<Rgb> = Vec::new();
    let mut canvas = None;
    let mut link = parse("#0000ee").expect("a colour");
    for (at, element) in tree.document.elements.iter().enumerate() {
        let mut won = Won::new();
        for (order, rule) in rules.iter().enumerate() {
            if tree.matches(at, &rule.selector) {
                let place = (
                    false,
                    false,
                    rule.is_layered,
                    specificity(&rule.selector),
                    order + 1,
                );
                declare(&mut won, &rule.declarations, place);
            }
        }
        if let Some(style) = &element.inline_style {
            declare(&mut won, style, (false, true, false, [0; 3], 0));
        }
        let parent = element.parent;
        let mut custom = parent.map(|p| customs[p].clone()).unwrap_or_default();
        for (property, (_, value)) in &won {
            if property.starts_with("--") {
                custom.insert(property.clone(), value.clone());
            }
        }
        let value = |property: &str| -> Option<Rgb> {
            let (_, value) = won.get(property)?;
            let value = match value.strip_prefix("var(") {
                Some(name) => custom.get(name.trim_end_matches(')'))?,
                None => value,
            };
            match &**value {
                "Canvas" => Some(grey(if view.dark { 0.1 } else { 1.0 })),
                "CanvasText" => Some(grey(if view.dark { 1.0 } else { 0.0 })),
                "transparent" => Some(CLEAR),
                value => parse(value),
            }
        };
        let attribute = |name: &str| element.attribute(name).and_then(legacy_colour);
        let tag = &*element.tag;
        if tag == "body" {
            link = attribute("link").unwrap_or(link);
        }
        let hinted = match tag {
            "body" => attribute("text"),
            "font" => attribute("color"),
            "mark" => Some(grey(0.0)),
            "a" => element.attribute("href").map(|_| link),
            _ => None,
        };
        let above = parent.map_or(grey(0.0), |p| inks[p]);
        inks.push(value("color").or(hinted).unwrap_or(above));

        let tables = ["body", "table", "thead", "tbody", "tfoot", "tr", "td", "th"];
        let hinted = attribute("bgcolor").filter(|_| tables.contains(&tag));
        let own = value("background-color").or(hinted).unwrap_or(CLEAR);
        // The page around `body` is `html`'s ground, or `body`'s where that has none.
        if matches!(tag, "html" | "body") && own.a > 0.0 {
            canvas.get_or_insert(own.over(grey(1.0)));
        }
        let behind = parent.map_or(grey(1.0), |p| grounds[p]);
        grounds.push(own.over(behind));
        customs.push(custom);
    }

    // The parser moves a stylesheet, and nothing of these is seen. `html`'s ground is the first.
    let is_seen = |tag: &str| !matches!(tag, "html" | "head" | "style");
    let mut out = Painting {
        inks: Vec::new(),
        grounds: vec![canvas.unwrap_or(grey(1.0))],
    };
    for (at, element) in tree.document.elements.iter().enumerate() {
        if is_seen(&element.tag) {
            out.grounds.push(grounds[at]);
            if element.has_text {
                out.inks.push(inks[at]);
            }
        }
    }
    out
}
