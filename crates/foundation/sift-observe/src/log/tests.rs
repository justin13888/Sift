//! The diagnostic log's tests.

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

const DAY: u64 = 24 * 60 * 60;

/// A scratch directory of the test's own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sift-observe-log-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn contents(dir: &Path) -> String {
    let mut all = String::new();
    for name in [PREVIOUS, CURRENT] {
        if let Ok(text) = fs::read_to_string(dir.join(name)) {
            all.push_str(&text);
        }
    }
    all
}

/// Known correspondence metadata and credential material, the kinds NFR-55 names.
const SENSITIVE: &[&str] = &[
    "alice@example.com",
    "Bob Smith <bob@corp.example.org>",
    "example.com",
    "corp.example.org",
    "Re: Quarterly invoice overdue",
    "invoice overdue",
    "ya29.a0AfH6SMBx-3kQ_zR9f",
    "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.sig",
    "1//0gL-refresh_token",
    "INBOX/Receipts",
    "",
];

/// Every constructor a call site uses, with the most revealing values it can be given.
fn every_event(account: u128) -> Vec<Event> {
    let words = ["needs_authentication", "healthy"].map(Word::new);
    let mut events = vec![
        Event::condition(account, words[0], words[1]),
        Event::pressure(3),
        Event::launch(true),
        Event::launch(false),
        Event::container_refused(Word::new("credential_store")),
        Event::timing(
            Subsystem::Sanitize,
            Word::new("cascade"),
            Duration::from_millis(7),
        ),
    ];
    for outcome in [
        Outcome::Ok,
        Outcome::Transient,
        Outcome::NonTransient,
        Outcome::Throttled,
        Outcome::CursorInvalidated,
        Outcome::Unknown,
    ] {
        events.push(Event::sync(account, outcome, Duration::from_millis(1234)));
        events.push(Event::flush(account, outcome, 9, Duration::from_secs(2)));
    }
    events
}

#[test]
fn nothing_nfr_55_forbids_can_become_a_word() {
    // The type is the redaction. If any of these were a word, a call site could log it.
    for text in SENSITIVE {
        assert!(
            Word::try_new(text).is_none(),
            "{text:?} was accepted as a word"
        );
    }
    // Including the tempting near-misses: a local part alone still carries no `@`, but a
    // subject word would pass the character set — which is why `Word` is `'static` too.
    assert!(Word::try_new(&"x".repeat(MAX_WORD + 1).leak()[..]).is_none());
}

#[test]
fn no_sensitive_text_reaches_the_file_through_any_constructor() {
    let scratch = Scratch::new();
    let mut log = Log::open(&scratch.0, BUDGET_BYTES, RETENTION, at(1_000)).unwrap();
    let account = 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef;
    for event in every_event(account) {
        log.record(at(1_000), &event).unwrap();
    }
    let text = contents(&scratch.0);
    for needle in SENSITIVE.iter().filter(|s| !s.is_empty()) {
        assert!(!text.contains(needle), "{needle:?} reached the log");
    }
    assert!(!text.contains('@') && !text.contains('.'));
    for line in text.split_inclusive('\n') {
        assert!(line_is_permitted(line), "{line:?} is outside the grammar");
    }
    assert!(text.contains(" account=0123456789abcdef0123456789abcdef "));
    assert!(text.contains("sync account="));
    assert!(text.contains("outcome=non_transient"));
    assert!(text.contains("elapsed=1234ms"));
    assert!(text.contains("governor pressure tier=3"));
    assert!(text.contains("runtime launch core_dumps=disabled"));
}

#[test]
fn the_grammar_refuses_what_a_word_could_not_have_produced() {
    assert!(line_is_permitted("12 sync sync outcome=ok\n"));
    for line in [
        "12 sync sync to=alice@example\n",
        "12 sync sync to=example.com\n",
        "12 sync sync subject=Hello\n",
        "12 sync sync  double\n",
        "12 sync sync token=a-b\n",
        "12 sync sync token=a/b+c\n",
        "12 sync sync\n\n",
        "12 sync sync",
        "x sync sync\n",
        "12\n",
    ] {
        assert!(!line_is_permitted(line), "{line:?} was permitted");
    }
}

#[test]
fn the_budget_holds_and_the_oldest_goes_first() {
    let scratch = Scratch::new();
    let budget = 1_000;
    let mut log = Log::open(&scratch.0, budget, RETENTION, at(1_000)).unwrap();
    for i in 0..200u64 {
        let event =
            Event::new(Subsystem::Sync, Word::new("tick")).field(Word::new("n"), Value::Count(i));
        log.record(at(1_000), &event).unwrap();
        let on_disk: u64 = [CURRENT, PREVIOUS]
            .iter()
            .filter_map(|n| fs::metadata(scratch.0.join(n)).ok())
            .map(|m| m.len())
            .sum();
        assert!(
            on_disk <= budget,
            "{on_disk} bytes over a {budget}-byte budget"
        );
        assert_eq!(on_disk, log.live_bytes());
    }
    let text = contents(&scratch.0);
    assert!(text.contains(" n=199\n"), "the newest line was evicted");
    assert!(
        !text.contains(" n=0\n"),
        "the oldest line survived past the budget"
    );
    // What survives is a contiguous tail: eviction never punches a hole in the middle.
    let kept: Vec<u64> = text
        .lines()
        .map(|l| l.rsplit('=').next().unwrap().parse().unwrap())
        .collect();
    assert!(kept.windows(2).all(|w| w[1] == w[0] + 1), "{kept:?}");
}

#[test]
fn no_line_outlives_the_retention_period() {
    let scratch = Scratch::new();
    let retention = Duration::from_secs(8 * DAY);
    let start = 100 * DAY;
    let mut log = Log::open(&scratch.0, BUDGET_BYTES, retention, at(start)).unwrap();
    let event =
        |n| Event::new(Subsystem::Sync, Word::new("tick")).field(Word::new("n"), Value::Count(n));
    // One line a day for a month. At every write, nothing older than the period remains.
    for day in 0..30u64 {
        let now = start + day * DAY;
        log.record(at(now), &event(day)).unwrap();
        for line in contents(&scratch.0).lines() {
            let t: u64 = line.split(' ').next().unwrap().parse().unwrap();
            assert!(
                now - t <= retention.as_secs(),
                "a line {} days old survived an {}-day retention",
                (now - t) / DAY,
                retention.as_secs() / DAY
            );
        }
    }
    // And pruning alone, with nothing to record, empties a log left untouched long enough.
    log.prune(at(start + 60 * DAY)).unwrap();
    assert_eq!(contents(&scratch.0), "");
    assert_eq!(log.live_bytes(), 0);
}

#[test]
fn a_reopened_log_resumes_its_segments_and_their_ages() {
    let scratch = Scratch::new();
    let retention = Duration::from_secs(8 * DAY);
    {
        let mut log = Log::open(&scratch.0, BUDGET_BYTES, retention, at(10 * DAY)).unwrap();
        log.record(at(10 * DAY), &Event::pressure(1)).unwrap();
    }
    let log = Log::open(&scratch.0, BUDGET_BYTES, retention, at(11 * DAY)).unwrap();
    assert!(log.live_bytes() > 0);
    assert_eq!(log.current_started, Some(10 * DAY));
    // Five days later the current segment is past half the period, and rotates on open.
    let log = Log::open(&scratch.0, BUDGET_BYTES, retention, at(15 * DAY)).unwrap();
    assert_eq!(log.current_len, 0);
    assert!(scratch.0.join(PREVIOUS).exists());
}

#[test]
fn a_line_is_attributed_to_the_logging_row() {
    // The Logging row exists for this buffer; a write that allocated under whichever tag
    // was current would charge another subsystem for it.
    let scratch = Scratch::new();
    let mut log = Log::open(&scratch.0, BUDGET_BYTES, RETENTION, at(1)).unwrap();
    let before = sift_alloc::current();
    log.record(at(1), &Event::launch(true)).unwrap();
    assert_eq!(
        sift_alloc::current(),
        before,
        "the tag leaked out of the write"
    );
    assert_eq!(log.budget(), BUDGET_BYTES);
    assert_eq!(log.directory(), scratch.0.as_path());
}

#[test]
#[should_panic(expected = "MAX_FIELDS")]
fn an_event_refuses_a_seventh_field() {
    let mut e = Event::new(Subsystem::Sync, Word::new("x"));
    for _ in 0..=MAX_FIELDS {
        e = e.field(Word::new("n"), Value::Count(1));
    }
}
