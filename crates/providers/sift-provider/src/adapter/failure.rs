//! The failure vocabulary: what a failure means, why it happened, and a provider's refusal
//! and method-error tables.

/// What a failure means to the layer that has to decide what happens next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The cursor is no longer accepted. **Progress, not a fault** — D-82 moves the folder
    /// to `Invalidated` and NFR-18 recovers without asking the user anything.
    CursorInvalidated,
    /// The credential presented was refused. Only the credential broker can decide whether
    /// the *grant* is gone; this says only that the request was not answered.
    CredentialRefused,
    /// The provider stated a delay. D-87 puts it on the wheel as a deadline, and the number
    /// is a floor rather than an instruction because the wheel coalesces.
    Throttled { retry_after_millis: u64 },
    /// Try again later, at the scheduler's discretion.
    Transient,
    /// The request went out and the answer did not come back. D-85 moves an intent to
    /// *Reconciling* rather than replaying it blindly.
    Unknown,
    /// Settled. Retrying changes nothing, and NFR-29 requires the reason be surfaced.
    Permanent,
}

/// Why a failure happened, by kind — the reason class NFR-55's log records beside the
/// [`Failure`].
///
/// [`Failure`] is what the layers above may branch on; this is only what a person reading a
/// diagnostic log needs to tell two failures of one class apart. **Every variant is a fixed
/// name**, and what one carries is a number or a `'static` name an adapter chose from a closed
/// table — never what the far end said, which quotes addresses and folder names back. That is
/// what lets it be logged at all.
///
/// Provider-neutral, as everything above the adapters is (D-12): a protocol's own error
/// vocabulary reaches here only as [`Reason::Method`]'s name, which nothing branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The adapter did not say. The default, so an adapter that predates the reason class —
    /// or a test double — still compiles and logs something honest.
    Unstated,
    /// The host name did not resolve.
    NameUnresolved,
    /// The name resolved only to addresses this transport may not dial — the network policy
    /// that keeps a sender from aiming the reader's machine at their own network.
    AddressRefused,
    /// The name resolved and no address accepted a connection.
    Unreachable,
    /// The transport failed in a way it says is worth retrying and says nothing more about.
    Retryable,
    /// The transport refused before or while setting up the exchange — the TLS session, a
    /// host name it cannot carry, a content coding it does not accept.
    TransportRefused,
    /// The server's certificate was not trusted by the platform's trust store (D-30).
    CertificateUntrusted,
    /// The request went out and no usable answer came back: the connection closed, reset or
    /// timed out mid-exchange, or what came back was not HTTP. The stage is where it was lost,
    /// written beside the name as a status's number is (#284).
    NoAnswer(crate::transport::Stage),
    /// The answer exceeded the fetch ceiling.
    TooLarge,
    /// No fixture covers the exchange. Only reachable under replay.
    NoFixture,
    /// The provider asked for a delay.
    Throttled,
    /// The credential presented was refused.
    CredentialRejected,
    /// The provider answered with an HTTP status that is neither a success nor one of the
    /// statuses above. The number is the status, which says nothing about the mailbox.
    Status(u16),
    /// The provider refused with an HTTP status and said, in its machine-readable error, why —
    /// which the adapter matched against [`Denial`]'s closed table. Named by the status's class,
    /// as [`Reason::Status`] is; the denial travels beside it.
    Denied { status: u16, denial: Denial },
    /// The answer did not have the shape the protocol gives it.
    Malformed,
    /// A method call answered with an error of its own, which the adapter matched against
    /// [`MethodError`]'s closed table.
    Method(MethodError),
    /// The stored cursor is no longer accepted.
    CursorInvalidated,
    /// The provider named somewhere other than the origin the account was added at.
    CrossOrigin,
    /// The provider offers no mail to this credential.
    NotMail,
    /// Something this adapter will not do.
    Unsupported,
}

/// Why a provider refused, where its error document says so in a machine-readable field —
/// the account-level reasons a person can act on, and nothing finer.
///
/// **A closed table, matched rather than copied**, as [`MethodError`] is: the provider's own
/// reason is a string it chose, and its prose message quotes project numbers and addresses back,
/// so neither crosses here. Provider-neutral (D-12): each variant is a meaning, and an adapter
/// maps its provider's vocabulary onto it.
///
/// Unlike [`Reason`], the layers above **may** branch on this: a refusal for an account-level
/// reason is a standing condition of the account (D-49), not a failed poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// The API the account is reached through is turned off for the application Sift signed
    /// in as — a switch on the application's side, not the person's, and the same for every
    /// account signed in through it.
    ServiceDisabled,
    /// The grant does not cover mail: a permission was declined at the consent screen. Signing
    /// in again and granting it is the remedy.
    ScopeInsufficient,
    /// The provider is limiting the rate of requests. It passes on its own.
    RateLimited,
    /// A machine reason the table does not hold.
    Other,
}

impl Denial {
    /// The denial's name, as the log writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ServiceDisabled => "service_disabled",
            Self::ScopeInsufficient => "scope_insufficient",
            Self::RateLimited => "rate_limited",
            Self::Other => "other",
        }
    }
}

/// The kind of a method-level error, for a provider whose requests carry several method calls
/// and answer each with its own error.
///
/// **A closed table, matched rather than copied.** The provider's error type is text it
/// chose; what crosses here is one of these, or [`MethodError::Other`], so nothing the far end
/// wrote can reach a log. The names are the request-and-response protocol's own general
/// method errors and the errors of its standard get, changes, query and set methods — not a
/// provider's name, and nothing above the adapters branches on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodError {
    ServerUnavailable,
    ServerFail,
    ServerPartialFail,
    UnknownMethod,
    InvalidArguments,
    InvalidResultReference,
    Forbidden,
    AccountNotFound,
    AccountNotSupported,
    AccountReadOnly,
    RequestTooLarge,
    CannotCalculateChanges,
    StateMismatch,
    AnchorNotFound,
    UnsupportedSort,
    UnsupportedFilter,
    TooManyChanges,
    /// A type the table does not hold.
    Other,
}

impl MethodError {
    /// The kind's name, as the log writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ServerUnavailable => "server_unavailable",
            Self::ServerFail => "server_fail",
            Self::ServerPartialFail => "server_partial_fail",
            Self::UnknownMethod => "unknown_method",
            Self::InvalidArguments => "invalid_arguments",
            Self::InvalidResultReference => "invalid_result_reference",
            Self::Forbidden => "forbidden",
            Self::AccountNotFound => "account_not_found",
            Self::AccountNotSupported => "account_not_supported",
            Self::AccountReadOnly => "account_read_only",
            Self::RequestTooLarge => "request_too_large",
            Self::CannotCalculateChanges => "cannot_calculate_changes",
            Self::StateMismatch => "state_mismatch",
            Self::AnchorNotFound => "anchor_not_found",
            Self::UnsupportedSort => "unsupported_sort",
            Self::UnsupportedFilter => "unsupported_filter",
            Self::TooManyChanges => "too_many_changes",
            Self::Other => "other",
        }
    }
}

impl Reason {
    /// The reason's name, as the log writes it: lowercase ASCII letters, digits and `_`.
    ///
    /// A status is written by its class here and by its number beside it, so a reader can
    /// group by the one and still see the other.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unstated => "unstated",
            Self::NameUnresolved => "name_unresolved",
            Self::AddressRefused => "address_refused",
            Self::Unreachable => "unreachable",
            Self::Retryable => "retryable",
            Self::TransportRefused => "transport_refused",
            Self::CertificateUntrusted => "certificate_untrusted",
            Self::NoAnswer(_) => "no_answer",
            Self::TooLarge => "too_large",
            Self::NoFixture => "no_fixture",
            Self::Throttled => "throttled",
            Self::CredentialRejected => "credential_rejected",
            Self::Status(status) | Self::Denied { status, .. } => match status / 100 {
                1 => "http_1xx",
                2 => "http_2xx",
                3 => "http_3xx",
                4 => "http_4xx",
                5 => "http_5xx",
                _ => "http_status",
            },
            Self::Malformed => "malformed",
            Self::Method(_) => "method_error",
            Self::CursorInvalidated => "cursor_invalidated",
            Self::CrossOrigin => "cross_origin",
            Self::NotMail => "not_mail",
            Self::Unsupported => "unsupported",
        }
    }
}
