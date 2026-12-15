//! What can go wrong above the transport, and how each failure is displayed.

use super::*;

/// What can go wrong, above the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// The wire failed. The scheduler decides what happens next, under D-87 — never this.
    Transport(TransportError),
    /// The provider answered, and the answer was not usable.
    Refusal(Refusal),
    /// The access token was refused.
    ///
    /// **Not a denied grant.** It says the presented token is not currently good, which is the
    /// ordinary state of an expired one; D-88's single-flight refresh runs in the credential
    /// broker. Only the refresh itself can conclude that the *grant* is gone.
    TokenRejected,
    /// Something this provider will not do.
    Unsupported(&'static str),
}

impl From<TransportError> for GraphError {
    fn from(e: TransportError) -> Self {
        Self::Transport(e)
    }
}

impl From<Refusal> for GraphError {
    fn from(e: Refusal) -> Self {
        Self::Refusal(e)
    }
}

impl core::fmt::Display for GraphError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "the wire failed: {e:?}"),
            Self::Refusal(Refusal::CursorInvalidated) => {
                write!(f, "the stored delta link has expired")
            }
            Self::Refusal(Refusal::Malformed(why)) => write!(f, "{why}"),
            Self::Refusal(Refusal::Denied { status, message }) => {
                write!(f, "the provider refused ({status}): {message}")
            }
            Self::TokenRejected => write!(f, "the access token was refused"),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}
