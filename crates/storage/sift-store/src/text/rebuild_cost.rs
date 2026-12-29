//! What each step of D-81's rebuild costs, and which part of the step it is spent in (#495).
//!
//! A measurement rather than a check: run it in release, on an otherwise quiet machine, and say
//! which machine and what load produced the figure.
//!
//! ```text
//! SIFT_REBUILD_DIR=<a directory on the internal disk> \
//!     cargo test --release -p sift-store -- --ignored rebuild_cost --nocapture
//! ```
//!
//! The account is sealed, holds `SIFT_REBUILD_MESSAGES` messages (100,000 by default) with one
//! body in `SIFT_REBUILD_BODIES` indexed (1 by default, so every one), and is declared as builds
//! before #380 declared it. It is made once in the directory and copied for each run, so two
//! builds can be timed in turn over the same store. `SIFT_REBUILD_STEPS` names a file to write
//! every step to.

use super::*;
use crate::account::{Account, AccountPaths};
use sift_foundation::identity::AccountId;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Frames the log holds before the engine writes it back into the file, by its own default.
const CHECKPOINT_FRAMES: c_int = 1000;

/// The parts of one step, in the order they happen.
const PARTS: [&str; 7] = [
    "copy",
    "order",
    "swap",
    "flush",
    "commit",
    "checkpoint",
    "discard",
];
const COPY: usize = 0;
const ORDER: usize = 1;
const SWAP: usize = 2;
/// The engine writing the step's entries into the index, and merging it, before the commit.
const FLUSH: usize = 3;
const COMMIT: usize = 4;
const CHECKPOINT: usize = 5;
/// Pages deleted from an index: merged segments, or an index being discarded. Inside the others.
const DISCARD: usize = 6;

/// What the engine reports as a step runs: each statement's start and end, the commit's own
/// start, and how many frames the log holds after it.
#[derive(Default)]
struct Watch {
    began: HashMap<usize, (Option<usize>, Instant)>,
    parts: [Duration; PARTS.len()],
    committing: Option<Instant>,
    frames: c_int,
}

/// The part of a step a statement belongs to, by its text.
fn part(sql: &str) -> Option<usize> {
    let sql = sql.trim_start();
    if sql.starts_with("INSERT INTO message_text_next (rowid") {
        Some(COPY)
    } else if sql.starts_with("INSERT OR IGNORE INTO message_text_order") {
        Some(ORDER)
    } else if sql.starts_with("DROP TABLE message_text") || sql.starts_with("ALTER TABLE message") {
        // The engine's own statements beneath these name its tables in quotes.
        Some(SWAP)
    } else if sql.starts_with("COMMIT") {
        Some(COMMIT)
    } else if sql.starts_with("DELETE FROM") && (sql.contains("_data") || sql.contains("_old_")) {
        Some(DISCARD)
    } else {
        None
    }
}

unsafe extern "C" fn traced(
    event: std::ffi::c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _detail: *mut c_void,
) -> c_int {
    // SAFETY: the context is the `Watch` the measurement holds for as long as the hooks are set,
    // and the engine calls this on the connection's one thread.
    let watch = unsafe { &mut *context.cast::<Watch>() };
    let key = statement as usize;
    if event == ffi::SQLITE_TRACE_STMT as std::ffi::c_uint {
        // SAFETY: the engine passes the statement it is running, and its text outlives the call.
        let sql = unsafe {
            let text = ffi::sqlite3_sql(statement.cast::<ffi::sqlite3_stmt>());
            std::ffi::CStr::from_ptr(text).to_string_lossy()
        };
        // A trigger's own statements report under the statement that fired it.
        watch
            .began
            .entry(key)
            .or_insert_with(|| (part(&sql), Instant::now()));
    } else if let Some((part, began)) = watch.began.remove(&key) {
        match part {
            Some(COMMIT) => {
                let committing = watch.committing.take().unwrap_or(began);
                watch.parts[FLUSH] += committing - began;
                watch.parts[COMMIT] += committing.elapsed();
            }
            Some(part) => watch.parts[part] += began.elapsed(),
            None => {}
        }
    }
    0
}

unsafe extern "C" fn committing(context: *mut c_void) -> c_int {
    // SAFETY: as `traced`.
    unsafe { (*context.cast::<Watch>()).committing = Some(Instant::now()) };
    0
}

unsafe extern "C" fn logged(
    context: *mut c_void,
    _db: *mut ffi::sqlite3,
    _name: *const c_char,
    frames: c_int,
) -> c_int {
    // SAFETY: as `traced`.
    unsafe { (*context.cast::<Watch>()).frames = frames };
    ffi::SQLITE_OK
}

/// Report to `watch` from here on. Setting the log's hook takes the place of the engine's own
/// checkpoint, which is a hook too, so the measurement makes each one where the engine would.
fn watch(conn: &Connection, watch: *mut Watch) {
    // SAFETY: the connection is live, and the caller keeps `watch` for as long as it is.
    unsafe {
        let mask = (ffi::SQLITE_TRACE_STMT | ffi::SQLITE_TRACE_PROFILE) as std::ffi::c_uint;
        ffi::sqlite3_trace_v2(conn.handle(), mask, Some(traced), watch.cast());
        ffi::sqlite3_commit_hook(conn.handle(), Some(committing), watch.cast());
        ffi::sqlite3_wal_hook(conn.handle(), Some(logged), watch.cast());
    }
}

/// `words` pseudo-random words from a fixed syllable set, some with diacritics, from `seed`.
fn prose(seed: &mut u64, words: usize) -> String {
    const SYLLABLES: [&str; 16] = [
        "ka", "ré", "mon", "tal", "si", "fo", "lün", "dra", "pe", "quo", "ves", "ña", "bri", "tor",
        "el", "gu",
    ];
    let mut out = String::new();
    for _ in 0..words {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let mut bits = *seed >> 33;
        for _ in 0..=(bits % 3) {
            bits >>= 4;
            out.push_str(SYLLABLES[(bits % 16) as usize]);
        }
        out.push(' ');
    }
    out
}

const ID: AccountId = AccountId::from_u128(1);
const KEY: [u8; 32] = [7; 32];

fn open(dir: &Path) -> Account {
    Account::open_sealed(&AccountPaths::under(dir, ID), ID, &KEY).expect("open")
}

/// The account an earlier build left: its index declared as the first build declared it, and no
/// received order kept. One message in `bodies` has its body indexed.
fn fill(dir: &Path, count: u128, bodies: u128) {
    let a = open(dir);
    a.store
        .execute_batch(
            "DROP TABLE message_text;
             CREATE VIRTUAL TABLE message_text USING fts5(
                 subject, sender, recipients, snippet, body, attachments, tokenize = 'sift'
             );",
        )
        .expect("declare");
    let mut seed = 1;
    for from in (0..count).step_by(500) {
        let tx = a.store.unchecked_transaction().expect("begin");
        for n in from..count.min(from + 500) {
            let id = n.to_be_bytes().to_vec();
            tx.prepare_cached(
                "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                                      sender, recipients, subject, snippet, provenance)
                 VALUES (?1, X'00', 1, ?4, 'alice@example.test', 'bob@example.test', ?2, ?3,
                         'Delivered')",
            )
            .expect("prepare")
            .execute(rusqlite::params![
                id,
                prose(&mut seed, 6),
                prose(&mut seed, 25),
                i64::try_from(n).expect("count")
            ])
            .expect("message");
            if n.is_multiple_of(bodies) {
                write_body(&tx, &id, &prose(&mut seed, 300), "").expect("body");
            }
        }
        tx.commit().expect("commit");
    }
    a.store
        .execute("DELETE FROM message_text_order", [])
        .expect("before the order");
    a.store
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
}

/// The directory of a run, whose files go with it.
struct Run(PathBuf);
impl Drop for Run {
    fn drop(&mut self) {
        let paths = AccountPaths::under(&self.0, ID);
        for file in [paths.store, paths.journal] {
            for suffix in ["", "-wal", "-shm"] {
                let mut name = file.clone().into_os_string();
                name.push(suffix);
                let _ = std::fs::remove_file(name);
            }
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Copy a file byte by byte and onto the disk. The system's own copy shares the original's blocks
/// until each is written, and the first checkpoint then waited half a second for that.
fn copy_out(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut out = std::fs::File::create(to)?;
    std::io::copy(&mut std::fs::File::open(from)?, &mut out)?;
    out.sync_all()
}

fn millis(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "a measurement: cargo test --release -p sift-store -- --ignored rebuild_cost --nocapture"]
fn rebuild_cost() {
    let asked = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|n| n.parse::<u128>().ok())
    };
    let count = asked("SIFT_REBUILD_MESSAGES").unwrap_or(100_000);
    let bodies = asked("SIFT_REBUILD_BODIES").unwrap_or(1).max(1);
    let root = std::env::var_os("SIFT_REBUILD_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let made = root.join(format!("rebuild-{count}-{bodies}"));
    if !AccountPaths::under(&made, ID).store.exists() {
        std::fs::create_dir_all(&made).expect("directory");
        fill(&made, count, bodies);
    }
    let run = Run(root.join(format!("rebuild-run-{}", std::process::id())));
    std::fs::create_dir_all(&run.0).expect("directory");
    let (from, to) = (
        AccountPaths::under(&made, ID),
        AccountPaths::under(&run.0, ID),
    );
    copy_out(&from.store, &to.store).expect("store");
    copy_out(&from.journal, &to.journal).expect("journal");

    let a = open(&run.0);
    let mut seen = Box::new(Watch::default());
    let seen: *mut Watch = &raw mut *seen;
    watch(&a.store, seen);
    let mut steps = Vec::new();
    let mut held = 0;
    let started = Instant::now();
    while owed(&a.store).expect("owed") {
        // SAFETY: nothing runs on the connection here, so no hook holds the watch.
        unsafe { *seen = Watch::default() };
        let step = Instant::now();
        rebuild_step(&a.store).expect("step");
        // SAFETY: as above.
        let (mut parts, frames) = unsafe { ((*seen).parts, (*seen).frames) };
        // The log begins again once a checkpoint has emptied it.
        let pages = if held >= CHECKPOINT_FRAMES {
            frames
        } else {
            frames - held
        };
        held = frames;
        if frames >= CHECKPOINT_FRAMES {
            let checkpoint = Instant::now();
            a.store
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
                .expect("checkpoint");
            parts[CHECKPOINT] = checkpoint.elapsed();
        }
        steps.push(Step {
            whole: step.elapsed(),
            parts,
            pages,
        });
    }
    let took = started.elapsed();
    println!("rebuild of {count} messages, one body in {bodies} indexed: {took:?}");
    report(&steps);
    drop(a);
}

/// One step: how long it held the store, how long each part of it took, and how many pages it
/// wrote to the log, which no other work on the machine changes.
struct Step {
    whole: Duration,
    parts: [Duration; PARTS.len()],
    pages: c_int,
}

/// How the steps are spread, and each part's longest and its share.
fn report(steps: &[Step]) {
    if let Some(file) = std::env::var_os("SIFT_REBUILD_STEPS") {
        let mut out = format!("step,pages,whole,{}\n", PARTS.join(","));
        for (n, step) in steps.iter().enumerate() {
            let _ = write!(out, "{n},{},{:.2}", step.pages, millis(step.whole));
            for part in &step.parts {
                let _ = write!(out, ",{:.2}", millis(*part));
            }
            out.push('\n');
        }
        std::fs::write(file, out).expect("steps");
    }
    let (copying, others): (Vec<&Step>, Vec<&Step>) = steps
        .iter()
        .partition(|step| step.parts[COPY] > Duration::from_micros(100));
    for (name, steps) in [("copying", copying), ("swapping or discarding", others)] {
        let mut whole: Vec<Duration> = steps.iter().map(|s| s.whole).collect();
        whole.sort_unstable();
        let at = |of: usize| whole.get(whole.len().saturating_sub(1) * of / 100);
        let at = |of: usize| at(of).copied().map_or(0.0, millis);
        println!(
            "{} steps {name}: median {:.1} ms, p99 {:.1} ms, longest {:.1} ms, most pages {}",
            steps.len(),
            at(50),
            at(99),
            at(100),
            steps.iter().map(|s| s.pages).max().unwrap_or(0)
        );
    }
    for (n, name) in PARTS.iter().enumerate() {
        let sum: Duration = steps.iter().map(|s| s.parts[n]).sum();
        let longest = steps.iter().map(|s| s.parts[n]).max().unwrap_or_default();
        println!(
            "  {name:<10} longest {:>8.1} ms, altogether {:>8.1} ms",
            millis(longest),
            millis(sum)
        );
    }
}
