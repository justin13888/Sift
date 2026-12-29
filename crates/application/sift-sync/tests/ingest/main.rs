//! The delta path, end to end, against the real schema.
//!
//! The adapter here is synthetic and deliberately nameless. D-12 is one reason — nothing
//! above the adapter layer may name a provider, and this crate is above it — but the better
//! one is that these are assertions about **the rules**, not about anybody's protocol: the
//! one-transaction rule, retirement rather than deletion, provenance that is written once.
//! An adapter that got any of them right by accident would still be tested here.

use sift_foundation::identity::{AccountId, AccountOrdinal, LocalIdGenerator};
use sift_provider::adapter::{
    Adapter, AuthenticationReport, Change, Cursor, Delta, Envelope, Failure, MutationOutcome,
    OpenedHeaders, Provenance, RemoteFolder, RemoteFolderId, RemoteMessageId, SpecialUse,
    WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::unsubscribe::{UnsubscribeReport, declared};
use sift_store::account::{Account, AccountPaths};
use sift_sync::ingest;
use sift_sync::run::{self, Turn};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

mod attachments;
mod budget;
mod driver;
mod folders;
mod hold;
mod inbox;
mod moves;
mod pages;
mod provenance;
mod recipients;
mod removal;
mod search;
mod thread_less;
mod threads;

// ---------------------------------------------------------------------------
// A scratch account, on disk, through the real schema.
// ---------------------------------------------------------------------------

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sift-ingest-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }

    fn open(&self) -> Account {
        let id = AccountId::from_u128(1);
        let account = Account::open(&AccountPaths::under(&self.0, id), id).expect("open");
        account
            .store
            .execute(
                "INSERT OR IGNORE INTO account (id, ordinal, display_name, capabilities)
                 VALUES (?1, 0, 'scratch', x'')",
                rusqlite::params![id.as_u128().to_be_bytes().to_vec()],
            )
            .expect("account row");
        account
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ids() -> LocalIdGenerator {
    LocalIdGenerator::new(AccountOrdinal::new(0))
}

// ---------------------------------------------------------------------------
// A scripted adapter. It answers from a list and records what it was asked.
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Scripted {
    capabilities: Capabilities,
    folders: Vec<RemoteFolder>,
    pages: RefCell<Vec<Result<Delta, &'static str>>>,
    envelopes: Vec<Envelope>,
    asked_for: RefCell<Vec<RemoteMessageId>>,
    /// How many identifiers each envelope fetch named, one entry per round trip.
    fetch_sizes: RefCell<Vec<usize>>,
    cursors_seen: RefCell<Vec<Option<Cursor>>>,
    /// The folders whose delta was asked for, in order.
    walked: RefCell<Vec<String>>,
    /// How many times the folders were enumerated.
    enumerated: Cell<usize>,
    /// Whether the adapter has read what its server says of the account.
    refined: bool,
    /// Set while a [`Watched`] hold is inside a step. D-122: no round trip may start then.
    inside: Rc<Cell<bool>>,
}

impl Scripted {
    fn new(folders: Vec<RemoteFolder>) -> Self {
        Self {
            capabilities: shape(),
            folders,
            pages: RefCell::new(Vec::new()),
            envelopes: Vec::new(),
            asked_for: RefCell::new(Vec::new()),
            fetch_sizes: RefCell::new(Vec::new()),
            cursors_seen: RefCell::new(Vec::new()),
            walked: RefCell::new(Vec::new()),
            enumerated: Cell::new(0),
            refined: true,
            inside: Rc::new(Cell::new(false)),
        }
    }

    /// Refuse, loudly, any round trip made while the store is held.
    fn outside(&self, call: &str) {
        assert!(
            !self.inside.get(),
            "{call} reached the provider while the account was held"
        );
    }

    fn answering(
        mut self,
        pages: Vec<Result<Delta, &'static str>>,
        envelopes: Vec<Envelope>,
    ) -> Self {
        self.pages = RefCell::new(pages);
        self.envelopes = envelopes;
        self
    }
}

fn shape() -> Capabilities {
    use sift_provider::capability::{
        ArchiveSemantics, AuthenticationVerdict, DeltaMechanism, IdStability, JunkReporting,
        LocationCardinality, Magnitude, PushMechanism, SnippetSource, TagSupport, ThreadOperations,
        TrashSemantics,
    };
    Capabilities {
        location_cardinality: LocationCardinality::OneOrMore,
        tag_support: TagSupport::ReadWrite,
        tag_hierarchy: sift_provider::capability::TagHierarchy::Flat,
        tag_identity: sift_provider::capability::TagIdentity::Exact,
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: false,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        delta: DeltaMechanism::HistoryCursor,
        push: PushMechanism::PollOnly,
        id_stability: IdStability::StableGlobally,
        server_search: sift_provider::capability::ServerSearch::ALL,
        max_fetch_batch_size: Magnitude::Unknown,
        max_mutation_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::WithEnvelope,
        attachment_presence: sift_provider::capability::AttachmentPresence::WithEnvelope,
        unrecognised: Vec::new(),
    }
}

impl Adapter for Scripted {
    type Error = &'static str;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn capabilities_refined(&self) -> bool {
        self.refined
    }

    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Self::Error> {
        self.outside("enumerate_folders");
        self.enumerated.set(self.enumerated.get() + 1);
        Ok(self.folders.clone())
    }

    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, Self::Error> {
        self.outside("delta");
        self.walked.borrow_mut().push(folder.0.clone());
        self.cursors_seen.borrow_mut().push(cursor.cloned());
        let mut pages = self.pages.borrow_mut();
        if pages.is_empty() {
            return Err("no page scripted");
        }
        pages.remove(0)
    }

    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Self::Error> {
        self.outside("fetch_envelopes");
        self.asked_for.borrow_mut().extend_from_slice(ids);
        self.fetch_sizes.borrow_mut().push(ids.len());
        Ok(self
            .envelopes
            .iter()
            .filter(|e| ids.contains(&e.id))
            .cloned()
            .collect())
    }

    fn structure(
        &self,
        _id: &RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Self::Error> {
        Ok(Vec::new())
    }

    fn fetch_part(&self, _id: &RemoteMessageId, _part: &str) -> Result<Vec<u8>, Self::Error> {
        Ok(Vec::new())
    }

    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error> {
        Ok(vec![MutationOutcome::Applied; batch.len()])
    }

    fn watch(&self, _folders: &[RemoteFolderId]) -> Result<(), Self::Error> {
        Ok(())
    }

    fn search(
        &self,
        _terms: &[sift_provider::adapter::SearchTerm],
        _limit: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        Ok(Vec::new())
    }

    fn classify(&self, error: &Self::Error) -> Failure {
        match *error {
            "cursor" => Failure::CursorInvalidated,
            "gone" => Failure::Permanent,
            _ => Failure::Transient,
        }
    }
}

fn inbox() -> RemoteFolder {
    RemoteFolder {
        id: RemoteFolderId("INBOX".into()),
        display_name: "Inbox".into(),
        special_use: Some(SpecialUse::Inbox),
        parent: None,
        system: true,
    }
}

fn archive() -> RemoteFolder {
    RemoteFolder {
        id: RemoteFolderId("ARCH".into()),
        display_name: "Archive".into(),
        special_use: Some(SpecialUse::Archive),
        parent: None,
        system: true,
    }
}

fn envelope(id: &str, subject: &str, received: u64) -> Envelope {
    Envelope {
        id: RemoteMessageId(id.into()),
        thread_id: Some(format!("t-{id}")),
        internet_message_id: Some(format!("<{id}@x.test>")),
        subject: Some(subject.into()),
        from: Some("someone@example.test".into()),
        to: vec!["me@example.test".into()],
        received_at_millis: received,
        origination_date_millis: Some(received),
        snippet: Some("a snippet".into()),
        folders: vec![RemoteFolderId("INBOX".into())],
        ..Envelope::default()
    }
}

fn page(changes: Vec<Change>, cursor: &str, more: bool) -> Result<Delta, &'static str> {
    Ok(Delta {
        changes,
        next: Cursor(cursor.as_bytes().to_vec()),
        more,
    })
}

fn present(id: &str, provenance: Provenance) -> Change {
    Change::Present {
        id: RemoteMessageId(id.into()),
        provenance,
    }
}
