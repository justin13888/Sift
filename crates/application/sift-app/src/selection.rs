//! The open accounts, the messages a selection names, and the capabilities D-99 plans that
//! selection against.

use crate::{App, OpenAccount, open_account::AnswerWait, rows};
use sift_foundation::identity::LocalId;
use sift_mutations::queue::Enqueued;
use sift_provider::capability::{
    ArchiveSemantics, AttachmentPresence, AuthenticationVerdict, Capabilities, DeltaMechanism,
    IdStability, JunkReporting, LocationCardinality, Magnitude, PushMechanism, ServerSearch,
    SnippetSource, TagHierarchy, TagSupport, ThreadOperations, TrashSemantics,
};
use sift_store::account::Account;

impl App {
    pub fn account(&mut self, name: &str) -> Result<&mut OpenAccount, String> {
        self.accounts
            .get_mut(name)
            .ok_or_else(|| format!("no account `{name}`"))
    }

    #[must_use]
    pub fn account_names(&self) -> Vec<&str> {
        self.accounts.keys().map(String::as_str).collect()
    }

    pub fn accounts(&self) -> impl Iterator<Item = (&String, &OpenAccount)> {
        self.accounts.iter()
    }

    /// The account whose **store** holds a message, by local identity.
    ///
    /// Distinct from [`Self::owner_of`], which answers from the harness's own map of what it
    /// ingested by hand. A synced message was never in that map, and asking the store is the
    /// only way to find it — which is also the only way a real shell could.
    #[must_use]
    pub fn owner_of_stored(&self, message: LocalId) -> Option<String> {
        self.accounts.iter().find_map(|(name, account)| {
            account
                .store
                .store
                .query_row(
                    "SELECT 1 FROM message WHERE id = ?1",
                    rusqlite::params![message.to_bytes().to_vec()],
                    |_| Ok(()),
                )
                .ok()
                .map(|()| name.clone())
        })
    }

    /// One message's list row, by identity alone — FR-23's activation, which may arrive on a
    /// process that has no window and therefore no list to find the row in.
    ///
    /// # Errors
    /// The owning store could not be read. A message no account holds, or one the overlay
    /// hides, is `Ok(None)`.
    pub fn message_row(&self, message: LocalId) -> Result<Option<rows::MessageRow>, String> {
        let Some(owner) = self.owner_of_stored(message) else {
            return Ok(None);
        };
        let Some(account) = self.accounts.get(&owner) else {
            return Ok(None);
        };
        rows::message_row(account, message)
    }

    /// The messages of the thread `message` belongs to, oldest first — D-54's native rows
    /// (#199), by identity alone like [`App::message_row`].
    ///
    /// # Errors
    /// The owning store could not be read. A message no account holds lists nothing.
    pub fn thread_rows(
        &self,
        message: LocalId,
        limit: u32,
    ) -> Result<Vec<rows::MessageRow>, String> {
        let Some(account) = self
            .owner_of_stored(message)
            .and_then(|owner| self.accounts.get(&owner))
        else {
            return Ok(Vec::new());
        };
        rows::thread_rows(account, message, limit)
    }

    /// Whether the selection is one message that stands for a conversation — what scopes
    /// `read.expand-thread` and `read.collapse-thread`.
    ///
    /// **Exactly one.** Expanding is something done to the row the caret is on; a selection of
    /// several has no one place for a thread's members to appear. A store that cannot be read
    /// answers no, which hides the two gestures rather than offering one that would fail.
    #[must_use]
    pub fn selection_is_thread(&self) -> bool {
        let [message] = self.selection[..] else {
            return false;
        };
        self.owner_of_stored(message)
            .and_then(|owner| self.accounts.get(&owner))
            .is_some_and(|account| rows::is_thread(account, message).unwrap_or(false))
    }

    /// The account a message belongs to, by local identity.
    #[must_use]
    pub fn owner_of(&self, message: LocalId) -> Option<&String> {
        self.accounts
            .iter()
            .find(|(_, a)| a.subjects.contains_key(&message))
            .map(|(n, _)| n)
    }

    pub fn next_intent_id(&mut self) -> u128 {
        self.next_intent += 1;
        self.next_intent
    }

    /// Put one intent on `owner`'s queue and in its journal, under `undo_group` — FR-13.
    ///
    /// Journal then queue, FR-14's order: the intent is durable before it is applied, and the
    /// queue in memory is what applies it — the overlay is drawn from it and the flush sends
    /// it. So a row the journal refused is reported and leaves the queue as it was (#351),
    /// rather than applying and sending a gesture reported refused that no restart remembers.
    /// The write-permission gate is not consulted here and must not be: it holds at the flush
    /// ([`App::may_issue`]), so an intent queued while writes are off waits rather than being
    /// lost.
    ///
    /// # Errors
    /// No such account, or the journal refused the row.
    pub fn enqueue_intent(
        &mut self,
        owner: &str,
        message: LocalId,
        intent: &sift_mutations::intent::Intent,
        undo_group: u128,
        now: u64,
    ) -> Result<(), String> {
        let intent_id = self.next_intent_id();
        let account = self.account(owner)?;
        let enqueued = account.queue.preview(intent_id, message, intent);
        let refused = |e: rusqlite::Error| format!("the journal refused `{}`: {e}", intent.name());
        let expires = i64::try_from(sift_mutations::intent::expiry_from(now)).unwrap_or(i64::MAX);
        // #349: a coalesce changes an entry the journal already holds, and a restart restores
        // without coalescing again — so the row follows the queue here, or the next launch
        // sends the pair D-86 collapsed, or the move the user replaced.
        match enqueued {
            Enqueued::Kept { sequence, .. } => account.store.journal.execute(
                "INSERT INTO intent (id, undo_group, message_id, operation, parameter,
                                     intent_version, state, created_millis,
                                     per_message_seq, expires_millis)
                 VALUES (?1, ?2, ?3, ?4, ?8, 1, 'Pending', ?5, ?6, ?7)",
                rusqlite::params![
                    intent_id.to_be_bytes().to_vec(),
                    undo_group.to_be_bytes().to_vec(),
                    message.to_bytes().to_vec(),
                    intent.name(),
                    i64::try_from(now).unwrap_or(i64::MAX),
                    i64::try_from(sequence).unwrap_or(i64::MAX),
                    expires,
                    // The destination or the tag. Without it a restart rebuilds a move with
                    // nowhere to go, which NFR-48 can only quarantine.
                    intent.parameter(),
                ],
            ),
            Enqueued::Annihilated { earlier } => account.store.journal.execute(
                "DELETE FROM intent WHERE id = ?1",
                [earlier.to_be_bytes().to_vec()],
            ),
            Enqueued::Replaced { survivor } => account.store.journal.execute(
                "UPDATE intent SET operation = ?2, parameter = ?3, undo_group = ?4,
                                   expires_millis = ?5
                 WHERE id = ?1",
                rusqlite::params![
                    survivor.to_be_bytes().to_vec(),
                    intent.name(),
                    intent.parameter(),
                    undo_group.to_be_bytes().to_vec(),
                    expires,
                ],
            ),
        }
        .map_err(refused)?;
        let applied = account
            .queue
            .enqueue(intent_id, message, intent.clone(), now);
        debug_assert_eq!(applied, enqueued, "the queue did other than it previewed");
        // A new change goes out at the next fire, whatever the flushes before it came to
        // (D-137). One that cancelled an earlier leaves nothing new to send.
        if !matches!(applied, Enqueued::Annihilated { .. }) {
            account.flush_wait = AnswerWait::default();
        }
        // D-38 (#334): acting on a corrected row is looking at it, and a mark left standing
        // would outlive a later change that succeeds, wherever the row then lands.
        account.corrected.remove(&message);
        Ok(())
    }

    /// D-99: affordances over a selection spanning accounts resolve to the **intersection**
    /// of those accounts' capabilities, not the union.
    ///
    /// The recorded cost is that the intersection silently shrinks available actions as a
    /// selection widens, with nothing saying why.
    #[must_use]
    pub fn selection_capabilities(&self) -> Option<Capabilities> {
        let mut owners: Vec<&OpenAccount> = Vec::new();
        for m in &self.selection {
            // The store rather than the harness's own map of what it ingested by hand: a
            // synced message was never in that map, and a selection over one would resolve
            // to no capabilities at all — every mutation absent, for a reason nothing said.
            let owner = self.accounts.values().find(|a| {
                a.subjects.contains_key(m)
                    || a.store
                        .store
                        .query_row(
                            "SELECT 1 FROM message WHERE id = ?1",
                            rusqlite::params![m.to_bytes().to_vec()],
                            |_| Ok(()),
                        )
                        .is_ok()
            })?;
            if !owners.iter().any(|o| o.id == owner.id) {
                owners.push(owner);
            }
        }
        let mut it = owners.into_iter();
        let first = it.next()?;
        let mut caps = first.capabilities.clone();
        for other in it {
            caps = intersect(&caps, &other.capabilities);
        }
        Some(caps)
    }
}

/// The capability intersection D-99 requires.
///
/// Every row narrows to the weaker of the two, because an affordance the union would offer
/// is one that fails on half the selection.
fn intersect(a: &Capabilities, b: &Capabilities) -> Capabilities {
    Capabilities {
        location_cardinality: if a.location_cardinality == b.location_cardinality {
            a.location_cardinality
        } else {
            LocationCardinality::ExactlyOne
        },
        tag_support: match (a.tag_support, b.tag_support) {
            (TagSupport::ReadWrite, TagSupport::ReadWrite) => TagSupport::ReadWrite,
            (TagSupport::None, _) | (_, TagSupport::None) => TagSupport::None,
            _ => TagSupport::ReadOnly,
        },
        // Only a hierarchy both declare: a name nested by one account's separator is a
        // flat name on an account that declares none.
        tag_hierarchy: if a.tag_hierarchy == b.tag_hierarchy {
            a.tag_hierarchy
        } else {
            TagHierarchy::Flat
        },
        // Absent on either is absent on both (#330): offered, it would be refused for that
        // account's half of the selection.
        archive: if b.offers_archive() {
            a.archive
        } else {
            b.archive
        },
        trash: a.trash,
        permanent_delete: a.permanent_delete && b.permanent_delete,
        thread_operations: if a.thread_operations == b.thread_operations {
            a.thread_operations
        } else {
            ThreadOperations::ClientFanOut
        },
        junk_reporting: match (a.junk_reporting, b.junk_reporting) {
            (JunkReporting::NativeReport, JunkReporting::NativeReport) => {
                JunkReporting::NativeReport
            }
            (JunkReporting::None, _) | (_, JunkReporting::None) => JunkReporting::None,
            _ => JunkReporting::FolderMoveOnly,
        },
        delta: a.delta,
        push: a.push,
        id_stability: a.id_stability,
        server_search: a.server_search.intersection(b.server_search),
        max_fetch_batch_size: smaller_batch(a.max_fetch_batch_size, b.max_fetch_batch_size),
        max_mutation_batch_size: smaller_batch(
            a.max_mutation_batch_size,
            b.max_mutation_batch_size,
        ),
        request_budget: Magnitude::Unknown,
        snippet_source: a.snippet_source,
        authentication_verdict: a.authentication_verdict,
        attachment_presence: if a.records_attachments_at_ingest()
            && b.records_attachments_at_ingest()
        {
            AttachmentPresence::WithEnvelope
        } else {
            AttachmentPresence::WithBody
        },
        unrecognised: Vec::new(),
    }
}

/// The smaller batch, because the larger would be refused by half the selection. Unknown on
/// either side is unknown, which plans conservatively.
fn smaller_batch(a: Magnitude, b: Magnitude) -> Magnitude {
    match (a, b) {
        (Magnitude::Known { value: x, .. }, Magnitude::Known { value: y, .. }) => {
            if x <= y {
                a
            } else {
                b
            }
        }
        _ => Magnitude::Unknown,
    }
}

/// Whether an account of this recorded kind signs in with a password — FR-1's server-address
/// kinds. Asked of the register, never answered from the kind's text.
#[must_use]
pub fn takes_password(kind: &str) -> bool {
    sift_registry::by_persisted(kind)
        .is_some_and(|d| d.authentication == sift_registry::Authentication::Password)
}

/// Capability shapes, named by what they *are* rather than by who has them.
///
/// D-12: everything above the adapter layer plans against capabilities, never provider
/// names — so the harness names shapes too. `cargo xtask invariants` would fail this file
/// otherwise, which is the rule doing its job.
pub(crate) fn shape_named(shape: &str) -> Result<Capabilities, String> {
    let base = Capabilities {
        location_cardinality: LocationCardinality::OneOrMore,
        tag_support: TagSupport::ReadWrite,
        // Tags nest by a separator, so a shell drawing the tag tree has one to draw (#341).
        tag_hierarchy: TagHierarchy::Separated('/'),
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: true,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        delta: DeltaMechanism::ChangesQuery,
        push: PushMechanism::EventStream,
        id_stability: IdStability::StableGlobally,
        server_search: ServerSearch::ALL,
        max_fetch_batch_size: Magnitude::Unknown,
        max_mutation_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::PerMessage,
        attachment_presence: AttachmentPresence::WithEnvelope,
        unrecognised: Vec::new(),
    };
    Ok(match shape {
        // Everything declared, everything native.
        "rich" => base,
        // One location, no tags, no junk reporting, no efficient delta — the pessimistic end
        // of what a probed account can turn out to be.
        "minimal" => Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            tag_support: TagSupport::None,
            tag_hierarchy: TagHierarchy::Flat,
            archive: ArchiveSemantics::MoveToSpecialUse,
            trash: TrashSemantics::FlagAndExpunge,
            thread_operations: ThreadOperations::ClientFanOut,
            junk_reporting: JunkReporting::None,
            delta: DeltaMechanism::FullScan,
            push: PushMechanism::PollOnly,
            id_stability: IdStability::StablePerFolder,
            snippet_source: SnippetSource::ClientDerived,
            authentication_verdict: AuthenticationVerdict::None,
            attachment_presence: AttachmentPresence::WithBody,
            ..base
        },
        // Identifiers that do not survive a move, which forces D-44's corroborated join.
        "unstable-ids" => Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            id_stability: IdStability::UnstableOnMove,
            delta: DeltaMechanism::DeltaLink,
            push: PushMechanism::PollOnly,
            ..base
        },
        other => {
            return Err(format!(
                "unknown shape `{other}` — try rich, minimal, or unstable-ids"
            ));
        }
    })
}

/// What an account declared, as its own store recorded it — D-127, #275.
///
/// - A stored set is read under the provider model's growth rules: an absent row declines,
///   an unrecognised one is kept.
/// - A capability shape written before sets were stored held its own name here, and is read
///   as that shape — it has no adapter to declare anything else.
/// - **Anything else is the undeclared set**, never a test shape. Builds 0.1.0 to 0.1.2 wrote
///   an account's kind here rather than its set, and read it back as the shape `rich` — so
///   every account restored at launch offered what that shape declares, not what its provider
///   does. The undeclared set offers nothing a declaration would have to grant, and the
///   account's first reconnect replaces it with its adapter's own and stores that, which is
///   the repair: nothing is re-added.
pub(crate) fn stored_capabilities(account: &Account, kind: &str) -> Capabilities {
    let stored: Option<Vec<u8>> = account
        .store
        .query_row("SELECT capabilities FROM account LIMIT 1", [], |r| r.get(0))
        .ok();
    let text = stored
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok());
    if let Some(declared) = text.and_then(Capabilities::decode) {
        return declared;
    }
    match text {
        Some(text) if text == kind => {
            shape_named(kind).unwrap_or_else(|_| Capabilities::undeclared())
        }
        _ => Capabilities::undeclared(),
    }
}

/// Whether two accounts of one provider might be the same mailbox, and so share a grant —
/// FR-4's revocation question.
///
/// Only two *known, different* addresses say no. Unknown on either side is "might be", because
/// the cost of guessing wrong is an account signed out behind the user's back.
pub(crate) fn may_be_one_mailbox(mine: Option<&str>, theirs: Option<&str>) -> bool {
    match (mine, theirs) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_provider::capability::MagnitudeSource;

    #[test]
    fn a_selection_batches_to_the_smaller_of_each_row_and_keeps_its_source() {
        let published = Magnitude::Known {
            value: 1000,
            source: MagnitudeSource::Published,
        };
        let conservative = Magnitude::Known {
            value: 20,
            source: MagnitudeSource::ConservativeDefault,
        };
        assert_eq!(smaller_batch(published, conservative), conservative);
        assert_eq!(smaller_batch(conservative, published), conservative);
        assert_eq!(
            smaller_batch(published, Magnitude::Unknown),
            Magnitude::Unknown
        );

        let mut a = shape_named("rich").unwrap();
        let mut b = a.clone();
        a.max_fetch_batch_size = conservative;
        a.max_mutation_batch_size = published;
        b.max_fetch_batch_size = published;
        b.max_mutation_batch_size = published;
        let both = intersect(&a, &b);
        assert_eq!(both.fetch_batch_size(), 20);
        assert_eq!(both.mutation_batch_size(), 1000);
    }

    #[test]
    fn a_selection_records_attachments_at_ingest_only_where_every_account_does() {
        // #288 under D-99: one account that learns presence only from a body makes the whole
        // selection's presence unknown, whichever side it is on.
        let envelope = shape_named("rich").unwrap();
        let body = shape_named("minimal").unwrap();
        assert!(intersect(&envelope, &envelope).records_attachments_at_ingest());
        assert!(!intersect(&envelope, &body).records_attachments_at_ingest());
        assert!(!intersect(&body, &envelope).records_attachments_at_ingest());
        assert!(!intersect(&body, &body).records_attachments_at_ingest());
    }

    #[test]
    fn a_selection_offers_archive_only_where_every_account_does() {
        // #330 under D-99: an account with nowhere to archive to takes archive away from the
        // whole selection, whichever side it is on.
        let archives = shape_named("rich").unwrap();
        let mut nowhere = archives.clone();
        nowhere.archive = ArchiveSemantics::None;
        assert!(intersect(&archives, &archives).offers_archive());
        assert!(!intersect(&archives, &nowhere).offers_archive());
        assert!(!intersect(&nowhere, &archives).offers_archive());
    }
}
