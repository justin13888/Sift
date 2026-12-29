//! Every numeric bound Sift enforces at runtime, in one place.
//!
//! Owns L-1 through L-62. See `docs/limits.md`.
//!
//! # Why this is a register rather than a scattered set of constants
//!
//! Three separate consumers must assert the *same* number, and two of them share code:
//! the enforcement site itself, NFR-40's property generator — which has to generate
//! inputs **at** the boundary to be worth running — and FR-33 item 9's live per-message
//! invariant check. A bound scattered across those three is a bound that drifts, and
//! **a property test cannot assert a limit it has to guess**. That is why [`ALL`] is
//! enumerable: a generator walks it rather than being handed a copy of each number.
//!
//! # Exceeding a limit rejects; it does not truncate
//!
//! A message that exceeds any parse limit, L-9 and L-58 aside, MUST degrade to the raw source view under
//! FR-9, and MUST NOT be rendered partially. The tempting alternative — truncate and
//! render what fits — is wrong twice. It shows the user a partial message with nothing
//! saying so, which is the dishonesty FR-12 rejects when it insists "not cached" and
//! "not available" stay distinct. And it hands the sanitizer's output contract to the
//! attacker: **a document truncated mid-tree is a document whose structure the sender
//! chose by choosing where the cap fell**, which is a parse-differential primitive of
//! exactly the kind I8 exists to close.
//!
//! Rejection also costs less than it appears, because NFR-19 already requires parse
//! failure to degrade to the raw view. The path exists, is tested, and is the one a user
//! already meets on malformed mail.
//!
//! **Two exceptions refuse the dark transform and not the message.** [`L9_CSS_DECLARATIONS`] and
//! [`L58_CASCADE_STEPS`] bound the work of darkening a body that has passed every other limit.
//! Past either one it is shown whole and light, as its sender wrote it, and never partly
//! transformed (D-150). Nothing of the message is missing, so the reasons above do not reach it.
//!
//! **One more, and it is not a message.** The snippet ([`L16_SNIPPET_CHARS`]) is a
//! summary Sift derives for the list rather than content it renders, so it is bounded by
//! truncation. That is consistent with I9, which permits removal and forbids invention.
//!
//! # Every number here is a hypothesis
//!
//! To be validated against the reference environment, on the same footing as every other
//! figure in the specification. They are chosen to be far above what legitimate mail uses
//! and far below what exhausts the machine, and the gap between those two is wide enough
//! that precision is not the point.
//!
//! # Changing a limit
//!
//! **A limit MUST NOT be raised to accommodate a single message.** The corpus decides: if
//! the fidelity corpus contains legitimate mail that a bound rejects, the bound is wrong
//! and moves with a note saying which message moved it. If it does not, the message is
//! the adversary this design is for, and rejection is the correct outcome rather than a
//! bug report.
//!
//! **A new limit arrives here, not beside the code that enforces it** — the same rule the
//! sanitizer applies to its allowlist. An addition that lands anywhere else is invisible
//! to the two other consumers that must assert it, and the failure is silent in both.

use core::time::Duration;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;

// ---------------------------------------------------------------------------
// Parse limits — asserted by pipeline stages 1 through 3 and by the sanitizer.
// ---------------------------------------------------------------------------

/// L-1 · Bytes of a single body part decoded into the sanitizer.
///
/// The part selected at stage 2, *after* transfer decoding. Larger parts exist and are
/// almost never legitimate HTML.
pub const L1_BODY_PART_BYTES: u64 = 8 * MIB;

/// L-2 · MIME parts per message, counted across the whole tree rather than per level.
pub const L2_MIME_PARTS: u64 = 1024;

/// L-3 · MIME nesting depth.
///
/// A `multipart` inside a `message/rfc822` inside a `multipart` is ordinary; thirty-two
/// levels is an attack.
pub const L3_MIME_DEPTH: u64 = 32;

/// L-4 · Bytes of the header block.
///
/// Applies *before* any header is decoded, so an encoded-word bomb is bounded before
/// NFR-28's decoding runs.
pub const L4_HEADER_BLOCK_BYTES: u64 = 256 * KIB;

/// L-5 · Header fields per message.
pub const L5_HEADER_FIELDS: u64 = 1024;

/// L-6 · DOM tree depth, at any point while the tree is built.
///
/// Held during the build because the tree builder walks its open elements for most tags, so
/// a tree this check only saw finished would already have cost the square of its depth.
pub const L6_DOM_DEPTH: u64 = 512;

/// L-7 · DOM nodes built for a document, whether or not the policy keeps them.
///
/// **This is the cap NFR-41's 30 ms budget is actually a function of**, and the one most
/// likely to move once measured.
pub const L7_DOM_NODES: u64 = 250_000;

/// L-8 · Attributes per element.
pub const L8_ATTRS_PER_ELEMENT: u64 = 256;

/// L-53 · Bytes of attributes across a document's tree.
///
/// Every element's own copy counts, at its value's length plus what the tree holds for the
/// attribute itself. The tree builder copies an unclosed formatting element, attributes and
/// all, into every later paragraph, so L-1, L-7 and L-8 together still admit gigabytes.
pub const L53_ATTRIBUTE_BYTES: u64 = 32 * MIB;

/// L-57 · Steps of the parser's own work, in each parse of a document — D-149.
///
/// A step is one look at an open element or at formatting still open. One tag can take
/// hundreds, so L-1, L-6 and L-7 together still admit billions. Searching the parser's table
/// of names is charged in the same steps, for every different long name so far each time one is
/// written. Counted, never timed, so a message is refused on every machine or on none.
pub const L57_TREE_STEPS: u64 = 250_000_000;

/// L-9 · CSS declarations resolved across all stylesheets and style attributes.
///
/// The bound on D-27's cascade, which is the pass most likely to miss NFR-41. Past it the
/// dark transform is withheld and the message is shown light, as it is past L-58.
pub const L9_CSS_DECLARATIONS: u64 = 100_000;

/// L-58 · Steps taken to darken one message — D-150.
///
/// A step is one look at one part of a selector for one element, and everything else the
/// cascade and the transform do is weighed against it. L-1, L-7 and L-9 bound the selectors
/// and the elements each on its own, and their product is billions. Counted, never timed, so a
/// message is darkened on every machine or on none.
pub const L58_CASCADE_STEPS: u64 = 250_000_000;

/// L-35 · Policy passes the sanitizer makes before refusing a document whose output will
/// not settle — D-121.
///
/// The first pass and the ones over its own reparsed output. One re-pass settles every
/// instability the fuzzing has found so far; the margin is for constructions it has not.
/// Each pass is a full parse, walk and serialization, so a document that never settles
/// costs this many before it is refused to the raw view.
pub const L35_SANITIZE_PASSES: u64 = 4;

// ---------------------------------------------------------------------------
// Resource limits — asserted by the broker, *before* a decoder is handed bytes.
// ---------------------------------------------------------------------------

/// L-10 · Encoded bytes of a single image accepted for rendering.
///
/// Checked against the declared length **and** enforced against the transferred length,
/// since a sender controls both.
pub const L10_IMAGE_BYTES: u64 = 32 * MIB;

/// L-11 · Pixels of an image decoded for classification.
///
/// D-29 decodes only for the dark transform's classifier. This is the decode-bomb bound,
/// and it is checked against the *declared* dimensions in the container **before any
/// decoder runs**.
pub const L11_DECODE_PIXELS: u64 = 40_000_000;

/// L-12 · Rasterized output of a vector image — the same bound as [`L11_DECODE_PIXELS`].
///
/// A vector image declares no pixel dimensions of its own, so the bound is on what it is
/// rasterized into. D-29 refuses what cannot be rasterized inside it.
pub const L12_RASTER_PIXELS: u64 = L11_DECODE_PIXELS;

/// L-13 · Bytes of a single fetch without explicit confirmation.
///
/// The default NFR-39 requires and does not supply. User-configurable, like the cache
/// budget.
pub const L13_FETCH_BYTES: u64 = 25 * MIB;

// ---------------------------------------------------------------------------
// Concurrency and connection limits.
// ---------------------------------------------------------------------------

/// L-23 · Concurrent provider connections per installation.
///
/// Scheduling's own arithmetic — five accounts watching three folders each — plus one for
/// on-demand work. It is what decides how many folders may be watched at all when a
/// provider cannot watch several over one connection.
pub const L23_CONNECTIONS: u64 = 16;

/// L-26 · Envelopes fetched per backfill page.
///
/// The page size D-53's resumable backfill requires. It is the granularity a resume
/// rewinds to, so it trades round trips against work repeated after an interruption.
pub const L26_BACKFILL_PAGE: u64 = 500;

/// L-32 · Messages one account's server-side search returns per query — FR-21.
///
/// Each hit the store does not hold costs one envelope fetch and one ingested row, so this
/// bounds what a single search can add; bodies are never fetched for it. A search that
/// reaches the bound says the server may hold more rather than implying it was exhaustive.
pub const L32_SERVER_SEARCH_HITS: u64 = 50;

/// L-29 · Concurrent resource loads per rendered document.
///
/// The bound D-91 requires so that one message with several hundred fetching positions
/// cannot saturate the pool the store, the queue and search share. **Requests beyond it
/// queue rather than fail.**
pub const L29_DOC_CONCURRENCY: u64 = 8;

/// L-48 · Bytes held for fetches that allowed requests share — D-133.
///
/// A bound on memory rather than on what can be fetched: a resource larger than this is
/// streamed to whoever is reading it and shared with nobody new.
pub const L48_SHARED_IMAGE_BYTES: u64 = 8 * MIB;

// ---------------------------------------------------------------------------
// Storage and display limits.
// ---------------------------------------------------------------------------

/// L-14 · Bytes of a single blob.
///
/// Above the cache budget's own default, so in practice NFR-14 binds first. This exists
/// so that a single attachment cannot be the thing that makes the budget unenforceable.
pub const L14_BLOB_BYTES: u64 = 2 * GIB;

/// L-15 · Characters in a tag name.
///
/// The charset is Unicode scalar values excluding control characters, normalized under
/// NFR-54 like every other attacker-controlled string.
pub const L15_TAG_NAME_CHARS: u64 = 256;

/// L-20 · Default envelope and index budget.
///
/// The value NFR-52 calls user-configurable, and which D-53 makes the *sole* bound on
/// first sync. At roughly two kilobytes per message including its index entry it lands
/// near the 500,000 messages NFR-5 is measured over, so the benchmark and the shipped
/// default describe the same product rather than two.
pub const L20_ENVELOPE_INDEX_BUDGET: u64 = GIB;

/// The least envelope and index budget a setting may hold — an eighth of L-20, part of L-20.
///
/// NFR-52's pass evicts down to whatever the setting says, and an evicted message comes back
/// only through FR-21's server search. A mistaken small value — a zero, or megabytes typed as
/// bytes — would empty an account's local history at its next sync, so a value under this is
/// refused when it is set and read as this where one was stored anyway. Roughly 65,000
/// messages at L-20's two kilobytes apiece.
pub const L20_ENVELOPE_INDEX_BUDGET_FLOOR: u64 = L20_ENVELOPE_INDEX_BUDGET / 8;

/// L-25 · Characters in a header-derived display value.
///
/// Over display names, subjects, folder and tag names and attachment names. Chosen as the
/// internet message format's own line bound: far above any legitimate value and far below
/// a denial of service against native chrome. Truncation is at a grapheme boundary and
/// **follows** normalization, per D-100.
pub const L25_DISPLAY_CHARS: u64 = 998;

/// L-16 · Characters in a snippet.
///
/// **Truncated rather than rejected** — the one exception to the rule above, because a
/// snippet is a summary Sift derives rather than content it renders. Bounds the envelope,
/// which NFR-52 budgets and which is retained far longer than any body.
pub const L16_SNIPPET_CHARS: u64 = 280;

/// L-33 · Bytes of the local diagnostic log, across both of its segments — NFR-55.
///
/// Two segments, each bounded at half; appending past that closes the current one and
/// discards the previous, so eviction is oldest-first and the files never exceed this. Counted
/// on disk. The log's memory is the Logging row of the attribution partition, not this.
pub const L33_DIAGNOSTIC_LOG_BYTES: u64 = 4 * MIB;

/// L-36 · Bytes of a message's raw source fetched for FR-9's raw view — D-126.
///
/// The one whole-message fetch the fetch discipline permits, and only on the person's own
/// request. **Refused rather than truncated**: a source cut short is one whose end the sender
/// chose, and a partial source shown as the source is the dishonesty FR-12 rejects. The same
/// figure as L-1, the most text Sift hands any single view; the structure, the plain-text
/// view and each attachment stay reachable for a message past it.
pub const L36_RAW_SOURCE_BYTES: u64 = 8 * MIB;

/// L-42 · Bytes of page cache one account's databases hold in memory — NFR-5's declared cache.
///
/// Store and journal together, the full-text index's pages included. Near what the engine
/// would hold by default, so search keeps the cache it was measured with; stated, so five
/// accounts cost five times a known figure and memory pressure has something to release.
pub const L42_ACCOUNT_PAGE_CACHE: u64 = 4 * MIB;

/// L-43 · Matches a smart folder's count reads before it says there are more — FR-44.
///
/// A count is a local search the sidebar runs for every saved search on the refresh that
/// already redraws the folders' unread counts, so this bounds what that refresh costs however
/// large a match set grows. Past it the count says *more than this* rather than a number.
pub const L43_SAVED_SEARCH_COUNT: u64 = 99;

/// L-44 · Index entries one step of a full-text index rebuild re-reads, or rows of a replaced
/// index one step discards — D-81, #339, #495.
///
/// Each step is one transaction and one hold of the application, so a shell action waits behind
/// one step rather than the account's whole text. It bounds the entries and rows and not the
/// step's time, which the engine's merges of the index and the disk add to.
pub const L44_REBUILD_STEP_ENTRIES: u64 = 200;

/// L-59 · Rows one step of a list's or a count's read examines — D-152.
///
/// Each step is one hold of the application, so this bounds how long a shell action waits
/// behind a read, however large the folder or the match set. The rows past it wait for the next
/// step, which any waiting shell action goes ahead of. A step over a slow disk ends sooner, once
/// it has held for a frame.
pub const L59_READ_STEP_ROWS: u64 = 50;

/// L-60 · Messages one step of a gesture reads or records, and the most a gesture made in the
/// call is over — D-156.
///
/// Each step is one hold of the application, and one durable commit where it records. A
/// selection past it is carried out in steps, which any waiting shell action goes ahead of. A
/// step that reads from a slow disk ends sooner, once it has held for a frame.
pub const L60_GESTURE_STEP_MESSAGES: u64 = 200;

/// L-45 · Bytes of a message's calendar part read for its invitation summary — FR-45.
///
/// Checked against the size the structure states before the part is asked for, and against the
/// transferred length after. **A part past it gives no summary**; the message renders as it
/// would without one, and the part stays in the attachment list.
pub const L45_CALENDAR_PART_BYTES: u64 = MIB;

/// L-50 · Bytes of one `List-Unsubscribe` header read for FR-42 — D-138.
///
/// **A header past it is not read at all**: a list of addresses cut short can end inside one,
/// and an address missing its end is a different address. The body's link is still offered.
pub const L50_UNSUBSCRIBE_HEADER_BYTES: u64 = 4 * 1024;

/// L-51 · Entries read from a message's `List-Unsubscribe` headers together — D-138.
///
/// What is past it is not considered. A message lists one or two.
pub const L51_UNSUBSCRIBE_ENTRIES: u64 = 8;

/// L-52 · Conditional groups, `@media` and `@supports` together, nested inside one another in
/// a stylesheet.
///
/// L-6 does not see this nesting, because a stylesheet is one text node. **A `<style>` element
/// past it is dropped whole**, and the message renders without it. The same depth D-27's
/// cascade follows groups to, so the cascade never skips a rule the engine applies: the two
/// move together.
pub const L52_CSS_GROUP_DEPTH: u64 = 8;

/// L-54 · Bytes of one response line read while signing in to an IMAP server — D-148.
///
/// The server has proven only its name by then, and before a STARTTLS handshake not even that.
/// **A line past it ends the sign-in.** The protocol's own guidance for a line's length.
pub const L54_SIGN_IN_LINE_BYTES: u64 = 8 * KIB;

/// L-55 · Response lines read during one IMAP sign-in — D-148.
///
/// An untagged line is legal at any point and answers nothing, so without this a server could
/// keep a sign-in alive for as long as it liked. **One more line ends the sign-in.**
pub const L55_SIGN_IN_LINES: u64 = 100;

/// L-56 · Iterations of the password hash a server may ask for in a SCRAM sign-in — D-148.
///
/// The server states the count and Sift does the work, so an unbounded one is a stall the
/// server chooses. **A count past it is refused before any of it is computed.** See
/// [`L56_SCRAM_ITERATIONS_FLOOR`].
pub const L56_SCRAM_ITERATIONS: u64 = 1_000_000;

/// The fewest iterations [`L56_SCRAM_ITERATIONS`]'s exchange accepts: the mechanism's own
/// minimum. Fewer makes the proof Sift sends cheap to guess the password from.
pub const L56_SCRAM_ITERATIONS_FLOOR: u64 = 4096;

// ---------------------------------------------------------------------------
// Time limits. Bounds on behaviour, not performance targets: a target belongs to its
// requirement, and appears here only if exceeding it changes what Sift *does* rather
// than how fast it does it.
// ---------------------------------------------------------------------------

/// L-17 · Age at which a queued intent stops being retried.
///
/// D-85 expires on elapsed time rather than attempts, because an intent that failed twice
/// in a week offline and one that failed two hundred times in a minute are not the same
/// situation. Long enough to cover an ordinary offline stretch; short enough that the
/// conflict pile-up FR-16 must adjudicate stays adjudicable.
pub const L17_INTENT_EXPIRY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// L-18 · Time with no reader visible before the body view is torn down.
///
/// Long enough to survive switching folders and returning; short enough that the largest
/// single allocation in the running application does not persist through an interruption.
/// D-90 defines what counts as visible, and it is minimization rather than occlusion.
pub const L18_BODY_VIEW_IDLE: Duration = Duration::from_secs(30);

/// L-61 · Time a reader keeps the message before on screen while the chosen one is on its way,
/// before it says that one is loading — #492.
///
/// Counted from when what is on screen stopped being what was chosen, and not begun again by
/// moving on. Long enough that an ordinary body already here is not announced as loading — one of
/// megabytes takes longer than this to render, and is; short enough that nobody reads the wrong
/// message.
pub const L61_READER_LOADING_DELAY: Duration = Duration::from_millis(150);

/// L-19 · Time the pressure signal must stay clear before a shed tier is released.
///
/// The hysteresis D-93 requires. Without it a system oscillating around the threshold
/// reparses the 40 MB filter engine on every crossing. **One value serves every tier,
/// which that decision records as its own weakest point** — a body view is cheap to
/// rebuild and a filter engine is not.
pub const L19_PRESSURE_DWELL: Duration = Duration::from_secs(60);

/// L-21 · Reader dwell before a message is marked read.
///
/// The value D-52 calls "a short configurable dwell", in the decision that argues this
/// number sets the queue write rate, the flush wakeup rate against NFR-11, and the
/// data-cap burn. Longer than arrow-key traversal and shorter than reading, which is the
/// only property it has to have. May be set to off.
pub const L21_READ_DWELL: Duration = Duration::from_secs(2);

/// L-22 · Duration of FR-15's timed undo window.
///
/// D-86 explains why the window withholds nothing, so this bounds an affordance rather
/// than a network delay.
pub const L22_UNDO_WINDOW: Duration = Duration::from_secs(10);

/// L-24 · Cap on reconnection and retry backoff.
///
/// The number NFR-38's "no retry storm on wake" rests on. **The cap matches the longest
/// aligned poll interval, so a backed-off account rejoins an existing wheel fire rather
/// than adding one.** See [`L24_BACKOFF_JITTER`].
pub const L24_BACKOFF_CAP: Duration = Duration::from_secs(15 * 60);

/// The jitter applied to [`L24_BACKOFF_CAP`], as a fraction either side.
pub const L24_BACKOFF_JITTER: f64 = 0.25;

/// L-27 · Interval at which an IMAP idle watch is re-issued.
///
/// A bound rather than a preference: it sits below the protocol's own thirty-minute
/// expectation and below common network-address-translation timeouts, and **exceeding it
/// drops a watch silently**.
pub const L27_IMAP_IDLE_REISSUE: Duration = Duration::from_secs(29 * 60);

/// L-28 · Interval between reattempts while a captive portal is present.
///
/// Under D-96 this is a bounded reattempt of the account's own next operation rather than
/// a probe to a detection host — Sift contacts no detection endpoint of any kind.
pub const L28_PORTAL_REATTEMPT: Duration = Duration::from_secs(60);

/// L-30 · The aligned interval at which an otherwise idle account polls for new mail.
///
/// **Aligned rather than periodic-from-arming.** Two accounts computing this against the
/// wall clock land on the same instant without coordinating, which is the whole of how they
/// share one wakeup instead of taking two — see `next_aligned`. NFR-11's budget is two
/// wakeups per minute for the *application* under D-94, so a minute is the largest interval
/// that leaves headroom for a flush fire in the same minute and the smallest that does not
/// spend the budget on polling alone.
///
/// This is a floor on freshness rather than the only way mail arrives: where a provider
/// offers practical push it is preferred, and this is what runs when it does not.
pub const L30_SYNC_POLL: Duration = Duration::from_secs(60);

/// L-46 · The aligned interval at which an account polls in the Minimal tier (#169).
///
/// NFR-31 allows an account 10 KB an hour there, and NFR-37 at most six wakes of the radio;
/// four polls leave room under both. A whole multiple of [`L30_SYNC_POLL`], so a poll always
/// lands on a fire the flush already takes. A hypothesis, like every number here.
pub const L46_MINIMAL_POLL: Duration = Duration::from_secs(15 * 60);

/// L-47 · How long after it began a remote fetch may be shared with another request — D-133.
///
/// Counted from the start of the fetch and never extended by use, so an image a sender
/// changes is seen changed within this long however often it is drawn.
pub const L47_SHARE_WINDOW: Duration = Duration::from_secs(5 * 60);

/// L-49 · The longest delay drawn before a message's allowed images are asked for — D-134.
///
/// The upper end of a uniform draw. L-31 adds to it, because the wheel ends the delay.
pub const L49_IMAGE_DELAY: Duration = Duration::from_secs(30);

/// L-31 · The scheduler's coalescing window.
///
/// Deadlines inside one window fire together, so this *is* the "this may fire late, batch
/// it" hint D-25 exists to express, and it is handed to the platform timer as its leeway.
/// Larger means fewer wakeups and later work.
pub const L31_WHEEL_SLACK: Duration = Duration::from_secs(5);

/// L-37 · Consecutive transport failures, while the network path is up, before an account is
/// D-49's *server unreachable*.
///
/// A name that did not resolve, no address that answered, a connection refused or timed out.
/// **Two**, so one dropped poll is not a condition and a server only a VPN reaches shows within
/// two polls of L-30 — about two minutes. Any exchange the server answers clears it.
pub const L37_UNREACHABLE_AFTER: u64 = 2;

/// L-38 · Bodies D-73's opportunistic prefetch fetches after one sync of one account.
///
/// The newest unread inbox messages not already cached, and only in the Unrestricted tier
/// (NFR-32). Small, so a prefetch is a handful of round trips that ends well inside one poll
/// of L-30, and so what it adds to the body cache is a sliver of NFR-14's budget rather than
/// a fill. What is beyond it is not queued: the next sync's prefetch reaches it, if it is still
/// unread and still uncached. A hypothesis, like every number here.
pub const L38_PREFETCH_BODIES_PER_SYNC: u64 = 25;

/// L-39 · Age beyond which a message is no longer a candidate for D-73's opportunistic
/// prefetch.
///
/// Counted from the message's received time back from now. L-38 bounds one run; this bounds
/// what all of them together reach, so once the unread inbox mail inside the window is cached
/// a run finds nothing and does not begin, rather than walking an unread backlog L-38 bodies
/// per poll until the cache budget or the memory governor stops it (#287). A week, so a
/// morning's or a weekend's mail is ready to read before the trip, and a backlog left unread
/// for longer is fetched when somebody opens it. A hypothesis, like every number here.
pub const L39_PREFETCH_RECENCY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// L-62 · Messages beside the one being read whose bodies are fetched before anybody opens
/// them — D-73, #492.
///
/// The one after it and the one before it, whichever way a person moves next. They replace the
/// last message's, so this is also the most that ever waits.
pub const L62_FETCHED_AHEAD: u64 = 2;

/// L-40 · Longest a provider's change stream is held waiting for a change before it ends.
///
/// The stream is asked for with no keep-alive, because a ping is a socket wake and NFR-11
/// counts it; so the hold is the only thing that notices a connection a network silently
/// dropped, and ending it is a wakeup of its own. Under L-27's thirty-minute reasoning, for the
/// same reason: one uncoalesced wake per account per half hour, and a dead connection found
/// within the hold. The poll at L-30 carries on beside the stream, so a stream lost early
/// costs latency and never mail (#176). A hypothesis, like every number here.
pub const L40_STREAM_HOLD: Duration = Duration::from_secs(29 * 60);

/// L-41 · Least time between two of D-129's re-checks of one account's messages held in no
/// location, made after a sync. A day, so a hit the server deleted leaves local search within
/// one, for one envelope request per batch. A hypothesis, like every number here.
pub const L41_LOCATIONLESS_RECHECK: Duration = Duration::from_secs(24 * 60 * 60);

/// L-34 · Age beyond which a line of the local diagnostic log is deleted — NFR-55.
///
/// A segment is closed once its first line is half this old and deleted once its last line
/// is, which together keep no line longer than this; both are checked whenever the log is
/// opened or written.
pub const L34_DIAGNOSTIC_LOG_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

mod register;

pub use register::*;

#[cfg(test)]
mod tests;
