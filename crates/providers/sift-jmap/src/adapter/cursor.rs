//! Where a folder is in its walk, carried in the opaque cursor.

use super::*;

/// Where a folder is in its walk, carried in the opaque cursor.
///
/// **The state is acquired before the walk starts and carried through it unchanged** — D-82's
/// cursor-first rule made structural: the only way to reach live is to have been holding a
/// state the whole time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    /// The email state the delta resumes from.
    pub state: String,
    /// `Some` while the walk is still going: the identifier of the last message it listed, which
    /// the next page is anchored after.
    pub walked: Option<String>,
}

impl Position {
    #[must_use]
    pub fn encode(&self) -> Cursor {
        let mut value = serde_json::Map::new();
        value.insert(
            "phase".into(),
            Value::from(if self.walked.is_some() {
                "backfill"
            } else {
                "live"
            }),
        );
        value.insert("state".into(), Value::from(self.state.clone()));
        if let Some(after) = &self.walked {
            value.insert("after".into(), Value::from(after.clone()));
        }
        Cursor(serde_json::to_vec(&value).unwrap_or_default())
    }

    /// # Errors
    /// [`Refusal::Malformed`] where the stored cursor is not one this adapter wrote.
    pub fn decode(cursor: &Cursor) -> Result<Self, Refusal> {
        let value: Value = serde_json::from_slice(&cursor.0)
            .map_err(|_| Refusal::Malformed("the stored cursor is not one this adapter wrote"))?;
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .ok_or(Refusal::Malformed("the stored cursor carried no state"))?
            .to_owned();
        let walked = match value.get("phase").and_then(Value::as_str) {
            Some("backfill") => Some(
                value
                    .get("after")
                    .and_then(Value::as_str)
                    .ok_or(Refusal::Malformed("the stored walk carried no anchor"))?
                    .to_owned(),
            ),
            Some("live") => None,
            _ => return Err(Refusal::Malformed("the stored cursor carried no phase")),
        };
        Ok(Self { state, walked })
    }
}
