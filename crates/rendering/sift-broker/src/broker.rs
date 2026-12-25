//! The request path.

use crate::token::{Address, Token};
use sift_block::engine::Authority;
use sift_block::heuristic::Finding;
use sift_block::origin::{Infrastructure, Origin};
use sift_foundation::limits::L29_DOC_CONCURRENCY;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

mod delay;
mod proxied;
mod refusal;
mod share;
#[cfg(test)]
mod tests;

pub use proxied::ProxyFault;
pub(crate) use refusal::transferred_bound;
use refusal::{Gate, refusal};
pub use share::Shared;
pub(crate) use share::{Reader, Window};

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
    /// L1 may be ordinary on a machine short of memory, so this is a state users will meet.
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
    /// The person set a proxy for images and it did not deliver this one (D-135). Told apart
    /// because it is their own setting at fault, so the reader is told; and never followed by
    /// a direct fetch.
    Proxy(ProxyFault),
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
    /// Signalled when a slot is given back, when the document's delay ends, and when it is
    /// revoked.
    changed: Condvar,
}

#[derive(Debug, Default)]
pub(crate) struct SlotState {
    pub(crate) in_flight: usize,
    revoked: bool,
    /// D-134's delay, shared by every fetch under the document.
    hold: delay::Hold,
    /// The positions the image proxy did not deliver, and why — at most one to a position.
    undelivered: BTreeMap<usize, ProxyFault>,
    /// The positions that ran out of time. Whether the proxy is why depends on the rest of the
    /// document, so it is asked when the reader's count is.
    late: BTreeSet<usize>,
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
    /// Which of the document's positions this is for.
    position: usize,
    slots: Arc<Slots>,
    /// Where the bytes of a fetch already made for this address are, if they are anywhere.
    /// Reached only through a grant, so only by a request that was itself allowed (D-133).
    pub(crate) window: Arc<Window>,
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
    /// The fetches allowed requests share — D-133.
    window: Arc<Window>,
}

impl Broker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            documents: BTreeMap::new(),
            tier_permits_fetch: true,
            tier_permits_prefetch: true,
            allowed_origins: Vec::new(),
            window: Arc::default(),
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
            // And so does every one waiting on bytes another document's fetch is reading.
            self.window.wake();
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
        self.window.wake();
    }

    /// What the shared fetches hold now — D-133.
    #[must_use]
    pub fn shared(&self) -> Shared {
        self.window.counts()
    }

    /// Give up every shared fetch the window has run out for. The window has no timer of its
    /// own: this is called on fires the wheel takes anyway, and every request does it too.
    pub fn expire_shared(&self, now: Instant) {
        self.window.expire(now);
    }

    /// Release the shared fetches' bytes, under memory pressure or once no window is left to
    /// draw them. A fetch still being read keeps only what its own readers have not had.
    pub fn release_shared(&self) {
        self.window.shed();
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
            Ok((_, _, position)) => Answer::Bytes {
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
        let (document, index, position) = self.decide(request, authority, infrastructure)?;
        Ok(Grant {
            position: index,
            url: position.url.clone(),
            declared_length: position.declared_length,
            slots: Arc::clone(&document.slots),
            window: Arc::clone(&self.window),
            held: false,
        })
    }

    /// Checks 1 through 6: the document and position a request names, or why it is refused.
    fn decide(
        &self,
        request: &Request,
        authority: &Authority,
        infrastructure: &Infrastructure,
    ) -> Result<(&Document, usize, &Position), Answer> {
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
        Ok((document, address.position, position))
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
