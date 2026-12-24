//! The schema, and D-32's forward-only migrations.
//!
//! # Two files per account (D-74)
//!
//! An account is a **store** that may be discarded and a **journal** that may not.
//!
//! D-57 forces this: backup exclusion is a property of a *file*, and with the mutation
//! queue inside the account database there was no way to exclude the cache from backup
//! without excluding the queue with it. A file is the unit of discarding as well as the
//! unit of backup.
//!
//! The relationship between them is an **ordering, not an atomicity** requirement, and the
//! order is normative: **journal first, store second**. A crash between the two leaves an
//! intent enqueued whose optimistic effect was never applied — invisible and
//! self-correcting, because the overlay is derived from the queue. The reverse order would
//! lose a mutation the user watched succeed, which is why the order is stated rather than
//! left to whoever writes the code.
//!
//! **Both files version and migrate together, and a build MUST refuse to open an account
//! whose two halves disagree about their version.** The one disagreement the migration order
//! itself produces — a journal one version ahead of its store, because the store's half of a
//! step failed or never ran — is an interrupted migration, and the open finishes it rather than
//! refusing; see [`admit_pair`].
//!
//! # Forward-only (D-32)
//!
//! A schema version is stamped in each file, migrations are ordered and forward-only, and a
//! database newer than the running binary is **refused rather than guessed at**. The named
//! cost is real: a downgrade after a migration discards writes the user watched succeed,
//! and the exposure is uneven by channel — the App Store offers no downgrade, Homebrew Cask
//! and Flatpak both do.
//!
//! The recovery path carries an obligation that is easy to skip: **removal-and-resync after
//! a refused open MUST drain or export the queue before it destroys the database, and MUST
//! NOT do neither silently.** A queued mutation is the one thing a resync cannot restore.

use rusqlite::{Connection, Result as SqlResult};

/// The schema version this build writes.
///
/// Version 2 is [`STORE_MIGRATION_V2`]: the two lookups ingest makes per message, indexed.
/// Version 3 is [`STORE_MIGRATION_V3`]: D-80's full-text index.
/// Version 4 is [`STORE_MIGRATION_V4`]: D-44's held departures, indexed.
/// Version 5 is [`STORE_MIGRATION_V5`]: NFR-14's body cache.
/// Version 6 is [`STORE_MIGRATION_V6`]: attachment presence owed to mail already held.
/// Version 7 is [`STORE_MIGRATION_V7`]: the reading of text the full-text index was built with.
/// Version 8 is [`STORE_MIGRATION_V8`]: each folder's parent, and whether it is a standard one.
/// Version 9 is [`JOURNAL_MIGRATION_V9`]: the `Issued` rows no earlier build settled, dropped.
pub const CURRENT_VERSION: u32 = 9;

/// The oldest version this build can migrate forward from — D-62's migration floor.
///
/// Advancing it is an amendment to `docs/build/packaging.md`, exactly as moving a
/// requirement between phases amends the roadmap, and it **must never be advanced past a
/// build that is still plausibly installed**.
pub const MIGRATION_FLOOR: u32 = 1;

/// What can go wrong opening an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// The file was written by a newer build. **Refused, never guessed at.**
    ///
    /// The user's recovery is removal and resync — and the queue must be drained or
    /// exported first.
    TooNew { found: u32, understood: u32 },
    /// Older than D-62's floor. The migration chain that would have carried it forward has
    /// been pruned.
    BelowFloor { found: u32, floor: u32 },
    /// The store and the journal disagree. D-74: the account does not open.
    HalvesDisagree { store: u32, journal: u32 },
}

impl core::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooNew { found, understood } => {
                write!(f, "schema version {found} is newer than {understood}")
            }
            Self::BelowFloor { found, floor } => {
                write!(
                    f,
                    "schema version {found} is below the migration floor {floor}"
                )
            }
            Self::HalvesDisagree { store, journal } => {
                write!(
                    f,
                    "store is version {store} and journal is version {journal}"
                )
            }
        }
    }
}

impl std::error::Error for SchemaError {}

/// Decide what to do with a file at `found`.
pub fn admit(found: u32) -> Result<Migration, SchemaError> {
    if found > CURRENT_VERSION {
        return Err(SchemaError::TooNew {
            found,
            understood: CURRENT_VERSION,
        });
    }
    if found != 0 && found < MIGRATION_FLOOR {
        return Err(SchemaError::BelowFloor {
            found,
            floor: MIGRATION_FLOOR,
        });
    }
    Ok(if found == CURRENT_VERSION {
        Migration::None
    } else {
        Migration::Forward { from: found }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Migration {
    None,
    Forward { from: u32 },
}

/// The two halves must agree before either is used.
///
/// With **one** exception, which [`migrate`]'s own order produces: a journal exactly one version
/// ahead of its store is a migration interrupted between its two halves — the journal's step
/// committed, the store's did not (a crash, a full disk, an I/O error). That state is resumed
/// rather than refused, because refusing it would make an ordinary failure during an upgrade
/// cost the account a removal and resync, which D-32 forbids. The resumed migration runs the
/// store's half of the step the journal already took, and carries both on from there.
///
/// Every other disagreement is refused, as D-74 requires: a store ahead of its journal, a gap of
/// more than one version, or a half at zero beside one that is not. None of them is a state
/// [`migrate`] can leave.
pub fn admit_pair(store: u32, journal: u32) -> Result<Migration, SchemaError> {
    if store == journal {
        return admit(store);
    }
    if store != 0 && store.checked_add(1) == Some(journal) {
        // Both halves must be versions this build understands: a journal from a newer build
        // is refused as too new, not resumed.
        admit(journal)?;
        return admit(store);
    }
    Err(SchemaError::HalvesDisagree { store, journal })
}

/// The store's schema — everything that may be discarded and refetched.
///
/// The entity list is `docs/storage/data-model.md`'s. Two absences are decisions rather
/// than omissions: **credentials are not here and MUST NOT be** (NFR-23 puts them only in
/// the OS credential store), and **contacts are not here** because D-41 resolves display
/// names from the platform store on demand and keeps nothing — a contact entity would be a
/// second sync domain that scope excludes.
///
/// The **mutation queue and its overlays are not here either**: they are the journal, per
/// D-74.
pub const STORE_SCHEMA_V1: &str = r"
CREATE TABLE account (
    -- One row. The file *is* the account.
    id                  BLOB PRIMARY KEY NOT NULL,
    ordinal             INTEGER NOT NULL,      -- D-78's per-installation slot
    display_name        TEXT NOT NULL,
    capabilities        BLOB NOT NULL          -- the declared set, serialised
) STRICT;

CREATE TABLE folder (
    -- D-83: local identity is the key; the remote identifier is an attribute.
    id                  INTEGER PRIMARY KEY,
    remote_id           TEXT,
    -- FR-5: semantic, never a display name. 'a locale table is a bug'.
    special_use         TEXT,
    display_name        TEXT NOT NULL,
    -- D-83: a folder that vanishes is retired, not deleted. Its messages stop being
    -- present *in it* and are still reachable through search and threads.
    retired             INTEGER NOT NULL DEFAULT 0,
    -- FR-43: the watched set, per account, user-selectable and persisted.
    watched             INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE UNIQUE INDEX folder_remote ON folder(remote_id) WHERE remote_id IS NOT NULL;

CREATE TABLE folder_sync_state (
    folder_id           INTEGER PRIMARY KEY REFERENCES folder(id) ON DELETE CASCADE,
    -- D-82's six states.
    state               TEXT NOT NULL,
    -- Held per folder, never per account: one folder's validity change MUST NOT
    -- invalidate the account.
    cursor              BLOB,
    validity            TEXT,
    last_success_millis INTEGER,
    -- Surfaced under NFR-29 rather than hidden.
    degraded_reason     TEXT,
    -- D-53's resumable backfill position.
    backfill_position   BLOB
) STRICT;

CREATE TABLE thread (
    -- D-103: local identity assigned at creation. Threads merge with the older identity
    -- surviving, and never split.
    id                  BLOB PRIMARY KEY NOT NULL,
    remote_thread_id    TEXT,
    normalized_subject  TEXT,
    -- D-102: these describe the messages still held, not the messages that ever existed.
    last_activity_millis INTEGER NOT NULL,
    message_count       INTEGER NOT NULL
) STRICT;

CREATE TABLE message (
    -- D-78. Fixed width, time-ordered, installation-unique, never reused.
    id                  BLOB PRIMARY KEY NOT NULL,
    remote_id           TEXT,
    internet_message_id TEXT,
    -- D-44: corroborates a join the scope already proposed. Never keys one.
    fallback_digest     BLOB NOT NULL,
    -- D-104: a comparison across rule versions counts as NO corroboration.
    digest_rule_version INTEGER NOT NULL,
    thread_id           BLOB REFERENCES thread(id),
    -- D-55: the server's received time is the authoritative sort key.
    received_at_millis  INTEGER NOT NULL,
    -- The sender's Date header. Displayed only, never ordered on.
    origination_millis  INTEGER,
    sender              TEXT NOT NULL,
    recipients          TEXT NOT NULL,
    subject             TEXT,
    -- L-16, truncated rather than rejected; present only where the account declares a
    -- snippet source.
    snippet             TEXT,
    -- The *base* state of D-51. The pending overlay lives with the queue, not here.
    flags               INTEGER NOT NULL DEFAULT 0,
    has_attachments     INTEGER NOT NULL DEFAULT 0,
    size_bytes          INTEGER,
    mime_structure      BLOB,
    -- Null when the body is not cached. An FR-12 'not cached' state, distinct from
    -- 'not available'.
    body_blob           BLOB,
    -- FR-23 needs this three phases after it must first be recorded, and it cannot be
    -- reconstructed without a resync NFR-18 forbids.
    provenance          TEXT NOT NULL
) STRICT;

-- D-55's comparator, as an index: received time, tiebroken on local identity. The SAME
-- comparator must serve this query and the in-memory unified-inbox merge.
CREATE INDEX message_order ON message(received_at_millis DESC, id DESC);
CREATE INDEX message_thread ON message(thread_id);
-- D-44 narrows candidates with this; it never keys a join.
CREATE INDEX message_internet_id ON message(internet_message_id)
    WHERE internet_message_id IS NOT NULL;

-- Location is an axis (D-12). A message may be in one folder or several depending on the
-- account's declared cardinality, so this is a relation rather than a column.
CREATE TABLE message_location (
    message_id          BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
    folder_id           INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
    PRIMARY KEY (message_id, folder_id)
) STRICT;

CREATE INDEX message_location_folder ON message_location(folder_id);

-- Tags are the other axis, present only where the account declares tag support.
CREATE TABLE tag (
    id                  INTEGER PRIMARY KEY,
    name                TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE message_tag (
    message_id          BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
    tag_id              INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    PRIMARY KEY (message_id, tag_id)
) STRICT;

-- FR-28: message authentication runs at ingest and its results are stored on the message,
-- feeding D-11's synthetic origin and the FR-33 debug view.
CREATE TABLE authentication_result (
    message_id          BLOB PRIMARY KEY REFERENCES message(id) ON DELETE CASCADE,
    signing_domain      TEXT,
    sender_policy_pass  INTEGER,
    alignment_pass      INTEGER
) STRICT;

-- The account's claim on a shared blob. Refcounts live in the shared index, not here.
CREATE TABLE blob_reference (
    content_address     BLOB NOT NULL,
    role                TEXT NOT NULL,
    message_id          BLOB REFERENCES message(id) ON DELETE CASCADE,
    PRIMARY KEY (content_address, role, message_id)
) STRICT;

-- D-101's account-scoped settings. Erased by FR-4 as part of the database.
CREATE TABLE account_policy (
    key                 TEXT PRIMARY KEY NOT NULL,
    value               TEXT NOT NULL
) STRICT;

-- The per-sender remote-content allowlist is SECURITY STATE, not a preference: write
-- access to it is write access to Sift's egress policy. It is keyed on the attested
-- synthetic origin and NEVER on a displayed sender.
CREATE TABLE sender_allowlist (
    attested_origin     TEXT PRIMARY KEY NOT NULL,
    allowed_at_millis   INTEGER NOT NULL
) STRICT;

CREATE TABLE sender_dark_mode (
    attested_origin     TEXT PRIMARY KEY NOT NULL,
    transform           INTEGER NOT NULL
) STRICT;
";

/// The journal's schema — the queue and its overlays. **Not discardable, and the only half
/// D-57 leaves in the backup.**
pub const JOURNAL_SCHEMA_V1: &str = r"
CREATE TABLE intent (
    -- Client-assigned, and the value sent as an idempotency key where a provider accepts
    -- one.
    id                  BLOB PRIMARY KEY NOT NULL,
    -- D-85's undo group: what a compensation acts over, assigned at the gesture.
    undo_group          BLOB,
    message_id          BLOB NOT NULL,
    -- FR-13's closed set, serialised. The discriminant only: NFR-48's quarantine keys on
    -- whether *this* build recognises the operation, and a name that carried its parameters
    -- would make an unrecognised parameter look like an unrecognised operation.
    operation           TEXT NOT NULL,
    -- What the gesture supplied and the register did not: a destination folder for a move,
    -- a name for a tag.
    --
    -- **Not optional decoration.** A move with no destination is not a move, and the first
    -- version of this table had no such column — so an intent read back from the journal
    -- would have been a `move-to` with nowhere to go. That is silent loss of a gesture the
    -- user watched succeed, which is the exact failure the journal exists to prevent.
    parameter           TEXT,
    -- NFR-48: serialised intents carry their own version, so a build that does not
    -- recognise one QUARANTINES it rather than dropping or guessing at it.
    intent_version      INTEGER NOT NULL,
    -- D-85's six states.
    state               TEXT NOT NULL,
    attempt_count       INTEGER NOT NULL DEFAULT 0,
    created_millis      INTEGER NOT NULL,
    -- Intents against ONE message apply in the order they were issued. Always, including
    -- through batching and retry.
    per_message_seq     INTEGER NOT NULL,
    expires_millis      INTEGER NOT NULL
) STRICT;

CREATE INDEX intent_message ON intent(message_id, per_message_seq);
CREATE INDEX intent_state ON intent(state);

-- D-51's pending overlay. Written here so it survives termination; read from memory on the
-- message path, and rebuilt at startup.
CREATE TABLE overlay (
    intent_id           BLOB PRIMARY KEY REFERENCES intent(id) ON DELETE CASCADE,
    message_id          BLOB NOT NULL,
    -- What the intent contributes over the base state the delta writes.
    delta               TEXT NOT NULL
) STRICT;

CREATE INDEX overlay_message ON overlay(message_id);
";

/// Version 2 of the store: the lookups ingest makes **once per message**, indexed.
///
/// Sync resolves every change in a delta page by provider identifier — is this message held,
/// which local identity is it — and every threaded envelope by the provider's conversation
/// identifier. Version 1 indexed neither, so each lookup scanned the whole table beneath the
/// page-decryption layer, and a first sync cost the square of the mailbox: a backfill of ten
/// thousand messages took minutes and one of the reference environment's 50,000-message inbox
/// did not finish. The scale corpus found it, by being written through that path.
///
/// Partial, because a message recorded as present before its envelope arrived may have no
/// conversation identifier, and these indexes serve only lookups by value. The one lookup by a
/// message's *absent* provider identifier is version 4's ([`STORE_MIGRATION_V4`]). **Not
/// unique**: that would be a claim about provider identifiers this layer has no standing to
/// make, and a violation would turn a delta page into a refused transaction.
pub const STORE_MIGRATION_V2: &str = r"
CREATE INDEX message_remote ON message(remote_id) WHERE remote_id IS NOT NULL;
CREATE INDEX thread_remote ON thread(remote_thread_id) WHERE remote_thread_id IS NOT NULL;
";

/// Version 3 of the store: D-80's full-text index, one per account (D-6).
///
/// **Content-storing** (D-80): the table holds its own copy of the text it indexes, because
/// after a body is evicted for space the index is the only copy of that text on the machine,
/// and an index pointing at content that no longer exists could never be rebuilt.
///
/// **Kept by triggers on the message row**, so an index entry is created, rewritten and
/// destroyed in the same transaction as the row it describes, by whichever path writes that
/// row. That is D-5's no-drift argument made mechanical rather than a rule each writer has to
/// remember, and NFR-52's "an envelope and its index entry evicted together as one unit": a
/// deleted message cannot leave its text behind. Envelope fields enter at ingest (D-81); body
/// text and attachment filenames are written at first fetch, and survive an envelope update
/// because the update trigger rewrites the envelope columns only.
///
/// The index is keyed through `message_text_key` rather than on the message table's implicit
/// row number, which a vacuum may renumber: a renumbered key would silently attach one
/// message's text to another.
///
/// Existing mail is indexed by the migration itself, from the envelope columns it already
/// holds. Bodies were never retained, so they enter as they are next opened — which is D-81's
/// rule for every body anyway.
pub const STORE_MIGRATION_V3: &str = r"
CREATE VIRTUAL TABLE message_text USING fts5(
    subject, sender, recipients, snippet, body, attachments,
    tokenize = 'sift'
);

CREATE TABLE message_text_key (
    docid               INTEGER PRIMARY KEY,
    message_id          BLOB NOT NULL UNIQUE
) STRICT;

INSERT INTO message_text_key (message_id) SELECT id FROM message;
INSERT INTO message_text (rowid, subject, sender, recipients, snippet)
    SELECT k.docid, m.subject, m.sender, m.recipients, m.snippet
    FROM message_text_key k JOIN message m ON m.id = k.message_id;

CREATE TRIGGER message_text_insert AFTER INSERT ON message BEGIN
    INSERT INTO message_text_key (message_id) VALUES (new.id);
    INSERT INTO message_text (rowid, subject, sender, recipients, snippet)
        VALUES ((SELECT docid FROM message_text_key WHERE message_id = new.id),
                new.subject, new.sender, new.recipients, new.snippet);
END;

CREATE TRIGGER message_text_envelope
    AFTER UPDATE OF subject, sender, recipients, snippet ON message
    WHEN old.subject IS NOT new.subject OR old.sender IS NOT new.sender
      OR old.recipients IS NOT new.recipients OR old.snippet IS NOT new.snippet
BEGIN
    UPDATE message_text
        SET subject = new.subject, sender = new.sender,
            recipients = new.recipients, snippet = new.snippet
        WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = new.id);
END;

CREATE TRIGGER message_text_delete AFTER DELETE ON message BEGIN
    DELETE FROM message_text
        WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = old.id);
    DELETE FROM message_text_key WHERE message_id = old.id;
END;
";

/// Version 4 of the store: D-44's held departures, found without a scan.
///
/// On an account whose provider identifiers do not survive a move, sync holds a message that
/// left its last folder rather than deleting it, until the round that may rejoin it to its
/// arrival settles. A held departure is the row whose provider identifier was cleared (the
/// provider reissued it), and every settle looks for those rows — once per sync round, beneath
/// the page-decryption layer. [`STORE_MIGRATION_V2`]'s index cannot serve that lookup, because
/// it holds only rows that *have* an identifier, so without this one every round of such an
/// account read the whole message table to find what is almost always nothing.
///
/// Partial on the absence itself, so it holds only the held rows: empty outside a round that
/// saw a move, and costing nothing on the ordinary write path.
pub const STORE_MIGRATION_V4: &str = r"
CREATE INDEX message_held ON message(remote_id) WHERE remote_id IS NULL;
";

/// Version 5 of the store: NFR-14's body cache, one row per message whose body was fetched.
///
/// **Its own table rather than the message row's `mime_structure` and `body_blob` columns**,
/// which version 1 declared and nothing ever wrote. A body is kilobytes to megabytes, and a
/// value that large in the message row spills to overflow pages that every list read whose
/// columns sit after it would walk — the envelope table is what NFR-1's scrolling reads, and
/// it should not pay for bodies it is not showing. Here the bodies are read only on open and
/// on eviction, and the two unwritten columns stay null, as FR-12's "not cached" already reads.
///
/// Inlined in the account database rather than written to D-77's content-addressed files:
/// a body part is bounded by L-1, which is the "small parts inlined" case the blob store's
/// own description makes, and the database is already sealed page by page under D-76, so a
/// body at rest is encrypted exactly as the envelope beside it is.
///
/// - `structure` is the provider's description of the parts, and `parts` the bytes of the
///   parts the open fetched — never an attachment, which is fetched only when asked for.
/// - `bytes` is what the entry costs against NFR-14's budget, recorded so the live size and
///   an eviction pass read one column rather than every body.
/// - `opened_millis` is wall-clock, the clock NFR-14's ninety days is measured on.
/// - `retired` is D-102's mark: the message is held only in Archive or Trash, or in no folder,
///   and is evicted before anything least-recently-used.
///
/// Cascades with its message, so an envelope evicted under NFR-52 takes its body with it.
pub const STORE_MIGRATION_V5: &str = r"
CREATE TABLE body_cache (
    message_id          BLOB PRIMARY KEY NOT NULL REFERENCES message(id) ON DELETE CASCADE,
    structure           BLOB NOT NULL,
    parts               BLOB NOT NULL,
    bytes               INTEGER NOT NULL,
    stored_millis       INTEGER NOT NULL,
    opened_millis       INTEGER NOT NULL,
    retired             INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX body_cache_eviction ON body_cache(retired DESC, opened_millis);
";

/// Version 6 of the store: FR-20's `has:attachment`, owed to the mail an account already held
/// when it began recording attachment presence at ingest (#288).
///
/// An account that starts recording presence with its envelopes — a build that learned to ask,
/// or a provider that began to say — holds messages whose `has_attachments` is the column's
/// default rather than anything the server said, and sync never asks for a held envelope
/// again. Until those are asked for, the account's ingest does not cover its mailbox, and a
/// search must keep saying so rather than treating the default as an answer.
///
/// `attachment_backfill` is that debt. Null owes nothing. Otherwise it is the D-78 identity of
/// the last message whose presence was asked for again — empty before the first — so a pass
/// cut short by a failure or a quit resumes after it, in the time order identities already
/// sort in, rather than starting over.
pub const STORE_MIGRATION_V6: &str = r"
ALTER TABLE account ADD COLUMN attachment_backfill BLOB;
";

/// Version 7 of the store: which reading of text wrote [`STORE_MIGRATION_V3`]'s index (D-80,
/// D-81).
///
/// The engine keeps the tokens a document produced when it was written and reads every query
/// with the tokenizer that is running, so an index written by one reading and asked by another
/// misses matches without an error anywhere. `text_index` holds the
/// [`sift_index::ingest::TOKENIZER_VERSION`] the index's entries were produced by, in one row,
/// and an open that finds it behind the running build owes a rebuild from the index's own stored
/// text — [`crate::text`] says how.
///
/// Every index that existed before this step was written by version 1, the only reading there
/// has been, so the step records 1 rather than whatever the running build reads: a later build
/// carrying a store from before this step forward then sees the difference and rebuilds.
pub const STORE_MIGRATION_V7: &str = r"
CREATE TABLE text_index (
    id                  INTEGER PRIMARY KEY CHECK (id = 0),
    tokenizer_version   INTEGER NOT NULL
) STRICT;

INSERT INTO text_index (id, tokenizer_version) VALUES (0, 1);
";

/// Version 8 of the store: the folder tree (FR-5, #285).
///
/// `parent_id` is the local identity (D-83) of the folder this one is nested beneath, as the
/// provider nests them, or null at the top. It is a local identity rather than the provider's
/// own so the tree survives a provider renaming its identifiers the way every other folder
/// reference here does, and a parent that is deleted leaves its children at the top rather
/// than deleting them.
///
/// `system` is whether the provider declares the folder one of its own standard mailboxes. A
/// folder with a special use is one by definition, so the step marks those; the rest, and every
/// parent, arrive with the next folder discovery, which runs at the start of every sync round.
///
/// `message_unread` indexes the messages not yet read, so each folder's unread count is a walk
/// of the mail that is unread rather than of all of it: a large mailbox is mostly read, and the
/// counts are asked for every time a sidebar redraws. The query that counts must spell the
/// index's condition exactly as it is written here for the planner to use it.
pub const STORE_MIGRATION_V8: &str = r"
ALTER TABLE folder ADD COLUMN parent_id INTEGER REFERENCES folder(id) ON DELETE SET NULL;
ALTER TABLE folder ADD COLUMN system INTEGER NOT NULL DEFAULT 0;

UPDATE folder SET system = 1 WHERE special_use IS NOT NULL AND special_use <> '';

CREATE INDEX message_unread ON message(id) WHERE (flags & 1) = 0;
";

/// Version 9 of the journal: the intents an earlier build left `Issued` however they ended.
///
/// No build before this one wrote a settle back, so the journal held every write ever issued
/// as `Issued`, and D-85's restart rule would reconcile each — sending every write the user
/// ever made once more, over whatever changed at the server since (#335). Almost all of them
/// were applied long ago; the one that may not have been is a crash's, milliseconds wide.
/// Dropping them costs at most that one; keeping them costs a replay of the account's history.
pub const JOURNAL_MIGRATION_V9: &str = r"
DELETE FROM intent WHERE state = 'Issued';
";

/// The columns D-44's settle reads for a held row, in this order: id, thread id, the thread's
/// remote conversation identifier, `Message-ID`, fallback digest, digest rule version.
macro_rules! held_select {
    () => {
        "SELECT m.id, m.thread_id, t.remote_thread_id, m.internet_message_id,
                m.fallback_digest, m.digest_rule_version
         FROM message m LEFT JOIN thread t ON t.id = m.thread_id"
    };
}

/// [`HELD_DEPARTURES`]'s columns with no filter, for a caller that narrows to one row.
pub const HELD_SELECT: &str = held_select!();

/// Every held departure: a message whose provider identifier was cleared and that is in no
/// folder. This is the statement sync's settle runs, once per round of an account whose
/// identifiers do not survive a move, and it is planned through [`STORE_MIGRATION_V4`]'s
/// `message_held` index — a test in this crate pins that it never scans the message table.
pub const HELD_DEPARTURES: &str = concat!(
    held_select!(),
    " WHERE m.remote_id IS NULL
       AND NOT EXISTS (SELECT 1 FROM message_location l WHERE l.message_id = m.id)"
);

/// Apply a schema to a fresh connection.
pub fn create(conn: &Connection, sql: &str, version: u32) -> SqlResult<()> {
    conn.execute_batch(sql)?;
    conn.pragma_update(None, "user_version", version)?;
    Ok(())
}

/// What one version adds to each half, in D-74's order: `(journal, store)`.
const fn step(version: u32) -> (&'static str, &'static str) {
    match version {
        2 => ("", STORE_MIGRATION_V2),
        3 => ("", STORE_MIGRATION_V3),
        4 => ("", STORE_MIGRATION_V4),
        5 => ("", STORE_MIGRATION_V5),
        6 => ("", STORE_MIGRATION_V6),
        7 => ("", STORE_MIGRATION_V7),
        8 => ("", STORE_MIGRATION_V8),
        9 => (JOURNAL_MIGRATION_V9, ""),
        _ => ("", ""),
    }
}

/// Carry both halves forward from `from` to [`CURRENT_VERSION`], one version at a time.
///
/// Each version is one transaction per half, and the half's version is stamped **inside** that
/// transaction, so a half is never left with a version its contents do not match. **Journal
/// first, store second** — D-74's order for everything written to the pair.
///
/// A failure or crash between the two leaves the journal exactly one version ahead of the
/// store. [`admit_pair`] admits that one state, and this resumes it: a half already stamped at a
/// version skips that version's step, so the store takes the step the journal already took and
/// both carry on together. Nothing runs twice, and no ordinary failure during an upgrade leaves
/// an account that only removal and resync can recover (D-32).
///
/// A fresh account runs this too, from version 1, so there is one path to the current schema
/// rather than a creation script and a migration chain that could drift apart.
///
/// # Errors
/// The engine refused a statement. The half that failed is left at the version it had, and the
/// next open resumes from there.
pub fn migrate(store: &Connection, journal: &Connection, from: u32) -> SqlResult<()> {
    migrate_to(store, journal, from, CURRENT_VERSION)
}

/// [`migrate`], stopping at `to` — which is how a test builds an account exactly as an older
/// build left it.
pub(crate) fn migrate_to(
    store: &Connection,
    journal: &Connection,
    from: u32,
    to: u32,
) -> SqlResult<()> {
    for version in from.saturating_add(1)..=to.min(CURRENT_VERSION) {
        let (journal_sql, store_sql) = step(version);
        for (conn, sql) in [(journal, journal_sql), (store, store_sql)] {
            if version_of(conn)? >= version {
                // This half took the step before an interruption; the other has yet to.
                continue;
            }
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
        }
    }
    Ok(())
}

/// The version stamped in a file. `0` means "fresh".
pub fn version_of(conn: &Connection) -> SqlResult<u32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map(|v| u32::try_from(v).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_store_is_refused_rather_than_guessed_at() {
        // D-32: "a refusal to open a database newer than the running binary understands."
        // Guessing would discard writes the user watched succeed.
        assert_eq!(
            admit(CURRENT_VERSION + 1),
            Err(SchemaError::TooNew {
                found: CURRENT_VERSION + 1,
                understood: CURRENT_VERSION
            })
        );
    }

    #[test]
    fn a_store_below_the_floor_is_refused() {
        // D-62's floor. Pruning too early strands users the project never knew it had,
        // which is why advancing it is an amendment rather than a deletion.
        let below = MIGRATION_FLOOR.saturating_sub(1);
        if below > 0 {
            assert!(matches!(admit(below), Err(SchemaError::BelowFloor { .. })));
        }
    }

    #[test]
    fn halves_that_disagree_do_not_open() {
        // D-74: "a build MUST refuse to open an account whose two halves disagree about
        // their version." A store migrated without its journal is an account whose overlay
        // no longer describes its base.
        assert_eq!(
            admit_pair(1, 0),
            Err(SchemaError::HalvesDisagree {
                store: 1,
                journal: 0
            })
        );
    }

    #[test]
    fn a_journal_one_step_ahead_is_an_interrupted_migration_and_resumes() {
        // Journal first, store second: a store step that fails or never runs leaves exactly
        // this. Refusing it would cost the account a resync, which D-32 forbids.
        assert_eq!(admit_pair(1, 2), Ok(Migration::Forward { from: 1 }));
    }

    #[test]
    fn every_other_disagreement_is_still_refused() {
        // None of these is a state `migrate` can leave, so D-74's refusal stands for them.
        for (store, journal) in [(2, 1), (1, 3), (0, 1)] {
            assert_eq!(
                admit_pair(store, journal),
                Err(SchemaError::HalvesDisagree { store, journal }),
                "store {store} and journal {journal} opened"
            );
        }
        // A journal one ahead but from a newer build is too new, not resumable.
        assert!(matches!(
            admit_pair(CURRENT_VERSION, CURRENT_VERSION + 1),
            Err(SchemaError::TooNew { .. })
        ));
    }

    #[test]
    fn a_current_pair_needs_no_migration() {
        assert_eq!(
            admit_pair(CURRENT_VERSION, CURRENT_VERSION),
            Ok(Migration::None)
        );
    }

    /// A floor above what this build writes would refuse every store it creates. Checked at
    /// compile time, because it is a property of two constants rather than of a run.
    const _: () = assert!(MIGRATION_FLOOR <= CURRENT_VERSION);

    #[test]
    fn the_store_schema_holds_no_credentials_and_no_contacts() {
        // Two absences that are decisions rather than omissions. NFR-23 puts credentials
        // only in the OS credential store; D-41 resolves contact names on demand and keeps
        // nothing, because a contact entity would be a second sync domain scope excludes.
        let s = STORE_SCHEMA_V1.to_lowercase();
        for forbidden in ["token", "password", "credential", "refresh", "contact"] {
            assert!(
                !s.contains(forbidden),
                "the store schema mentions `{forbidden}`"
            );
        }
    }

    #[test]
    fn a_version_seven_folder_is_standard_by_its_special_use_and_at_the_top() {
        // #285: the step cannot know a parent or a role FR-5 does not name — the next discovery
        // writes those — but a folder with a special use is a standard one by definition.
        let store = Connection::open_in_memory().expect("store");
        let journal = Connection::open_in_memory().expect("journal");
        create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        crate::text::register(&store).expect("tokenizer");
        migrate_to(&store, &journal, 1, 7).expect("v7");
        store
            .execute_batch(
                "INSERT INTO folder (id, remote_id, special_use, display_name)
                 VALUES (1, 'a', 'Trash', 'Bin'), (2, 'b', NULL, 'Receipts'), (3, 'c', '', 'X');",
            )
            .expect("folders");
        migrate(&store, &journal, 7).expect("v8");
        let mut stmt = store
            .prepare("SELECT id, system, parent_id FROM folder ORDER BY id")
            .expect("columns");
        let rows: Vec<(i64, i64, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("read")
            .collect::<SqlResult<_>>()
            .expect("rows");
        assert_eq!(rows, [(1, 1, None), (2, 0, None), (3, 0, None)]);
    }

    #[test]
    fn the_queue_is_in_the_journal_and_not_in_the_store() {
        // D-74 exists so that D-57 can exclude the cache from backup without excluding the
        // queue with it. If the queue were in the store, that would be unimplementable.
        assert!(JOURNAL_SCHEMA_V1.contains("CREATE TABLE intent"));
        assert!(!STORE_SCHEMA_V1.contains("CREATE TABLE intent"));
        assert!(JOURNAL_SCHEMA_V1.contains("CREATE TABLE overlay"));
        assert!(!STORE_SCHEMA_V1.contains("CREATE TABLE overlay"));
    }
}
