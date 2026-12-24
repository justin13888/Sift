//! D-135 — which of a document's allowed images the person's proxy did not deliver.
//!
//! The broker makes no connection and knows no proxy. The fetch it was handed says what became
//! of the proxy, and this is where that is kept, by position, for as long as the document is
//! open. Refusals are decided before anything is fetched and [`Broker::withheld`] answers them
//! again from the position alone; what a proxy did is known only once it has done it.

use super::{Broker, Grant, Unavailable};

/// Why a proxy did not deliver an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyFault {
    /// It could not be reached.
    Unreachable,
    /// It wants a login, or did not accept the one it was sent.
    Login,
    /// It was reached and would not fetch, or is not a proxy of the kind it was set as.
    Refused,
    /// The setting that names it, or its login, could not be read.
    Unreadable,
}

impl Broker {
    /// The positions of a live document whose images the proxy did not deliver, in order.
    ///
    /// **Running out of time counts against a proxy known to have failed this document**,
    /// whichever came first. One that never answers uses up each fetch's whole wait, so the
    /// images queued behind the first few (L-29) reach their deadline without having been
    /// tried, and may do so just before the first few have failed.
    #[must_use]
    pub fn undelivered(&self, token: &str) -> Vec<(usize, ProxyFault)> {
        self.documents
            .get(token)
            .map(|d| {
                let state = d.slots.lock();
                let mut all = state.undelivered.clone();
                if let Some(fault) = all.values().next().copied() {
                    for position in &state.late {
                        all.entry(*position).or_insert(fault);
                    }
                }
                all.into_iter().collect()
            })
            .unwrap_or_default()
    }
}

impl Grant {
    /// Record what became of this grant's fetch, and pass it on. A later request for the same
    /// position that gets past the proxy takes back what an earlier one recorded.
    pub(crate) fn settled<T>(&self, outcome: Result<T, Unavailable>) -> Result<T, Unavailable> {
        let mut state = self.slots.lock();
        match &outcome {
            Err(Unavailable::Proxy(fault)) => {
                state.undelivered.insert(self.position, *fault);
            }
            Err(Unavailable::Deadline) => {
                state.late.insert(self.position);
            }
            Err(Unavailable::Revoked) => {}
            _ => {
                state.undelivered.remove(&self.position);
                state.late.remove(&self.position);
            }
        }
        drop(state);
        outcome
    }
}
