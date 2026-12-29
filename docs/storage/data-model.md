# Data model

What Sift stores, and how it is partitioned.

**Owns:** D-6, D-21, D-32, D-44, D-74, D-78, D-104, D-108, NFR-48.

## D-6 — One database per account

**Chosen:** a separate embedded relational database file per account, with a shared blob store.
**Rejected:** a single database holding all accounts.

**Why.** The embedded database permits one writer at a time. Per-account files give parallel writers
across accounts, make [account removal](../mail/accounts.md) a file deletion, and contain the blast radius
of corruption to one account.

**What it costs.** No cross-account SQL. A [unified inbox](../architecture/presentation-layer.md) must be
assembled in memory by merging per-account result streams, and correct paging over that merge is the main
cost of this decision.

**"One database per account" is one *store* per account, and D-74 below adds a second file.** Everything
this decision argues — parallel writers across accounts, removal as a deletion, corruption contained to
one account — holds unchanged over the pair. What changes is that the account's undiscardable half is not
in the same file as its discardable one, for reasons D-57 forced and D-73 explains.

**Contestable because:** the unified inbox is a shipped feature (D-4), so the cost is paid in the default
view rather than an edge case. If the merge proves to be the dominant complexity in the presentation
layer, this decision is the one to revisit.

## D-108 — The installation container, and the queue rebuilt from the journal

**Chosen:** a sealed registry beside the account files, holding each account's identity, ordinal, provider
kind, display name and **write authorisation**. Identity is 128 random bits. Ordinals are monotonic and
never reclaimed. Each account's queue is **rebuilt from its journal** when the container opens.
**Rejected:** a file of account names; a sequential identity; keeping the write authorisation in the
account's own store.

**Why the queue rebuild is part of this decision rather than a later one.** [D-74](#d-74--an-account-is-two-files-a-store-that-may-be-discarded-and-a-journal-that-may-not)
makes the journal the file that may not be discarded, on the grounds that the store can be resynced from
the provider and a queued gesture cannot be recovered from anywhere. That argument is only true if
something reads the journal back. Nothing did: the queue started empty at every launch, and the only
statements in the workspace that selected an intent were inside a test module. The defect was invisible
for exactly as long as nothing persisted — and would have become **silent loss of every gesture a user
watched succeed and that had not yet been issued** on the first restart of a durable container. So the
container and the rebuild land together, and neither is correct alone.

Reading an intent back also required the journal to store what a gesture supplied and the register did
not — a destination folder for a move, a name for a tag. The first version of the table had no such
column, so a restored `move-to` would have had nowhere to go.

**Why identity is random.** [D-89](../architecture/state-register.md) makes re-adding an account a *new*
account, which is what makes [FR-4](../product/scope.md)'s erasure provable. A sequential identity breaks
that directly: remove the third account and add another, and the new one is the third account again —
sharing the file names and the credential keys of a predecessor whose erasure may not have finished.
Ordinals are a separate, smaller thing: they are what local identity is generated from, they are 16 bits,
and [D-78](#d-78--local-identity-is-globally-comparable-and-time-ordered-without-coordination) never
reuses one. So the watermark is what is recorded, not the highest in use.

**Why the write authorisation is in the registry.** An account store is discardable by construction —
[D-73](encryption.md) says a file that fails to authenticate is discarded and never repaired. A security
flag whose safe state can be flipped to unsafe by deleting a file is not a flag.

**Contestable because:** the registry is a single point whose loss orphans every account's files at once.
That is recoverable — the files are unreadable without keys the registry does not hold, so the recovery is
to delete them and resync — but it is recovery as *deletion* rather than as repair, and a user who loses a
registry loses their queued gestures with it. The alternative, deriving the account list from the files
present, was rejected because it cannot carry the write authorisation, which is the one field that must
not be inferable from what is on disk.

## D-74 — An account is two files: a store that may be discarded, and a journal that may not

**Chosen:** each account is a **store** — envelopes, messages, threads, folder sync state, the full-text
index, account policy — and a separate **journal** holding the mutation queue and the pending overlays
attached to it. Both are versioned, migrated and encrypted alike; only the journal is backed up.
**Rejected:** one file per account, which is what D-6 above previously implied.

**Why this was forced rather than chosen.** [D-57](cache-and-blobs.md) excludes *"the account databases'
cache-shaped content"* from platform backup and states that *"the mutation queue is not excluded"*.
Backup exclusion is a property of a **file**. With the queue inside the account database there is no
operation that expresses D-57, and the decision was unimplementable as written — not marginally, but in
the sense that no correct build could satisfy it.

**Why the split falls exactly here.** [D-73](cache-and-blobs.md) makes every byte of the cache
discardable, and the queue is the one thing in an account that is not: it holds intents the provider has
never heard of, which is D-57's own argument and D-32's reason below for requiring a drain before a
destructive resync. **A file is the unit of discarding as well as
the unit of backup**, so putting the discardable and the undiscardable in one file makes them share a
fate in both directions. Splitting them turns three separate operations — exclude from backup, discard a
corrupt store, remove an account — from awkward into obvious.

The corruption path is where the gain is largest. [Failure model](../runtime/failure-model.md) requires
that *"the queue is drained or exported before anything is destroyed"* and that *"draining first is not
optional"*, while [D-42](encryption.md) says a page that fails authentication *"MUST NOT be treated as a
recoverable read error"*. Those two compose badly on one file: the queue that must be drained lives in
the pages that cannot be trusted. With two files the store can be discarded whole and the journal read
independently, and the rule becomes executable instead of aspirational.

**What stays in one transaction, and what only needs ordering.** The atomicity D-6's neighbours depend on
is entirely within the store: *"advancing a cursor and applying the change it describes MUST commit in
one transaction"* is a store-only statement and is unaffected. The cross-file relationship is an
**ordering** rather than an atomicity requirement, and it was already written that way —
[failure model](../runtime/failure-model.md) says an intent *"MUST be durably enqueued before it is
applied optimistically to local state"*, which is satisfied by writing the journal first and the store
second. There is no operation in this design that must commit to both files at once.

The failure mode of that ordering is stated rather than left implied: a crash between the two leaves an
intent enqueued whose optimistic effect was never applied. That is invisible to the user, and it is
self-correcting, because the overlay is derived from the queue rather than stored independently of it.
The reverse order would lose a mutation the user watched succeed, which is why the order is normative.

**The overlay is read from memory, not from the journal, on the message path.**
[D-51](../mail/mutations.md) makes the overlay small and short-lived and retires it with the intent that
created it, so it is reconstructible from the queue. It is held in memory and rebuilt at startup, which
is what keeps a cross-file read off the path NFR-2 and NFR-3 measure. It is written to the journal
because it must survive termination, not because it is read from there.

**Both files version and migrate together.** D-32's forward-only rule and NFR-48 apply to the pair, and a
build MUST refuse to open an account whose two halves disagree about their version. The alternative — two
independently versioned files — would produce a store migrated past a journal it can no longer interpret,
which is the intent-quarantine case NFR-48 already handles arriving through a door nobody would think to
guard.

**One disagreement is an interrupted migration, not a refusal.** A migration step is applied journal
first, store second, like every other write to the pair, and each half records its new version with the
step itself. A failure or crash between the two — a full disk, an I/O error, a killed process — therefore
leaves exactly one state: the journal one version ahead of its store. The next open finishes the store's
half of that step and carries both forward, because refusing it would make an ordinary failure during an
upgrade cost the account its removal and resync, which D-32 forbids. Every other disagreement — a store
ahead of its journal, a gap of more than one version, one half never created — is a state no migration
leaves, and is refused.

**Account removal is still a deletion**, which was D-6's argument, and is now the deletion of two files
plus the blob refcount decrement [FR-4](../mail/accounts.md) already requires.

**What it costs:** two file handles, two schema versions, and a second place a reviewer must look before
believing an account has been fully erased. Also a genuine loss of atomicity that D-6's single file gave
for free — enqueue-then-apply is now two durable writes rather than one, and the cost of that ordering is
a real `fsync` on the path NFR-7 budgets at 16 ms.

**Contestable because:** D-57's queue exception is what forces this, and D-57 is itself contestable — an
account restored onto a new machine has pending mutations, no bodies, and, if the credential material did
not travel, no way to read either file. If D-57 were reversed to exclude only the blob store, the queue
could stay in the account database and this decision disappears. That is the thing to revisit if the
restore story turns out worse than the exclusion is worth.

## D-21 — The embedded database is SQLite

**Chosen:** SQLite, with its full-text extension serving [D-5](search.md).
**Rejected:** a pure-Rust embedded key-value store paired with a separate index; a client-server database.

**Why.** This document and [search](search.md) already described SQLite without naming it — one writer at
a time, write-ahead logging, a built-in full-text index, an optional trigram index. Naming it is not new
information; it is the difference between a decision a reader can act on and one they must infer.

The convention in this documentation set is that a dependency is named where the choice **is** the
architectural decision. That is the case twice over here. D-5 chose "the embedded database's full-text
index" over a dedicated search engine, and that sentence is unactionable without knowing whose index, with
what ranking function and what tokenizer. D-6's entire argument rests on single-writer semantics and
per-file isolation, which are properties of this engine rather than of embedded databases generally.

A key-value store with a separate index was rejected for the reason D-5 already gives: a second index is a
second consistency problem and a second memory budget.

**What it costs:** a C dependency in a project that otherwise argues hard for Rust on hostile-input paths.
The mitigation is that the database never parses attacker-controlled bytes — everything reaching it has
already been through the [pipeline](../rendering/pipeline.md) — so it is not on the surface D-8 is about.

**Contestable because:** D-5 concedes that ranking quality is where this choice is weakest, and ranking is
the product. Naming the engine here makes that weakness concrete rather than resolving it.

## Entities

Per-account, unless noted.

| Entity | Holds | Notes |
|---|---|---|
| Account | provider, display name, declared capabilities, attachment-presence backfill position | one row; the file *is* the account. The backfill position is the attachment-presence debt [provider model](../mail/provider-model.md) describes for an account that comes to declare presence *with the envelope* while it already holds mail: absent when nothing is owed, otherwise the identity of the last message whose presence was asked for again, so a pass cut short resumes after it rather than starting over |
| Folder | local identity, remote identifier, semantic kind, display name, retired flag, parent folder, standard flag | kind is semantic, never a display name — see FR-5. Local identity is what FR-43's watched set and the per-folder notification rules key on, per [D-83](../mail/sync-engine.md); the remote identifier is an attribute, for the reason it is one on Message. The parent is held by local identity, as the provider nests the folder; the standard flag is whether the provider declares the folder one of its own, which is wider than the semantic kinds FR-5 names |
| Folder unread count | per folder: how many of the messages it holds are not marked read | kept by the store in the transaction that changes the mail, never counted when asked for ([D-152](../architecture/view-protocol.md)); D-51's overlay is not in it and is laid over it when it is read. Derived, so a migration can always make it again |
| Folder sync state | per folder: state, cursor, validity identifier, last successful sync, degradation reason | one row per folder; the state is one of the six [D-82](../mail/sync-engine.md) enumerates, and the other columns are only meaningful in some of them |
| Message | remote identifier, internet message identifier, fallback identity digest with its rule version, thread identifier, location, sender, recipients, subject, received time, origination date, flags, attachment presence, size, snippet | a body, when one is cached, is a Cached body row rather than part of this one; received time is the server's and is what [D-55](../architecture/presentation-layer.md) orders on, while the origination date is the sender's `Date` header and is only displayed; the snippet is present only where the account declares a snippet source, and is bounded by L-16; the digest is computed at ingest under D-44. Location and flags are the **base** state [D-51](../mail/mutations.md) defines; the pending overlay is held with the queue, not here |
| Cached body | per message: the provider's description of its parts, the bytes of the parts an open fetched, their cost against the budget, the last-opened time, and the retired mark | the body cache of [NFR-14 and D-102](cache-and-blobs.md); absent is FR-12's *not cached*. Kept apart from the message row so the envelope reads that list scrolling makes never pass over a body, and removed with its message |
| Thread | local identity, remote thread identifier, normalized subject, last activity, message count | scoped to the account — see [threading](../mail/threading.md), which owns the local identity under D-103 and the merge rule that needs it. Last activity and message count describe the messages still held, per [D-102](cache-and-blobs.md) |
| Tag | tag identity and display name, and its membership | present only where the account declares tag support |
| Full-text index | subject, body text, sender text, recipient text | see [search](search.md) |
| Searched order | per message: received time, local identity, and its full-text index entry | D-55's order with the index's own number for each message, which a search walks ([D-81](search.md)). Derived from the two, and kept by the store in the transaction that changes either |
| Mutation queue — in the account **journal** rather than the store, per D-74 | serialized intent, intent schema version, state, attempt count, creation time, per-message sequence, expiry, and the pending overlay the intent contributes | durable across process death *and upgrades* — see [mutations](../mail/mutations.md). The overlay lives here because it is retired with the intent that created it, never independently |
| Blob reference | content hash, role | the account's claim on a shared blob; refcounts live elsewhere, see below |
| Authentication result | per message: signing domain, sender-policy and alignment outcomes | feeds the [synthetic origin](../rendering/sender-origin.md) |
| Unsubscribe destination | per message: the one address its header declares, or that it was read and declares none | what [D-138](../rendering/link-handling.md) offers when the body opens, from the cache included. Kept apart from the message row because most mail has none and the address can be long. It carries a per-recipient token, so it never leaves this database but to be shown and opened |
| Account policy | per-sender remote-content allowlist, per-sender dark-mode choice, notification rules per folder, whether the user has paused this account under [D-95](../runtime/network-conditions.md) | user decisions scoped to this account — see below |

Credentials are **not** in this list and MUST NOT be stored here. See
[encryption](encryption.md) and [credentials](../security/credentials.md).

**Contacts are not in this list either, and their absence is a decision rather than an omission.**
Display-name resolution reads the platform's own contact store on demand and keeps nothing — see
[D-41](../architecture/presentation-layer.md). A contact entity here would be the second sync domain
[scope](../product/scope.md) excludes, and a durable record of the user's correspondents that nobody
asked for.

## Policy state has two scopes, and neither was previously stored anywhere

Requirements across this documentation set assume a durable record of what the user has decided, and
until now no document said where any of it lives. The per-sender allowlist FR-8 requires, the per-sender
dark-mode persistence FR-31 requires, the per-network override FR-35 requires, the list subscriptions
FR-27 requires, the cache budget NFR-14 calls user-configurable, and the preference FR-33 hides the debug
view behind are all durable user decisions with no entity, no owner, and no migration coverage. That is a
gap of the same shape as the one [D-43](encryption.md) closed for the shared blob index: state that
belongs to no account, and is therefore reached by no rule written per account.

**Two scopes, and the split follows erasure.** State that is meaningless without its account is
per-account and lives in the account database, so that FR-4's removal takes it with everything else.
State that outlives any one account is installation-scoped and lives in a single installation store
beside the shared blob index.

| Scope | Holds | Erased by |
|---|---|---|
| Account policy | per-sender allowlist, per-sender dark-mode choice, per-account and per-folder notification rules, the watched folder set under [FR-43](../runtime/scheduling.md), and the backfill's resume position | [FR-4](../mail/accounts.md) account removal, as part of the database |
| Installation policy | filter-list subscriptions and custom rules, per-network overrides keyed by network identity, cache and data budgets, the FR-36 accounting window, its running counters and the installation-scoped traffic D-96's rule charges there, quiet-mode and notification defaults, dark-mode default, the debug-view preference, and the view state [D-72](../architecture/lifecycle.md) makes durable, and the saved searches [FR-44](search.md) keeps at the user's request | uninstallation only — except a saved search scoped to one account, which FR-4 erases with that account |

**The per-sender allowlist is security state, not a preference, and MUST be treated as such.** It is the
record of which senders may cause the [resource broker](../architecture/resource-broker.md) to make a
network request, so write access to it is write access to Sift's egress policy — the same reasoning
[encryption](encryption.md) applies to authenticated storage generally, arriving at the same conclusion
from a different direction. It MUST be keyed on the **attested synthetic origin** and never on a displayed
sender, which is [sender origin](../rendering/sender-origin.md)'s rule restated at the point of storage
rather than a second rule.

**The installation store is encrypted and authenticated under the per-installation secret**, exactly as
the shared blob index is, and for the same reason D-43 gives: it belongs to no account, so the per-account
keys of [D-22](encryption.md) cannot cover it, and left in the clear it is both a profile of the user's
networks and a writable handle on the allowlist's installation-wide half.

**Both stores are covered by NFR-48 below.** A migration that preserved envelopes and queued mutations
while silently discarding a user's allowlist would satisfy the old wording and still hand every sender's
images back to blocked-by-default without saying so.

## Sync state is per folder, not per account

Cursors are held per folder, not on the account. This is not an implementation detail: two of the four
providers make it structural. A delta link is issued **per folder** on Microsoft Graph, and an IMAP folder
carries both a validity identifier and its own modification sequence. An account-level cursor cannot
express either, and cursor invalidation under NFR-18 is a per-folder event — one folder's validity change
MUST NOT invalidate the account.

Advancing a cursor and applying the change it describes MUST commit in one transaction. A cursor that
advances past changes that were not applied is silent data loss, and it is invisible until a user notices
a message that never arrived.

## D-129 — A message in no location is re-checked by identifier, not aged out

Per-folder sync has a blind spot, and it is not small. A message held in **no location** is named by no
folder's delta, so nothing a delta does can remove it. FR-21's server-side search writes such a row: it
stores a hit whose envelope names no folder the account enumerates — every archived Gmail message is one,
because archiving is the absence of a location label. Without something else, a message found this way
and later deleted on the server stays in the store, and in local search, for good.

A retired folder's messages are not this pass's. [D-83](../mail/sync-engine.md) treats them as no longer
present in that folder, but their location still names the retired folder, so they are not rows in no
location; D-83 leaves them to NFR-52's budget "in the ordinary way rather than by a special path", and
this pass does not become that special path.

**Chosen: re-check by identifier.** Every row with a remote identifier and no location is asked of the
provider again through the ordinary envelope fetch, in batches of the account's declared fetch-batch size.
What the provider answers for is refreshed as a search refreshes it, so one that now names a folder the
account knows lands there; what it does not answer for is deleted, its full-text entries with it, so local
search stops returning it in the same transaction. A row that a delta gave a location between the listing
and the answer is the delta's and is spared. So is a row in [D-102](cache-and-blobs.md)'s spared set — one
a queued intent names, or one open in a reader — read when the answer is settled: deleting the target of
a queued intent would leave that intent nothing to resolve at any flush, and the provider's silence is
not strong enough evidence to do that on. A held departure under D-44's move window has no remote
identifier and is not this pass's.

**When it runs.** After a sync of the account whose walk succeeded, while the sync still holds the
adapter, and only where at least L-41 has passed since the account's last re-check in this process — so
the first sync after launch runs it and the next a day later. It is skipped while the account
is paused, and in every network tier but Unrestricted and Conservative: nobody asked for it, so Minimal
defers it ([D-132](../runtime/network-conditions.md)). A batch the provider fails stops
the pass with nothing deleted for it; the next pass is L-41 away. There is no timer of its own: the pass
rides the poll the coalesced scheduler already fires, as D-25 requires. The last re-check's time is held
in memory, not stored.

**Rejected: evicting after a stated age.** An age says nothing about whether the server still has the
message, so it deletes a hit the person may open again tomorrow and keeps a deleted one for the whole age.
It would also need an age kept per row that no other rule reads. NFR-52's eviction still bounds these rows
with every other envelope; this pass bounds how long a deleted one outlives the server's copy.

**What it costs, said plainly.** One envelope request per batch per account per L-41, for as long as the
account holds rows in no location — which for an account that searches its archive is permanently. And
the provider's answer is read as presence: an adapter that skips an item for any reason, including a
per-item throttle inside a batch, makes this pass delete a row the server still holds. That loses nothing
on the server, and nothing the person decided, because a row a queued intent names is spared — the row is
a cached search hit, and the next search that matches it brings it back — but it is a deletion on
evidence weaker than a delta's.

## The shared blob index owns refcounts

The blob store is shared across accounts and content-addressed, so a reference count is a property of the
*store*, not of any one account. It therefore lives in a **shared blob index** alongside the store — hash,
size, last use, count, and the image classification derived from the content under
[dark mode](../rendering/dark-mode.md) — while each account database holds only its own references. The
index is encrypted under the per-installation secret in [D-43](encryption.md); it belongs to no single
account, so the per-account keys of [D-22](encryption.md) cannot cover it.

This split needs an ordering rule, because the two are separate databases and cannot commit atomically:

- **On add**, write the account's reference first, then increment the shared count.
- **On remove**, decrement the shared count first, then drop the account's reference.

Both orders fail toward **over-counting** — a blob retained that could have been collected — never toward
under-counting, which would free bytes another account still points at. Over-retention is bounded by the
hard cap in NFR-14, so the failure mode costs disk that eviction was going to reclaim anyway.

A refcount rebuild from the union of all account references MUST exist, and MUST run after abnormal
termination. **It MUST also collect blob files the index does not name**, which
[D-77](cache-and-blobs.md) requires for the reason eviction cannot: eviction reads the index, so a file
with no row is disk no budget can see. It is a repair path, not the collection mechanism; collection
itself runs as part of eviction per NFR-14 in [cache and blobs](cache-and-blobs.md).

## Identity

Local identity is Sift's own, assigned on ingest. Remote identifiers are attributes, not keys, because
[one provider's identifiers change on move](../mail/providers/microsoft-graph.md) and IMAP identifiers are
only unique within a folder generation.

**The internet message identifier is not reliably unique.** Some servers and some senders duplicate it,
and some omit it. Any deduplication or cross-folder join keyed on it MUST have a defined fallback and MUST
NOT assume uniqueness. That fallback is D-44 below.

## D-78 — Local identity is globally comparable and time-ordered, without coordination

**Chosen:** local identity is a fixed-width value generated per account with no cross-account
coordination, ordered by generation time, unique across every account in an installation, never reused,
and stable for the life of the message.
**Rejected:** a per-database row identifier; a per-account counter; a single installation-wide counter.

**Why this is not an implementation detail.** [D-55](../architecture/presentation-layer.md) makes local
identity the tiebreak for the unified inbox's sort, and argues that a merge over independently mutating
per-account streams *"needs a **total** order"*. Under D-6 each account is a separate file with no
cross-account SQL, so a per-database row identifier or a per-account counter
gives values that collide constantly across accounts — five accounts all have a message number seven.
D-55's tiebreak then does not break ties; it produces an ordering that depends on the order accounts
happened to be merged, which is exactly the instability D-55 says it must not have.

**Why not one installation-wide counter.** It is the obvious repair and it is the wrong one: it puts a
write to a shared store on the ingest path of every message in every account, which serializes the
parallel writers D-6 exists to provide and makes the installation policy store hot during the one
operation — [D-53](../mail/sync-engine.md)'s backfill — that is already
the heaviest thing Sift does.

**Why time-ordered rather than random.** A random identifier would satisfy uniqueness and total order and
would make the tiebreak arbitrary. Ordering by generation time makes it *meaningful*: two messages the
server stamped with the same received time are ordered by which Sift ingested first, which is the closest
thing to a real answer available and is stable across restarts and across the merge. It also keeps
identities that are adjacent in time adjacent in the store, which is the access pattern the list has.

**Stability, and its one exception.** Local identity is stable for as long as the message exists in that
account, which is what [view protocol](../architecture/view-protocol.md) already permits a shell to rely
on for selection, the undo stack and notification click-through. **It is never reused after deletion**,
so a stale identity resolves to nothing rather than to a different message — the failure that would turn
a queued intent or a notification into an action on unrelated mail. The exception is D-44's: a move that
does not corroborate to exactly one candidate presents as a delete plus an arrival, and the arrival has a
new identity.

**What it costs:** a wider key than a row identifier, in every index and every foreign reference in the
store, and in every row crossing the [C ABI](../architecture/view-protocol.md).

**Contestable because:** the width is paid everywhere and the property is needed in one place — the
unified inbox merge. An installation-wide counter would be narrower and is only rejected on a contention
argument that has not been measured, and D-4 itself concedes the unified inbox is the feature to cut if
the merge dominates. If it is cut, this decision loses its reason.

## D-44 — Identity joins are corroborated, and an uncorroborated join does not happen

**Chosen:** the internet message identifier narrows a join's candidates and never keys it; the result is
corroborated against a **fallback identity digest** stored per message; and a candidate set that does not
reduce to one resolves to distinct messages.
**Rejected:** a normalized-header digest promoted to a second identity key; accepting the ambiguity and
never joining at all.

Three documents required a fallback here and none defined one — [threading](../mail/threading.md)'s
reconstruction, the cross-folder join above, and the move join on
[Microsoft Graph](../mail/providers/microsoft-graph.md). All three are joins *within one account*, because
threading forbids merging across them, and that is what lets one rule serve all three.

**Every join is scoped before it is keyed.** Candidates are drawn from within one account and from the
bounded set the join's own context supplies: the reference chain for FR-11 reconstruction, the
conversation identifier for the Graph move join, the sibling folder for a cross-folder join. Sift MUST NOT
discover a join by scanning a store for identifier equality. Scoping is what does the work; the identifier
only orders the candidates within a scope that was already small.

**The digest corroborates a candidate; it does not key one.** The digest is taken at ingest over a
normalized tuple — originator address, origination date, normalized subject with its whitespace made
insignificant, and the message's own reference chain — chosen because those are what a compliant relay
carries unchanged, which the measurement below now supports for the transformations it names. It MUST be
used only to confirm or reject a candidate the scope already proposed. Promoted to a key, it would join a
mailing-list copy to a direct copy of the same mail, which is right for deduplication and wrong for the
move join, where the two are separate objects the user can move independently.

**Ambiguity resolves to distinct messages.** Where the identifier is absent, or the candidate set is not a
singleton after corroboration, Sift MUST NOT join, and MUST record the near-miss for the FR-33 debug view
rather than passing over it silently.

**Why.** The two failure directions are not symmetric, so a rule that must guess should default to the
recoverable one. A missed join shows a message twice, or shows two threads where there should be one: it
is visible, the user can see both copies, and nothing is destroyed. A false join collapses two distinct
messages into one entity — and because FR-13 intents act on the entity, the next archive or delete reaches
mail the user never saw. Failing to merge is a display defect; merging wrongly is data loss wearing a
display defect's clothes.

**What it costs.** A fixed-size digest per message, computed on a path that already parses the headers.
Duplicates survive where a server both omits the identifier and rewrites the corroborating headers, and
that combination is not rare on the mailing lists where the problem is worst. On Microsoft Graph, a move
that cannot be resolved presents as a delete plus an arrival, so local flags and read state for that
message do not survive it. Changing the normalization rules is a reindex of one column, not a resync,
which is what keeps this inside NFR-48.

**What the measurement found.** The tuple is measured against a header-transit corpus checked into the tree
beside the digest. It is not part of the [reference environment](../product/reference-environment.md)'s
fidelity corpus, which holds bodies for rendering, but it follows the same provenance discipline D-115 sets
there: every group records whether it is captured or constructed, and what documents it. Each of its groups is either one
message observed at several points in transit, or two distinct messages one scope could propose together,
and each records which elements agree and whether the digest does; the corpus's own test recomputes both
under the current rule, so the recorded result cannot drift from it. Every group is constructed, so what
follows is a statement about the transformations the corpus names, not a frequency in real mail.

- **Survival.** Origination date and reference chain survive every transit group, and the originator
  address survives every one except the list redistributions that rewrite From (below): trace and
  signature fields added by a relay hop, a refolded chain, a date re-emitted in another zone or with an
  obsolete zone name, an address whose case a gateway changed, a display name re-encoded or rewritten from
  the obsolete comment form. The first measurement found the subject was the weak element:
  a relay that folds with a tab, a folder that inserts a space, and a gateway that strips trailing spaces
  each diverged the digest on mail that was otherwise unchanged. The subject's whitespace is therefore
  insignificant — every run is one space and the ends are trimmed — and that change is the digest's second
  rule version under D-104.
- **Where it still diverges.** Only across list redistribution: a subject prefix, a From rewritten so the
  list's copy passes the sender's DMARC policy, or both. The sender's own copy and the list's copy then stay
  distinct, which is the recoverable direction and the one this decision already names as its cost.
- **Collision.** Distinct messages collide only when sender, subject and chain agree and the date either
  agrees to the second or is absent from both — automated mail: an appliance that reuses one message
  identifier and sends twice in one second, or a sender that omits the date. A collision becomes a wrong
  join only where the two also share an identifier within one scope and are the only agreeing candidate,
  which the first case does and the second may.

Neither retreat condition is met: nothing diverges across an ordinary relay hop, and the collisions are
confined to senders whose messages carry no discriminator the tuple could use. Encoded-word decoding is
outside the measurement — the tuple is taken over the values an adapter hands over, and decoding is the
adapter's — and so is the Microsoft Graph move join, whose adapter does not yet construct an envelope.

**Contestable because:** the corpus that supports the tuple is constructed, so it proves only the
transformations its author catalogued, and [R-5](../open-questions.md) stays open against the frequencies
until captured mail measures them. If captured mail shows the tuple collides materially, or diverges across
an ordinary relay hop, the retreat is the rejected third option: never join. That costs duplicate display
and the Graph move, and nothing else, which is why it is a retreat rather than a redesign.

## D-32 — Migrations are versioned, forward-only, and never resync

**Chosen:** a schema version stamped in each account database, ordered forward-only migrations, and a
refusal to open a database newer than the running binary understands.
**Rejected:** an additive-only schema that any version can read; dropping and rebuilding derived state on
schema change.

**Why.** No migration story existed at all, in a design that has a durable queue of **serialized intents
outliving upgrades** and a stored capability set that will gain fields. That is not a gap that stays
theoretical past the second release.

Refusing to open a newer database matters because Sift is user-installed software that can be downgraded,
and silently reading a future schema is how a downgrade corrupts data instead of merely failing.

Additive-only was rejected because the schema accretes dead fields permanently and old and new code
disagree about which are authoritative — a subtler failure than a migration that runs. Rebuild-derived-
state was rejected because rebuilding a full-text index over 500,000 messages is exactly the visible,
expensive, network-free-but-not-free resync that NFR-18 works to avoid.

**Forward-only means the chain has no natural end, and one is stated elsewhere.** A build must migrate
from whatever it finds, and [D-33](../product/platforms-and-distribution.md) removes any ability to make
a user upgrade — so without a bound the chain reaches back to the oldest build still installed, forever.
[D-62](../build/packaging.md) bounds it with a stated migration floor and makes advancing that floor a
deliberate amendment. Nothing about forward-only changes; what changes is that the obligation it creates
is now owned by something.

**Contestable because:** forward-only means a downgrade is unsupported once a migration has run, and the
only recovery is account removal and resync. For a cache-shaped store that is defensible; a reader who
finds it indefensible should argue for reversible migrations, not for additive-only.

**The store is cache-shaped in every place but one, and that is where this costs something.** NFR-48 below
preserves queued mutations across an *upgrade*. Nothing preserves them across the downgrade this decision
makes unsupported, because the stated recovery is removal and resync, and a resync restores what the
provider knows. A queued mutation is exactly what the provider does not know yet. So a downgrade after a
migration discards writes the user watched succeed — the one failure [mutations](../mail/mutations.md)
says the queue exists to prevent, arriving down a path that document does not cover.

That is not an argument for reversing D-32. It is a requirement on the recovery path: removal-and-resync
after a refused open MUST drain or export the queue before it destroys the database, and MUST NOT do
neither silently. The exposure is also uneven across channels, which is worth knowing before judging how
theoretical it is — the Mac App Store offers users no way to downgrade, while Homebrew Cask and Flatpak
both do. See [platforms and distribution](../product/platforms-and-distribution.md).

**NFR-48.** A schema migration MUST preserve envelopes, cached blobs, queued mutations together with the
pending overlays [D-51](../mail/mutations.md) attaches to them, and **both scopes of policy state above**,
and MUST NOT require a resynchronization from the provider. Serialized intents carry their own
version so that an intent enqueued by an older build remains executable after upgrade.

**An intent the executing build does not recognise MUST be quarantined and surfaced — never dropped, and
never guessed at.** This is the other half of forward-only migration. Refusing to open a newer database
prevents the common downgrade, but an intent can also be unrecognised without a schema change: FR-13's
list is closed today and D-40 has already extended it once, so a build that predates an intent type may
still meet one in a queue it can otherwise read. Dropping it silently loses a mutation the user watched
succeed, which is the single failure [mutations](../mail/mutations.md) says the queue exists to prevent;
executing a best guess at it is worse, because the guess is a write to the user's mail. Holding it,
showing it in the queue under FR-34, and letting a later build execute it is the only option that loses
nothing.

## D-104 — Everything Sift can misread carries a version, including the two it forgot

**Chosen:** the two installation-scoped stores carry schema versions and the same forward-only,
refuse-a-newer-store rule as account stores; and D-44's fallback identity digest carries the version of
the rule that produced it, with a comparison across versions counting as **no corroboration**.
**Rejected:** versioning account stores only; an unversioned digest reindexed in place.

**Why the installation stores.** D-32 above stamps a version *"in each account database"*. The shared
blob index and the installation policy store are databases of the same engine, holding refcounts, image
classifications, the network-override map, the FR-36 counters, and the installation-wide half of the
per-sender allowlist — which this document calls **security state**. They had no version, no migration
ordering, and no rule against a downgrade opening them. **A downgrade silently reading a newer policy
store is the exact failure D-32 exists to prevent, reaching the one store that holds egress policy**, and
it was outside the rule only because the rule was written per account.

**Why the digest.** D-44 says changing the normalization rules is *"a reindex of one column, not a
resync"*, which is true and leaves a window during which some rows carry the old digest and some the new.
Without a version on the value, a comparison across that window is a comparison of two different
functions' outputs — which does not fail loudly; it **fails to corroborate**, silently, so joins that
should succeed quietly resolve to distinct messages for the duration of the reindex.

Recording the version makes the mixed comparison explicit, and the answer is D-44's own: a comparison it
cannot make is not corroboration, so the candidate set stays ambiguous and the messages stay distinct.
That is the same safe direction, arrived at deliberately rather than by accident.

**What it costs:** a few bytes per message and two more version stamps to migrate.

**Contestable because:** the digest version will change approximately never, so this is a permanent
per-row cost against a one-off event. The answer is that the one-off event is a reindex over every
message in every account, and the cost of getting it wrong is joins failing quietly for as long as it
runs.

## Durability

The store runs in write-ahead-logging mode with a durable commit, satisfying NFR-16 in
[mutations](../mail/mutations.md). The store is authoritative; the [cache tier](cache-and-blobs.md) is not.
