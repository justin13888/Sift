//! NFR-26's scale corpus: the population every performance and resource target is measured
//! against.
//!
//! `docs/product/reference-environment.md` fixes its shape — about five accounts, 500,000
//! messages, 50,000 of them in an inbox — and makes synthetic generation acceptable. This crate
//! is that generation.
//!
//! # What it writes, and through what
//!
//! **An installation container the application opens at launch**, not loose database files.
//! NFR-1's cold start is defined as a launch "with the store already populated from the scale
//! corpus", so the corpus has to be where a launch looks: a sealed registry naming every
//! account, each account's two sealed files under a key from the credential store, exactly as
//! adding an account writes them.
//!
//! **Every message goes through sync's own ingest** — [`sift_sync::ingest::apply_page`], a page
//! of L-26's size at a time, each page and its cursor in one transaction. Rows written by a
//! generator's own statements would look like the product's and not be them: a different
//! normalization, a missing thread row, a cursor that was never advanced. Every figure measured
//! against such a store would describe that difference. When the last page of a folder lands,
//! its sync state is `Live`, which is the reference environment's idle: every account
//! synchronized and quiescent.
//!
//! # What it does not do
//!
//! [`generate`] writes no bodies. D-81 indexes body text at first fetch, and a corpus of
//! never-read mail is what a fresh first sync produces; the envelope is the unit L-20's budget
//! and NFR-5's population are both stated in. [`into_app`], NFR-5's benchmark corpus, opens a
//! stated share of it, because a search is typed against a mailbox somebody has been reading.
//! Content is deterministic from the seed; **local identities are not**, because D-78 makes
//! them Sift's own and time-ordered at ingest, and a generator that chose them would be testing
//! a store the product cannot produce.

mod content;
pub mod shape;

use rusqlite::params;
use sift_app::App;
use sift_app::container::{self, Container};
use sift_credentials::store::CredentialStore;
use sift_foundation::identity::{AccountId, AccountOrdinal, LocalId, LocalIdGenerator};
use sift_foundation::limits::L26_BACKFILL_PAGE;
use sift_index::ingest::Document;
use sift_provider::adapter::{
    Change, Cursor, Delta, Provenance, RemoteFolder, RemoteFolderId, RemoteMessageId, SpecialUse,
};
use sift_store::account::{Account, AccountPaths};
use std::path::Path;

pub use shape::{AccountPlan, FolderPlan, Shape, ShapeError};

/// The kind every corpus account is registered as.
///
/// A capability shape rather than a provider kind, so that a launch reconnects it to nothing:
/// the reference environment's idle excludes network events, and an account with no adapter
/// has none to make. It is the shape adding an account by shape records, so the application
/// restores its capability set the same way.
pub const KIND: &str = "rich";

/// What a run is asked to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub shape: Shape,
    /// Names the content. Two runs with one seed write the same mail.
    pub seed: u64,
    /// The newest a message may be. Fixed rather than read from the clock, so a seed names
    /// one corpus rather than one per day it is generated on.
    pub anchor_millis: u64,
}

impl Options {
    /// 2026-01-01T00:00:00Z.
    pub const DEFAULT_ANCHOR_MILLIS: u64 = 1_767_225_600_000;
    pub const DEFAULT_SEED: u64 = 22;

    #[must_use]
    pub const fn scale() -> Self {
        Self {
            shape: Shape::SCALE,
            seed: Self::DEFAULT_SEED,
            anchor_millis: Self::DEFAULT_ANCHOR_MILLIS,
        }
    }
}

/// Why a run stopped.
#[derive(Debug)]
pub enum CorpusError {
    Shape(ShapeError),
    /// The container already holds accounts. A corpus written beside a person's own mail would
    /// be a measurement of neither, and a generator that cleared it first would be a deletion
    /// nobody asked for.
    NotEmpty {
        accounts: usize,
    },
    /// The container, the credential store, or an account's files refused.
    Container(String),
    Ingest(sift_sync::ingest::IngestError),
    Store(rusqlite::Error),
    /// The run failed, and erasing the accounts it had registered failed too. `left` names
    /// the accounts still in the container, each with its files and credential items.
    RollBack {
        cause: Box<CorpusError>,
        left: Vec<AccountId>,
    },
}

impl core::fmt::Display for CorpusError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Shape(e) => write!(f, "{e}"),
            Self::NotEmpty { accounts } => write!(
                f,
                "the container already holds {accounts} account(s); a corpus needs an empty one"
            ),
            Self::Container(e) => write!(f, "{e}"),
            Self::Ingest(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::RollBack { cause, left } => {
                write!(
                    f,
                    "{cause}; erasing what the run had registered also failed, leaving account(s)"
                )?;
                for id in left {
                    write!(f, " {id}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for CorpusError {}

impl From<ShapeError> for CorpusError {
    fn from(e: ShapeError) -> Self {
        Self::Shape(e)
    }
}
impl From<sift_sync::ingest::IngestError> for CorpusError {
    fn from(e: sift_sync::ingest::IngestError) -> Self {
        Self::Ingest(e)
    }
}
impl From<rusqlite::Error> for CorpusError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e)
    }
}

/// How far a run has got, reported once per page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub account: usize,
    pub written: u64,
    pub total: u64,
}

/// What a run wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub accounts: Vec<AccountReport>,
    /// The bytes of token text the envelope index would hold for this population — D-81's
    /// ingest-stage document for every message. The store's file sizes are the other half of
    /// L-20's "two kilobytes per message including its index entry", and this is the half the
    /// store cannot report.
    pub index_token_bytes: u64,
}

impl Report {
    #[must_use]
    pub fn messages(&self) -> u64 {
        self.accounts.iter().map(|a| a.messages).sum()
    }

    /// Every account's two files, on disk.
    #[must_use]
    pub fn file_bytes(&self) -> u64 {
        self.accounts
            .iter()
            .map(|a| a.store_bytes + a.journal_bytes)
            .sum()
    }
}

/// One account's share of what was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReport {
    pub id: AccountId,
    pub display_name: String,
    pub messages: u64,
    pub inbox: u64,
    pub folders: usize,
    pub store_bytes: u64,
    pub journal_bytes: u64,
}

/// Write the corpus into the container at `root`.
///
/// A run that fails partway erases every account it registered before returning, so the
/// container is left as empty as it was found and the next run is not refused. A run that is
/// killed cannot; the binary's documentation says how to clear what it leaves.
///
/// # Errors
/// The shape cannot be planned, the container already holds accounts, or the container, the
/// credential store, or the store refused. [`CorpusError::RollBack`] where the erasure after a
/// failure refused as well.
pub fn generate<S: CredentialStore>(
    root: &Path,
    credentials: &S,
    options: &Options,
    progress: &mut dyn FnMut(Progress),
) -> Result<Report, CorpusError> {
    let plan = options.shape.plan()?;
    let mut container = Container::open(root, credentials).map_err(CorpusError::Container)?;
    let existing = container.accounts().map_err(CorpusError::Container)?;
    if !existing.is_empty() {
        return Err(CorpusError::NotEmpty {
            accounts: existing.len(),
        });
    }

    let mut report = Report {
        accounts: Vec::with_capacity(plan.len()),
        index_token_bytes: 0,
    };
    // Every account this run registered, so a failure can take back exactly those. The
    // container was empty on the way in, and a run that stops partway must leave it empty
    // again: the next run refuses a container holding accounts, so a half-written corpus left
    // behind would be one nothing but a person could clear.
    let mut registered: Vec<AccountId> = Vec::with_capacity(plan.len());
    for account in &plan {
        let outcome = container
            .register(KIND, &account.display_name)
            .map_err(CorpusError::Container)
            .and_then(|r| {
                registered.push(r.id);
                write_account(root, credentials, options, account, r, progress)
            });
        match outcome {
            Ok((written, tokens)) => {
                report.index_token_bytes += tokens;
                report.accounts.push(written);
            }
            Err(cause) => return Err(roll_back(&mut container, credentials, &registered, cause)),
        }
    }
    Ok(report)
}

/// What a run into an application's own accounts is asked to produce: the corpus, and how much
/// of it has been opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scratch {
    pub options: Options,
    /// The share of messages, in a hundred, whose body text is indexed — D-81 indexes a body
    /// only once it has been opened, so a mailbox's body index covers what its owner has read,
    /// never all of it.
    pub opened_percent: u64,
}

impl Scratch {
    /// A tenth of the mailbox opened: a guess at what a person has read of ten years of mail,
    /// stated so two runs search the same index. A hypothesis like every other figure here.
    pub const DEFAULT_OPENED_PERCENT: u64 = 10;

    /// 2023-11-01T00:00:00Z: before every message of D-65's recorded inbox.
    pub const MEASURED_ANCHOR_MILLIS: u64 = 1_698_796_800_000;

    /// The one corpus `sift-corpus --unattended` writes and the footprint protocol's scratch
    /// session opens (`SIFT_SCALE_CORPUS`): the scale corpus, dated so that the recorded inbox
    /// opened beside it holds the newest messages. A corpus message has no provider to fetch a
    /// body from, so a list with one on top would open on a reader with nothing to show.
    ///
    /// One value rather than an argument to each side, because [`attach`] opens only what was
    /// written with the same seed.
    #[must_use]
    pub const fn measured() -> Self {
        let mut options = Options::scale();
        options.anchor_millis = Self::MEASURED_ANCHOR_MILLIS;
        Self {
            options,
            opened_percent: Self::DEFAULT_OPENED_PERCENT,
        }
    }
}

/// What [`into_app`] wrote: the corpus report, and how many bodies it indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScratchReport {
    pub report: Report,
    pub opened: u64,
}

/// Write the corpus into `app`'s own accounts, **without the credential store** — for a
/// benchmark that runs unattended, where a keychain prompt or a person's container would be
/// out of place (#296).
///
/// Each planned account is added to `app` by shape, as a scratch application adds one, and its
/// store is then replaced by one **sealed** under a key drawn from the seed and written under
/// `dir`, so every page the search reads is decrypted as it is in the product (D-42). The
/// messages go through sync's own ingest, exactly as [`generate`] writes them, and a
/// `opened_percent` share of them have their body text written through the application's own
/// first-fetch indexing, [`sift_app::document::index_body`].
///
/// `app` must hold no account of a planned name, and `dir` is the caller's: nothing here
/// removes it.
///
/// # Errors
/// The shape cannot be planned, an account could not be added, or the store refused.
pub fn into_app(
    app: &mut App,
    dir: &Path,
    scratch: &Scratch,
    progress: &mut dyn FnMut(Progress),
) -> Result<ScratchReport, CorpusError> {
    let options = &scratch.options;
    let plan = options.shape.plan()?;
    std::fs::create_dir_all(dir).map_err(|e| CorpusError::Container(e.to_string()))?;
    let mut out = ScratchReport {
        report: Report {
            accounts: Vec::with_capacity(plan.len()),
            index_token_bytes: 0,
        },
        opened: 0,
    };
    for account in &plan {
        app.add_account(&account.display_name, KIND)
            .map_err(CorpusError::Container)?;
        let open = app
            .account(&account.display_name)
            .map_err(CorpusError::Container)?;
        let paths = AccountPaths::under(dir, open.id);
        let key = scratch_key(options.seed, account.index);
        let mut sealed = Account::open_sealed(&paths, open.id, &key)
            .map_err(|e| CorpusError::Container(e.to_string()))?;
        // The ordinal the application gave this account, read off an identity its own
        // generator issues, so the corpus's identities are the ones the application would mint.
        let ordinal = open.ids.next().ordinal();
        account_row(&sealed, ordinal, &account.display_name)?;
        out.report.index_token_bytes += fill(&mut sealed, &open.ids, options, account, progress)?;
        open.store = sealed;
        out.opened += open_bodies(open, options.seed, account.index, scratch.opened_percent)?;
        out.report
            .accounts
            .push(account_report(&paths, open.id, account));
    }
    Ok(out)
}

/// Open the corpus [`into_app`] wrote under `dir` in a fresh application — a launch, as far as
/// the store is concerned: new connections, an empty page cache, every page read and decrypted
/// from the file again. Nothing is written.
///
/// `app` must be new, so its accounts get the identities the writing application gave them,
/// and `scratch` must be what the corpus was written with — save that a divided corpus opens
/// under the undivided one's options, because only the seed and the accounts are read here.
///
/// # Errors
/// The shape cannot be planned, an account could not be added, or its files are missing or do
/// not open under the key the seed names.
pub fn attach(app: &mut App, dir: &Path, scratch: &Scratch) -> Result<(), CorpusError> {
    let options = &scratch.options;
    for account in &options.shape.plan()? {
        app.add_account(&account.display_name, KIND)
            .map_err(CorpusError::Container)?;
        let open = app
            .account(&account.display_name)
            .map_err(CorpusError::Container)?;
        let paths = AccountPaths::under(dir, open.id);
        if !paths.store.exists() {
            return Err(CorpusError::Container(format!(
                "{} holds no corpus for `{}`",
                dir.display(),
                account.display_name
            )));
        }
        let key = scratch_key(options.seed, account.index);
        open.store = Account::open_sealed(&paths, open.id, &key)
            .map_err(|e| CorpusError::Container(e.to_string()))?;
    }
    Ok(())
}

/// The key a scratch account is sealed under: from the seed, so a run is reproducible, and
/// never a secret, because nothing it protects is.
fn scratch_key(seed: u64, account: usize) -> [u8; 32] {
    let mut rng = content::Rng::new(seed ^ 0x5EA1_ED00 ^ account as u64);
    let mut key = [0u8; 32];
    for chunk in key.chunks_mut(8) {
        chunk.copy_from_slice(&rng.next_u64().to_le_bytes());
    }
    key
}

/// Index the body text of an `opened_percent` share of `open`'s messages, as their first fetch
/// would, in one transaction. Which messages, and what their bodies say, follow from the seed.
fn open_bodies(
    open: &sift_app::OpenAccount,
    seed: u64,
    account: usize,
    opened_percent: u64,
) -> Result<u64, CorpusError> {
    let mut rng = content::Rng::new(seed ^ 0x00B0_D1E5 ^ (account as u64).rotate_left(32));
    let ids: Vec<Vec<u8>> = {
        let mut stmt = open
            .store
            .store
            .prepare("SELECT id FROM message ORDER BY id")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    let tx = open.store.store.unchecked_transaction()?;
    let mut opened = 0;
    for id in ids {
        if !rng.chance(opened_percent) {
            continue;
        }
        let Ok(bytes) = <[u8; 16]>::try_from(id.as_slice()) else {
            continue;
        };
        let text = content::body_text(&mut rng);
        sift_app::document::index_body(open, LocalId::from_bytes(bytes), &text, &[], false)
            .map_err(CorpusError::Container)?;
        opened += 1;
    }
    tx.commit()?;
    Ok(opened)
}

/// Erase every account a failed run registered, through the same FR-4 erasure removing an
/// account uses: credential items, both sealed files, the registry row.
///
/// The cause is what the caller is told. Where the erasure itself refuses, both are reported,
/// with the identities left behind, because those are what a person has to clear by hand.
fn roll_back<S: CredentialStore>(
    container: &mut Container,
    credentials: &S,
    registered: &[AccountId],
    cause: CorpusError,
) -> CorpusError {
    let left: Vec<AccountId> = registered
        .iter()
        .rev()
        .filter(|id| container.forget(**id, credentials).is_err())
        .copied()
        .collect();
    if left.is_empty() {
        cause
    } else {
        CorpusError::RollBack {
            cause: Box::new(cause),
            left,
        }
    }
}

fn write_account<S: CredentialStore>(
    root: &Path,
    credentials: &S,
    options: &Options,
    plan: &AccountPlan,
    registered: container::Registered,
    progress: &mut dyn FnMut(Progress),
) -> Result<(AccountReport, u64), CorpusError> {
    let owner =
        container::account_secret(credentials, registered.id).map_err(CorpusError::Container)?;
    let paths = AccountPaths::under(root, registered.id);
    let mut account = Account::open_sealed(&paths, registered.id, &owner)
        .map_err(|e| CorpusError::Container(e.to_string()))?;
    account_row(&account, registered.ordinal, &plan.display_name)?;
    let ids = LocalIdGenerator::new(registered.ordinal);
    let tokens = fill(&mut account, &ids, options, plan, progress)?;
    drop(account);
    Ok((account_report(&paths, registered.id, plan), tokens))
}

/// The account row adding an account by shape writes, so a launch restores the same capability
/// set from it.
fn account_row(
    account: &Account,
    ordinal: AccountOrdinal,
    display_name: &str,
) -> Result<(), CorpusError> {
    account.store.execute(
        "INSERT INTO account (id, ordinal, display_name, capabilities) VALUES (?1, ?2, ?3, ?4)",
        params![
            account.id.as_u128().to_be_bytes().to_vec(),
            i64::from(ordinal.get()),
            display_name,
            KIND.as_bytes().to_vec()
        ],
    )?;
    Ok(())
}

fn account_report(paths: &AccountPaths, id: AccountId, plan: &AccountPlan) -> AccountReport {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    AccountReport {
        id,
        display_name: plan.display_name.clone(),
        messages: plan.messages(),
        inbox: plan.inbox(),
        folders: plan.folders.len(),
        store_bytes: size(&paths.store),
        journal_bytes: size(&paths.journal),
    }
}

/// Discover `plan`'s folders into `account` and ingest every one of its messages, a page at a
/// time, through sync's own path. Returns the bytes of envelope index tokens written.
fn fill(
    account: &mut Account,
    ids: &LocalIdGenerator,
    options: &Options,
    plan: &AccountPlan,
    progress: &mut dyn FnMut(Progress),
) -> Result<u64, CorpusError> {
    let remote: Vec<RemoteFolder> = plan
        .folders
        .iter()
        .map(|f| RemoteFolder {
            id: RemoteFolderId(f.remote_id.clone()),
            display_name: f.display_name.clone(),
            special_use: f.special_use,
            parent: None,
            system: f.special_use.is_some(),
        })
        .collect();
    sift_sync::ingest::reconcile_folders(&account.store, &remote)?;

    let mut writer = content::Writer::new(
        options.seed,
        plan.index,
        &plan.address,
        options.anchor_millis,
    );
    let total = plan.messages();
    let mut written = 0u64;
    let mut tokens = 0u64;

    for folder in &plan.folders {
        let remote_id = RemoteFolderId(folder.remote_id.clone());
        let local = sift_sync::ingest::folder_local_id(&account.store, &remote_id)?;
        // Every folder the corpus fills was synchronized, so every one is in FR-43's watched
        // set: the reference environment's idle is every account synchronized and quiescent,
        // and a filled folder nobody watches is a state no sync produces.
        sift_sync::ingest::set_watched(&account.store, local, true)?;
        let sent = folder.special_use == Some(SpecialUse::Sent);

        let mut remaining = folder.messages;
        let mut page_number = 0u64;
        loop {
            let this_page = remaining.min(L26_BACKFILL_PAGE);
            let envelopes: Vec<_> = (0..this_page)
                .map(|_| writer.envelope(&remote_id, sent))
                .collect();
            for e in &envelopes {
                tokens += index_bytes(e);
            }
            remaining -= this_page;
            page_number += 1;
            let page = Delta {
                changes: envelopes
                    .iter()
                    .map(|e| Change::Present {
                        id: RemoteMessageId(e.id.0.clone()),
                        // A backfill discovers; only a delta delivers.
                        provenance: Provenance::Discovered,
                    })
                    .collect(),
                next: Cursor(page_number.to_be_bytes().to_vec()),
                more: remaining > 0,
            };
            sift_sync::ingest::apply_page(&mut account.store, local, &page, &envelopes, ids)?;
            written += this_page;
            progress(Progress {
                account: plan.index,
                written,
                total,
            });
            // An empty folder still gets its one page: its cursor is what says it synced.
            if remaining == 0 {
                break;
            }
        }
    }

    Ok(tokens)
}

/// The token text D-81 would index for this envelope at ingest.
fn index_bytes(e: &sift_provider::adapter::Envelope) -> u64 {
    let doc = Document::at_ingest(
        e.subject.as_deref().unwrap_or(""),
        e.from.as_deref().unwrap_or(""),
        &e.recipient_text(),
        &[],
    );
    [&doc.subject, &doc.sender, &doc.recipients]
        .iter()
        .flat_map(|t| t.iter())
        .map(|t| t.text.len() as u64)
        .sum()
}
