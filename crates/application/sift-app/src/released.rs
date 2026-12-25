//! Account work that waits on a provider or on the credential store, split so that wait is
//! made with the application let go of (#271).
//!
//! Four operations used to run whole under the session: a browser sign-in's token exchange and
//! mailbox-address lookup, a new password's write to the credential store, an account's
//! erasure, and the reconnect that rebuilds an adapter for an account the last run left behind.
//! A shell's loop waited for each — the first three because the boundary ran them inside the
//! call that asked, the last because it held the session every gesture on the loop takes.
//!
//! Each is now three steps, as a flush and a mid-run refresh already were (D-122): a **held**
//! step that reads and decides, a **released** step that makes the round trip or touches the
//! credential store or the disk, and a **held** step that records what came of it. The
//! released step carries what it needs — a handle on the credential store, a bound transport,
//! the adapter constructor — so it reaches nothing the session protects, and it fails a debug
//! build where it is made on the shell's loop.
//!
//! A removal has two released steps, with the registry's record of it held between them (D-147).
//! The installation secret's discard-and-refill (#154) is made the same way, and came later.
//!
//! The one-call forms ([`App::complete_authorization`], [`App::set_password`],
//! [`App::forget_account`], [`App::reconnect`]) are the same steps through the application
//! held outright, for the harness and the tests.

use crate::{
    App, BearerConnect, Credentials, Forgotten, Live, Locked, REPLAYED_KIND, Revocation,
    UNREACHABLE, Unreached, authorize, container, diagnostics, shape_named, takes_password,
};
use sift_credentials::store::CredentialStore as _;
use sift_foundation::identity::AccountId;
use sift_foundation::shell_loop::assert_off;
use std::path::PathBuf;

mod discard;
mod forget;
mod grants;
mod password;
mod reconnect;
mod sign_in;

pub use forget::Forgetting;
pub(crate) use grants::Grants;
pub use password::PasswordChange;
pub use sign_in::{Completion, Exchanged};
