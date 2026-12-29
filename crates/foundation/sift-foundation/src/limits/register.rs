//! The register: every bound in [`super`], enumerable — what NFR-40's generator walks.

use super::*;

/// What Sift does when a bound is crossed.
///
/// This is not decoration. `docs/limits.md` is emphatic that the answer for a *message*
/// is rejection rather than truncation, and the two consequences below that look
/// permissive — [`Truncate`](Consequence::Truncate) and [`Queue`](Consequence::Queue) —
/// are each permitted for a stated reason rather than by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consequence {
    /// The message degrades to FR-9's raw source view and **is not rendered partially**.
    ///
    /// A document truncated mid-tree is a document whose structure the sender chose by
    /// choosing where the cap fell — a parse-differential primitive of the kind I8 exists
    /// to close.
    RejectToRawView,
    /// The dark transform is withheld, and the message is shown light and **whole**, as its
    /// sender wrote it — D-150.
    ///
    /// Only for a bound on work the message can be shown without. What is refused is Sift's own
    /// adaptation, so there is no partial document for a sender to have chosen.
    WithholdTransform,
    /// The resource resolves to the broker's deterministic blocked answer, and **is not
    /// handed over partially decoded**.
    ///
    /// A denied address resolves to this rather than to nothing, so that a fabricated or
    /// stale address resolving to nothing stays distinguishable from a decision.
    Blocked,
    /// The operation proceeds only on explicit user confirmation.
    RequireConfirmation,
    /// The value is refused. Unlike [`RejectToRawView`](Consequence::RejectToRawView) this
    /// is about one field rather than a whole message.
    Refuse,
    /// The value is truncated. Permitted only where the bounded thing is something Sift
    /// *derived* rather than content it renders, which is consistent with I9: removal is
    /// permitted, invention is not.
    Truncate,
    /// Work beyond the bound queues rather than failing.
    Queue,
    /// A governing quantity — a budget or a capacity — rather than a threshold that
    /// rejects a particular input.
    Capacity,
    /// A duration Sift enforces. Exceeding it changes what Sift does rather than how fast.
    Deadline,
}

/// The quantity a limit bounds, kept typed so the register cannot claim 30 seconds is
/// 30 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Magnitude {
    Bytes(u64),
    Count(u64),
    Pixels(u64),
    Chars(u64),
    Time(Duration),
}

impl Magnitude {
    /// The scalar, for a limit that has one. `None` for a duration.
    #[must_use]
    pub fn scalar(self) -> Option<u64> {
        match self {
            Self::Bytes(v) | Self::Count(v) | Self::Pixels(v) | Self::Chars(v) => Some(v),
            Self::Time(_) => None,
        }
    }
}

/// One numeric bound, with what it bounds and what happens when it is crossed.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    /// The stable identifier. Never renumbered, never reused.
    pub id: &'static str,
    pub magnitude: Magnitude,
    /// What the number bounds, in the words `docs/limits.md` uses.
    pub bounds: &'static str,
    pub consequence: Consequence,
}

impl Limit {
    /// The values a property generator should try: **at** the bound, and either side of
    /// it. NFR-40's generator "has to generate inputs *at* the boundary to be worth
    /// running", and this is what stops it having to guess where the boundary is.
    ///
    /// `None` for a duration, which is not something an input generator produces.
    #[must_use]
    pub fn boundary(&self) -> Option<[u64; 3]> {
        let v = self.magnitude.scalar()?;
        Some([v.saturating_sub(1), v, v.saturating_add(1)])
    }

    /// Whether a value crosses this bound. Limits are inclusive maxima: the stated value
    /// is legal and one more is not.
    #[must_use]
    pub fn exceeded_by(&self, value: u64) -> bool {
        self.magnitude.scalar().is_some_and(|v| value > v)
    }
}

use Consequence::{
    Blocked, Capacity, Deadline, Queue, Refuse, RejectToRawView, RequireConfirmation, Truncate,
    WithholdTransform,
};
use Magnitude::{Bytes, Chars, Count, Pixels, Time};

/// Every limit Sift enforces at runtime.
///
/// Enumerable on purpose: this is what the property generator and the live per-message
/// invariant check walk, rather than each holding its own copy of twenty-nine numbers.
pub const ALL: &[Limit] = &[
    // Parse limits.
    Limit {
        id: "L-1",
        magnitude: Bytes(L1_BODY_PART_BYTES),
        bounds: "bytes of a single body part decoded into the sanitizer",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-2",
        magnitude: Count(L2_MIME_PARTS),
        bounds: "MIME parts per message",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-3",
        magnitude: Count(L3_MIME_DEPTH),
        bounds: "MIME nesting depth",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-4",
        magnitude: Bytes(L4_HEADER_BLOCK_BYTES),
        bounds: "bytes of the header block",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-5",
        magnitude: Count(L5_HEADER_FIELDS),
        bounds: "header fields per message",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-6",
        magnitude: Count(L6_DOM_DEPTH),
        bounds: "DOM tree depth while the tree is built",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-7",
        magnitude: Count(L7_DOM_NODES),
        bounds: "DOM nodes built for a document",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-8",
        magnitude: Count(L8_ATTRS_PER_ELEMENT),
        bounds: "attributes per element",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-53",
        magnitude: Bytes(L53_ATTRIBUTE_BYTES),
        bounds: "bytes of attributes across a document's tree, every copy counted",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-57",
        magnitude: Count(L57_TREE_STEPS),
        bounds: "steps the parser takes over its own lists in one parse of a document",
        consequence: RejectToRawView,
    },
    Limit {
        id: "L-9",
        magnitude: Count(L9_CSS_DECLARATIONS),
        bounds: "CSS declarations resolved across all stylesheets and style attributes",
        consequence: WithholdTransform,
    },
    Limit {
        id: "L-58",
        magnitude: Count(L58_CASCADE_STEPS),
        bounds: "steps the cascade and the dark transform take over one message",
        consequence: WithholdTransform,
    },
    Limit {
        id: "L-35",
        magnitude: Count(L35_SANITIZE_PASSES),
        bounds: "sanitizer policy passes before a document whose output will not settle is refused",
        consequence: RejectToRawView,
    },
    // Resource limits.
    Limit {
        id: "L-10",
        magnitude: Bytes(L10_IMAGE_BYTES),
        bounds: "encoded bytes of a single image accepted for rendering",
        consequence: Blocked,
    },
    Limit {
        id: "L-11",
        magnitude: Pixels(L11_DECODE_PIXELS),
        bounds: "pixels of an image decoded for classification",
        consequence: Blocked,
    },
    Limit {
        id: "L-12",
        magnitude: Pixels(L12_RASTER_PIXELS),
        bounds: "rasterized output of a vector image",
        consequence: Blocked,
    },
    Limit {
        id: "L-13",
        magnitude: Bytes(L13_FETCH_BYTES),
        bounds: "bytes of a single fetch without explicit confirmation",
        consequence: RequireConfirmation,
    },
    // Storage and display limits.
    Limit {
        id: "L-14",
        magnitude: Bytes(L14_BLOB_BYTES),
        bounds: "bytes of a single blob",
        consequence: Blocked,
    },
    Limit {
        id: "L-15",
        magnitude: Chars(L15_TAG_NAME_CHARS),
        bounds: "characters in a tag name",
        consequence: Refuse,
    },
    Limit {
        id: "L-16",
        magnitude: Chars(L16_SNIPPET_CHARS),
        bounds: "characters in a snippet",
        consequence: Truncate,
    },
    Limit {
        id: "L-20",
        magnitude: Bytes(L20_ENVELOPE_INDEX_BUDGET),
        bounds: "default envelope and index budget",
        consequence: Capacity,
    },
    Limit {
        id: "L-25",
        magnitude: Chars(L25_DISPLAY_CHARS),
        bounds: "characters in a header-derived display value",
        consequence: Truncate,
    },
    // Concurrency and connection limits.
    Limit {
        id: "L-23",
        magnitude: Count(L23_CONNECTIONS),
        bounds: "concurrent provider connections per installation",
        consequence: Capacity,
    },
    Limit {
        id: "L-26",
        magnitude: Count(L26_BACKFILL_PAGE),
        bounds: "envelopes fetched per backfill page",
        consequence: Capacity,
    },
    Limit {
        id: "L-29",
        magnitude: Count(L29_DOC_CONCURRENCY),
        bounds: "concurrent resource loads per rendered document",
        consequence: Queue,
    },
    // Time limits.
    Limit {
        id: "L-17",
        magnitude: Time(L17_INTENT_EXPIRY),
        bounds: "age at which a queued intent stops being retried",
        consequence: Deadline,
    },
    Limit {
        id: "L-18",
        magnitude: Time(L18_BODY_VIEW_IDLE),
        bounds: "time with no reader visible before the body view is torn down",
        consequence: Deadline,
    },
    Limit {
        id: "L-61",
        magnitude: Time(L61_READER_LOADING_DELAY),
        bounds: "time the message before stays on screen before the chosen one is said to load",
        consequence: Deadline,
    },
    Limit {
        id: "L-19",
        magnitude: Time(L19_PRESSURE_DWELL),
        bounds: "time the pressure signal must stay clear before a shed tier is released",
        consequence: Deadline,
    },
    Limit {
        id: "L-21",
        magnitude: Time(L21_READ_DWELL),
        bounds: "reader dwell before a message is marked read",
        consequence: Deadline,
    },
    Limit {
        id: "L-22",
        magnitude: Time(L22_UNDO_WINDOW),
        bounds: "duration of FR-15's timed undo window",
        consequence: Deadline,
    },
    Limit {
        id: "L-24",
        magnitude: Time(L24_BACKOFF_CAP),
        bounds: "cap on reconnection and retry backoff",
        consequence: Deadline,
    },
    Limit {
        id: "L-27",
        magnitude: Time(L27_IMAP_IDLE_REISSUE),
        bounds: "interval at which an IMAP idle watch is re-issued",
        consequence: Deadline,
    },
    Limit {
        id: "L-28",
        magnitude: Time(L28_PORTAL_REATTEMPT),
        bounds: "interval between reattempts while a captive portal is present",
        consequence: Deadline,
    },
    Limit {
        id: "L-30",
        magnitude: Time(L30_SYNC_POLL),
        bounds: "aligned interval at which an idle account polls for new mail",
        consequence: Deadline,
    },
    Limit {
        id: "L-46",
        magnitude: Time(L46_MINIMAL_POLL),
        bounds: "the aligned interval at which an account polls in the Minimal tier",
        consequence: Deadline,
    },
    Limit {
        id: "L-47",
        magnitude: Time(L47_SHARE_WINDOW),
        bounds: "how long after it began a remote fetch is shared with another request",
        consequence: Deadline,
    },
    Limit {
        id: "L-48",
        magnitude: Bytes(L48_SHARED_IMAGE_BYTES),
        bounds: "bytes held for remote fetches that allowed requests share",
        consequence: Capacity,
    },
    Limit {
        id: "L-49",
        magnitude: Time(L49_IMAGE_DELAY),
        bounds: "the longest delay drawn before a message's allowed images are asked for",
        consequence: Deadline,
    },
    Limit {
        id: "L-31",
        magnitude: Time(L31_WHEEL_SLACK),
        bounds: "the scheduler's coalescing window, handed to the platform timer as leeway",
        consequence: Deadline,
    },
    Limit {
        id: "L-32",
        magnitude: Count(L32_SERVER_SEARCH_HITS),
        bounds: "messages one account's server-side search returns per query",
        consequence: Capacity,
    },
    Limit {
        id: "L-33",
        magnitude: Bytes(L33_DIAGNOSTIC_LOG_BYTES),
        bounds: "bytes of the local diagnostic log, across both of its segments",
        consequence: Capacity,
    },
    Limit {
        id: "L-36",
        magnitude: Bytes(L36_RAW_SOURCE_BYTES),
        bounds: "bytes of a message's raw source fetched for the raw view",
        consequence: Refuse,
    },
    Limit {
        id: "L-45",
        magnitude: Bytes(L45_CALENDAR_PART_BYTES),
        bounds: "bytes of a calendar part read for the invitation summary",
        consequence: Refuse,
    },
    Limit {
        id: "L-50",
        magnitude: Bytes(L50_UNSUBSCRIBE_HEADER_BYTES),
        bounds: "bytes of one unsubscribe header read",
        consequence: Refuse,
    },
    Limit {
        id: "L-51",
        magnitude: Count(L51_UNSUBSCRIBE_ENTRIES),
        bounds: "entries read from a message's unsubscribe headers",
        consequence: Capacity,
    },
    Limit {
        id: "L-52",
        magnitude: Count(L52_CSS_GROUP_DEPTH),
        bounds: "conditional groups nested inside one another in a stylesheet",
        consequence: Refuse,
    },
    Limit {
        id: "L-54",
        magnitude: Bytes(L54_SIGN_IN_LINE_BYTES),
        bounds: "bytes of one response line read while signing in to an IMAP server",
        consequence: Refuse,
    },
    Limit {
        id: "L-55",
        magnitude: Count(L55_SIGN_IN_LINES),
        bounds: "response lines read during one IMAP sign-in",
        consequence: Refuse,
    },
    Limit {
        id: "L-56",
        magnitude: Count(L56_SCRAM_ITERATIONS),
        bounds: "iterations of the password hash a server may ask for in a sign-in",
        consequence: Refuse,
    },
    Limit {
        id: "L-42",
        magnitude: Bytes(L42_ACCOUNT_PAGE_CACHE),
        bounds: "bytes of page cache one account's databases hold in memory",
        consequence: Capacity,
    },
    Limit {
        id: "L-43",
        magnitude: Count(L43_SAVED_SEARCH_COUNT),
        bounds: "matches a smart folder's count reads before it says there are more",
        consequence: Capacity,
    },
    Limit {
        id: "L-44",
        magnitude: Count(L44_REBUILD_STEP_ENTRIES),
        bounds: "index entries one step of a full-text index rebuild re-reads, or rows it discards",
        consequence: Queue,
    },
    Limit {
        id: "L-59",
        magnitude: Count(L59_READ_STEP_ROWS),
        bounds: "rows one step of a list's or a count's read examines",
        consequence: Queue,
    },
    Limit {
        id: "L-60",
        magnitude: Count(L60_GESTURE_STEP_MESSAGES),
        bounds: "messages one step of a gesture over a long selection reads or records",
        consequence: Queue,
    },
    Limit {
        id: "L-37",
        magnitude: Count(L37_UNREACHABLE_AFTER),
        bounds: "consecutive transport failures before an account is server unreachable",
        consequence: Capacity,
    },
    Limit {
        id: "L-38",
        magnitude: Count(L38_PREFETCH_BODIES_PER_SYNC),
        bounds: "bodies opportunistic prefetch fetches after one sync of one account",
        consequence: Capacity,
    },
    Limit {
        id: "L-39",
        magnitude: Time(L39_PREFETCH_RECENCY),
        bounds: "age beyond which a message is no longer a candidate for opportunistic prefetch",
        consequence: Deadline,
    },
    Limit {
        id: "L-62",
        magnitude: Count(L62_FETCHED_AHEAD),
        bounds: "messages beside the one being read whose bodies are fetched ahead",
        consequence: Capacity,
    },
    Limit {
        id: "L-40",
        magnitude: Time(L40_STREAM_HOLD),
        bounds: "longest a change stream is held waiting for a change",
        consequence: Deadline,
    },
    Limit {
        id: "L-41",
        magnitude: Time(L41_LOCATIONLESS_RECHECK),
        bounds: "least time between two re-checks of an account's messages in no location",
        consequence: Deadline,
    },
    Limit {
        id: "L-34",
        magnitude: Time(L34_DIAGNOSTIC_LOG_RETENTION),
        bounds: "age beyond which a line of the local diagnostic log is deleted",
        consequence: Deadline,
    },
];

/// Look a limit up by identifier.
#[must_use]
pub fn get(id: &str) -> Option<&'static Limit> {
    ALL.iter().find(|l| l.id == id)
}
