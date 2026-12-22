//! Why the container refused to open, by class — NFR-55's word for it, and the text beside it.
//!
//! A launch refused at the container is the one that most needs a diagnostic, and the error it
//! carried was text: a path, a database's own message, a credential store's answer. None of
//! that may reach the log, so the open says *which step* refused as an [`OpenRefusal`], which
//! is a fixed word, and keeps the text for the caller that shows it to the person at the
//! machine (#232).

use sift_observe::log::Word;

/// The step at which [`crate::App::open_container`] refused. Nothing a provider or a person
/// wrote is in it, so it is what the diagnostic log records and what a caller branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRefusal {
    /// The root directory could not be made.
    Root,
    /// The credential store could not be read, or held no usable installation secret — D-71
    /// makes that a refusal rather than a key in a file.
    CredentialStore,
    /// The registry did not open, did not authenticate under the installation secret, or could
    /// not be read. A registry left by an installation whose secret is gone (#231) is this.
    Registry,
    /// An account's key could not be read, or its D-22 rotation could not be settled.
    AccountKey,
    /// An account's own store did not open or authenticate — D-73 makes that a refusal rather
    /// than a repair — or could not be read once open.
    AccountStore,
    /// An account's journal could not be read back into its queue.
    Journal,
}

impl OpenRefusal {
    /// The word the log records it under.
    #[must_use]
    pub const fn word(self) -> Word {
        Word::new(match self {
            Self::Root => "root",
            Self::CredentialStore => "credential_store",
            Self::Registry => "registry",
            Self::AccountKey => "account_key",
            Self::AccountStore => "account_store",
            Self::Journal => "journal",
        })
    }
}

/// A refused open: its class, and the text that says more, which is never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRefused {
    pub reason: OpenRefusal,
    detail: String,
}

impl OpenRefused {
    #[must_use]
    pub const fn new(reason: OpenRefusal, detail: String) -> Self {
        Self { reason, detail }
    }

    /// Classify an error as refused at `reason`'s step — for `map_err`.
    pub fn at(reason: OpenRefusal) -> impl Fn(String) -> Self {
        move |detail| Self::new(reason, detail)
    }
}

impl core::fmt::Display for OpenRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for OpenRefused {}

/// The text alone, for a caller whose errors are text.
impl From<OpenRefused> for String {
    fn from(refused: OpenRefused) -> Self {
        refused.detail
    }
}
