//! The protocol itself: one origin, one session resource, and method calls batched into one
//! request.
//!
//! Every builder here produces a JSON value and every parser takes bytes the server sent.
//! Nothing here touches a socket or holds a credential; the adapter does both, and only
//! through the transport it was given.
//!
//! **Everything parsed here is attacker-influenced.** A subject, a preview and a display name
//! arrive from whoever sent the mail, and the session resource from whatever answered at the
//! address the person typed. So nothing is trusted to be the shape the specification says:
//! a missing field is a refusal or a default, never a panic.

use serde_json::{Value, json};
use sift_provider::adapter::{
    AuthenticationReport, Envelope, MethodError, PartDescriptor, RemoteFolderId, RemoteMessageId,
    SearchTerm, SpecialUse,
};
use sift_provider::authres;
use sift_provider::transport::{Replay, Request, Response, Transport, TransportError};
use sift_provider::unsubscribe::{self, UnsubscribeReport};

mod call;
mod date;
mod email;
mod event;
mod fixture;
mod mailbox;
mod search;
mod session;
mod set;

pub use call::*;
pub use date::*;
pub use email::*;
pub use event::*;
pub use fixture::*;
pub use mailbox::*;
pub use search::*;
pub use session::*;
pub use set::*;

/// The core capability. Every request names it.
pub const CORE: &str = "urn:ietf:params:jmap:core";
/// The mail capability. Every request names it, and a session without it is not a mail
/// account.
pub const MAIL: &str = "urn:ietf:params:jmap:mail";
/// The submission capability, named here **only so a test can assert it is never asked for**.
///
/// It is what turns a JMAP account into one that sends. Sift has no send path, so no request
/// this crate builds names it in `using`, and no method it calls belongs to it.
pub const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

/// What every request declares it uses: core and mail, and nothing else.
pub const USING: [&str; 2] = [CORE, MAIL];

/// Where session discovery starts.
pub const WELL_KNOWN: &str = "/.well-known/jmap";

/// How many same-origin redirects discovery follows before giving up.
///
/// A server answers the well-known address with one redirect to its session resource; a
/// chain longer than this is a misconfiguration, or a loop, and neither is followed forever.
pub const MAX_REDIRECTS: usize = 4;

/// Every method this adapter ever names.
///
/// **The list is closed.** A method added to a builder without a line here fails
/// [`crate::schema`]'s test, and none of them belongs to the submission capability.
pub const METHODS: &[&str] = &[
    "Mailbox/get",
    "Email/get",
    "Email/query",
    "Email/changes",
    "Email/set",
];

#[cfg(test)]
mod tests;
