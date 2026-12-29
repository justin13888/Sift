//! What the filter kept of a run of declarations, the colour of a `background` among them (D-157).

use super::Removal;
use super::background::{Shorthand, read};

/// Why a declaration that fetches is not kept.
pub(super) const FETCHES: &str = "I2 no implicit egress — CSS fetching position";

/// What the filter made of a run of declarations.
#[derive(Debug, Default)]
pub(super) struct Filtered {
    /// The property and the value of each that is kept, in order.
    pub(super) kept: Vec<(String, String)>,
    pub(super) dropped: Vec<Removal>,
    /// Whether one of them was a `background`, which is a colour that was not always kept.
    pub(super) has_new_colour: bool,
}

impl Filtered {
    /// Take in a declaration that is kept as it is.
    pub(super) fn keep(&mut self, property: String, value: &str) {
        self.kept.push((property, value.to_owned()));
    }

    /// Take in a declaration that is refused under `rule`.
    pub(super) fn refuse(&mut self, property: String, rule: &'static str) {
        self.dropped.push(Removal {
            rule,
            what: property,
        });
    }

    /// Take in a `background`, of which only the colour is kept, and under its own name.
    /// `refusal` is what a colour is refused for.
    pub(super) fn translate(
        &mut self,
        property: String,
        value: &str,
        refusal: impl Fn(&str) -> Option<&'static str>,
    ) {
        let Shorthand::Colour {
            colour,
            important,
            has_image,
        } = read(value)
        else {
            return self.refuse(property, FETCHES);
        };
        if let Some(rule) = refusal(colour) {
            return self.refuse(property, rule);
        }
        if has_image {
            self.refuse(property, FETCHES);
        }
        self.has_new_colour = true;
        let mark = if important { " !important" } else { "" };
        self.keep("background-color".to_owned(), &format!("{colour}{mark}"));
    }

    /// Whether `property` is among what is kept.
    pub(super) fn sets(&self, property: &str) -> bool {
        self.kept.iter().any(|(kept, _)| kept == property)
    }

    /// The same with none kept but the text and the background colour.
    pub(super) fn colours_alone(mut self) -> Self {
        self.kept
            .retain(|(property, _)| matches!(&**property, "color" | "background-color"));
        self
    }

    /// The declarations that are kept, as they are written.
    pub(super) fn css(&self) -> String {
        join(&self.kept)
    }
}

/// Declarations as they are written.
pub(super) fn join(declarations: &[(String, String)]) -> String {
    let declarations: Vec<String> = declarations
        .iter()
        .map(|(property, value)| format!("{property}:{value}"))
        .collect();
    declarations.join(";")
}
