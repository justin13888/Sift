//! D-17's running layer: the one runtime both shells hold.
//!
//! The macOS shell reaches it through `sift-abi`, whose C entry points convert pointers and
//! call it; the GTK shell is Rust and calls it directly. **Everything between a call and its
//! answer is here** — the worker and its jobs, the tickets and the sinks each answer goes
//! through, the hop onto the shell's loop, the coalesced timer, D-122's held steps — so there
//! is one implementation of it rather than one per shell.
//!
//! # What a shell may reach
//!
//! **Exactly what the C ABI exposes.** A capability one shell has and the other cannot name is
//! a defect in the boundary (D-17), and the failure is quiet, so it is checked from both
//! sides: `cargo xtask arch` holds the GTK shell to this crate, and a test in `sift-abi` fails
//! where a function here has no entry point calling it.
//!
//! **No path to the store, the index, or a provider adapter.** The session is private, and
//! what crosses is prepared view models: rows, counts, rendered documents.
//!
//! # Threads
//!
//! D-48 is the contract and `docs/architecture/view-protocol.md` states it. A shell calls from
//! its main loop. Every answer and every [`Host`] callback reaches it from inside
//! [`run_scheduled`], on that loop — except [`Host::schedule`] and [`Host::arm_timer`], which
//! are called from any thread and only post, and the two pressure sheds, which are issued from
//! inside [`Layer::memory_pressure`].

mod accounts;
mod announce;
mod bodies;
mod body_view;
mod carrying;
mod documents;
mod flush;
mod gestures;
mod host;
mod jobs;
mod layer;
mod observe;
mod post;
mod reads;
mod resources;
mod saved;
mod search;
mod searching;
mod settings;
mod sign_in;
mod tags;
#[cfg(feature = "test-support")]
pub mod testing;
mod work;

pub use accounts::{Account, AccountAnswer, Refused, Unreachable};
pub use bodies::{BodyAnswer, Saved};
pub use body_view::{body_view_rules, internal_scheme};
pub use carrying::{GestureProgress, GestureStage};
pub use documents::{AttachmentPlan, OpenDocument};
pub use flush::{FlushAnswer, Flushed};
pub use gestures::{Done, Undoable, action_ids};
pub use host::{HOST_CALLBACKS, Host};
pub use layer::{Init, Layer};
pub use post::run_scheduled;
pub use reads::CountAnswer;
pub use resources::{ResourceAnswer, ResourceLoad, resource_concurrency};
pub use saved::CountedSearch;
pub use search::{ServerAnswer, check_query, query_operators};
pub use searching::{EveryAnswer, LocalAnswer, Unanswered};
pub use settings::{Annunciator, NetworkOverride, Queued, memory};
pub use sign_in::{Provider, SignedIn};

/// The vocabulary the calls above are made and answered in, re-exported so a shell that links
/// only this crate can name it.
pub mod model {
    pub use sift_app::attachment::{Attachment, Warning};
    pub use sift_app::attention::Signal;
    pub use sift_app::body::Reconsidered;
    pub use sift_app::container::OpenRefusal;
    pub use sift_app::document::invitation::{
        Kind as InvitationKind, Moment, Summary as Invitation, When,
    };
    pub use sift_app::document::{Document, Link, Scheme, Sealed, Unsubscribe, Withheld, Wrapper};
    pub use sift_app::folder::Folder;
    pub use sift_app::rows::MessageRow;
    pub use sift_app::search::{
        Cursor, Hit, Operator, Position, Reading, Report, Shown, Source, TokenCheck, Values,
    };
    pub use sift_app::settings::{Scope, Setting, Value};
    pub use sift_app::signin::ServerCheck;
    pub use sift_foundation::condition::AccountCondition;
    pub use sift_foundation::identity::{AccountId, LocalId};
    pub use sift_foundation::state::ContentValue;
    pub use sift_governor::{Pressure, Tier as PressureTier};
    pub use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
    pub use sift_net::tier::Tier;
    pub use sift_observe::cache::Report as CacheReport;
    pub use sift_provider::capability::JunkReporting;
    pub use sift_session::{Generation, ObservationId, Tag, TagNode};
}

/// The call failed in a way the design anticipated.
///
/// **A state, never a message** (D-56): what went wrong reaches a shell as the account's
/// condition, a refusal it can read back, or an answer's own kind — never as Sift's prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

impl<T> From<std::sync::PoisonError<T>> for Failed {
    fn from(_: std::sync::PoisonError<T>) -> Self {
        Self
    }
}

impl From<String> for Failed {
    /// The words are for the diagnostic log and the harness, never for a shell.
    fn from(_: String) -> Self {
        Self
    }
}

/// The wall clock, in milliseconds since the Unix epoch.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A count as every surface carries one.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
