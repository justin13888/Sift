//! The request path.

use crate::token::{Address, Token};
use sift_block::engine::{Authority, Decision};
use sift_block::heuristic::{self, Candidate, Finding};
use sift_block::origin::{Infrastructure, Origin};
use sift_foundation::limits::{
    L10_IMAGE_BYTES, L11_DECODE_PIXELS, L12_RASTER_PIXELS, L13_FETCH_BYTES, L29_DOC_CONCURRENCY,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

/// One of exactly three answers.
///
/// D-91: **every request receives exactly one of these.** Leaving a failed or timed-out load
/// unanswered was rejected, because an unanswered request is one the engine waits on
/// forever and a document that never finishes loading is worse than one that finishes
/// incomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The bytes. Streamed rather than buffered whole — buffering each resource was
    /// rejected, and a message with several hundred positions is why.
    Bytes { length: u64 },
    /// The **deterministic** blocked answer, with the reason.
    ///
    /// Deterministic rather than nothing, and the distinction is load-bearing: a fabricated
    /// or stale address resolving to nothing is a *defect being caught*, and conflating the
    /// two would hide it.
    Blocked(Reason),
    /// Could not be produced. Distinct from blocked, because "Sift refused this" and "this
    /// did not arrive" are different facts and FR-12 insists such pairs stay distinct.
    Unavailable(Unavailable),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A filter rule matched. Carries which, for FR-33.
    Rule(String),
    /// FR-29's heuristics, independent of list coverage. **Every heuristic block logs its
    /// reason.**
    Heuristic(Vec<Finding>),
    /// Remote content is blocked by default and this sender is not allowed — FR-8.
    NotAllowedBySender,
    /// The active network policy tier forbids it. NFR-32: zero speculative prefetch in
    /// Conservative or Minimal.
    NetworkPolicy,
    /// The account the document belongs to is paused — D-95's per-account flag, which stops
    /// fetching for that account whatever the network tier says.
    Paused,
    /// A bound in the limits register. Checked **before any decoder is handed bytes**.
    Bounds(&'static str),
    /// D-29's bounded structural validation refused what arrived: not a format the broker
    /// passes through, a vector image, or a header that does not describe a real image.
    /// Carries which, because "blocked" with no reason sends a reader looking for a rule.
    Validation(&'static str),
    /// No blocking authority is loaded.
    ///
    /// **Names the shed rather than a rule**, because there was no rule. Telling a user
    /// their image matched a filter would send them looking for one that does not exist.
    /// L1 is not a rare event on the reference rig, so this is a state users will meet.
    Shed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// The document's token was revoked while this was in flight.
    ///
    /// **Cancelled and answered**, rather than raced: D-90 revokes at navigation and NFR-46
    /// tears views down routinely, so this is ordinary rather than exceptional.
    Revoked,
    /// The deadline passed. Every load has one; unanswered within it, the work is cancelled
    /// and this is returned.
    Deadline,
    /// The address does not correspond to a position in this document.
    ///
    /// A fabricated or stale address. **Not** a block — see [`Answer::Blocked`].
    UnknownAddress,
    /// The bytes are not held and could not be fetched now.
    NotFetchable,
    /// A blob failed to authenticate and was discarded.
    DecryptFailed,
}

/// What is known about one position at request time.
#[derive(Debug, Clone)]
pub struct Position {
    pub url: String,
    pub declared_length: Option<u64>,
    pub declared_width: Option<u32>,
    pub declared_height: Option<u32>,
    pub declared_pixels: Option<u64>,
    pub style: Option<String>,
    pub alt: Option<String>,
    pub in_zero_height_container: bool,
    /// `image`, `font`, `stylesheet` — what the engine says it is asking for.
    pub request_type: String,
}

/// A live document: its token, its positions, and the origin it renders under.
#[derive(Debug)]
pub struct Document {
    pub token: Token,
    pub origin: Origin,
    pub positions: Vec<Position>,
    /// D-91 bounds per-document concurrency at L-29 and **queues beyond it rather than
    /// failing**: one message with several hundred fetching positions must not saturate the
    /// pool the store, the queue and search share.
    ///
    /// Shared with every [`Grant`] issued under this document, because a fetch runs off the
    /// broker's lock and must still learn of revocation and give its slot back.
    slots: Arc<Slots>,
    /// FR-8's *load once*: this open document may fetch, and nothing outlives it.
    ///
    /// **Per document rather than per sender, and that is the distinction the two controls
    /// are.** "Always allow" writes the sender into `allowed_origins` and survives; this
    /// dies with the token, so re-opening the same message asks again. A single flag serving
    /// both would make the transient choice permanent, which is the failure mode a user
    /// cannot see and cannot undo.
    allowed_once: bool,
    /// Whether the account this document belongs to is paused. The broker knows no accounts,
    /// so the application sets it through [`Broker::hold`] before every decision.
    held: bool,
    /// The account this document belongs to, as an opaque key the application assigns
    /// through [`Broker::scope`]. A durable allowance is matched only against documents in
    /// the scope it was granted in — the data model's account-policy scope.
    scope: String,
}

/// A request as the engine hands it over.
#[derive(Debug, Clone)]
pub struct Request {
    pub url: String,
    /// The transferred length, where known. Checked **as well as** the declared length,
    /// because a sender controls both.
    pub transferred_length: Option<u64>,
}

/// One document's fetch slots, shared between the broker and every fetch it granted.
#[derive(Debug, Default)]
pub(crate) struct Slots {
    state: Mutex<SlotState>,
    /// Signalled when a slot is given back and when the document is revoked.
    changed: Condvar,
}

#[derive(Debug, Default)]
pub(crate) struct SlotState {
    pub(crate) in_flight: usize,
    revoked: bool,
}

impl Slots {
    /// The state, whether or not a holder panicked. The lock guards two words of bookkeeping
    /// that no panic can leave half-written, and refusing every later fetch because of one
    /// would be a message whose images never load for a reason nobody can see.
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn revoke(&self) {
        self.lock().revoked = true;
        self.changed.notify_all();
    }
}

/// What fetching one allowed resource needs: where it lives, and a claim on a slot.
///
/// Issued by [`Broker::grant`] under the broker's lock and carried away from it, so the fetch
/// itself runs with nothing held that the store, the queue or the next request waits on.
/// **A grant does not outlive its document in any way that matters**: revoking the token
/// wakes a grant waiting for a slot and fails every later read, so a fetch in flight at
/// navigation is cancelled and answered rather than left to complete into nothing.
#[derive(Debug)]
pub struct Grant {
    /// The remote address the position named. The one place it leaves the broker, and only
    /// for a position every check has passed.
    pub url: String,
    /// What the message declared about the resource's length, where it said.
    pub declared_length: Option<u64>,
    slots: Arc<Slots>,
    /// Whether this grant holds a slot, so that dropping it gives back exactly what it took.
    held: bool,
}

impl Grant {
    /// Wait for one of the document's L-29 slots, until `deadline`.
    ///
    /// **Queues rather than fails** — refusing a legitimate image because eight others were
    /// already loading would be a rendering defect wearing a safety argument. The wait is
    /// bounded, because D-91 gives every load a deadline, and it ends early at revocation.
    ///
    /// # Errors
    /// [`Unavailable::Revoked`] where the document went while waiting, and
    /// [`Unavailable::Deadline`] where no slot came free in time.
    pub fn acquire(&mut self, deadline: Instant) -> Result<(), Unavailable> {
        if self.held {
            return Ok(());
        }
        let bound = usize::try_from(L29_DOC_CONCURRENCY).unwrap_or(usize::MAX);
        let mut state = self.slots.lock();
        loop {
            if state.revoked {
                return Err(Unavailable::Revoked);
            }
            if state.in_flight < bound {
                state.in_flight += 1;
                self.held = true;
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Unavailable::Deadline);
            }
            state = self
                .slots
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Whether the document this was granted under has since been revoked.
    #[must_use]
    pub fn is_revoked(&self) -> bool {
        self.slots.lock().revoked
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        if self.held {
            self.slots.lock().in_flight -= 1;
            self.slots.changed.notify_one();
        }
    }
}

/// The broker.
#[derive(Debug, Default)]
pub struct Broker {
    documents: BTreeMap<String, Document>,
    /// Whether the active network policy tier permits a fetch the user asked for.
    pub tier_permits_fetch: bool,
    /// Whether it permits one nobody asked for yet — NFR-32's zero speculative prefetch
    /// outside Unrestricted. Separate from the field above because the two differ in
    /// Conservative and Minimal, where a reader's allowed image loads and nothing is fetched
    /// ahead of being shown.
    pub tier_permits_prefetch: bool,
    /// Senders the user has explicitly allowed — FR-8. Keyed on the **attested synthetic
    /// origin**, never on a displayed sender: this is security state, and write access to it
    /// is write access to Sift's egress policy.
    ///
    /// Each entry is `(scope, key)`: an allowance belongs to the account it was granted in,
    /// and applies only to documents [`Broker::scope`] placed in that account.
    allowed_origins: Vec<(String, String)>,
}

impl Broker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            documents: BTreeMap::new(),
            tier_permits_fetch: true,
            tier_permits_prefetch: true,
            allowed_origins: Vec::new(),
        }
    }

    /// Register a document. Returns the token its addresses are minted under.
    pub fn open_document(&mut self, origin: Origin, positions: Vec<Position>) -> Token {
        let token = Token::mint();
        self.documents.insert(
            token.as_str().to_owned(),
            Document {
                token: token.clone(),
                origin,
                positions,
                slots: Arc::default(),
                allowed_once: false,
                held: false,
                scope: String::new(),
            },
        );
        token
    }

    /// Place a live document in the account `scope` names, so the durable allowances granted
    /// in that account — and only those — apply to it. The broker knows no accounts; the key
    /// is opaque to it, exactly as [`Broker::hold`]'s pause is.
    ///
    /// Returns false where the token names no live document.
    pub fn scope(&mut self, token: &str, scope: &str) -> bool {
        match self.documents.get_mut(token) {
            Some(document) => {
                scope.clone_into(&mut document.scope);
                true
            }
            None => false,
        }
    }

    /// Hold or release a live document's fetches because its account is paused — D-95.
    ///
    /// A held document is refused [`Reason::Paused`] for every position, in the answer, the
    /// grant and the withheld count alike. Fetches already granted run on: pausing stops new
    /// requests, as it does for the rest of the account.
    ///
    /// Returns false where the token names no live document.
    pub fn hold(&mut self, token: &str, held: bool) -> bool {
        match self.documents.get_mut(token) {
            Some(document) => {
                document.held = held;
                true
            }
            None => false,
        }
    }

    /// Revoke a document's token.
    ///
    /// D-90 revokes when navigation away begins — earlier and more often than teardown.
    /// Everything in flight under it is **cancelled and answered `Revoked`**, not left to
    /// race: an unanswered request is one the engine waits on forever.
    pub fn revoke(&mut self, token: &Token) -> bool {
        self.revoke_named(token.as_str())
    }

    /// Revoke by the token's own text.
    ///
    /// A shell holds a document's token as a string — it is in every address in the document
    /// it was handed — and revoking is what it does with it when the view navigates away.
    /// Taking the text rather than a [`Token`] avoids giving anything a way to *construct*
    /// one, which is the part that has to stay unforgeable.
    ///
    /// Forging a value here gains nothing in any case: the only thing it can do is revoke,
    /// and a caller that can name a live token already holds the document it belongs to.
    pub fn revoke_named(&mut self, token: &str) -> bool {
        self.documents.remove(token).is_some_and(|document| {
            // Every fetch under it learns at its next read, and every one queued for a slot
            // wakes to answer `Revoked` rather than waiting for a slot that means nothing now.
            document.slots.revoke();
            true
        })
    }

    /// Allow a sender's remote content durably — FR-8 — in the account `scope` names.
    ///
    /// Refuses for a null origin, because there is nothing to key on. That is not an error
    /// to report to the user: the interface must not have offered the control at all.
    ///
    /// **Scoped to the account it was granted in.** The data model files the per-sender
    /// allowlist under account policy, so allowing a sender while reading one account does
    /// not load that sender's images in another.
    pub fn allow_origin(&mut self, scope: &str, origin: &Origin) -> bool {
        let Some(key) = Self::durable_key(origin) else {
            return false;
        };
        self.record_allowance(scope.to_owned(), key);
        true
    }

    /// The key a durable allowance for `origin` is recorded under, or `None` where it cannot
    /// carry one — the same refusal [`Broker::allow_origin`] makes.
    ///
    /// **One derivation for the live list and the stored one.** The application writes this
    /// key to the account's `sender_allowlist` before granting, so a row read back at the next
    /// launch matches exactly what the gate compares against.
    #[must_use]
    pub fn durable_key(origin: &Origin) -> Option<String> {
        let domain = origin.domain()?;
        origin
            .can_carry_a_durable_allowance()
            .then(|| domain.to_ascii_lowercase())
    }

    /// Replace every durable allowance with the `(scope, key)` pairs stored ones were
    /// recorded under — FR-8's allowance read back at launch, and re-read when an account's
    /// are erased.
    ///
    /// The keys come from [`Broker::durable_key`] by way of storage; they are normalised again
    /// rather than trusted, so a row in another case still matches the gate's comparison.
    pub fn replace_allowances<I: IntoIterator<Item = (String, String)>>(&mut self, entries: I) {
        self.allowed_origins.clear();
        for (scope, key) in entries {
            let key = key.trim().to_ascii_lowercase();
            if !key.is_empty() {
                self.record_allowance(scope, key);
            }
        }
    }

    /// Every durable allowance held now, as `(scope, key)`, in the order they were granted.
    #[must_use]
    pub fn allowances(&self) -> &[(String, String)] {
        &self.allowed_origins
    }

    fn record_allowance(&mut self, scope: String, key: String) {
        // Deduplicated: the control can be pressed twice, and a list that grows per click is
        // a linear scan on every resource request that never shrinks.
        let entry = (scope, key);
        if !self.allowed_origins.contains(&entry) {
            self.allowed_origins.push(entry);
        }
    }

    /// FR-8's *load once* — let this open document fetch, and nothing after it.
    ///
    /// Returns false where the token names no live document, which is the ordinary outcome
    /// when a view navigated away between the click and the call.
    pub fn allow_once(&mut self, token: &str) -> bool {
        match self.documents.get_mut(token) {
            Some(document) => {
                document.allowed_once = true;
                true
            }
            None => false,
        }
    }

    /// Release what a shed tier says to release — D-93.
    ///
    /// **Every live document goes**, which means every capability token with it — so this is
    /// called only where the views holding those tokens are actually destroyed, which today is
    /// L3 and only L3.
    ///
    /// That qualification is the correction of an earlier premise. This used to say "L2
    /// destroys the body view and L3 destroys every window", and the first half was not true
    /// of anything that exists: D-67's callback set is closed and contains nothing that can
    /// destroy a body view, so revoking at L2 left a reader on screen whose every resource
    /// request answered `Revoked` and whose reason no shell could state.
    ///
    /// Durable per-sender allowances are **kept**. They are the user's decisions rather than a
    /// cache, and a shed that silently withdrew consent would make memory pressure quietly
    /// change what Sift is permitted to fetch.
    pub fn shed(&mut self) {
        for document in self.documents.values() {
            document.slots.revoke();
        }
        self.documents.clear();
    }

    /// Whether this document carries a one-off allowance.
    ///
    /// The state is otherwise only observable through a fetch, and a fetch also passes through
    /// the authority — which denies while no filter engine is loaded — so without this a test
    /// cannot tell "allowed" from "allowed and then shed" at all.
    #[must_use]
    pub fn is_allowed_once(&self, token: &str) -> bool {
        self.documents.get(token).is_some_and(|d| d.allowed_once)
    }

    /// The origin a live document came from, for keying a durable allowance on.
    ///
    /// The shell holds a token and not an origin — the origin is the layer's, derived from
    /// what authenticated the message — so this is how "always allow this sender" resolves
    /// the sender without the shell ever naming one.
    #[must_use]
    pub fn origin_of(&self, token: &str) -> Option<Origin> {
        self.documents.get(token).map(|d| d.origin.clone())
    }

    /// Give a live document drawn under a **null** origin the origin its sender's verdict,
    /// read after the draw, attests.
    ///
    /// A document is drawn before its verdict is known where the body came from the cache
    /// first; the verdict arriving later is the same evidence an open would have rendered
    /// under, so the document is judged by it from now on. **Only null is replaced**: an origin
    /// already derived from a verdict is never rewritten by another, so nothing here can move
    /// a document from one attested sender to a different one.
    ///
    /// Returns whether the origin was replaced.
    pub fn attest(&mut self, token: &str, origin: Origin) -> bool {
        match self.documents.get_mut(token) {
            Some(document) if document.origin == Origin::Null => {
                document.origin = origin;
                true
            }
            _ => false,
        }
    }

    /// Answer one request.
    ///
    /// The order of the checks is the design. Identity first, because an address that names
    /// no position is a defect being caught rather than a decision to make. Then bounds,
    /// **before any decoder is handed bytes**. Then policy, then the authority, then the
    /// heuristics — which run whether or not a list matched, because public lists cover
    /// email tracking poorly.
    pub fn answer(
        &mut self,
        request: &Request,
        authority: &Authority,
        infrastructure: &Infrastructure,
    ) -> Answer {
        match self.decide(request, authority, infrastructure) {
            Ok((_, position)) => Answer::Bytes {
                length: position.declared_length.unwrap_or(0),
            },
            Err(refused) => refused,
        }
    }

    /// Answer one request, and where the answer is the bytes, hand back what fetching them
    /// needs — the remote address, the ceiling, and a claim on one of the document's slots.
    ///
    /// **The same decision as [`Broker::answer`]**, by construction; this adds only what a
    /// fetch carries away with it. Nothing here touches the network: the grant is taken
    /// under whatever lock guards the broker, and the fetch then runs without it — D-91's
    /// rule that blocking work never happens where the engine is waiting.
    ///
    /// # Errors
    /// The blocked or unavailable answer, exactly as [`Broker::answer`] gives it.
    pub fn grant(
        &self,
        request: &Request,
        authority: &Authority,
        infrastructure: &Infrastructure,
    ) -> Result<Grant, Answer> {
        let (document, position) = self.decide(request, authority, infrastructure)?;
        Ok(Grant {
            url: position.url.clone(),
            declared_length: position.declared_length,
            slots: Arc::clone(&document.slots),
            held: false,
        })
    }

    /// Checks 1 through 6: the document and position a request names, or why it is refused.
    fn decide(
        &self,
        request: &Request,
        authority: &Authority,
        infrastructure: &Infrastructure,
    ) -> Result<(&Document, &Position), Answer> {
        // 1. Is this address valid for this view at all? D-28.
        let Some(address) = Address::parse(&request.url) else {
            return Err(Answer::Unavailable(Unavailable::UnknownAddress));
        };
        let Some(document) = self.documents.get(address.token.as_str()) else {
            // The token was revoked, or was never minted. Either way the document this
            // claims to belong to is not here.
            return Err(Answer::Unavailable(Unavailable::Revoked));
        };
        let Some(position) = document.positions.get(address.position) else {
            return Err(Answer::Unavailable(Unavailable::UnknownAddress));
        };

        // 2 through 6, in one place shared with [`Broker::withheld`], so that what a reader
        // is told was withheld and what a request is actually answered cannot disagree.
        if let Some(reason) = refusal(
            &Gate {
                tier_permits_fetch: self.tier_permits_fetch,
                allowed_origins: &self.allowed_origins,
                authority,
                infrastructure,
            },
            document,
            position,
            request.transferred_length,
        ) {
            return Err(Answer::Blocked(reason));
        }
        Ok((document, position))
    }

    /// How many fetches under a live document hold a slot right now. `None` for a token
    /// that names no live document.
    #[must_use]
    pub fn in_flight(&self, token: &str) -> Option<usize> {
        self.documents.get(token).map(|d| d.slots.lock().in_flight)
    }

    /// What each of a live document's positions would be refused for, were it requested now.
    ///
    /// **The same checks as [`Broker::answer`], by construction** — both call one function —
    /// so the blocked-content count a reader is shown is the broker's answer rather than a
    /// second opinion beside it. The count used to come from the render's authority verdicts
    /// alone, which never consulted the sender allowance: with an engine loaded it would have
    /// said "nothing withheld" over a message whose every image the broker was refusing.
    ///
    /// `None` for a token that names no live document. Positions are in document order, and
    /// the transferred length is unknown before a request, so only the declared bounds apply.
    #[must_use]
    pub fn withheld(
        &self,
        token: &str,
        authority: &Authority,
        infrastructure: &Infrastructure,
    ) -> Option<Vec<Option<Reason>>> {
        let document = self.documents.get(token)?;
        let gate = Gate {
            tier_permits_fetch: self.tier_permits_fetch,
            allowed_origins: &self.allowed_origins,
            authority,
            infrastructure,
        };
        Some(
            document
                .positions
                .iter()
                .map(|position| refusal(&gate, document, position, None))
                .collect(),
        )
    }

    /// Whether prefetching is permitted right now.
    ///
    /// > "**If the broker prefetches remote images, that prefetch *is* the tracking
    /// > event.**"
    ///
    /// So prefetch is gated on the same allow decision as display, and **disabled entirely**
    /// under a constrained tier — NFR-32's zero speculative prefetch. The same trap applies
    /// to link unwrapping, which is why FR-30 recovers a destination locally or says it
    /// cannot.
    #[must_use]
    pub const fn may_prefetch(&self) -> bool {
        self.tier_permits_fetch && self.tier_permits_prefetch
    }

    #[must_use]
    /// The tokens of every live document.
    ///
    /// FR-34's runtime panel needs this — "what is the body view holding" is one of the
    /// things that panel exists to answer, and a count alone cannot be checked against
    /// anything. It hands out addresses that are already in the document they belong to, so
    /// it discloses nothing the holder of that document does not have.
    pub fn live_tokens(&self) -> Vec<&str> {
        self.documents.keys().map(String::as_str).collect()
    }

    #[must_use]
    pub fn live_documents(&self) -> usize {
        self.documents.len()
    }
}

/// The broker-wide state checks 3 to 5 read.
struct Gate<'a> {
    tier_permits_fetch: bool,
    allowed_origins: &'a [(String, String)],
    authority: &'a Authority,
    infrastructure: &'a Infrastructure,
}

/// Checks 2 through 6 of [`Broker::answer`]: why this position is refused, or `None`.
///
/// The order is the design. Bounds **before any decoder is handed bytes**, then policy, then
/// the sender, then the authority, then the heuristics — which run whether or not a list
/// matched, because public lists cover email tracking poorly.
fn refusal(
    gate: &Gate<'_>,
    document: &Document,
    position: &Position,
    transferred: Option<u64>,
) -> Option<Reason> {
    // 2. Bounded means bounded **before the decode, not during it**. A decode bomb is a
    //    denial of service under NFR-19, and checking dimensions after handing bytes to a
    //    decoder is checking them too late.
    if let Some(bound) = exceeds_a_bound(position, transferred) {
        return Some(Reason::Bounds(bound));
    }

    // 3. May it be fetched now? The tier's answer does not depend on the message.
    if !gate.tier_permits_fetch {
        return Some(Reason::NetworkPolicy);
    }
    //    And the account's own pause, which the tier does not see.
    if document.held {
        return Some(Reason::Paused);
    }

    // 4. Has the user allowed this sender? Remote content is blocked **by default**.
    // **A durable allowance is matched only for an origin that could have earned one.**
    // Without the second condition a `From:` header alone matches a domain the user
    // granted on an attested message, so a spoof inherits the real sender's allowances —
    // which is the property `Origin` exists to hold and states in its own header.
    let allowed = document.allowed_once
        || (document.origin.can_carry_a_durable_allowance()
            && document.origin.domain().is_some_and(|d| {
                let d = d.to_ascii_lowercase();
                gate.allowed_origins
                    .iter()
                    .any(|(scope, key)| scope == &document.scope && key == &d)
            }));
    let first_party = gate
        .infrastructure
        .is_first_party(&document.origin, host_of(&position.url));
    if !allowed && !first_party {
        return Some(Reason::NotAllowedBySender);
    }

    // 5. The authority. An absent one denies, and names the shed rather than a rule.
    let source = document.origin.domain().unwrap_or("invalid.");
    match gate
        .authority
        .decide(&position.url, source, &position.request_type)
    {
        Decision::AbsentAuthority => return Some(Reason::Shed),
        d if !d.permits_fetch() => return Some(Reason::Rule(describe(&d))),
        _ => {}
    }

    // 6. FR-29's heuristics, independent of filter-list coverage.
    let findings = heuristic::examine(
        &Candidate {
            url: &position.url,
            declared_width: position.declared_width,
            declared_height: position.declared_height,
            style: position.style.as_deref(),
            alt: position.alt.as_deref(),
            in_zero_height_container: position.in_zero_height_container,
        },
        &document.origin,
    );
    if !findings.is_empty() {
        return Some(Reason::Heuristic(findings));
    }
    None
}

/// Every bound checked before a decoder sees a byte.
fn exceeds_a_bound(position: &Position, transferred: Option<u64>) -> Option<&'static str> {
    // L-10 is checked against the declared length **and** enforced against the transferred
    // length, because a sender controls both and a small declaration with a large body is
    // the obvious way around a declared-length check.
    if position
        .declared_length
        .is_some_and(|n| n > L10_IMAGE_BYTES)
        || transferred.is_some_and(|n| n > L10_IMAGE_BYTES)
    {
        return Some("L-10 image bytes");
    }
    if position
        .declared_length
        .is_some_and(|n| n > L13_FETCH_BYTES)
        || transferred.is_some_and(|n| n > L13_FETCH_BYTES)
    {
        return Some("L-13 single fetch without confirmation");
    }
    // L-11 is the decode-bomb bound, checked against the **declared dimensions in the
    // container** before any decoder runs.
    if position
        .declared_pixels
        .is_some_and(|p| p > L11_DECODE_PIXELS)
    {
        return Some("L-11 decoded pixels");
    }
    if let (Some(w), Some(h)) = (position.declared_width, position.declared_height)
        && u64::from(w) * u64::from(h) > L12_RASTER_PIXELS
    {
        return Some("L-12 rasterized pixels");
    }
    None
}

/// The bound a count of bytes actually received breaks, if any.
///
/// The transferred half of [`exceeds_a_bound`], in the same order, for a fetch that counts
/// as it streams: a sender controls the declaration and the body both, so what arrives is
/// held to the bound whatever was declared.
pub(crate) const fn transferred_bound(received: u64) -> Option<&'static str> {
    if received > L10_IMAGE_BYTES {
        return Some("L-10 image bytes");
    }
    if received > L13_FETCH_BYTES {
        return Some("L-13 single fetch without confirmation");
    }
    None
}

fn describe(decision: &Decision) -> String {
    match decision {
        Decision::Agreed(v) => format!("authority and backstop agreed: {v:?}"),
        Decision::Disagreed {
            authority,
            backstop,
        } => {
            // Surfaced rather than silently resolved — D-10 requires the debug view show it.
            format!("layers disagreed: authority {authority:?}, backstop {backstop:?}")
        }
        Decision::AbsentAuthority => "no authority loaded".to_owned(),
    }
}

fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_block::engine::Blocker;
    use sift_block::origin::Authentication;

    fn attested(domain: &str) -> Origin {
        Origin::derive(&Authentication {
            signing_domain: Some(domain.to_owned()),
            ..Authentication::default()
        })
    }

    fn position(url: &str) -> Position {
        Position {
            url: url.to_owned(),
            declared_length: Some(1024),
            declared_width: Some(600),
            declared_height: Some(400),
            declared_pixels: Some(240_000),
            style: None,
            alt: Some("an image".to_owned()),
            in_zero_height_container: false,
            request_type: "image".to_owned(),
        }
    }

    fn authority() -> Authority {
        Authority::Loaded(Box::new(Blocker::from_rules(&[
            "||tracker.test^".to_owned()
        ])))
    }

    fn broker_with(origin: Origin, positions: Vec<Position>) -> (Broker, Token) {
        let mut b = Broker::new();
        let t = b.open_document(origin, positions);
        (b, t)
    }

    #[test]
    fn remote_content_is_blocked_by_default() {
        // FR-8. The user has allowed nothing, so nothing loads — and the reason says which
        // of the several possible reasons it was.
        let (mut b, t) = broker_with(
            attested("sender.test"),
            vec![position("https://cdn.other.test/x.png")],
        );
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Blocked(Reason::NotAllowedBySender));
    }

    #[test]
    fn what_a_reader_is_told_was_withheld_is_what_a_request_is_answered() {
        // The count and the disclosure are drawn from `withheld`, the fetches from `answer`.
        // One disagreement is a reader told nothing was withheld over images that never load,
        // which is what the count said while it came from the authority's verdicts alone.
        let positions = vec![
            position("https://cdn.other.test/x.png"),
            position("https://tracker.test/p.gif"),
        ];
        for allow in [false, true] {
            for loaded in [false, true] {
                let (mut b, t) = broker_with(attested("sender.test"), positions.clone());
                if allow {
                    assert!(b.allow_once(t.as_str()));
                }
                let authority = if loaded {
                    authority()
                } else {
                    Authority::Absent
                };
                let infrastructure = Infrastructure::default();
                let told = b
                    .withheld(t.as_str(), &authority, &infrastructure)
                    .expect("live");
                for (i, reason) in told.into_iter().enumerate() {
                    let answered = b.answer(
                        &Request {
                            url: Address {
                                token: t.clone(),
                                position: i,
                            }
                            .to_url(),
                            transferred_length: None,
                        },
                        &authority,
                        &infrastructure,
                    );
                    match reason {
                        Some(r) => assert_eq!(answered, Answer::Blocked(r)),
                        None => assert!(matches!(answered, Answer::Bytes { .. }), "{answered:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn a_revoked_document_has_nothing_withheld_to_report() {
        let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://x.test/")]);
        assert!(b.revoke(&t));
        assert!(
            b.withheld(t.as_str(), &authority(), &Infrastructure::default())
                .is_none()
        );
    }

    /// FR-8's *load once*, at the layer that decides it.
    ///
    /// Asserted here, at the layer that decides it, rather than through a document's
    /// `blocked` count — which is derived from [`Broker::withheld`] and so from this.
    #[test]
    fn loading_once_permits_this_document_and_no_other() {
        let origin = attested("sender.test");
        let (mut b, first) = broker_with(
            origin.clone(),
            vec![position("https://cdn.other.test/x.png")],
        );
        assert!(b.allow_once(first.as_str()));

        let ask = |b: &mut Broker, token: &Token| {
            b.answer(
                &Request {
                    url: Address {
                        token: token.clone(),
                        position: 0,
                    }
                    .to_url(),
                    transferred_length: None,
                },
                &authority(),
                &Infrastructure::default(),
            )
        };

        assert_ne!(
            ask(&mut b, &first),
            Answer::Blocked(Reason::NotAllowedBySender),
            "the document the user allowed is still refused for that reason"
        );

        // A second render of the same sender is a second decision. This is the case the
        // re-render produces, and the one an allowance keyed on the token could not express.
        let second = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
        assert_eq!(
            ask(&mut b, &second),
            Answer::Blocked(Reason::NotAllowedBySender),
            "`once` leaked into a document the user was never asked about"
        );
    }

    /// A durable allowance is the sender's, so it applies to the next document too — which is
    /// exactly what distinguishes it from the one above.
    #[test]
    fn a_durable_allowance_applies_to_the_next_document_from_that_sender() {
        let origin = attested("sender.test");
        let (mut b, _) = broker_with(
            origin.clone(),
            vec![position("https://cdn.other.test/x.png")],
        );
        assert!(b.allow_origin("", &origin));

        let next = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
        let answer = b.answer(
            &Request {
                url: Address {
                    token: next,
                    position: 0,
                }
                .to_url(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_ne!(answer, Answer::Blocked(Reason::NotAllowedBySender));
    }

    /// **A spoof does not inherit the real sender's allowance.**
    ///
    /// The allowance is stored as a domain, and an unauthenticated origin carries the same
    /// domain string taken from a header the sender wrote. Matching on the string alone would
    /// hand every `From: bank.test` message whatever the real `bank.test` was granted, which
    /// is the property `Origin` exists to hold.
    #[test]
    fn an_unauthenticated_origin_does_not_match_a_durable_allowance() {
        let attested_origin = attested("bank.test");
        let mut b = Broker::new();
        assert!(b.allow_origin("", &attested_origin));

        // A `From:` header and nothing behind it — no signature, no envelope check. Same
        // domain string, no authentication.
        let spoof = Origin::derive(&Authentication {
            from_domain: Some("bank.test".to_owned()),
            ..Authentication::default()
        });
        assert!(
            !spoof.can_carry_a_durable_allowance(),
            "the fixture did not produce an unauthenticated origin"
        );

        let token = b.open_document(spoof, vec![position("https://cdn.other.test/x.png")]);
        let answer = b.answer(
            &Request {
                url: Address { token, position: 0 }.to_url(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(
            answer,
            Answer::Blocked(Reason::NotAllowedBySender),
            "a spoofed sender inherited the real sender's allowance"
        );
    }

    /// #269: a document drawn under null is judged by the verdict that arrives after it, so a
    /// sender allowed durably loads in the document already open — and an attested origin is
    /// never rewritten by another.
    #[test]
    fn a_null_document_is_attested_in_place_and_an_attested_one_never_rewritten() {
        let mut b = Broker::new();
        assert!(b.allow_origin("", &attested("sender.test")));
        let token = b.open_document(Origin::Null, vec![position("https://cdn.other.test/x.png")]);
        let withheld = |b: &Broker| {
            b.withheld(token.as_str(), &authority(), &Infrastructure::default())
                .expect("live")
        };
        assert_eq!(withheld(&b), vec![Some(Reason::NotAllowedBySender)]);

        assert!(b.attest(token.as_str(), attested("sender.test")));
        assert_eq!(b.origin_of(token.as_str()), Some(attested("sender.test")));
        assert_eq!(withheld(&b), vec![None]);

        assert!(!b.attest(token.as_str(), attested("other.test")));
        assert_eq!(b.origin_of(token.as_str()), Some(attested("sender.test")));
        assert!(!b.attest("not-a-token", attested("sender.test")));
    }

    #[test]
    fn a_durable_allowance_is_recorded_once_however_often_it_is_granted() {
        let origin = attested("sender.test");
        let mut b = Broker::new();
        for _ in 0..5 {
            assert!(b.allow_origin("", &origin));
        }
        assert_eq!(
            b.allowed_origins.len(),
            1,
            "each click added an entry, so every resource request scans a list that only grows"
        );
    }

    /// #219: a stored allowance read back at launch is matched exactly as a granted one is,
    /// and a replacement drops what it does not name.
    #[test]
    fn a_restored_allowance_is_the_key_a_grant_records() {
        let origin = attested("Sender.TEST");
        assert_eq!(Broker::durable_key(&origin).as_deref(), Some("sender.test"));
        assert_eq!(Broker::durable_key(&Origin::Null), None);

        let (mut b, _) = broker_with(
            origin.clone(),
            vec![position("https://cdn.other.test/x.png")],
        );
        b.replace_allowances([
            (String::new(), "SENDER.test ".to_owned()),
            (String::new(), "sender.test".to_owned()),
        ]);
        assert_eq!(b.allowances(), [(String::new(), "sender.test".to_owned())]);
        let next = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
        let ask = |b: &mut Broker| {
            b.answer(
                &Request {
                    url: Address {
                        token: next.clone(),
                        position: 0,
                    }
                    .to_url(),
                    transferred_length: None,
                },
                &authority(),
                &Infrastructure::default(),
            )
        };
        assert_ne!(
            ask(&mut b),
            Answer::Blocked(Reason::NotAllowedBySender),
            "a restored allowance did not apply"
        );

        b.replace_allowances(std::iter::empty());
        assert!(b.allowances().is_empty());
        assert_eq!(ask(&mut b), Answer::Blocked(Reason::NotAllowedBySender));
    }

    /// The data model files the allowlist under account policy: a sender allowed while
    /// reading one account loads there, and nowhere else.
    #[test]
    fn a_durable_allowance_applies_only_in_the_account_it_was_granted_in() {
        let origin = attested("sender.test");
        let mut b = Broker::new();
        assert!(b.allow_origin("first", &origin));
        let ask = |b: &mut Broker, scope: &str| {
            let token = b.open_document(
                origin.clone(),
                vec![position("https://cdn.other.test/x.png")],
            );
            assert!(b.scope(token.as_str(), scope));
            b.answer(
                &Request {
                    url: Address { token, position: 0 }.to_url(),
                    transferred_length: None,
                },
                &authority(),
                &Infrastructure::default(),
            )
        };
        assert_ne!(
            ask(&mut b, "first"),
            Answer::Blocked(Reason::NotAllowedBySender)
        );
        assert_eq!(
            ask(&mut b, "second"),
            Answer::Blocked(Reason::NotAllowedBySender),
            "an allowance granted in one account applied in another"
        );
        assert!(!b.scope("no-such-token", "first"));
    }

    #[test]
    fn an_allowed_sender_loads() {
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(
            origin.clone(),
            vec![position("https://cdn.other.test/x.png")],
        );
        assert!(b.allow_origin("", &origin));
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert!(matches!(a, Answer::Bytes { .. }), "{a:?}");
    }

    #[test]
    fn a_null_origin_cannot_be_allowed_durably() {
        // FR-8's allowlist keys on the origin. For a null origin there is nothing to key on,
        // and the interface must not have offered the control — so this refuses rather than
        // inventing a key.
        let mut b = Broker::new();
        assert!(!b.allow_origin("", &Origin::Null));
    }

    #[test]
    fn a_fabricated_address_resolves_to_unavailable_rather_than_blocked() {
        // "A denied address resolves to a deterministic blocked answer, not to nothing" —
        // and the converse matters as much: an address that names no position is **a defect
        // being caught**, and conflating it with a block would hide it.
        let (mut b, _t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
        let a = b.answer(
            &Request {
                url: "sift-resource://deadbeef/0".to_owned(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Unavailable(Unavailable::Revoked));
    }

    #[test]
    fn a_position_that_does_not_exist_is_unavailable() {
        let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
        let url = Address {
            token: t,
            position: 99,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Unavailable(Unavailable::UnknownAddress));
    }

    #[test]
    fn revoking_cancels_everything_under_the_token() {
        // D-90 revokes at navigation rather than at teardown, which is earlier and more
        // often. Anything in flight is answered rather than left to race — an unanswered
        // request is one the engine waits on forever.
        let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
        assert!(b.revoke(&t));
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Unavailable(Unavailable::Revoked));
        assert_eq!(b.live_documents(), 0);
    }

    #[test]
    fn two_documents_do_not_share_an_address_space() {
        // What the per-document token buys: an address minted for one document names nothing
        // in another, so two messages cannot correlate through a guessed address.
        let mut b = Broker::new();
        let first = b.open_document(attested("a.test"), vec![position("https://a.test/x")]);
        let second = b.open_document(attested("b.test"), vec![position("https://b.test/y")]);
        assert_ne!(first.as_str(), second.as_str());

        let crossed = Address {
            token: first,
            position: 0,
        }
        .to_url();
        let parsed = Address::parse(&crossed).expect("well formed");
        assert_ne!(parsed.token.as_str(), second.as_str());
    }

    #[test]
    fn bounds_are_checked_before_anything_is_decoded() {
        // "Dimensions and resource limits are checked before any decoder is handed bytes."
        // A decode bomb is a denial of service under NFR-19, and checking after handing the
        // bytes over is checking too late.
        let mut oversized = position("https://a.test/x.png");
        oversized.declared_pixels = Some(L11_DECODE_PIXELS + 1);
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![oversized]);
        b.allow_origin("", &origin);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Blocked(Reason::Bounds("L-11 decoded pixels")));
    }

    #[test]
    fn the_transferred_length_is_checked_as_well_as_the_declared_one() {
        // A sender controls both. A small declaration with a large body is the obvious way
        // around a declared-length check, so L-10 is enforced against what actually arrives.
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
        b.allow_origin("", &origin);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: Some(L10_IMAGE_BYTES + 1),
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Blocked(Reason::Bounds("L-10 image bytes")));
    }

    #[test]
    fn an_absent_authority_names_the_shed_rather_than_a_rule() {
        // L1 is not a rare event on the reference rig, so this is a state users will meet.
        // Telling them their image matched a filter would send them looking for a rule that
        // does not exist.
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
        b.allow_origin("", &origin);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &Authority::Absent,
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Blocked(Reason::Shed));
    }

    #[test]
    fn a_constrained_tier_refuses_before_asking_anything_else() {
        // NFR-32: zero speculative prefetch in Conservative or Minimal. The tier's answer
        // does not depend on the message, so it is asked before the message is consulted.
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
        b.allow_origin("", &origin);
        b.tier_permits_fetch = false;
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(a, Answer::Blocked(Reason::NetworkPolicy));
        assert!(!b.may_prefetch(), "prefetch survived a constrained tier");
    }

    #[test]
    fn a_held_document_is_refused_as_paused_until_it_is_released() {
        // D-95: the account's pause stops fetching even where the tier would permit it.
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
        b.allow_origin("", &origin);
        let request = Request {
            url: Address {
                token: t.clone(),
                position: 0,
            }
            .to_url(),
            transferred_length: None,
        };
        let infrastructure = Infrastructure::default();
        assert!(b.grant(&request, &authority(), &infrastructure).is_ok());

        assert!(b.hold(t.as_str(), true));
        assert_eq!(
            b.answer(&request, &authority(), &infrastructure),
            Answer::Blocked(Reason::Paused)
        );
        assert_eq!(
            b.grant(&request, &authority(), &infrastructure)
                .unwrap_err(),
            Answer::Blocked(Reason::Paused)
        );
        assert_eq!(
            b.withheld(t.as_str(), &authority(), &infrastructure),
            Some(vec![Some(Reason::Paused)])
        );

        assert!(b.hold(t.as_str(), false));
        assert!(b.grant(&request, &authority(), &infrastructure).is_ok());
        assert!(b.revoke(&t));
        assert!(!b.hold(t.as_str(), true), "a revoked token held nothing");
    }

    #[test]
    fn prefetch_is_gated_on_the_same_decision_as_display() {
        // "If the broker prefetches remote images, that prefetch **is** the tracking event."
        let mut b = Broker::new();
        assert!(b.may_prefetch());
        b.tier_permits_fetch = false;
        assert!(!b.may_prefetch());
    }

    #[test]
    fn a_tracking_pixel_is_blocked_by_heuristic_even_when_no_rule_matches() {
        // FR-29: public filter lists cover email tracking poorly, so the heuristics run
        // whether or not a list matched — and the block names the heuristic rather than a
        // rule, because there was no rule.
        let mut pixel = position("https://unlisted.test/open.gif");
        pixel.declared_width = Some(1);
        pixel.declared_height = Some(1);
        pixel.declared_pixels = Some(1);
        pixel.alt = None;

        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![pixel]);
        b.allow_origin("", &origin);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        match a {
            Answer::Blocked(Reason::Heuristic(findings)) => {
                assert!(!findings.is_empty());
                for f in findings {
                    assert!(
                        !f.evidence.is_empty(),
                        "a heuristic blocked without evidence"
                    );
                }
            }
            other => panic!("a 1x1 pixel from an unlisted host loaded: {other:?}"),
        }
    }

    #[test]
    fn a_listed_tracker_is_blocked_by_the_authority() {
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://tracker.test/p.png")]);
        b.allow_origin("", &origin);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert!(matches!(a, Answer::Blocked(Reason::Rule(_))), "{a:?}");
    }

    #[test]
    fn attested_infrastructure_loads_without_a_per_sender_allowance() {
        // D-37, gated on attestation. This is the case that makes real mail work: a bank's
        // images live on a mail provider's infrastructure, and refusing them would break
        // legitimate mail for everybody.
        let origin = attested("bank.test");
        let (mut b, t) = broker_with(
            origin,
            vec![position("https://img.mailinfra.test/logo.png")],
        );
        let list = Infrastructure::new(vec!["mailinfra.test".to_owned()]);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &list,
        );
        assert!(matches!(a, Answer::Bytes { .. }), "{a:?}");
    }

    #[test]
    fn an_unauthenticated_sender_gets_nothing_from_the_infrastructure_list() {
        let spoof = Origin::derive(&Authentication {
            from_domain: Some("bank.test".to_owned()),
            ..Authentication::default()
        });
        let (mut b, t) = broker_with(spoof, vec![position("https://img.mailinfra.test/logo.png")]);
        let list = Infrastructure::new(vec!["mailinfra.test".to_owned()]);
        let url = Address {
            token: t,
            position: 0,
        }
        .to_url();
        let a = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &list,
        );
        assert_eq!(a, Answer::Blocked(Reason::NotAllowedBySender));
    }

    #[test]
    fn every_request_receives_exactly_one_answer() {
        // D-91. "Leaving a failed or timed-out load unanswered" was rejected: an unanswered
        // request is one the engine waits on forever, and a document that never finishes
        // loading is worse than one that finishes incomplete.
        let origin = attested("sender.test");
        let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
        for url in [
            Address {
                token: t,
                position: 0,
            }
            .to_url(),
            "sift-resource://nope/0".to_owned(),
            "https://external.test/x".to_owned(),
            "not-a-url".to_owned(),
            String::new(),
        ] {
            let _: Answer = b.answer(
                &Request {
                    url,
                    transferred_length: None,
                },
                &authority(),
                &Infrastructure::default(),
            );
        }
    }

    #[test]
    fn an_external_scheme_never_resolves_here() {
        // N-1 rejects every other scheme at the engine's policy layer; this is the second
        // check rather than the first, and it must not accept what the first refused.
        let (mut b, _t) = broker_with(attested("a.test"), vec![position("https://a.test/x")]);
        for url in [
            "https://a.test/x",
            "file:///etc/passwd",
            "data:text/html,x",
            "about:blank",
        ] {
            let a = b.answer(
                &Request {
                    url: url.to_owned(),
                    transferred_length: None,
                },
                &authority(),
                &Infrastructure::default(),
            );
            assert_eq!(
                a,
                Answer::Unavailable(Unavailable::UnknownAddress),
                "{url} resolved"
            );
        }
    }
}
