//! What can go wrong above the transport, and how each failure is displayed.

use super::*;

/// What can go wrong, above the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JmapError {
    /// The wire failed. The scheduler decides what happens next, under D-87 — never this.
    Transport(TransportError),
    /// The server answered, and the answer was not usable.
    Refusal(Refusal),
    /// The password was refused.
    ///
    /// It says the request was not answered under this credential — and **only** that. A
    /// transport failure or an answer that does not parse is never this, because the account
    /// would then ask the person for a password that was never wrong.
    CredentialRejected,
    /// Something this adapter will not do.
    Unsupported(&'static str),
}

impl From<TransportError> for JmapError {
    fn from(e: TransportError) -> Self {
        Self::Transport(e)
    }
}

impl From<Refusal> for JmapError {
    fn from(e: Refusal) -> Self {
        Self::Refusal(e)
    }
}

impl core::fmt::Display for JmapError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "the wire failed: {e:?}"),
            Self::Refusal(Refusal::CursorInvalidated) => {
                write!(
                    f,
                    "the stored state is older than the server keeps changes for"
                )
            }
            Self::Refusal(Refusal::Malformed(why)) => write!(f, "{why}"),
            Self::Refusal(Refusal::Denied { status, message }) => {
                write!(f, "the server refused ({status}): {message}")
            }
            Self::Refusal(Refusal::Method { kind }) => write!(f, "the server refused: {kind}"),
            Self::Refusal(Refusal::CrossOrigin(what)) => {
                write!(f, "{what} is on another origin, so it was not followed")
            }
            Self::Refusal(Refusal::NotMail) => write!(f, "the server offers no mail account"),
            Self::CredentialRejected => write!(f, "the password was refused"),
            Self::Unsupported(what) => write!(f, "{what}"),
        }
    }
}
