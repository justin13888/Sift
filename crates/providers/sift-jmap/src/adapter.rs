//! The adapter itself: the contract's responsibilities over one transport, to one origin.

use base64::Engine as _;
use core::cell::{OnceCell, RefCell};
use serde_json::Value;
use sift_foundation::limits::{L26_BACKFILL_PAGE, L32_SERVER_SEARCH_HITS, L36_RAW_SOURCE_BYTES};
use sift_provider::adapter::{
    Adapter, Change, Cursor, Delta, Envelope, Failure, MutationOutcome, Operation, PartDescriptor,
    Provenance, Reason, RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::{Capabilities, Magnitude, MagnitudeSource};
use sift_provider::transport::{Request, Response, Transport, TransportError};

use crate::wire::{self, Answers, Mailbox, Origin, Refusal, Session};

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

/// Where a folder is in its walk, carried in the opaque cursor.
///
/// **The state is acquired before the walk starts and carried through it unchanged** — D-82's
/// cursor-first rule made structural: the only way to reach live is to have been holding a
/// state the whole time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    /// The email state the delta resumes from.
    pub state: String,
    /// `Some` while the walk is still going: the identifier of the last message it listed, which
    /// the next page is anchored after.
    pub walked: Option<String>,
}

impl Position {
    #[must_use]
    pub fn encode(&self) -> Cursor {
        let mut value = serde_json::Map::new();
        value.insert(
            "phase".into(),
            Value::from(if self.walked.is_some() {
                "backfill"
            } else {
                "live"
            }),
        );
        value.insert("state".into(), Value::from(self.state.clone()));
        if let Some(after) = &self.walked {
            value.insert("after".into(), Value::from(after.clone()));
        }
        Cursor(serde_json::to_vec(&value).unwrap_or_default())
    }

    /// # Errors
    /// [`Refusal::Malformed`] where the stored cursor is not one this adapter wrote.
    pub fn decode(cursor: &Cursor) -> Result<Self, Refusal> {
        let value: Value = serde_json::from_slice(&cursor.0)
            .map_err(|_| Refusal::Malformed("the stored cursor is not one this adapter wrote"))?;
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .ok_or(Refusal::Malformed("the stored cursor carried no state"))?
            .to_owned();
        let walked = match value.get("phase").and_then(Value::as_str) {
            Some("backfill") => Some(
                value
                    .get("after")
                    .and_then(Value::as_str)
                    .ok_or(Refusal::Malformed("the stored walk carried no anchor"))?
                    .to_owned(),
            ),
            Some("live") => None,
            _ => return Err(Refusal::Malformed("the stored cursor carried no phase")),
        };
        Ok(Self { state, walked })
    }
}

/// The adapter.
///
/// The transport is behind a cell because the contract takes `&self` — the adapter is a
/// **plan executor**, and the layers above hold every durable thing it produces. What it
/// caches — the session and the mailbox list — is re-read from the server whenever it could
/// have gone stale.
pub struct Jmap<T: Transport> {
    transport: RefCell<T>,
    /// The one origin the credential may be sent to. Taken from the caller.
    origin: Origin,
    username: String,
    /// Replaced by the credential broker, the only place a secret comes from.
    password: RefCell<String>,
    session: RefCell<Option<Session>>,
    mailboxes: RefCell<Vec<Mailbox>>,
    /// The table [`crate::capabilities`] declares, which is what is planned against until the
    /// session has been read.
    declared: Capabilities,
    /// The table as the session refined it. Set once, from the first session read.
    discovered: OnceCell<Capabilities>,
}

impl<T: Transport> core::fmt::Debug for Jmap<T> {
    // The password is never printed, and neither is the user name: a debug line is the kind of
    // thing that ends up in a diagnostic log.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Jmap")
            .field("origin", &self.origin)
            .field("session", &self.session.borrow().is_some())
            .field("mailboxes", &self.mailboxes.borrow().len())
            .finish_non_exhaustive()
    }
}

impl<T: Transport> Jmap<T> {
    /// An adapter for the account `username` holds at `origin`, reached over `transport`.
    ///
    /// `transport` must already be bound to `origin`: the adapter sends paths, and the
    /// transport decides which host they reach. Nothing is sent until the first operation.
    #[must_use]
    pub fn new(transport: T, origin: Origin, username: &str, password: &str) -> Self {
        Self {
            transport: RefCell::new(transport),
            origin,
            username: username.to_owned(),
            password: RefCell::new(password.to_owned()),
            session: RefCell::new(None),
            mailboxes: RefCell::new(Vec::new()),
            declared: crate::capabilities(),
            discovered: OnceCell::new(),
        }
    }

    /// The transport, for a test that needs to assert on what was *asked for*.
    #[must_use]
    pub fn transport(&self) -> core::cell::Ref<'_, T> {
        self.transport.borrow()
    }

    /// The origin this account was added at.
    #[must_use]
    pub const fn origin(&self) -> &Origin {
        &self.origin
    }

    fn send(&self, request: Request<'_>) -> Result<Response, JmapError> {
        // A user name with a colon cannot be carried by Basic authentication at all: the
        // server would read a different user and a different password.
        if self.username.contains(':') {
            return Err(JmapError::Unsupported(
                "a user name may not contain a colon",
            ));
        }
        let credential = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            self.username,
            self.password.borrow()
        ));
        let request = request.header("authorization", &format!("Basic {credential}"));
        let response = self.transport.borrow_mut().exchange(&request)?;
        if response.status == 401 {
            return Err(JmapError::CredentialRejected);
        }
        Ok(response)
    }

    /// Discover the session, following redirects **within this origin only**.
    ///
    /// The transport follows no redirect of its own, so this is the only place one is
    /// followed. A redirect to another origin is refused before anything is sent there — the
    /// credential is a password, and a server that can redirect discovery elsewhere could
    /// otherwise collect it.
    fn discover(&self) -> Result<Session, JmapError> {
        let mut target = wire::WELL_KNOWN.to_owned();
        for _ in 0..=wire::MAX_REDIRECTS {
            let response =
                self.send(Request::new("GET", &target).header("accept", "application/json"))?;
            match response.status {
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .header("location")
                        .ok_or(Refusal::Malformed("a redirect named nowhere"))?;
                    target = self
                        .origin
                        .path_of(location)
                        .ok_or(Refusal::CrossOrigin("session discovery's redirect"))?;
                }
                s if (200..300).contains(&s) => {
                    return Ok(wire::parse_session(&self.origin, &response.body)?);
                }
                s => return Err(wire::refusal(s, &response.body).into()),
            }
        }
        Err(Refusal::Malformed("session discovery redirected too many times").into())
    }

    /// The session, read once and again whenever the server says it changed.
    ///
    /// # Errors
    /// See [`JmapError`].
    pub fn session(&self) -> Result<Session, JmapError> {
        if let Some(session) = self.session.borrow().as_ref() {
            return Ok(session.clone());
        }
        let session = self.discover()?;
        let _ = self.discovered.set(self.refine(&session));
        *self.session.borrow_mut() = Some(session.clone());
        Ok(session)
    }

    /// The declared table, refined by what the session advertises.
    ///
    /// JMAP is the one provider whose limits are **fetched rather than assumed**: the session
    /// states how many objects one call may get or set, and Q-9's batch size is the smaller of
    /// the two rather than the conservative default every other adapter plans against.
    fn refine(&self, session: &Session) -> Capabilities {
        let mut table = self.declared.clone();
        // The server states it, in the protocol's own terms, for this account — which is the
        // claim `Published` makes, rather than a number somebody chose.
        table.max_batch_size = Magnitude::Known {
            value: session.max_objects_in_get.min(session.max_objects_in_set),
            source: MagnitudeSource::Published,
        };
        table
    }

    /// `calls`, answered — in one request, or in as many as the session's
    /// `maxCallsInRequest` requires, sent in order so the calls are still processed in order.
    ///
    /// A server refuses a request carrying more calls than it advertises as a whole, so
    /// exceeding the limit would fail every sync. A split request cannot carry a
    /// back-reference from one part to another; a caller that uses them checks the limit
    /// first, as [`Self::live`] does.
    fn call(&self, calls: &[Value]) -> Result<Answers, JmapError> {
        let session = self.session()?;
        let per = usize::try_from(session.max_calls_in_request)
            .unwrap_or(usize::MAX)
            .max(1);
        let mut answered: Option<Answers> = None;
        for part in calls.chunks(per) {
            let answers = self.request(&session, part)?;
            match answered.as_mut() {
                Some(earlier) => earlier.extend(answers),
                None => answered = Some(answers),
            }
        }
        answered.ok_or_else(|| Refusal::Malformed("a request carried no method call").into())
    }

    /// One request carrying `calls`, answered.
    fn request(&self, session: &Session, calls: &[Value]) -> Result<Answers, JmapError> {
        let body = wire::request_body(calls);
        let response = self.send(
            Request::new("POST", &session.api)
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .body(&body),
        )?;
        if !response.is_success() {
            return Err(wire::refusal(response.status, &response.body).into());
        }
        let answers = wire::parse_answers(&response.body)?;
        // The session changed under us — an account added, a URL moved. Read it again before
        // the next request rather than continuing on a stale one.
        if answers
            .session_state
            .as_deref()
            .is_some_and(|s| s != session.state)
        {
            *self.session.borrow_mut() = None;
        }
        Ok(answers)
    }

    fn load_mailboxes(&self) -> Result<Vec<Mailbox>, JmapError> {
        let account = self.session()?.account;
        let answers = self.call(&[wire::mailboxes_call(&account)])?;
        let mailboxes = wire::parse_mailboxes(answers.of("m", "Mailbox/get")?);
        self.mailboxes.borrow_mut().clone_from(&mailboxes);
        Ok(mailboxes)
    }

    fn mailboxes(&self) -> Result<Vec<Mailbox>, JmapError> {
        let cached = self.mailboxes.borrow().clone();
        if cached.is_empty() {
            self.load_mailboxes()
        } else {
            Ok(cached)
        }
    }

    fn page_size(session: &Session) -> u64 {
        L26_BACKFILL_PAGE.min(u64::from(session.max_objects_in_get))
    }

    /// The first page of a walk, with the state taken **in the same request and before it**.
    ///
    /// Method calls in one request are processed in order, so the state the first call reads
    /// is one the second call's listing cannot have run ahead of.
    fn begin(&self, folder: &RemoteFolderId) -> Result<Delta, JmapError> {
        let session = self.session()?;
        let limit = Self::page_size(&session);
        let answers = self.call(&[
            wire::state_call(&session.account),
            wire::page_call(&session.account, folder, None, limit),
        ])?;
        let state = wire::state_of(answers.of("s", "Email/get")?)?;
        let page = wire::parse_page(answers.of("q", "Email/query")?, limit);
        Ok(Self::walked(state, page))
    }

    /// The page after `after`, on the state the walk began with.
    ///
    /// Where `after` has itself left the folder since the last page, there is nothing left to
    /// anchor on, and the walk starts again from the top **on the same state**. Listing a
    /// message twice discovers it twice, which costs a request and changes nothing; stepping
    /// over one loses it for good, because the delta only reports what changed. Everything
    /// that did change since the state, the anchor included, the delta reports as usual.
    fn backfill(
        &self,
        folder: &RemoteFolderId,
        state: &str,
        after: &str,
    ) -> Result<Delta, JmapError> {
        let session = self.session()?;
        let limit = Self::page_size(&session);
        let answers = self.call(&[wire::page_call(
            &session.account,
            folder,
            Some(after),
            limit,
        )])?;
        let page = match answers.of("q", "Email/query") {
            Ok(page) => wire::parse_page(page, limit),
            Err(Refusal::Method { kind }) if kind == wire::ANCHOR_NOT_FOUND => {
                let answers =
                    self.call(&[wire::page_call(&session.account, folder, None, limit)])?;
                wire::parse_page(answers.of("q", "Email/query")?, limit)
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self::walked(state.to_owned(), page))
    }

    fn walked(state: String, page: wire::Page) -> Delta {
        let count = page.ids.len() as u64;
        // A full page may have more behind it; a short one is the end.
        let more = count > 0 && count >= page.limit;
        let after = page.ids.last().cloned();
        Delta {
            changes: page
                .ids
                .into_iter()
                .map(|id| Change::Present {
                    id: RemoteMessageId(id),
                    // A backfill discovers. Only the delta delivers.
                    provenance: Provenance::Discovered,
                })
                .collect(),
            next: Position {
                state,
                walked: after.filter(|_| more),
            }
            .encode(),
            more,
        }
    }

    fn live(&self, folder: &RemoteFolderId, since: &str) -> Result<Delta, JmapError> {
        let session = self.session()?;
        let max_changes = Self::page_size(&session);
        let joined = session.max_calls_in_request >= 3;
        let answers = if joined {
            self.call(&wire::changes_calls(&session.account, since, max_changes))?
        } else {
            self.call(&[wire::changes_call(&session.account, since, max_changes)])?
        };
        // Read first, so a stale state is reported as itself rather than as the error its
        // back-references produce.
        let changes = answers.of("c", "Email/changes")?;
        // A server too small for the three calls in one request gets the membership in a
        // request of its own, naming the identifiers the changes answered with.
        let fetched;
        let membership = if joined {
            &answers
        } else {
            fetched = self.call(&[
                wire::membership_call(&session.account, &wire::ids(changes, "created"), "cm"),
                wire::membership_call(&session.account, &wire::ids(changes, "updated"), "um"),
            ])?;
            &fetched
        };
        let new_state = changes
            .get("newState")
            .and_then(Value::as_str)
            .ok_or(Refusal::Malformed("the changes carried no new state"))?
            .to_owned();
        let more = changes
            .get("hasMoreChanges")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (created_in, _) = wire::membership(membership.of("cm", "Email/get")?, folder);
        let (updated_in, updated_out) = wire::membership(membership.of("um", "Email/get")?, folder);

        let mut out = Vec::new();
        // An arrival in this folder was delivered. One created elsewhere is not this folder's
        // business at all.
        out.extend(created_in.into_iter().map(|id| Change::Present {
            id: RemoteMessageId(id),
            provenance: Provenance::Delivered,
        }));
        // An update that leaves a message here may have moved it here, so it is re-read as
        // present — discovered, never delivered, because a move is not a delivery. One that
        // leaves it elsewhere is a removal from this folder, which is a no-op where it was never
        // in it.
        out.extend(updated_in.into_iter().map(|id| Change::Present {
            id: RemoteMessageId(id),
            provenance: Provenance::Discovered,
        }));
        out.extend(
            updated_out
                .into_iter()
                .chain(wire::ids(changes, "destroyed"))
                .map(|id| Change::Removed {
                    id: RemoteMessageId(id),
                }),
        );
        Ok(Delta {
            changes: out,
            next: Position {
                state: new_state,
                walked: None,
            }
            .encode(),
            more,
        })
    }

    /// The patch one intent resolves to, or the outcome it settles at without a request.
    fn patch(
        &self,
        operation: &Operation,
        mailboxes: &[Mailbox],
    ) -> Result<serde_json::Map<String, Value>, MutationOutcome> {
        let role = |role: &str| {
            mailboxes
                .iter()
                .find(|m| {
                    m.role
                        .as_deref()
                        .is_some_and(|r| r.eq_ignore_ascii_case(role))
                })
                .map(|m| m.id.clone())
        };
        let mut patch = serde_json::Map::new();
        let mut set = |(path, value): (String, Value)| {
            patch.insert(path, value);
        };
        match operation {
            // Leaving the inbox, which is what `RemoveFromInbox` declares — and landing in the
            // archive mailbox where the account has one, because a message the protocol
            // requires to be in at least one mailbox cannot be left in none.
            Operation::Archive => {
                set(wire::mailbox_patch(
                    &role("inbox").ok_or(MutationOutcome::Refused)?,
                    false,
                ));
                if let Some(archive) = role("archive") {
                    set(wire::mailbox_patch(&archive, true));
                }
            }
            Operation::DeleteToTrash => {
                set(wire::only_in(
                    &role("trash").ok_or(MutationOutcome::Refused)?,
                ));
            }
            Operation::MoveTo(folder) => set(wire::only_in(&folder.0)),
            Operation::SetRead(read) => set(wire::keyword_patch("$seen", *read)),
            Operation::SetFlagged(flagged) => set(wire::keyword_patch("$flagged", *flagged)),
            Operation::AddTag(name) | Operation::RemoveTag(name) => {
                // L-15's bound and the capability first, then the protocol's own charset.
                if !self.capabilities().accepts_tag_name(name) || !wire::is_keyword(name) {
                    return Err(MutationOutcome::Refused);
                }
                set(wire::keyword_patch(
                    name,
                    matches!(operation, Operation::AddTag(_)),
                ));
            }
            // The standard junk keywords are the report; the move to the junk mailbox is what
            // a person sees happen, and the account may not have one to move to.
            Operation::ReportJunk => {
                for p in wire::junk_patches(true) {
                    set(p);
                }
                if let Some(junk) = role("junk") {
                    set(wire::only_in(&junk));
                }
            }
            Operation::ReportNotJunk => {
                for p in wire::junk_patches(false) {
                    set(p);
                }
                if let Some(inbox) = role("inbox") {
                    set(wire::only_in(&inbox));
                }
            }
            // Handled as a destruction, never as a patch.
            Operation::PermanentlyDelete => {}
        }
        Ok(patch)
    }
}

/// What one message's `Email/set` result says happened to it.
fn outcome_of(set: &Value, id: &str, destroying: bool) -> MutationOutcome {
    let (done, refused) = if destroying {
        ("destroyed", "notDestroyed")
    } else {
        ("updated", "notUpdated")
    };
    let applied = if destroying {
        wire::ids(set, done).iter().any(|d| d == id)
    } else {
        set.get(done)
            .and_then(Value::as_object)
            .is_some_and(|m| m.contains_key(id))
    };
    if applied {
        return MutationOutcome::Applied;
    }
    let Some(error) = set.get(refused).and_then(|m| m.get(id)) else {
        // The server answered the call and said nothing about this message. Whether it
        // applied is not known, so D-85 establishes it rather than guessing.
        return MutationOutcome::Unknown;
    };
    match error.get("type").and_then(Value::as_str).unwrap_or("") {
        // Destroying what is already gone has succeeded: exactly-once *observable*.
        "notFound" if destroying => MutationOutcome::Applied,
        "notFound" | "forbidden" | "invalidPatch" | "invalidProperties" | "tooManyKeywords"
        | "tooManyMailboxes" | "overQuota" | "willDestroy" | "singleton" => {
            MutationOutcome::Refused
        }
        _ => MutationOutcome::Transient,
    }
}

impl<T: Transport> Adapter for Jmap<T> {
    type Error = JmapError;

    fn capabilities(&self) -> &Capabilities {
        self.discovered.get().unwrap_or(&self.declared)
    }

    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Self::Error> {
        Ok(self
            .load_mailboxes()?
            .into_iter()
            .map(|m| RemoteFolder {
                special_use: m.special_use(),
                id: RemoteFolderId(m.id),
                display_name: m.name,
            })
            .collect())
    }

    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, Self::Error> {
        match cursor.map(Position::decode).transpose()? {
            // D-82, structurally: the state is taken in the same request as the first page,
            // and before it.
            None => self.begin(folder),
            Some(Position {
                state,
                walked: Some(after),
            }) => self.backfill(folder, &state, &after),
            Some(Position {
                state,
                walked: None,
            }) => self.live(folder, &state),
        }
    }

    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Self::Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let session = self.session()?;
        let chunk = usize::try_from(session.max_objects_in_get)
            .unwrap_or(1)
            .max(1);
        let mut out = Vec::with_capacity(ids.len());
        for slice in ids.chunks(chunk) {
            let answers = self.call(&[wire::envelopes_call(&session.account, slice)])?;
            let got = answers.of("e", "Email/get")?;
            for email in got
                .get("list")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                // A message that vanished between the delta and the fetch is in `notFound`,
                // and is skipped rather than failed: the delta that removes it is on its way.
                let Ok(envelope) = wire::parse_envelope(email, &self.origin.host) else {
                    continue;
                };
                // **Only what was asked for.** An envelope nobody requested would enter the
                // store as a message this folder never listed.
                if slice.contains(&envelope.id) {
                    out.push(envelope);
                }
            }
        }
        Ok(out)
    }

    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error> {
        let account = self.session()?.account;
        let answers = self.call(&[wire::structure_call(&account, id)])?;
        Ok(wire::parse_structure(answers.of("b", "Email/get")?))
    }

    /// A part is its blob, fetched from the session's download address on this origin.
    fn fetch_part(&self, _id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, Self::Error> {
        let session = self.session()?;
        let target = wire::download_target(&session.download, &session.account, part);
        let response = self.send(Request::new("GET", &target))?;
        if response.is_success() {
            Ok(response.body)
        } else {
            Err(wire::refusal(response.status, &response.body).into())
        }
    }

    /// D-126: the message's own blob, which is its RFC 5322 source, refused past L-36.
    ///
    /// The size the server states is checked **before** the download, so a source past the
    /// bound costs one small call rather than its own transfer; the downloaded length is
    /// checked again after, because the sender controls both.
    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, Self::Error> {
        let too_large = || {
            JmapError::Transport(TransportError::TooLarge {
                limit_bytes: L36_RAW_SOURCE_BYTES,
            })
        };
        let session = self.session()?;
        let answers = self.call(&[wire::source_call(&session.account, id)])?;
        let (blob, size) = wire::parse_source(answers.of("r", "Email/get")?, id)?;
        if size > L36_RAW_SOURCE_BYTES {
            return Err(too_large());
        }
        let target = wire::download_target(&session.download, &session.account, &blob);
        let response = self.send(Request::new("GET", &target))?;
        if !response.is_success() {
            return Err(wire::refusal(response.status, &response.body).into());
        }
        if u64::try_from(response.body.len()).unwrap_or(u64::MAX) > L36_RAW_SOURCE_BYTES {
            return Err(too_large());
        }
        Ok(Some(response.body))
    }

    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error> {
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        let session = self.session()?;
        let mailboxes = self.mailboxes()?;
        // One outcome per intent, in order; `None` until the server answers for it.
        let mut outcomes: Vec<Option<MutationOutcome>> = vec![None; batch.len()];
        let mut update = serde_json::Map::new();
        let mut destroy = Vec::new();
        for (slot, mutation) in outcomes.iter_mut().zip(batch) {
            if mutation.operation == Operation::PermanentlyDelete {
                destroy.push(mutation.message.0.as_str());
                continue;
            }
            match self.patch(&mutation.operation, &mailboxes) {
                Ok(patch) => {
                    update.insert(mutation.message.0.clone(), Value::Object(patch));
                }
                Err(settled) => *slot = Some(settled),
            }
        }
        if update.is_empty() && destroy.is_empty() {
            return Ok(outcomes
                .into_iter()
                .map(|o| o.unwrap_or(MutationOutcome::Refused))
                .collect());
        }
        // No `ifInState`: every patch here sets a property to a value rather than toggling it,
        // so applying one twice is the same as applying it once, and D-85's *Reconciling*
        // resolves by re-issuing. A state precondition would be account-wide, and would fail
        // every queued intent each time any message in the account changed.
        let answers = self.call(&[wire::set_call(&session.account, &update, &destroy)])?;
        let set = match answers.of("u", "Email/set") {
            Ok(set) => set.clone(),
            Err(Refusal::Method { kind }) => {
                let whole = match kind.as_str() {
                    "serverFail" | "serverUnavailable" | "serverPartialFail" => {
                        MutationOutcome::Transient
                    }
                    _ => MutationOutcome::Refused,
                };
                return Ok(outcomes
                    .into_iter()
                    .map(|o| o.unwrap_or(whole.clone()))
                    .collect());
            }
            Err(e) => return Err(e.into()),
        };
        Ok(outcomes
            .into_iter()
            .zip(batch)
            .map(|(settled, mutation)| {
                settled.unwrap_or_else(|| {
                    outcome_of(
                        &set,
                        &mutation.message.0,
                        mutation.operation == Operation::PermanentlyDelete,
                    )
                })
            })
            .collect())
    }

    /// **Polling only, for now.** The protocol has an event stream that needs no publicly
    /// reachable endpoint, and #176 builds it; until then the declared table says `PollOnly`,
    /// nothing above this calls it, and it refuses rather than quietly watching nothing.
    fn watch(&self, _folders: &[RemoteFolderId]) -> Result<(), Self::Error> {
        Err(JmapError::Unsupported(
            "change notification is not built for this provider yet",
        ))
    }

    /// FR-21: one `Email/query`, identifiers only.
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let session = self.session()?;
        let mailboxes = if terms.iter().any(|t| matches!(t, SearchTerm::Location(_))) {
            self.mailboxes()?
        } else {
            Vec::new()
        };
        // A location that names no mailbox can match nothing, and asking the server would
        // only widen the search by dropping the term.
        let Some(filter) = wire::search_filter(terms, &mailboxes) else {
            return Ok(Vec::new());
        };
        let bound = (limit as u64).min(L32_SERVER_SEARCH_HITS);
        let answers = self.call(&[wire::search_call(&session.account, filter, bound)])?;
        let page = wire::parse_page(answers.of("q", "Email/query")?, bound);
        Ok(page
            .ids
            .into_iter()
            .take(usize::try_from(bound).unwrap_or(usize::MAX))
            .map(RemoteMessageId)
            .collect())
    }

    fn present_credential(&self, secret: &str) {
        *self.password.borrow_mut() = secret.to_owned();
    }

    /// The session's user name, where it is shaped like an address — the server's statement of
    /// whose credential this is, not the name the person typed. Discovering the session is all
    /// this costs, and the session is held afterwards, so a sync that follows discovers it no
    /// second time.
    fn mailbox_address(&self) -> Result<Option<String>, Self::Error> {
        Ok(wire::mailbox_address(&self.session()?))
    }

    fn wire_bytes(&self) -> (u64, u64) {
        self.transport.borrow().wire_bytes()
    }

    fn classify(&self, error: &Self::Error) -> Failure {
        match error {
            Self::Error::Refusal(Refusal::CursorInvalidated) => Failure::CursorInvalidated,
            Self::Error::CredentialRejected => Failure::CredentialRefused,
            Self::Error::Transport(TransportError::Throttled { retry_after_millis }) => {
                Failure::Throttled {
                    retry_after_millis: *retry_after_millis,
                }
            }
            Self::Error::Transport(
                TransportError::Transient
                | TransportError::Unresolved
                | TransportError::Unreachable
                | TransportError::ServerError { .. }
                // A captive portal or an inspection proxy answers TLS with a certificate the
                // trust store refuses; settling on it would degrade every account at once.
                | TransportError::Untrusted,
            ) => Failure::Transient,
            Self::Error::Transport(TransportError::Unknown) => Failure::Unknown,
            // An answer that did not parse says nothing about the account. A captive portal's
            // sign-in page arrives here, and settling it would degrade every account on a
            // hotel network.
            Self::Error::Refusal(Refusal::Malformed(_)) => Failure::Transient,
            Self::Error::Refusal(Refusal::Method { kind })
                if matches!(
                    kind.as_str(),
                    "serverFail" | "serverUnavailable" | "serverPartialFail"
                ) =>
            {
                Failure::Transient
            }
            Self::Error::Transport(
                TransportError::NoFixture(_)
                | TransportError::TooLarge { .. }
                | TransportError::Refused(_)
                | TransportError::Inadmissible(_),
            )
            | Self::Error::Refusal(
                Refusal::Denied { .. }
                | Refusal::Method { .. }
                | Refusal::CrossOrigin(_)
                | Refusal::NotMail,
            )
            | Self::Error::Unsupported(_) => Failure::Permanent,
        }
    }

    fn reason(&self, error: &Self::Error) -> Reason {
        match error {
            Self::Error::Transport(e) => e.reason(),
            Self::Error::CredentialRejected => Reason::CredentialRejected,
            Self::Error::Refusal(Refusal::CursorInvalidated) => Reason::CursorInvalidated,
            Self::Error::Refusal(Refusal::Malformed(_)) => Reason::Malformed,
            Self::Error::Refusal(Refusal::Denied { status, .. }) => Reason::Status(*status),
            Self::Error::Refusal(Refusal::Method { kind }) => {
                Reason::Method(wire::method_error(kind))
            }
            Self::Error::Refusal(Refusal::CrossOrigin(_)) => Reason::CrossOrigin,
            Self::Error::Refusal(Refusal::NotMail) => Reason::NotMail,
            Self::Error::Unsupported(_) => Reason::Unsupported,
        }
    }
}
