//! FR-1's sign-in by server address, user name and password — checked against the server
//! before anything is saved (#248).
//!
//! # Why the add asks the server first
//!
//! An account added without asking anybody looks added. The window closed, the sidebar showed a
//! healthy account, and every poll after it failed — a host that did not resolve, a password the
//! server would never take — with nothing said. So the add is three steps, and only the last
//! one writes anything:
//!
//! 1. [`crate::App::prepare_password_account`] reads what was typed and refuses what cannot be
//!    used, **under the application and without the network**;
//! 2. [`PasswordSignIn::check`] discovers the server's session, **with the application
//!    released** — it is a round trip, and D-122 holds the application across store work only;
//! 3. [`crate::App::add_checked_password_account`] creates the account and stores the password,
//!    **only once the server has accepted it** — D-88's credential store holds no password for
//!    an account that does not exist.
//!
//! A failed check says which of a small closed set of things went wrong, as a state rather
//! than as prose: the shell writes the words (D-56).

use crate::{Live, container};
use sift_provider::adapter::Reason;
use std::sync::Arc;

/// How a server account's adapter is built from what the person typed, at the sign-in and at
/// every reconnect.
///
/// The register's own constructor outside tests, which put a replay or a fake behind the
/// sign-in instead: a test cannot reach a server, and the classes a check reports are about
/// what a server does.
pub type ServerConnect = Arc<
    dyn Fn(&'static sift_registry::Descriptor, &str, &str, &str) -> sift_registry::Connected
        + Send
        + Sync,
>;

/// The adapter constructor outside a test.
pub(crate) fn server_connect() -> ServerConnect {
    Arc::new(|descriptor, server, username, password| {
        descriptor.connect_to_server(server, username, password)
    })
}

/// Why a server did not accept a sign-in — a closed set, each a thing the person can act on.
///
/// Read from the adapter's own [`Reason`], made where the concrete error still existed; no
/// text the server wrote is consulted. The shell renders each in its own words (D-56).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerCheck {
    /// The host name did not resolve — a typing mistake, or a name only a VPN or another
    /// network can resolve.
    NameUnresolved,
    /// The name resolved and no connection could be made, or the connection ended before an
    /// answer came back.
    Unreachable,
    /// The server's certificate is not trusted by the platform (D-30).
    CertificateUntrusted,
    /// Something answered, but not as a mail server of the kind chosen.
    NotAServer,
    /// The server refused the user name and password.
    PasswordRefused,
    /// The server answered with trouble of its own, or asked for time.
    ServerTrouble,
    /// Anything else. Not expected from a live server; kept so a new reason is a class
    /// rather than a panic.
    Other,
}

impl ServerCheck {
    /// The class of a failed exchange.
    #[must_use]
    pub const fn of(reason: Reason) -> Self {
        match reason {
            Reason::NameUnresolved => Self::NameUnresolved,
            Reason::Unreachable
            | Reason::AddressRefused
            | Reason::Retryable
            | Reason::TransportRefused
            | Reason::NoAnswer(_) => Self::Unreachable,
            Reason::CertificateUntrusted => Self::CertificateUntrusted,
            // 403 too: at session discovery it is the server declining this credential.
            Reason::CredentialRejected
            | Reason::Status(401 | 403)
            | Reason::Denied {
                status: 401 | 403, ..
            } => Self::PasswordRefused,
            Reason::Throttled => Self::ServerTrouble,
            Reason::Status(status) | Reason::Denied { status, .. } if status >= 500 => {
                Self::ServerTrouble
            }
            Reason::Status(_)
            | Reason::Denied { .. }
            | Reason::Malformed
            | Reason::NotMail
            | Reason::CrossOrigin
            | Reason::Method(_)
            | Reason::Unsupported => Self::NotAServer,
            Reason::Unstated | Reason::TooLarge | Reason::NoFixture | Reason::CursorInvalidated => {
                Self::Other
            }
        }
    }

    /// The class's name, as a log or a test writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NameUnresolved => "name_unresolved",
            Self::Unreachable => "unreachable",
            Self::CertificateUntrusted => "certificate_untrusted",
            Self::NotAServer => "not_a_server",
            Self::PasswordRefused => "password_refused",
            Self::ServerTrouble => "server_trouble",
            Self::Other => "other",
        }
    }
}

impl core::fmt::Display for ServerCheck {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "the server check failed: {}", self.name())
    }
}

/// What was typed, read and found usable, and not yet sent anywhere.
pub struct PasswordSignIn {
    pub(crate) name: String,
    pub(crate) descriptor: &'static sift_registry::Descriptor,
    pub(crate) server: container::Server,
    pub(crate) password: String,
    pub(crate) connect: ServerConnect,
}

impl core::fmt::Debug for PasswordSignIn {
    /// Without the password, which reaches nothing but the adapter and the credential store
    /// (NFR-23).
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PasswordSignIn")
            .field("kind", &self.descriptor.kind)
            .finish_non_exhaustive()
    }
}

impl PasswordSignIn {
    /// The label the account will be added under.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Ask the server: build the adapter, and discover its session as the person.
    ///
    /// **A round trip, so never under the application** (D-122) **and never on the shell's
    /// loop** (D-48). The adapter that asked is the one the account keeps, so its first sync
    /// does not discover the session a second time.
    ///
    /// # Errors
    /// The class of what went wrong. An adapter that could not be built at all — the trust
    /// store could not be consulted — is [`ServerCheck::Other`].
    pub fn check(self) -> Result<Checked, ServerCheck> {
        let adapter = (self.connect)(
            self.descriptor,
            &self.server.address,
            &self.server.username,
            &self.password,
        )
        .map_err(|_| ServerCheck::Other)?;
        let address = adapter
            .mailbox_address()
            .map_err(|e| ServerCheck::of(e.reason))?;
        Ok(Checked {
            sign_in: self,
            adapter,
            address,
        })
    }
}

/// A sign-in the server accepted, with the adapter that asked and the mailbox address its
/// session stated, where it stated one.
pub struct Checked {
    pub(crate) sign_in: PasswordSignIn,
    pub(crate) adapter: Live,
    pub(crate) address: Option<String>,
}

impl core::fmt::Debug for Checked {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Checked")
            .field("sign_in", &self.sign_in)
            .finish_non_exhaustive()
    }
}

impl Checked {
    /// The mailbox's address, as the server's session stated it — `None` where it did not
    /// state one shaped like an address.
    #[must_use]
    pub fn address(&self) -> Option<&str> {
        self.address.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_provider::adapter::MethodError;

    #[test]
    fn each_transport_failure_is_the_class_a_person_can_act_on() {
        assert_eq!(
            ServerCheck::of(Reason::NameUnresolved),
            ServerCheck::NameUnresolved
        );
        for reason in [
            Reason::Unreachable,
            Reason::AddressRefused,
            Reason::Retryable,
            Reason::TransportRefused,
            Reason::NoAnswer(sift_provider::transport::Stage::Tls),
        ] {
            assert_eq!(
                ServerCheck::of(reason),
                ServerCheck::Unreachable,
                "{reason:?}"
            );
        }
        assert_eq!(
            ServerCheck::of(Reason::CertificateUntrusted),
            ServerCheck::CertificateUntrusted
        );
        assert_eq!(
            ServerCheck::of(Reason::CredentialRejected),
            ServerCheck::PasswordRefused
        );
        assert_eq!(
            ServerCheck::of(Reason::Status(403)),
            ServerCheck::PasswordRefused
        );
        for reason in [
            Reason::Status(404),
            Reason::Status(302),
            Reason::Malformed,
            Reason::NotMail,
            Reason::CrossOrigin,
            Reason::Method(MethodError::UnknownMethod),
        ] {
            assert_eq!(
                ServerCheck::of(reason),
                ServerCheck::NotAServer,
                "{reason:?}"
            );
        }
        assert_eq!(
            ServerCheck::of(Reason::Status(502)),
            ServerCheck::ServerTrouble
        );
        assert_eq!(
            ServerCheck::of(Reason::Throttled),
            ServerCheck::ServerTrouble
        );
        assert_eq!(ServerCheck::of(Reason::Unstated), ServerCheck::Other);
    }
}
