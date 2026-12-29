//! An adapter out to a job, and what its server said about being asked again — D-87, D-137,
//! #492.
//!
//! **Every conversation goes through a loan**: a sync and what follows it, a flush, a search, a
//! reader's open, a fetch ahead. So a delay a server named is heard here whoever it was told
//! to, and whatever the asker made of the failure, and is recorded as the adapter comes back.
//! What reads the record is what asks for something nobody is waiting for
//! ([`App::leaves_ahead`]); a floor under every request is #454's.

use std::cell::Cell;

use sift_foundation::identity::AccountId;
use sift_provider::adapter::{
    Cursor, Delta, Envelope, Failure, MutationOutcome, OpenedHeaders, PartDescriptor, RemoteFolder,
    RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::erased::{ErasedAdapter, ProviderError};
use sift_scheduler::clock::Monotonic;

use crate::reach::unanswered;
use crate::{App, Live};

/// What a server said about being asked again, over one loan.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Said {
    /// The longest delay it named, in milliseconds.
    delay: Option<u64>,
    /// Whether the last exchange of the loan went unanswered.
    unanswered: bool,
}

/// A lent adapter. It answers as the adapter does, and hears what the adapter answers.
pub(crate) struct Lent {
    adapter: Live,
    said: Cell<Said>,
}

impl Lent {
    pub(crate) fn new(adapter: Live) -> Self {
        Self {
            adapter,
            said: Cell::default(),
        }
    }

    /// The adapter, and what was said while it was out.
    pub(crate) fn done(self) -> (Live, Said) {
        (self.adapter, self.said.get())
    }

    fn hear<T>(&self, result: Result<T, ProviderError>) -> Result<T, ProviderError> {
        let mut said = self.said.get();
        said.unanswered = matches!(&result, Err(e) if unanswered(e.reason));
        if let Err(e) = &result
            && let Failure::Throttled { retry_after_millis } = e.failure
        {
            said.delay = said.delay.max(Some(retry_after_millis));
        }
        self.said.set(said);
        result
    }
}

impl AsRef<dyn ErasedAdapter> for Lent {
    fn as_ref(&self) -> &(dyn ErasedAdapter + 'static) {
        self
    }
}

impl ErasedAdapter for Lent {
    fn capabilities(&self) -> &Capabilities {
        self.adapter.capabilities()
    }
    fn capabilities_refined(&self) -> bool {
        self.adapter.capabilities_refined()
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, ProviderError> {
        self.hear(self.adapter.enumerate_folders())
    }
    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, ProviderError> {
        self.hear(self.adapter.delta(folder, cursor))
    }
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, ProviderError> {
        self.hear(self.adapter.fetch_envelopes(ids))
    }
    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, ProviderError> {
        self.hear(self.adapter.structure(id))
    }
    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, ProviderError> {
        self.hear(self.adapter.fetch_part(id, part))
    }
    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, ProviderError> {
        self.hear(self.adapter.fetch_source(id))
    }
    fn opened_headers(&self, id: &RemoteMessageId) -> Result<OpenedHeaders, ProviderError> {
        self.hear(self.adapter.opened_headers(id))
    }
    fn invitation(
        &self,
        id: &RemoteMessageId,
    ) -> Result<Option<sift_mime::calendar::Invitation>, ProviderError> {
        self.hear(self.adapter.invitation(id))
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, ProviderError> {
        self.hear(self.adapter.apply(batch))
    }
    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), ProviderError> {
        self.hear(self.adapter.watch(folders))
    }
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, ProviderError> {
        self.hear(self.adapter.search(terms, limit))
    }
    fn present_credential(&self, secret: &str) {
        self.adapter.present_credential(secret);
    }
    fn mailbox_address(&self) -> Result<Option<String>, ProviderError> {
        self.hear(self.adapter.mailbox_address())
    }
    fn wire_bytes(&self) -> (u64, u64) {
        self.adapter.wire_bytes()
    }
    fn answers(&self) -> u64 {
        self.adapter.answers()
    }
}

impl App {
    /// Record what `id`'s server said over a loan that has ended.
    ///
    /// **After whatever the job made of an answer** ([`App::end_waits`]): a server that answered
    /// first and then stopped answering is one that is not answering.
    pub(crate) fn heed(&mut self, id: AccountId, said: Said) {
        if let Some(millis) = said.delay {
            self.asked_to_wait(id, millis);
        }
        if said.unanswered
            && let Some(account) = self.by_id_or_leaving(id)
        {
            account.went_unanswered = true;
        }
    }

    /// `id`'s server named a delay before it is asked again. A shorter one named later does not
    /// end a longer one that is running.
    pub(crate) fn asked_to_wait(&mut self, id: AccountId, millis: u64) {
        // Saturating: the number is the server's, and its nanoseconds can exceed what the clock
        // holds.
        let nanos =
            u64::try_from(core::time::Duration::from_millis(millis).as_nanos()).unwrap_or(u64::MAX);
        let until = Monotonic(self.clock.monotonic().0.saturating_add(nanos));
        if let Some(account) = self.by_id_or_leaving(id) {
            account.not_before = account.not_before.max(Some(until));
        }
    }

    /// Whether a delay `id`'s server named is still running, whoever it was told to: a job with
    /// the account, a flush whose batch was answered message by message, or the change stream,
    /// which is held on an adapter of its own.
    pub(crate) fn told_to_wait(&mut self, id: AccountId) -> bool {
        let now = self.clock.monotonic();
        let streamed = self.streams.told_to_wait(id, now);
        streamed
            || self
                .by_id(id)
                .and_then(|account| account.not_before.max(account.flush_not_before))
                .is_some_and(|until| until > now)
    }

    /// Whether `id` is asked for nothing ahead of being opened: its server named a delay that
    /// is running, or did not answer the last time something asked it — the wheel's poll or
    /// flush, which D-137 then puts off, or anything else.
    ///
    /// From the first failure rather than from the first wait D-137 lengthens: a message each
    /// step of a list would otherwise hold the worker for a connection's whole timeout. The next
    /// answer to anything ends it, and so does a change of path.
    pub(crate) fn leaves_ahead(&mut self, id: AccountId) -> bool {
        self.told_to_wait(id)
            || self.by_id(id).is_none_or(|account| {
                account.went_unanswered
                    || account.poll_wait.unanswered()
                    || account.flush_wait.unanswered()
            })
    }
}
