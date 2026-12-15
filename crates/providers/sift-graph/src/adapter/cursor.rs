//! Where a folder is in its walk, carried in the opaque cursor.

use super::*;

/// Where a folder is in its walk, carried in the opaque cursor.
///
/// **The link is the cursor.** A folder's first round is its backfill, and the provider's
/// sync state is fixed by the request that starts it: a change made while the round is still
/// paging is reported by the round after, not lost behind it. So D-82's cursor-first rule
/// holds structurally here — there is no request that walks without holding a position — and
/// what the cursor records is only the link to ask next and whether the first round is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    /// Whether the first round has completed. Only after it does a presence mean *delivered*.
    pub live: bool,
    /// The next page of this round, or the delta link that starts the next one.
    pub link: String,
}

impl Position {
    #[must_use]
    pub fn encode(&self) -> Cursor {
        let value = serde_json::json!({
            "phase": if self.live { "live" } else { "backfill" },
            "link": self.link,
        });
        Cursor(serde_json::to_vec(&value).unwrap_or_default())
    }

    /// # Errors
    /// [`Refusal::Malformed`] where the stored cursor is not one this adapter wrote, or where
    /// its link would leave the provider.
    pub fn decode(cursor: &Cursor) -> Result<Self, Refusal> {
        let value: serde_json::Value = serde_json::from_slice(&cursor.0)
            .map_err(|_| Refusal::Malformed("the stored cursor is not one this adapter wrote"))?;
        let link = value
            .get("link")
            .and_then(|l| l.as_str())
            .ok_or(Refusal::Malformed("the stored cursor carried no link"))?;
        // A stored link is re-checked rather than trusted: the store is where it came from,
        // and the bearer token goes wherever it points.
        if !link.starts_with(&format!("{}/", wire::ROOT)) {
            return Err(Refusal::Malformed(
                "the stored cursor pointed outside the provider",
            ));
        }
        Ok(Self {
            live: value.get("phase").and_then(|p| p.as_str()) == Some("live"),
            link: link.to_owned(),
        })
    }
}
