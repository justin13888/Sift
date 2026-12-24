//! The origin an account was added at, the session resource it serves, and how a refusal or a
//! method error is read.

use super::*;

/// What the provider said that the adapter cannot use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The state string is older than the server can calculate changes from. D-82's
    /// `Invalidated`, which NFR-18 recovers from without asking anyone anything.
    CursorInvalidated,
    /// The answer was not the shape the protocol gives it.
    Malformed(&'static str),
    /// The request was refused at the HTTP level, with the server's own words.
    Denied { status: u16, message: String },
    /// A method call answered with an error of its own.
    Method { kind: String },
    /// The session named somewhere other than the origin the person typed in.
    ///
    /// **Refused rather than followed.** The credential is a password, and a session that
    /// points its API, its downloads or its discovery redirect at another origin is asking for
    /// that password to be sent there. Nothing is sent.
    CrossOrigin(&'static str),
    /// The session has no mail capability, or no account to read mail from.
    NotMail,
}

/// The origin an account was added at: an HTTPS host, and its port.
///
/// **Taken from the caller, never from a provider list.** A self-hosted server has no fixed
/// host, so the person types this in and the adapter holds it as the one place its credential
/// may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub host: String,
    pub port: u16,
}

impl Origin {
    /// Read an origin from what the person typed: `https://host`, `https://host:port`, or a
    /// bare `host` or `host:port`, which is read as HTTPS.
    ///
    /// # Errors
    /// Where the scheme is anything but HTTPS, or the text carries a user, a path, a query or
    /// a fragment — none of which an origin has, and each of which would make the account's
    /// address mean something other than what it appears to.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let text = text.trim();
        let rest = match text.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
            Some(_) => return Err("only an https address is accepted"),
            None => text,
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.is_empty() || rest.contains(['/', '?', '#', '@', ' ']) {
            return Err("the address must be a host name, with a port at most");
        }
        if !rest.starts_with('[') && rest.matches(':').count() > 1 {
            return Err("an IPv6 address must be written in brackets");
        }
        let (host, port) = split_authority(rest).ok_or("the port is not a number")?;
        if host.is_empty() {
            return Err("the address has no host");
        }
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// The path a URL names on this origin, where it names this origin at all.
    ///
    /// An absolute path is on this origin by construction. An absolute URL is only where its
    /// scheme is HTTPS and its host and port are this one's. Everything else — another host,
    /// plain HTTP, a scheme-relative URL, a relative reference — is `None`, and the caller
    /// refuses rather than guessing.
    #[must_use]
    pub fn path_of(&self, url: &str) -> Option<String> {
        let url = url.trim();
        if url.starts_with('/') && !url.starts_with("//") {
            return Some(url.to_owned());
        }
        let (scheme, rest) = url.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(split);
        if authority.contains('@') {
            return None;
        }
        let (host, port) = split_authority(authority)?;
        if !host.eq_ignore_ascii_case(&self.host) || port != self.port {
            return None;
        }
        Some(if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        })
    }
}

/// The origin as an address: `https://host`, with the port where it is not 443 and an IPv6
/// literal in brackets.
///
/// **What an account records**, so it reads back through [`Origin::parse`] as the origin it
/// was written from — the form the person typed is normalised once, when the account is added.
impl core::fmt::Display for Origin {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("https://")?;
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port != 443 {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// `host` or `host:port`, with an IPv6 literal in brackets. The port defaults to 443.
///
/// An unbracketed authority with more than one colon is an IPv6 literal written without its
/// brackets, and is refused rather than split on its last colon into a host and port that are
/// not the address meant.
fn split_authority(authority: &str) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => 443,
            None => return None,
        };
        return Some((host.to_owned(), port));
    }
    if authority.matches(':').count() > 1 {
        return None;
    }
    match authority.split_once(':') {
        Some((host, port)) => Some((host.to_owned(), port.parse().ok()?)),
        None => Some((authority.to_owned(), 443)),
    }
}

/// What the session resource says, reduced to what the adapter uses.
#[derive(Clone, PartialEq, Eq)]
pub struct Session {
    /// The API endpoint, as a path on the origin.
    pub api: String,
    /// The download template, as a path on the origin.
    pub download: String,
    /// The event-source template, as a path on the origin — the change stream #176 holds.
    ///
    /// `None` where the session names none, or names one on another origin: the stream is an
    /// improvement on polling and never a condition of reaching the account, so a session
    /// whose stream cannot be used is still a session, and is polled.
    pub event_source: Option<String>,
    /// The account mail is read from.
    pub account: String,
    /// The session's own state, which every API answer echoes. A change means the session
    /// must be fetched again.
    pub state: String,
    pub max_objects_in_get: u32,
    pub max_objects_in_set: u32,
    /// How many method calls one request may carry. More than this is refused by the server
    /// as a whole, so the adapter splits a request that would exceed it.
    pub max_calls_in_request: u32,
    /// The user name the server says the credential belongs to — RFC 8620's `username`, the
    /// empty string where it says none.
    pub username: String,
}

impl core::fmt::Debug for Session {
    // The user name is not printed, for the reason the adapter's own debug line gives: a debug
    // line is the kind of thing that ends up in a diagnostic log.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session")
            .field("api", &self.api)
            .field("download", &self.download)
            .field("event_source", &self.event_source)
            .field("account", &self.account)
            .field("state", &self.state)
            .field("max_objects_in_get", &self.max_objects_in_get)
            .field("max_objects_in_set", &self.max_objects_in_set)
            .field("max_calls_in_request", &self.max_calls_in_request)
            .finish_non_exhaustive()
    }
}

/// Read the session resource.
///
/// # Errors
/// [`Refusal::NotMail`] where it advertises no mail capability or no mail account;
/// [`Refusal::CrossOrigin`] where its API or download address is on another origin; and
/// [`Refusal::Malformed`] where it is not a session resource at all.
pub fn parse_session(origin: &Origin, body: &[u8]) -> Result<Session, Refusal> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| Refusal::Malformed("the session resource is not JSON"))?;
    let capabilities =
        value
            .get("capabilities")
            .and_then(Value::as_object)
            .ok_or(Refusal::Malformed(
                "the session resource names no capabilities",
            ))?;
    if !capabilities.contains_key(CORE) || !capabilities.contains_key(MAIL) {
        return Err(Refusal::NotMail);
    }
    let account = value
        .get("primaryAccounts")
        .and_then(|p| p.get(MAIL))
        .and_then(Value::as_str)
        .ok_or(Refusal::NotMail)?
        .to_owned();
    let url = |key: &str| value.get(key).and_then(Value::as_str);
    let api = origin
        .path_of(url("apiUrl").ok_or(Refusal::Malformed("the session names no API"))?)
        .ok_or(Refusal::CrossOrigin("the session's API address"))?;
    let download = origin
        .path_of(url("downloadUrl").ok_or(Refusal::Malformed("the session names no download"))?)
        .ok_or(Refusal::CrossOrigin("the session's download address"))?;
    let event_source = url("eventSourceUrl").and_then(|u| origin.path_of(u));
    let core = &capabilities[CORE];
    let limit = |key: &str, default: u32| {
        core.get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .unwrap_or(default)
    };
    Ok(Session {
        api,
        download,
        event_source,
        account,
        state: url("state").unwrap_or_default().to_owned(),
        max_objects_in_get: limit("maxObjectsInGet", CONSERVATIVE_OBJECTS),
        max_objects_in_set: limit("maxObjectsInSet", CONSERVATIVE_OBJECTS),
        max_calls_in_request: limit("maxCallsInRequest", 1),
        username: url("username").unwrap_or_default().to_owned(),
    })
}

/// The address of the mailbox the session reaches — D-89.
///
/// The session's user name where it is shaped like an address, and `None` where it is not: a
/// server may sign in by a bare name, and two accounts called `admin` on two servers are not
/// one mailbox. The sending identities would say it better, but they belong to the submission
/// capability this adapter never declares.
#[must_use]
pub fn mailbox_address(session: &Session) -> Option<String> {
    let name = session.username.trim();
    let (local, domain) = name.split_once('@')?;
    (!local.is_empty() && !domain.is_empty() && !domain.contains('@')).then(|| name.to_owned())
}

/// What a limit the session does not state is planned against. The specification requires
/// every one of them, so this is reached only by a server that omits one.
const CONSERVATIVE_OBJECTS: u32 = 20;

/// Read an HTTP-level refusal.
#[must_use]
pub fn refusal(status: u16, body: &[u8]) -> Refusal {
    // A request-level error is a problem document whose `type` says what went wrong; an
    // answer that is not one is still a refusal, carrying what could be read of it.
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("type")
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("status {status}"));
    Refusal::Denied { status, message }
}

/// A method error's type as NFR-55's log may name it: matched against [`MethodError`]'s
/// closed table, and [`MethodError::Other`] for any type the table does not hold.
///
/// **The server's text is matched, never copied**, so nothing the far end chose reaches the
/// log.
#[must_use]
pub fn method_error(kind: &str) -> MethodError {
    match kind {
        // RFC 8620 §3.6.2, the method-level errors any method may answer with.
        "serverUnavailable" => MethodError::ServerUnavailable,
        "serverFail" => MethodError::ServerFail,
        "serverPartialFail" => MethodError::ServerPartialFail,
        "unknownMethod" => MethodError::UnknownMethod,
        "invalidArguments" => MethodError::InvalidArguments,
        "invalidResultReference" => MethodError::InvalidResultReference,
        "forbidden" => MethodError::Forbidden,
        "accountNotFound" => MethodError::AccountNotFound,
        "accountNotSupportedByMethod" => MethodError::AccountNotSupported,
        "accountReadOnly" => MethodError::AccountReadOnly,
        // The errors of the standard methods this adapter calls (RFC 8620 §5).
        "requestTooLarge" => MethodError::RequestTooLarge,
        "cannotCalculateChanges" => MethodError::CannotCalculateChanges,
        "stateMismatch" => MethodError::StateMismatch,
        "anchorNotFound" => MethodError::AnchorNotFound,
        "unsupportedSort" => MethodError::UnsupportedSort,
        "unsupportedFilter" => MethodError::UnsupportedFilter,
        "tooManyChanges" => MethodError::TooManyChanges,
        _ => MethodError::Other,
    }
}
