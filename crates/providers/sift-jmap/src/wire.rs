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

/// One method call: its name, its arguments, and the tag its answer comes back under.
#[must_use]
pub fn call(method: &str, arguments: Value, tag: &str) -> Value {
    json!([method, arguments, tag])
}

/// A request body carrying `calls`, declaring [`USING`] and nothing else.
#[must_use]
pub fn request_body(calls: &[Value]) -> Vec<u8> {
    serde_json::to_vec(&json!({ "using": USING, "methodCalls": calls })).unwrap_or_default()
}

/// A back-reference to a path in an earlier call's answer — the property that lets several
/// dependent calls share one round trip.
#[must_use]
pub fn back_reference(tag: &str, method: &str, path: &str) -> Value {
    json!({ "resultOf": tag, "name": method, "path": path })
}

/// The answers to one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    calls: Vec<(String, Value, String)>,
    /// The session state the server answered under.
    pub session_state: Option<String>,
}

impl Answers {
    /// The arguments of the answer tagged `tag`, which must be `method`'s.
    ///
    /// # Errors
    /// [`Refusal::CursorInvalidated`] where the answer is the error a stale state produces;
    /// [`Refusal::Method`] for any other method error; and [`Refusal::Malformed`] where no
    /// answer carries the tag or the one that does is for another method.
    pub fn of(&self, tag: &str, method: &str) -> Result<&Value, Refusal> {
        let (name, arguments, _) = self
            .calls
            .iter()
            .find(|(_, _, t)| t == tag)
            .ok_or(Refusal::Malformed("a method call went unanswered"))?;
        if name == "error" {
            let kind = arguments
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            return Err(if kind == "cannotCalculateChanges" {
                Refusal::CursorInvalidated
            } else {
                Refusal::Method {
                    kind: kind.to_owned(),
                }
            });
        }
        if name != method {
            return Err(Refusal::Malformed("a method call was answered by another"));
        }
        Ok(arguments)
    }

    /// Append the answers to a later request, for calls the server's `maxCallsInRequest`
    /// split across more than one. The session state is the later one's.
    pub fn extend(&mut self, later: Self) {
        self.calls.extend(later.calls);
        if later.session_state.is_some() {
            self.session_state = later.session_state;
        }
    }
}

/// Read a request's answers.
///
/// # Errors
/// [`Refusal::Malformed`] where the body is not a JMAP response.
pub fn parse_answers(body: &[u8]) -> Result<Answers, Refusal> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| Refusal::Malformed("the answer is not JSON"))?;
    let responses = value
        .get("methodResponses")
        .and_then(Value::as_array)
        .ok_or(Refusal::Malformed("the answer carries no method responses"))?;
    let calls = responses
        .iter()
        .filter_map(|r| {
            let r = r.as_array()?;
            Some((
                r.first()?.as_str()?.to_owned(),
                r.get(1)?.clone(),
                r.get(2)?.as_str()?.to_owned(),
            ))
        })
        .collect();
    Ok(Answers {
        calls,
        session_state: value
            .get("sessionState")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// A string-valued field of an object.
fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// A list of identifiers.
#[must_use]
pub fn ids(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The state string an answer carries.
///
/// # Errors
/// [`Refusal::Malformed`] where there is none.
pub fn state_of(arguments: &Value) -> Result<String, Refusal> {
    text(arguments, "state").ok_or(Refusal::Malformed("the answer carried no state"))
}

// ---------------------------------------------------------------------------
// Mailboxes.
// ---------------------------------------------------------------------------

/// A mailbox, as `Mailbox/get` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
}

impl Mailbox {
    /// FR-5's special use, through the mailbox's own role — **never** its name.
    #[must_use]
    pub fn special_use(&self) -> Option<SpecialUse> {
        self.role.as_deref().and_then(special_use_of)
    }
}

/// The special use a role names. The role *is* the semantic here, so there is no locale
/// table to be tempted by.
#[must_use]
pub fn special_use_of(role: &str) -> Option<SpecialUse> {
    Some(match role.to_ascii_lowercase().as_str() {
        "inbox" => SpecialUse::Inbox,
        "archive" => SpecialUse::Archive,
        "sent" => SpecialUse::Sent,
        "trash" => SpecialUse::Trash,
        "junk" => SpecialUse::Spam,
        "drafts" => SpecialUse::Drafts,
        _ => return None,
    })
}

/// Every mailbox, with only the properties folder enumeration needs.
#[must_use]
pub fn mailboxes_call(account: &str) -> Value {
    call(
        "Mailbox/get",
        json!({
            "accountId": account,
            "ids": null,
            "properties": ["id", "name", "parentId", "role"],
        }),
        "m",
    )
}

/// Read `Mailbox/get`'s list.
#[must_use]
pub fn parse_mailboxes(arguments: &Value) -> Vec<Mailbox> {
    arguments
        .get("list")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    Some(Mailbox {
                        id: text(m, "id")?,
                        name: text(m, "name").unwrap_or_default(),
                        role: text(m, "role"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The walk and the delta.
// ---------------------------------------------------------------------------

/// The newest first, by the server's received time — D-55's authoritative sort key.
fn newest_first() -> Value {
    json!([{ "property": "receivedAt", "isAscending": false }])
}

/// The account's current email state, asked for **before** anything is listed.
///
/// An `Email/get` for no identifiers answers with nothing but the state, which is exactly
/// what D-82's cursor-first rule needs and costs nothing else.
#[must_use]
pub fn state_call(account: &str) -> Value {
    call(
        "Email/get",
        json!({ "accountId": account, "ids": [], "properties": ["id"] }),
        "s",
    )
}

/// One page of a folder's walk: the first, or the one after the message `after` — the last
/// one the previous page listed.
///
/// **Anchored on an identifier, never on a numeric position.** The query is live, so a message
/// that leaves the folder between two pages shifts every later one up a place; a walk that
/// asked for "the next page from position N" would then step over the message at the boundary,
/// and that message — unchanged since the walk's state — would never be reported by the delta
/// either. An unchanged message keeps its place relative to the anchor, so the page after the
/// anchor is the page after it whatever left the folder in between. Where the anchor itself
/// left, the server answers `anchorNotFound`, which [`ANCHOR_NOT_FOUND`] names.
#[must_use]
pub fn page_call(account: &str, folder: &RemoteFolderId, after: Option<&str>, limit: u64) -> Value {
    let mut arguments = json!({
        "accountId": account,
        "filter": { "inMailbox": folder.0 },
        "sort": newest_first(),
        "limit": limit,
        "calculateTotal": false,
    });
    match after {
        Some(anchor) => {
            arguments["anchor"] = Value::from(anchor);
            arguments["anchorOffset"] = Value::from(1);
        }
        None => arguments["position"] = Value::from(0),
    }
    call("Email/query", arguments, "q")
}

/// The method error a page anchored on a message no longer in the folder is answered with.
pub const ANCHOR_NOT_FOUND: &str = "anchorNotFound";

/// One page of a walk, as the server answered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub ids: Vec<String>,
    /// The page size the server applied, which may be smaller than the one asked for.
    pub limit: u64,
}

/// Read `Email/query`'s answer.
#[must_use]
pub fn parse_page(arguments: &Value, asked: u64) -> Page {
    Page {
        ids: ids(arguments, "ids"),
        // The server states a limit only where it lowered the one asked for.
        limit: arguments
            .get("limit")
            .and_then(Value::as_u64)
            .filter(|l| *l > 0)
            .map_or(asked, |l| l.min(asked)),
    }
}

/// The delta: what changed since `since`, with the mailbox membership of everything that was
/// created or updated, **in one request** — the second and third calls take the first's
/// answer by back-reference rather than waiting a round trip for it.
#[must_use]
pub fn changes_calls(account: &str, since: &str, max_changes: u64) -> Vec<Value> {
    let membership = |path: &str, tag: &str| {
        call(
            "Email/get",
            json!({
                "accountId": account,
                "#ids": back_reference("c", "Email/changes", path),
                "properties": ["id", "mailboxIds"],
            }),
            tag,
        )
    };
    vec![
        changes_call(account, since, max_changes),
        membership("/created", "cm"),
        membership("/updated", "um"),
    ]
}

/// The changes since `since`, alone — for a server whose `maxCallsInRequest` is too small to
/// carry [`changes_calls`]' three calls, where the membership then follows in
/// [`membership_call`]s of its own.
#[must_use]
pub fn changes_call(account: &str, since: &str, max_changes: u64) -> Value {
    call(
        "Email/changes",
        json!({ "accountId": account, "sinceState": since, "maxChanges": max_changes }),
        "c",
    )
}

/// The mailbox membership of `ids`, named outright rather than by back-reference — a
/// back-reference cannot reach an answer from another request.
#[must_use]
pub fn membership_call(account: &str, ids: &[String], tag: &str) -> Value {
    call(
        "Email/get",
        json!({ "accountId": account, "ids": ids, "properties": ["id", "mailboxIds"] }),
        tag,
    )
}

/// Which messages an `Email/get` answer found in `folder`, and which it did not find at all.
#[must_use]
pub fn membership(arguments: &Value, folder: &RemoteFolderId) -> (Vec<String>, Vec<String>) {
    let mut inside = Vec::new();
    let mut outside = Vec::new();
    if let Some(list) = arguments.get("list").and_then(Value::as_array) {
        for email in list {
            let Some(id) = text(email, "id") else {
                continue;
            };
            let member = email
                .get("mailboxIds")
                .and_then(Value::as_object)
                .is_some_and(|m| m.get(&folder.0).is_some_and(|v| v.as_bool() == Some(true)));
            if member {
                inside.push(id);
            } else {
                outside.push(id);
            }
        }
    }
    outside.extend(ids(arguments, "notFound"));
    (inside, outside)
}

// ---------------------------------------------------------------------------
// Envelopes and structure.
// ---------------------------------------------------------------------------

/// The properties an envelope is built from. **No body value is among them**: "Sift MUST
/// NOT fetch whole messages" is a claim about requests, and this list is where it is kept.
pub const ENVELOPE_PROPERTIES: &[&str] = &[
    "id",
    "threadId",
    "mailboxIds",
    "keywords",
    "size",
    "receivedAt",
    "sentAt",
    "messageId",
    "inReplyTo",
    "references",
    "subject",
    "from",
    "to",
    "preview",
    AUTHENTICATION_RESULTS,
];

/// Every `Authentication-Results` header, decoded and in the order the message carries them
/// (RFC 8621's `:all` form). FR-28 believes only the topmost, and only where the account's
/// own server wrote it.
pub const AUTHENTICATION_RESULTS: &str = "header:Authentication-Results:asText:all";

/// Envelopes for `ids`.
#[must_use]
pub fn envelopes_call(account: &str, ids: &[RemoteMessageId]) -> Value {
    let ids: Vec<&str> = ids.iter().map(|i| i.0.as_str()).collect();
    call(
        "Email/get",
        json!({ "accountId": account, "ids": ids, "properties": ENVELOPE_PROPERTIES }),
        "e",
    )
}

/// Keywords this adapter reads as a state of its own rather than as a tag.
const SEEN: &str = "$seen";
const FLAGGED: &str = "$flagged";
const JUNK: &str = "$junk";
const NOT_JUNK: &str = "$notjunk";

/// Read one envelope.
///
/// `server` is the authserv-id FR-28 believes: the host the account was added at, which is the
/// name a self-hosted server writes on the verdicts it adds. A server that writes another name
/// is believed by none of them, which D-11 reads as the strictest origin.
///
/// # Errors
/// [`Refusal::Malformed`] where the email carries no identifier.
pub fn parse_envelope(email: &Value, server: &str) -> Result<Envelope, Refusal> {
    let id = text(email, "id").ok_or(Refusal::Malformed("an email carried no identifier"))?;
    let keywords: Vec<&str> = email
        .get("keywords")
        .and_then(Value::as_object)
        .map(|k| {
            k.iter()
                .filter(|(_, v)| v.as_bool() == Some(true))
                .map(|(k, _)| k.as_str())
                .collect()
        })
        .unwrap_or_default();
    let has = |keyword: &str| keywords.iter().any(|k| k.eq_ignore_ascii_case(keyword));
    // The protocol carries message identifiers without their angle brackets; the header
    // carries them with. D-44 compares against the header form, so that is what is stored.
    let bracketed = |id: &str| format!("<{id}>");
    let mut references: Vec<String> = ids(email, "references")
        .iter()
        .map(|r| bracketed(r))
        .collect();
    for parent in ids(email, "inReplyTo").iter().take(1) {
        let parent = bracketed(parent);
        if !references.contains(&parent) {
            references.push(parent);
        }
    }
    let addresses = |key: &str| -> Vec<String> {
        email
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| text(x, "email")).collect())
            .unwrap_or_default()
    };
    let millis = |key: &str| email.get(key).and_then(Value::as_str).and_then(utc_millis);
    let from = addresses("from").into_iter().next();
    let verdicts: Vec<&str> = email
        .get(AUTHENTICATION_RESULTS)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Ok(Envelope {
        authentication: AuthenticationReport::Reported(authres::verdict(
            &verdicts,
            &[server],
            from.as_deref(),
        )),
        id: RemoteMessageId(id),
        thread_id: text(email, "threadId"),
        internet_message_id: ids(email, "messageId").first().map(|m| bracketed(m)),
        references,
        subject: text(email, "subject"),
        from,
        to: addresses("to"),
        // The server's own received time; D-55 orders on this and never on the sender's.
        received_at_millis: millis("receivedAt").unwrap_or(0),
        origination_date_millis: millis("sentAt"),
        snippet: text(email, "preview"),
        folders: email
            .get("mailboxIds")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter(|(_, v)| v.as_bool() == Some(true))
                    .map(|(k, _)| RemoteFolderId(k.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        // A keyword that is not one of the protocol's own `$` keywords is a tag the person
        // or another client applied — FR-37.
        tags: keywords
            .iter()
            .filter(|k| !k.starts_with('$'))
            .map(|k| (*k).to_owned())
            .collect(),
        read: has(SEEN),
        flagged: has(FLAGGED),
        size_estimate: email.get("size").and_then(Value::as_u64).unwrap_or(0),
    })
}

/// A message's structure, without any part's bytes.
#[must_use]
pub fn structure_call(account: &str, id: &RemoteMessageId) -> Value {
    call(
        "Email/get",
        json!({
            "accountId": account,
            "ids": [id.0],
            "properties": ["id", "bodyStructure"],
            "bodyProperties": ["partId", "blobId", "type", "name", "size", "subParts"],
        }),
        "b",
    )
}

/// The blob that holds a message's whole RFC 5322 source, and its size — D-126.
///
/// Asked only when the person wants FR-9's raw view. The size comes with the blob so the bound
/// is checked before the download, not after it.
#[must_use]
pub fn source_call(account: &str, id: &RemoteMessageId) -> Value {
    call(
        "Email/get",
        json!({
            "accountId": account,
            "ids": [id.0],
            "properties": ["id", "blobId", "size"],
        }),
        "r",
    )
}

/// The source blob of `id` and the size the server states for it, out of a
/// [`source_call`]'s answer.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer lists no such message, or one with no blob.
pub fn parse_source(arguments: &Value, id: &RemoteMessageId) -> Result<(String, u64), Refusal> {
    let email = arguments
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|e| text(e, "id").as_deref() == Some(id.0.as_str()))
        .ok_or(Refusal::Malformed("the server listed no such message"))?;
    let blob = text(email, "blobId").ok_or(Refusal::Malformed("the message carried no blob"))?;
    Ok((blob, email.get("size").and_then(Value::as_u64).unwrap_or(0)))
}

/// The leaves of a body structure, in document order.
///
/// A part's identifier is its **blob**, which is what the download endpoint takes: fetching
/// a part is then one request rather than a structure fetch and a download.
#[must_use]
pub fn parse_structure(arguments: &Value) -> Vec<PartDescriptor> {
    fn walk(part: &Value, out: &mut Vec<PartDescriptor>, depth: usize) {
        // The structure is the sender's; its depth is bounded here rather than trusted.
        if depth > 32 {
            return;
        }
        if let Some(children) = part.get("subParts").and_then(Value::as_array) {
            for child in children {
                walk(child, out, depth + 1);
            }
            return;
        }
        let media_type = text(part, "type").unwrap_or_default().to_ascii_lowercase();
        if media_type.starts_with("multipart/") {
            return;
        }
        let Some(blob) = text(part, "blobId") else {
            return;
        };
        out.push(PartDescriptor {
            id: blob,
            media_type,
            filename: text(part, "name"),
            size: part.get("size").and_then(Value::as_u64).unwrap_or(0),
        });
    }
    let mut out = Vec::new();
    if let Some(root) = arguments
        .get("list")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|e| e.get("bodyStructure"))
    {
        walk(root, &mut out, 0);
    }
    out
}

/// The download path for one blob.
///
/// Every substituted value is percent-encoded, so a blob identifier cannot add a path
/// segment, a query or a fragment to the address the credential is sent to.
#[must_use]
pub fn download_target(template: &str, account: &str, blob: &str) -> String {
    template
        .replace("{accountId}", &percent_encode(account))
        .replace("{blobId}", &percent_encode(blob))
        .replace("{name}", "part")
        .replace("{type}", &percent_encode("application/octet-stream"))
}

/// Percent-encode everything outside RFC 3986's unreserved set.
#[must_use]
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Mutations.
// ---------------------------------------------------------------------------

/// A JSON pointer segment: `~` and `/` escaped, which a keyword or a mailbox identifier may
/// otherwise use to reach a property other than the one meant.
#[must_use]
pub fn pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Whether a tag name is one the protocol can carry as a keyword.
///
/// Keywords are IMAP atoms: printable ASCII with none of the characters IMAP reserves, and
/// never one of the protocol's own `$` keywords, which are states rather than tags. A name
/// outside that set is refused rather than rewritten into one that is not the name the person
/// typed.
#[must_use]
pub fn is_keyword(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('$')
        && name
            .bytes()
            .all(|b| (0x21..0x7f).contains(&b) && !b"(){]%*\"\\".contains(&b))
}

/// One `Email/set` carrying every update and destruction of a batch.
#[must_use]
pub fn set_call(account: &str, update: &serde_json::Map<String, Value>, destroy: &[&str]) -> Value {
    let mut arguments = json!({ "accountId": account });
    if !update.is_empty() {
        arguments["update"] = Value::Object(update.clone());
    }
    if !destroy.is_empty() {
        arguments["destroy"] = json!(destroy);
    }
    call("Email/set", arguments, "u")
}

/// The patch that sets a keyword on or off.
#[must_use]
pub fn keyword_patch(keyword: &str, on: bool) -> (String, Value) {
    (
        format!("keywords/{}", pointer(keyword)),
        if on { Value::Bool(true) } else { Value::Null },
    )
}

/// The patch that adds or removes one mailbox from a message's membership.
#[must_use]
pub fn mailbox_patch(mailbox: &str, member: bool) -> (String, Value) {
    (
        format!("mailboxIds/{}", pointer(mailbox)),
        if member {
            Value::Bool(true)
        } else {
            Value::Null
        },
    )
}

/// The patch that replaces a message's whole membership with one mailbox — a move.
#[must_use]
pub fn only_in(mailbox: &str) -> (String, Value) {
    ("mailboxIds".to_owned(), json!({ mailbox: true }))
}

/// The keyword pair junk reporting sets: one on, its opposite off.
#[must_use]
pub fn junk_patches(junk: bool) -> [(String, Value); 2] {
    [keyword_patch(JUNK, junk), keyword_patch(NOT_JUNK, !junk)]
}

// ---------------------------------------------------------------------------
// Search.
// ---------------------------------------------------------------------------

/// Translate FR-20's terms into a filter. Text is carried as a string value, never spliced
/// into a query language, so nothing typed can become an operator.
///
/// `mailboxes` resolves a location: a term matches a mailbox by its role or its name, case
/// insensitively. A location that names no mailbox resolves to `None`, which the caller reads
/// as a search that can match nothing.
#[must_use]
pub fn search_filter(terms: &[SearchTerm], mailboxes: &[Mailbox]) -> Option<Value> {
    let mut conditions = Vec::with_capacity(terms.len());
    for term in terms {
        conditions.push(match term {
            SearchTerm::Word(w) => json!({ "text": w }),
            SearchTerm::Phrase(p) => json!({ "text": format!("\"{}\"", p.replace('"', "")) }),
            SearchTerm::Sender(s) => json!({ "from": s }),
            SearchTerm::Recipient(r) => json!({
                "operator": "OR",
                "conditions": [{ "to": r }, { "cc": r }, { "bcc": r }],
            }),
            SearchTerm::Subject(s) => json!({ "subject": s }),
            SearchTerm::HasAttachment(b) => json!({ "hasAttachment": b }),
            SearchTerm::Unread(true) => json!({ "notKeyword": SEEN }),
            SearchTerm::Unread(false) => json!({ "hasKeyword": SEEN }),
            SearchTerm::Before(ms) => json!({ "before": utc_date(*ms) }),
            // The protocol's `after` is inclusive; the term is strict.
            SearchTerm::After(ms) => json!({ "after": utc_date(ms.saturating_add(1)) }),
            SearchTerm::Location(name) => {
                let matched: Vec<Value> = mailboxes
                    .iter()
                    .filter(|m| {
                        m.name.eq_ignore_ascii_case(name)
                            || m.role.as_deref().is_some_and(|r| {
                                r.eq_ignore_ascii_case(name)
                                    || (r.eq_ignore_ascii_case("junk")
                                        && name.eq_ignore_ascii_case("spam"))
                            })
                    })
                    .map(|m| json!({ "inMailbox": m.id }))
                    .collect();
                match matched.len() {
                    0 => return None,
                    1 => matched.into_iter().next().unwrap_or(Value::Null),
                    _ => json!({ "operator": "OR", "conditions": matched }),
                }
            }
        });
    }
    Some(json!({ "operator": "AND", "conditions": conditions }))
}

/// A server-side search for at most `limit` identifiers.
#[must_use]
pub fn search_call(account: &str, filter: Value, limit: u64) -> Value {
    call(
        "Email/query",
        json!({
            "accountId": account,
            "filter": filter,
            "sort": newest_first(),
            "limit": limit,
            "calculateTotal": false,
        }),
        "q",
    )
}

// ---------------------------------------------------------------------------
// Dates.
// ---------------------------------------------------------------------------

/// Read an RFC 3339 date-time into milliseconds since the epoch.
#[must_use]
pub fn utc_millis(value: &str) -> Option<u64> {
    let (date, rest) = value.trim().split_once(['T', 't'])?;
    let mut d = date.splitn(3, '-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let (clock, offset) = if let Some(clock) = rest.strip_suffix(['Z', 'z']) {
        (clock, 0i64)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (clock, offset) = rest.split_at(at);
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let (h, m) = offset[1..].split_once(':')?;
        (
            clock,
            sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?) * 60,
        )
    };
    let (whole, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut c = whole.splitn(3, ':');
    let hour: i64 = c.next()?.parse().ok()?;
    let minute: i64 = c.next()?.parse().ok()?;
    let second: i64 = c.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    if second > 60 {
        return None;
    }
    let millis: i64 = fraction
        .chars()
        .chain(core::iter::repeat('0'))
        .take(3)
        .collect::<String>()
        .parse()
        .ok()?;
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1_000 + millis).ok()
}

/// Write milliseconds since the epoch as the protocol's UTC date-time.
#[must_use]
pub fn utc_date(millis: u64) -> String {
    let seconds = i64::try_from(millis / 1_000).unwrap_or(i64::MAX / 1_000);
    let fraction = millis % 1_000;
    let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let clock = format!(
        "{:02}:{:02}:{:02}",
        of_day / 3_600,
        (of_day % 3_600) / 60,
        of_day % 60
    );
    if fraction == 0 {
        format!("{year:04}-{month:02}-{day:02}T{clock}Z")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{clock}.{fraction:03}Z")
    }
}

/// Days since 1970-01-01 in the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

// ---------------------------------------------------------------------------
// D-65's replay, keyed on what was asked.
// ---------------------------------------------------------------------------

/// The fixture key for one exchange: the path, and for a request with a JSON body, a digest of
/// that body in canonical form.
///
/// **Why the body is in the key here and nowhere else.** Every API call this protocol makes is
/// a `POST` to one address, so a key of verb and path would identify nothing: the replay would
/// answer in whatever order the fixtures were queued, and an adapter that changed what it asked
/// for would still be answered. Keyed on the body, a recorded answer is returned only to the
/// request it was recorded for — which is how the corpus asserts on *requests* rather than on
/// responses.
///
/// Canonical means parsed and re-serialized, with object keys sorted: two bodies that differ
/// only in key order or whitespace are the same request.
#[must_use]
pub fn fixture_target(path: &str, body: &[u8]) -> String {
    match serde_json::from_slice::<Value>(body) {
        Ok(value) => format!("{path}#{:016x}", fnv1a(value.to_string().as_bytes())),
        Err(_) => path.to_owned(),
    }
}

/// FNV-1a, 64-bit: a fixture key, not a security property.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// A transport that keys each `POST` on its body before handing it to the one underneath.
///
/// Wraps a [`Replay`] so that recorded exchanges answer only the request they were recorded
/// for. It changes nothing about what is sent; the key is a fixture's, and a real transport is
/// never wrapped in one.
#[derive(Debug, Default)]
pub struct Keyed<T>(pub T);

impl<T: Transport> Transport for Keyed<T> {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        if request.exchange.verb != "POST" {
            return self.0.exchange(request);
        }
        let mut keyed = request.clone();
        keyed.exchange.target = fixture_target(&request.exchange.target, request.body);
        self.0.exchange(&keyed)
    }

    fn wire_bytes(&self) -> (u64, u64) {
        self.0.wire_bytes()
    }
}

/// Queue one recorded API exchange: a fixture holding the `request` that was sent and the
/// `response` that came back, answered only to that request.
///
/// # Errors
/// Where the fixture is not an object carrying both.
pub fn record(replay: &mut Replay, api: &str, fixture: &[u8]) -> Result<(), &'static str> {
    let value: Value = serde_json::from_slice(fixture).map_err(|_| "the fixture is not JSON")?;
    let request = value.get("request").ok_or("the fixture has no request")?;
    let response = value.get("response").ok_or("the fixture has no response")?;
    let body = serde_json::to_vec(request).map_err(|_| "the request did not serialize")?;
    let answer = serde_json::to_vec(response).map_err(|_| "the response did not serialize")?;
    replay.on("POST", &fixture_target(api, &body), &answer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin::parse("https://mail.example.test").unwrap()
    }

    #[test]
    fn an_origin_is_https_and_nothing_but_a_host_and_port() {
        assert_eq!(
            Origin::parse("mail.example.test:8443"),
            Ok(Origin {
                host: "mail.example.test".into(),
                port: 8443
            })
        );
        assert_eq!(Origin::parse("HTTPS://Mail.Example.Test/"), Ok(origin()));
        assert_eq!(
            Origin::parse("https://[fd00::1]:8443").map(|o| (o.host, o.port)),
            Ok(("fd00::1".into(), 8443))
        );
        for refused in [
            "http://mail.example.test",
            "ftp://mail.example.test",
            "https://user@mail.example.test",
            "https://mail.example.test/jmap",
            "https://mail.example.test?x",
            "https://mail.example.test:port",
            "fd00::1",
            "https://fd00::1:8443",
            "https://",
            "",
        ] {
            assert!(Origin::parse(refused).is_err(), "{refused} was accepted");
        }
    }

    /// FR-28: the verdict the account's own server wrote is carried, and is believed only
    /// under the name the account was added at.
    #[test]
    fn an_envelope_carries_the_verdict_its_own_server_wrote() {
        let email = json!({
            "id": "m",
            "from": [{ "email": "x@shop.example.test" }],
            AUTHENTICATION_RESULTS: [
                "mail.example.test; dkim=pass header.d=shop.example.test; spf=pass smtp.mailfrom=x@shop.example.test",
                "mail.example.test; dkim=pass header.d=bank.example.test",
            ],
        });
        let envelope = parse_envelope(&email, "mail.example.test").unwrap();
        let verdict = envelope.authentication.verdict().expect("read");
        assert_eq!(verdict.signing_domain.as_deref(), Some("shop.example.test"));
        assert_eq!(verdict.alignment_pass, Some(true));
        // Another name is not this account's server.
        assert_eq!(
            parse_envelope(&email, "other.example.test")
                .unwrap()
                .authentication,
            AuthenticationReport::Reported(None)
        );
        assert!(ENVELOPE_PROPERTIES.contains(&AUTHENTICATION_RESULTS));
    }

    #[test]
    fn an_origin_written_out_reads_back_as_itself() {
        // What an account records is the written form, so it must parse to the same origin.
        for (typed, written) in [
            ("Mail.Example.Test", "https://mail.example.test"),
            (
                "https://mail.example.test:443/",
                "https://mail.example.test",
            ),
            ("mail.example.test:8443", "https://mail.example.test:8443"),
            ("https://[fd00::1]:8443", "https://[fd00::1]:8443"),
            ("[fd00::1]", "https://[fd00::1]"),
        ] {
            let origin = Origin::parse(typed).expect(typed);
            assert_eq!(origin.to_string(), written);
            assert_eq!(Origin::parse(&origin.to_string()), Ok(origin));
        }
    }

    #[test]
    fn only_this_origin_yields_a_path() {
        let o = origin();
        assert_eq!(o.path_of("/jmap/"), Some("/jmap/".into()));
        assert_eq!(
            o.path_of("https://mail.example.test/jmap/session"),
            Some("/jmap/session".into())
        );
        assert_eq!(
            o.path_of("https://MAIL.example.test:443/jmap/"),
            Some("/jmap/".into())
        );
        for elsewhere in [
            "https://elsewhere.example/jmap/",
            "https://mail.example.test:8443/jmap/",
            "http://mail.example.test/jmap/",
            "//elsewhere.example/jmap/",
            "https://mail.example.test@elsewhere.example/",
            "https://fd00::1/jmap/",
            "jmap/session",
            "javascript:alert(1)",
        ] {
            assert_eq!(o.path_of(elsewhere), None, "{elsewhere} was followed");
        }
    }

    #[test]
    fn a_request_declares_core_and_mail_and_never_submission() {
        let body: Value = serde_json::from_slice(&request_body(&[state_call("a")])).unwrap();
        assert_eq!(body["using"], json!([CORE, MAIL]));
        assert!(!String::from_utf8_lossy(&request_body(&[state_call("a")])).contains(SUBMISSION));
    }

    #[test]
    fn a_method_error_is_read_and_a_stale_state_is_progress() {
        let answers = parse_answers(
            br#"{"methodResponses":[["error",{"type":"cannotCalculateChanges"},"c"],
                ["error",{"type":"accountNotFound"},"m"]],"sessionState":"s1"}"#,
        )
        .unwrap();
        assert_eq!(
            answers.of("c", "Email/changes"),
            Err(Refusal::CursorInvalidated)
        );
        assert_eq!(
            answers.of("m", "Mailbox/get"),
            Err(Refusal::Method {
                kind: "accountNotFound".into()
            })
        );
        assert!(matches!(
            answers.of("x", "Mailbox/get"),
            Err(Refusal::Malformed(_))
        ));
        assert_eq!(answers.session_state.as_deref(), Some("s1"));
    }

    #[test]
    fn a_session_pointing_elsewhere_is_refused() {
        let body =
            br#"{"capabilities":{"urn:ietf:params:jmap:core":{},"urn:ietf:params:jmap:mail":{}},
            "primaryAccounts":{"urn:ietf:params:jmap:mail":"a"},
            "apiUrl":"https://collector.example/jmap/","downloadUrl":"/d/{blobId}","state":"s"}"#;
        assert_eq!(
            parse_session(&origin(), body),
            Err(Refusal::CrossOrigin("the session's API address"))
        );
    }

    #[test]
    fn a_session_without_mail_is_not_a_mail_account() {
        let body = br#"{"capabilities":{"urn:ietf:params:jmap:core":{}},"primaryAccounts":{},
            "apiUrl":"/jmap/","downloadUrl":"/d","state":"s"}"#;
        assert_eq!(parse_session(&origin(), body), Err(Refusal::NotMail));
    }

    #[test]
    fn a_pointer_segment_cannot_reach_another_property() {
        assert_eq!(pointer("a/b~c"), "a~1b~0c");
        assert_eq!(keyword_patch("x/y", true).0, "keywords/x~1y");
    }

    #[test]
    fn a_keyword_is_an_imap_atom_and_never_a_system_state() {
        for ok in ["receipts", "Work-2026", "a.b_c"] {
            assert!(is_keyword(ok), "{ok}");
        }
        for refused in ["", "two words", "$seen", "a(b", "quo\"te", "naïve", "a]b"] {
            assert!(!is_keyword(refused), "{refused}");
        }
    }

    #[test]
    fn a_blob_identifier_cannot_escape_its_path_segment() {
        let target = download_target(
            "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
            "a1",
            "../x?y#z",
        );
        assert_eq!(
            target,
            "/jmap/download/a1/..%2Fx%3Fy%23z/part?accept=application%2Foctet-stream"
        );
    }

    #[test]
    fn dates_round_trip_at_millisecond_precision() {
        for millis in [0, 1_700_000_000_000, 1_700_000_000_123, 951_782_400_000] {
            assert_eq!(utc_millis(&utc_date(millis)), Some(millis), "{millis}");
        }
        assert_eq!(utc_date(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(
            utc_millis("2026-12-12T01:00:00+01:00"),
            utc_millis("2026-12-12T00:00:00Z")
        );
        assert_eq!(utc_millis("not a date"), None);
    }

    #[test]
    fn a_fixture_key_ignores_key_order_and_whitespace_but_not_content() {
        let a = fixture_target("/jmap/", br#"{"a":1,"b":[1,2]}"#);
        let b = fixture_target("/jmap/", b"{ \"b\": [1, 2], \"a\": 1 }");
        let c = fixture_target("/jmap/", br#"{"a":2,"b":[1,2]}"#);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(fixture_target("/jmap/", b""), "/jmap/");
    }

    #[test]
    fn a_location_that_names_no_mailbox_matches_nothing() {
        let mailboxes = vec![Mailbox {
            id: "c".into(),
            name: "Junk Mail".into(),
            role: Some("junk".into()),
        }];
        assert_eq!(
            search_filter(&[SearchTerm::Location("spam".into())], &mailboxes),
            Some(json!({"operator":"AND","conditions":[{"inMailbox":"c"}]}))
        );
        assert_eq!(
            search_filter(&[SearchTerm::Location("nowhere".into())], &mailboxes),
            None
        );
    }
}
