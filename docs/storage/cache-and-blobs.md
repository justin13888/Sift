# Cache and blobs

**Owns:** D-23, D-57, D-73, D-77, D-102, D-141, FR-10, FR-12, NFR-14, NFR-49, NFR-52, NFR-53.

## The cache is not the source of truth

The local cache is a **bounded, evictable tier**. The provider is the source of truth. Anything the cache
holds may be discarded at any moment — under [memory pressure](../runtime/memory-pressure.md), under a
disk budget, or on eviction — and the application MUST remain correct when it is.

This framing is what permits aggressive shedding without a correctness argument each time.

## Tiering

**Envelopes are kept for as long as their own budget allows**, which in practice means far longer than any
body. They are small, and they are what makes list scrolling instant. An account whose envelopes are
retained is browsable and searchable offline even with no bodies cached at all.

They were previously described as retained *indefinitely*, and that was the one place this documentation
set contradicted its own hard constraint. See NFR-52.

**Bodies and attachments are bounded.** Default budget: 90 days or 2 GB, whichever binds first, evicted
retired-first and then least-recently-opened under D-102. The budget is user-configurable.

The ninety days is wall-clock age and the last-use ordering is recorded on the same clock, so that the two
halves of one policy cannot disagree after a time correction. This is the opposite choice from the
[timing wheel](../runtime/scheduling.md), and deliberately: a retention policy is about calendar time,
while a deadline is about elapsed time.

## The body cache

**What an open fetches is kept, and nothing else** — save D-73's prefetch, which on an unmetered network
fetches what an open *would* fetch for a few of the newest unread inbox messages, and for the two beside
the one being read, and keeps it the same way, as a body nobody has opened yet. A body is cached because somebody read it (D-73): the
entry holds the provider's description of the message's parts and the bytes of the parts the open
actually asked for — the chosen body, and the wrapper part a sealed message needs told apart — with the few
fields of an invitation's event that [FR-45](../rendering/pipeline.md) shows. Never an attachment, which is
fetched only when asked for. The next open of the message reads the entry and asks the
provider nothing, which is what makes FR-12's offline read true for a message once opened. An entry that
cannot be read back is a miss and is dropped, because the cache may discard anything.

**Each entry carries a last-opened time and a retired mark.** The time is wall-clock, the clock the ninety
days is measured on. The mark says the message is held only in Archive or Trash, or in no folder at all —
mail the person has put away — and it is recomputed from where the message is after every sync.

**Bodies are inlined in the account database rather than written to the blob store.** A body part is
bounded by [L-1](../limits.md), which is the small-part case the blob store's own description inlines; the
account database is already sealed page by page under [D-76](encryption.md), so a cached body is encrypted
at rest exactly as the envelope beside it is. Inside that database the bodies are kept apart from the
message rows, so the envelope reads that list scrolling makes never pass over one, and they go with their
message when NFR-52 evicts it. Attachments, which L-1 does not bound, remain the blob store's.

**The cache reports itself** — live bytes, entries, budget, hits, misses and evictions — in the same
report every declared cache gives, read by the runtime panel and the harness. **It has nothing for the
[pressure governor](../runtime/memory-pressure.md) to shed**: its entries are on disk and none is held in
memory beyond the open that read it. Its figure is a disk figure for the same reason, and is not counted in
the memory residual.

## Blob store

Bodies and attachments live in a **content-addressed store on disk**, keyed by a **keyed** cryptographic
hash of the plaintext content — see [D-43](encryption.md), which explains why a bare hash of the
plaintext is not usable as the address — with small parts inlined into the account database instead.
Blobs are reference-counted and collected when their count reaches zero; the count is held in the shared
blob index and its ordering rules are in [data model](data-model.md).

Content addressing gives deduplication for free, which matters more in mail than elsewhere: the same
attachment arrives repeatedly, in multiple accounts, forwarded and re-forwarded. It also makes the
[image classification](../rendering/dark-mode.md) keyable by content hash.

**"Classified once ever" is a claim about durability, and it therefore needs a durable home.** A
classification is the output of a full decode — the one expensive operation
[D-29](../rendering/content-blocking.md) exists to avoid — and it is a pure function of the bytes, so
recomputing it is waste rather than correctness. If it lived only in an in-memory cache, the L1 shed tier
in [memory pressure](../runtime/memory-pressure.md) would discard it and "once ever" would be false in
exactly the conditions under which decoding is least affordable.

Classifications are therefore held in the **shared blob index**, beside the hash, size, last use and
reference count already recorded there — see [data model](data-model.md). The in-memory classification
cache is a read-through cache over that record, declared and budgeted and sheddable like any other; the
record beneath it is not. It is a few bytes per distinct image, it is evicted with the blob it describes
rather than on its own schedule, and it is encrypted under the per-installation secret with the rest of
the index under [D-43](encryption.md). A recorded outcome that is not a classification — no safe
decoder, a failed or refused decode, a caught panic — is not a function of the bytes alone, so it is held
with the build that reached it and is re-attempted once by any other build, as
[D-29](../rendering/content-blocking.md) states.

Reference counting is what makes [account removal](../mail/accounts.md) correct rather than approximate.

## D-77 — A blob is a chunked, sealed file whose name is its address

**Chosen:** a blob is stored as a sequence of independently sealed chunks under one header; its filename
is its content address and it is placed in a directory fan-out derived from that address; a decrypt
failure discards the file, and the plaintext hash is **not** re-verified on read.
**Rejected:** one authenticated seal over the whole blob; a flat directory; storing blobs under a
per-account name.

**Why chunks rather than one seal.** [L-14](../limits.md) permits a blob of 2 GB, and a single seal over
the whole file makes it unreadable until all of it has been read and authenticated. Three things in this
design already need less than the whole file: FR-10's hand-off to the platform's preview facility,
[NFR-39](../runtime/network-conditions.md)'s byte ceiling on a single fetch, and a body part that streams
into the pipeline under [NFR-19](../rendering/pipeline.md)'s never-materialize-a-large-part rule. A
whole-file seal forecloses all three, and would do it invisibly — everything works until the first large
attachment.

**Chunks inherit [D-76](encryption.md)'s nonce rule exactly**, with the chunk index taking the place of
the page number and the same durable counter beneath it. A blob is written once and never rewritten, so
the reuse hazard is smaller here than in a database — but "smaller" is not a construction, and one rule
for both is what makes it reviewable.

**Why the filename is the address.** The address is already a keyed hash under
[D-43](encryption.md), which is what makes it safe to expose: it is not derivable by anyone who does not
hold the per-installation secret, so the filename discloses nothing about the content to a filesystem
observer. That is the property that lets the store be a flat mapping from address to file with no index
lookup on the read path. A per-account name would defeat [D-22](encryption.md)'s deduplication, which is
the entire reason the store is shared.

**Why a fan-out.** A single directory holding hundreds of thousands of entries is a performance cliff on
some filesystems and an operational hazard on all of them. The fan-out is derived from the address so it
requires no state to compute, and its depth is one more thing that is fixed at first release, because
[platform baseline](../product/platform-baseline.md) records that the on-disk layout *"is published in
the Cask zap stanza and depended on by every installed copy"*.

**Why the plaintext hash is not re-verified on read.** The authenticated seal already proves the bytes are
the bytes Sift wrote, under a key an attacker does not hold. Re-hashing proves the same thing again, at
the cost of reading the whole blob before yielding any of it — which is exactly the property chunking
exists to provide. **The two failures are different events and only one of them is real**: a decrypt
failure means the file was tampered with or corrupted, and a hash mismatch on correctly-decrypting bytes
would mean Sift stored the wrong content under an address, which is a defect rather than an attack. The
second is worth asserting in tests and not on every read.

**A blob that fails to authenticate is deleted, not repaired**, and its reference count is left alone —
the accounts still legitimately reference that content; they simply do not have it. The next fetch
re-downloads it. This is D-73's discardability doing the work again, and it is why a corrupt attachment
is a re-download rather than an error.

### Orphans in both directions, and only one of them is a leak

Reference counting handles the case the design already names: a count reaching zero collects the file.
Two other states exist and neither had a rule.

**A file with no index row** — a write that completed after the crash that lost its index entry, or a
file left by a partial download. It is invisible to eviction, because eviction reads the index, so it is
unbounded disk that NFR-14's budget cannot see. **The refcount rebuild [data model](data-model.md)
already requires after abnormal termination MUST also collect files the index does not name**, which is
the same pass and the same trigger.

**An index row with no file** — a file deleted beneath Sift, or the failure above already handled. It is
harmless and MUST NOT be an error: the row is dropped and the content is treated as not cached, which is
a state FR-12 already has and the user already understands.

The asymmetry is the point. A missing file is a cache miss; a missing row is a leak, and a leak in the
one place D-73 says the user may throw everything away is the failure that makes them unable to.

**What it costs:** per-chunk overhead, a header format that joins the identifier register in permanence,
and a collection pass that must walk the store's directories rather than only its index.

**Contestable because:** chunking is complexity bought for large attachments in a client that does not
send mail and whose users mostly receive small ones. If the corpus shows the large-attachment case is
rare, a whole-file seal is simpler and the preview hand-off could copy to a temporary file instead —
which is a real alternative, and a worse one only because it writes plaintext to disk to avoid reading
ciphertext from it.

## D-23 — BLAKE3 as the content address

**Chosen:** BLAKE3, both as the store's key and as the input to the convergent blob keys in
[D-22](encryption.md).
**Rejected:** SHA-256, with or without a hardware-acceleration requirement.

**Why — and the first thing to record is what this decision is *not* about.** Blob hashing is dominated by
I/O in every realistic case. Hashing a typical body is a rounding error against NFR-3's 80 ms budget, and
hashing a large attachment is under two per cent of the time spent transferring it. **Nothing hashes at
idle**, so this choice has no bearing on NFR-12 or on battery. The primitive is not
performance-load-bearing, and a future reader who "optimizes" it on speed grounds is solving a problem
that does not exist.

What decided it is the absence of a hardware requirement. SHA-256 is the more conservative primitive and
is the one nobody argues about, but its competitive throughput depends on a CPU extension that arrived
late on mainstream Intel mobile parts — later than some the
[platform floor](../product/platform-baseline.md) admits. Making acceleration a hard startup requirement
could therefore exclude supported Intel machines and narrow the Linux install base, to buy back a
millisecond nobody perceives. BLAKE3 performs uniformly across the target CPUs with no
mandate at all, and its keyed derivation feeds D-22 without a separate step.

That last property turned out to be worth more than it looked. [D-43](encryption.md) keys the content
address itself under a per-installation secret, which with BLAKE3 is a mode of the same primitive rather
than a construction bolted around a different one.

**Contestable because:** SHA-256 is the primitive a security reviewer expects to find, and choosing
anything else costs a paragraph of explanation forever — this one. If that friction outweighs the
uniformity argument, SHA-256 with acceleration treated as an optimization and never as a requirement is a
perfectly good answer.

## FR-10 — Attachments

An attachment list MUST be shown with lazy download, save-to-disk, and open-with-system-handler. Opening
an executable type MUST require an explicit warning first.

**What counts as an executable type is decided from three sources, and disagreement between them is itself
a reason to warn.** The declared media type, the sniffed content, and the extension of the name about to
be written are each incomplete alone, and the platform does not consult the one a naive check would: what
happens when a file is opened is decided by its **extension**, not by the type the sender declared. A
message can therefore declare `text/plain` on a file whose name ends in an executable extension and defeat
any type-based check entirely. Sift MUST warn on the union of the three, and MUST treat a mismatch among
them as suspicious in its own right — a sender who labels an executable as a document has told Sift
something about their intent.

**Previewing an attachment through the platform's own preview facility is permitted and preferred over
building one.** It decodes hostile bytes out of process, in a component maintained by the platform, which
is strictly better than the alternative of teaching Sift to render more formats. This is a *different*
decode path from the classification decode [Q-14](../open-questions.md) was about, and the memory-safe
constraint [D-29](../rendering/content-blocking.md#where-the-bytes-are-decoded) places on that decode does
not reach it.
Dragging an attachment out to the file system is likewise permitted, and MUST carry NFR-49's provenance
marking exactly as a save does — it is the same act of writing sender-controlled bytes to disk.

## NFR-53 — A sender-supplied name never becomes a path

**NFR-53.** Sift MUST NOT use a sender-supplied filename as a filesystem path. The name written is derived
from it under the normalization NFR-54 in
[presentation layer](../architecture/presentation-layer.md) applies to every attacker-controlled string,
with path separators, traversal segments, absolute prefixes, control characters and reserved names
removed; the exact final path MUST be shown to the user before the write; and an existing file MUST NOT
be overwritten.

This is the first place Sift writes attacker-controlled bytes to a user-chosen location under an
attacker-chosen name, and no document covered it. NFR-28 in [the pipeline](../rendering/pipeline.md)
already requires decoding parameter continuations and encoded words in headers — so the *output* of that
decoding is arbitrary sender-chosen text, and it is that text which was going to become a path.

The failure that makes this a requirement rather than hygiene is the one
[link handling](../rendering/link-handling.md) already defends against for URLs: a right-to-left override
inside a filename produces a name that renders as a document and executes as a program. Showing the final
path is what makes that visible, and it is the same remedy — display the thing honestly rather than try to
detect malice.

The [threat model](../security/threat-model.md) carries the filename parameter and the save path as inputs
in its own table, which they were previously absent from.

## D-102 — Eviction spares what is live, and a fetch is staged before it is addressed

**Chosen:** eviction skips any message carrying a pending overlay or a queued intent, and any message
currently open; among the rest it takes **retired** messages — held only in Archive or Trash, or in no
folder — before anything else, and then the least recently opened; it runs in batches down to a low-water
mark rather than per insertion, after every sync's store step and after a write that takes the cache past
its budget; a thread's
aggregate figures describe the messages still held, and a thread with none is retired. A fetch is staged
outside the content-addressed store and enters it only when complete; concurrent requests for the same
content coalesce; and a transfer is checked against its declared length.
**Rejected:** evicting purely by age and budget; least-recently-opened alone, blind to where a message is;
evicting one row per insertion; writing partial content into the store under a provisional address.

**Why eviction has to see live state.** NFR-52 below evicts envelopes *"oldest-first"*, which is correct
about ordering and silent about exceptions — and two of them are load-bearing. A message with a queued
intent is the target of a write that has not happened; evicting its row leaves
[D-85](../mail/mutations.md)'s intent naming a message the store no longer has, and its pending overlay
attached to a base row that is gone. **The queue is the one thing in an account that outlives the cache**
under [D-74](data-model.md), so the cache MUST NOT evict what the queue still refers to. A message the
user is reading is the second: evicting it while it is on screen is a defect a user watches happen.

**Neither exception unbounds the budget**, which is the objection to make. An intent is bounded by
[L-17](../limits.md) and an open message is one per window, so the spared set is small and self-draining
— unlike a general pinning mechanism, which is why there is not one.

**Why retired mail goes first.** Least-recently-opened alone treats a message the person archived an
hour ago as more worth keeping than one in their inbox they opened yesterday, which is backwards: putting
mail in Archive or Trash is the person saying they are done with it, and it is the one signal about future
reads the store already holds. A retired body that is wanted again is an ordinary FR-12 fetch, not a loss.
Within the retired set, and then within the rest, the order is least recently opened.
**A prefetched body nobody has opened has no last-opened time** (D-73), so it goes before every body
somebody did open, and its age is measured from when it was stored; the open that reads it gives it one.

**Why batches and a low-water mark.** NFR-52 says eviction is *"driven by the budget rather than by a
periodic sweep"*, which taken literally means a store at its cap evicts on every insert — during
[D-53](../mail/sync-engine.md)'s backfill, that is an eviction per envelope for as long as the backfill
runs. Evicting in batches down below the cap gives the same bound with a fraction of the work, and it is
the same hysteresis argument [D-93](../runtime/memory-pressure.md) makes for shed tiers. For the body cache
the low-water mark is 90% of the budget, a hypothesis like every number here. A pass runs after every
sync's store step, which is when retired marks change; and after a write that takes the cache over its
budget, so the cap holds while sync is paused or the network is gone — the low-water mark is what keeps
that second trigger from becoming a pass per open.

**A thread describes what is held.** [Data model](data-model.md) gives a thread a message count and a
last activity, and eviction changes both. They describe the messages the account still holds, and a
thread whose members are all evicted is retired with them — the alternative is a thread row claiming
messages that are not there, which is a search result that opens onto nothing.

**A re-delivered message is discovered, not arrived.** Mail evicted and later re-fetched arrives at
ingest looking new, and [FR-23](../architecture/ui-shell.md) defines new as *delivered* rather than
discovered. Re-ingest after eviction is a rediscovery, exactly as
[D-84](../mail/sync-engine.md)'s recovery is, and it MUST NOT notify — otherwise a user's cache filling
up is a burst of notifications about mail they have already read.

**Why a fetch is staged.** A blob's address is a hash of its complete content, so **it is not known until
the last byte arrives**. Writing partial content into the content-addressed store therefore requires
inventing a provisional name, which is a second naming scheme in the one place
D-77 says there is one. Staging outside the store and moving in on completion keeps the store's
invariant — every file in it is complete and named by what it contains — and makes an interrupted fetch
leave nothing the store has to reason about. Interrupted stages are collected by the same pass that
collects orphans under D-77.

**A body enters the cache only once its open has fetched it whole**, which is the staging rule applied to
the body cache: an open that fails part-way writes no entry, so there is never a partial body to read back.
Two concurrent opens of one message write the same entry twice rather than coalescing, which costs a
duplicate transfer and never a damaged entry, because the write replaces rather than appends.

**Concurrent requests for the same content coalesce**, because two accounts holding the same attachment
is the case [D-22](encryption.md)'s deduplication exists for and is exactly when both are likely to want
it at once. They share one transfer and each takes its own wrapped key.

**A transfer is checked against its declared length.** [L-10](../limits.md) does this for images and
nothing did it for attachments — so a sender who declares a small attachment and sends an endless one
meets [L-14](../limits.md)'s 2 GB bound and nothing sooner. Enforcing the declared length as well means
the mismatch is caught at the point it becomes a mismatch, which is also the point at which it is
evidence rather than a resource problem.

**What it costs:** eviction that must consult the queue, a staging area outside the store, and a
coalescing table on the fetch path.

**Contestable because:** sparing messages with queued intents means a store at its budget can grow past
it, briefly, by the size of the queue's working set. That is a real violation of a hard-capped budget,
accepted because the alternative violates something worse — and it is bounded only by L-17, which is
seven days.

## D-57 — The cache is excluded from backup; the queue is not

**Chosen:** the blob store and the account databases' cache-shaped content are excluded from the
platform's backup mechanism. **The mutation queue is not excluded.**
**Rejected:** backing up everything; excluding the whole data directory.

**Why exclude.** The store is a refillable cache of a provider's data, and it is bounded by NFR-14 at a
default of 2 GB per installation. Backing that up spends the user's backup capacity on bytes their mail
provider already holds — and it spends it on bytes that will not work when restored, because
[D-43](encryption.md)'s per-installation secret lives in the credential store and does not travel with the
files. A restored copy is either useless or, in the case the secret is genuinely gone, precisely the
orphaned store D-43 requires to be **discarded wholesale**.

**Why the queue is the exception, and why a blanket exclusion is wrong.** A queued mutation is the one
thing in the store that the provider does not know about, which
[D-32](data-model.md) already establishes when it explains why a downgrade must drain the queue first.
Excluding the whole data directory would therefore make queued triage the single unrecoverable loss in the
product, quietly, as a side effect of a storage-efficiency decision.

**This is implementable only because an account is two files.** Backup exclusion operates on files, so
"exclude the store and not the queue" is not an operation that exists while both live in one database.
[D-74](data-model.md) splits them, and this decision is what forced the split.

**Cached bodies are inside the excluded half.** The body cache lives in the account's store file, the
discardable one, so the store's exclusion covers it and it adds no third scope. A restore therefore brings
back an account with no cached bodies, which is the state this decision already describes.

**What it costs:** two exclusion scopes rather than one, and a restore that produces an account with
pending mutations and no cached bodies — a state that must be correct, and which the cache-is-not-the-
source-of-truth framing at the top of this document already requires it to be.

**Contestable because:** the first real restore onto a new machine is when D-43's orphaned-store path is
exercised for the first time, and this decision makes that path more likely rather than less by ensuring
the blobs are absent rather than merely unreadable. That is the correct outcome and it does mean the code
which has never run is the code every migrating user meets.

Attachments MUST NOT be fetched as part of message fetch. See the fetch discipline in
[sync engine](../mail/sync-engine.md). A single fetch is additionally capped by byte ceiling under
constrained network conditions — see NFR-39 in [network conditions](../runtime/network-conditions.md).

## NFR-49 — Saved attachments carry their provenance

A file written by save-to-disk MUST carry the platform's own marking for content that arrived from an
untrusted source — the quarantine attribute on macOS, so that Gatekeeper evaluates it on first open.

The reason is that FR-10's warning protects only the path through Sift. A user who saves an attachment and
opens it an hour later from their file manager gets no warning from Sift and never will, because Sift is
not involved. The provenance marking is what carries the fact forward to the system component whose job it
is — and every browser already does this, so an attachment that arrives by mail would otherwise be treated
*more* trustingly than the same bytes downloaded from the web.

Where a platform offers no equivalent mechanism, that MUST be stated in the interface rather than assumed
away: the user is then relying on FR-10's warning alone, and deserves to know it.

**On macOS the shell applies the marking itself, and does not rely on the sandbox to.** After every save it
reads the written file's quarantine properties back, sets them through the platform's own file-metadata
interface where they are absent, and reads them back again. A marking the platform already applied is left
as it is. A file that still carries none is reported to the user in the save's outcome, which is this
section's "stated in the interface" for the case where the platform refuses. Whether the sandbox would
have marked the file unaided is therefore not load-bearing — it differs between build shapes (see
[platform baseline](../product/platform-baseline.md)) — but it was checked on the Developer ID build, and
there the sandbox **does** mark a file the process writes before the shell looks, so the shell's own
marking is a backstop that changes nothing on that channel. `mise run keychain-access-probe` repeats the
check on the exported bundle, for a file in the process's own container; the QA checklist checks a file
saved through the panel into a directory the user chose.

## D-141 — On Linux a saved attachment is not marked, and the save says so

**Chosen:** Sift writes no provenance marking on Linux. Every save, and every attachment dragged out,
tells the user that this system does not mark the file as coming from someone else, so nothing will warn them
when it is opened later.
**Rejected:** writing the extended attributes freedesktop.org proposes for mail attachments; clearing the
file's permission to execute and presenting that as the marking; saying it once, in settings or
documentation.

**Why.** NFR-49 wants a marking that another part of the system acts on. The nearest thing on Linux is
freedesktop.org's [list of common extended attributes](https://www.freedesktop.org/wiki/CommonExtendedAttributes/),
read on 2026-12-25. It proposes recording an attachment's subject, sender and message identifier, so that the
message can be traced. It describes nothing that checks them when a file is opened. Writing them would look
like protection and give none, and would attach a correspondent's details to a file the user may pass on.
Whether some desktop acts on them is unverified. If one is shown to, this decision reopens.

A file is still written without permission to execute, as an ordinary file is. That is not provenance, and the
interface does not call it that.

**What it costs:** a sentence on every save, which people stop reading.

**Contestable because:** a notice repeated on every save becomes noise. It is still said each time because
the risk belongs to the file being saved, and a notice shown once is forgotten by the time it matters.

## FR-12 — Offline read, and honest state

Any cached message MUST be readable offline. The UI MUST clearly distinguish **"not cached"** from **"not
available"**.

These are different facts and conflating them is a lie of omission. "Not cached" means Sift can fetch it
when the network returns. "Not available" means the server no longer has it. A user deciding whether to
find another way to reach a message needs to know which they are looking at.

## D-73 — Offline is best-effort, and there is no floor

**Chosen:** bodies are cached because a user read them, plus opportunistic prefetch on an unmetered
network. Sift promises no quantity of mail readable without a network, and MUST NOT be built around one.
**Rejected:** a stated retention target that sync actively fills; requiring a network, and treating the
store as a pure latency cache.

**Why this needed a decision at all.** Sift's position on offline was correct in four documents and
asserted in none. This one opens with the cache never being authoritative; FR-12 above requires any
cached message to be readable; [D-58](../runtime/network-conditions.md) gives offline two tiers that
queue everything; and the mutation queue survives weeks without a network. A reader can hold all four and
still not know whether offline usefulness is a **promise**. It is not, and the difference decides whether
[D-53](../mail/sync-engine.md)'s no-bodies-during-backfill rule is a limitation to be worked around or
the design.

**Why no floor.** A guaranteed corpus of recent mail means sync fetching bodies nobody asked for — which
is the body backfill D-53 refuses, on the grounds that *"a backfill that fetches body text for half a
million messages to fill one column is a different product"*. It would also spend a user's data
allowance on a prediction, in an application whose network behaviour is otherwise governed entirely by
what the user did. Best-effort keeps FR-12's *"not cached"* state honest: it is the truthful report of a
cache, rather than the symptom of a promise that went unmet.

**Why not the other direction either — requiring a network buys nothing.** It is worth stating because
the trade looks appealing and is not: **snappiness does not come from the body cache.** The list, search
and triage are local reads off envelopes in every design, and an uncached body is already budgeted at
NFR-4's 600 ms. Requiring a network would therefore leave the store, its encryption, its eviction and its
budgets exactly as they are — the envelope cache is what NFR-1, NFR-2 and NFR-5 are about — while adding
a round trip to every message open and stranding the durable queue, which exists so that triage survives
a bad network.

**The counterweight, which is what licenses everything else.** Because there is no floor, **every byte on
this machine is discardable**, which is this document's opening claim taken to its conclusion. That is
what permits shedding under pressure without a correctness argument each time, what permits
[encryption](encryption.md) to define a strict on-disk format that refuses rather than repairs, and what
makes [D-32](data-model.md)'s removal-and-resync path an acceptable last resort rather than data loss. A
guaranteed offline corpus would have quietly withdrawn all three, because a store you promised something
about is a store you cannot throw away.

**What it costs:** a user who boards a plane without opening their mail first has envelopes, search over
those envelopes, and few bodies. That is a real disappointment and it is the honest one, since the
alternative was to have downloaded their mail on cellular to prepare for it.

**Amended — what opportunistic prefetch is.** The "plus" above was a direction with no shape, and it now
has one. **After a sync whose walk succeeded, while that sync still holds the account**, Sift fetches the
bodies of the account's newest unread inbox messages that are not already cached and were received within
[L-39](../limits.md) of now — at most [L-38](../limits.md) per sync, newest first, leaving out any message
a queued intent names. It fetches
**exactly what an open would**: the structure and the one part stage 2 chooses, through the same fetch path,
never an attachment. It runs only in the **Unrestricted** tier, which is [NFR-32](../runtime/network-conditions.md)
read as a gate rather than restated; only while the memory governor holds no shed tier, because prefetch is
the first work worth dropping under pressure; and only while the cache is under the low-water mark
D-102 above evicts down to,
so what prefetch adds never costs a body somebody opened. All of this is asked again **before every fetch**,
since any of it can change while a round trip is out.

A throttle, a transport failure or a refused credential **ends the run at once**: the next sync is the
retry, on the schedule that already exists, and a provider asking Sift to slow down is not answered with
the next request. A failure about one message skips that message. Each run that began writes one
diagnostic line — bodies, bytes, and a fixed word for why it stopped — and nothing that names mail.

**A prefetched body is not a read.** It is stored with no last-opened time, so under the budget it goes
before every body a person opened, and it ages from when it was stored; the open that reads it is what
gives it one, exactly as the cache's other entries get theirs. A message opened while its prefetch was out
is kept as the open kept it. And **a person's open comes first**: each fetch is one round trip with the
application let go of on either side ([D-122](../architecture/lifecycle.md)), L-38 bounds how long
the account stays held for it, and an open queued behind the run (D-122 as amended by #258) is served
before the next prefetch fetch, through the conversation the run already has — so it waits for the one
fetch in flight, never for the run.

**Amended (#287) — prefetch settles.** L-38 bounds one run and nothing bounded what the runs reach
together: each sync took the next L-38 uncached unread bodies, so a large unread backlog was fetched
continuously, a poll at a time, until the cache's mark or the governor stopped it. L-39's recency window is
that bound. Once the unread mail inside it is cached a run finds nothing and does not begin, and an older
unread message is fetched the way every uncached body is, when somebody opens it.

**Amended (#492) — the messages either side of the one being read.** A sync's prefetch is unread mail of
the last week, so a person moving through older mail, or mail read elsewhere, waited for the provider at
every step. A reader now names the messages beside the one it shows, at most [L-62](../limits.md) of them,
and their bodies are fetched on the same terms: exactly what an open would fetch, behind the same three
gates asked before each one, and kept as a body nobody has opened. Nothing is opened for it: no document,
no remote image and no attachment, and **nothing is marked read, here or on a server**.

Each choice replaces the set and choosing nothing empties it, so running down a list leaves nothing
behind it to fetch. **What a person asked for comes first**: nothing is fetched ahead while a reader's
request waits, and an open of the message being fetched is drawn from that fetch. An account that a sync
or an open has, or that is not connected yet, is passed over rather than waited for. So is one whose
server named a delay that is still running, **whoever it was named to** — an open, a flush, a sync, a
prefetch or the change stream — because the server asked Sift to wait and not one part of it
([D-87](../mail/provider-model.md)); a sync's own prefetch waits for the same delay. And so is one whose
server did not answer when it was last asked for anything ([D-137](../runtime/scheduling.md)), until it
answers something or the network path changes: a connection that is going to time out would keep the
account from the open that wants it. Any failure of the provider but a throttle gives up the set. No
diagnostic line is written, since there would be one for every message chosen.

**This does not reintroduce a floor.** L-38 bounds a sync's prefetch rather than promising a corpus; a
cache at its mark, a metered network or a pressured machine prefetches nothing, and the state a person sees
for an unfetched body is still FR-12's honest *not cached*.

**Contestable because:** "read it before you lose signal" is a workflow users should not have to know,
and a small floor — the current folder's visible screen, say — would cover most of the disappointment for
little data. The reason it is not here is that any floor makes offline a promise, and a promise makes the
cache undiscardable, which is the property the rest of the design spends.

## NFR-14, NFR-52 — Two budgets, and together they are the whole of disk

**NFR-14.** Bodies, attachments and the blob store MUST stay within the user-configured cache budget to
within 5%, and the cap MUST be **enforced, never advisory**. A cache that grows forever is not a cache. The
budget is per installation, across every account, in bytes and in days since last opened, whichever binds
first; eviction follows D-102's order, and the cache MUST report its live size. The only excess permitted is
D-102's spared set, and it is reported rather than hidden.

**NFR-52.** Envelopes, the message rows carrying them, and their
[full-text index](search.md) entries MUST stay within a second declared, user-configurable budget,
defaulting to L-20 in [limits](../limits.md), evicted oldest-first, with an envelope and its index entry
evicted together as one unit.

**NFR-14 was false as written, and the repair is a coherence fix rather than a measurement.** It said disk
was bounded by the cache budget and hard-capped, while this document retained envelopes indefinitely and
[search](search.md) indexed body text. Neither was inside the budget and nothing else bounded them, so the
one requirement bounding disk did not reach the two artefacts that grow forever — in a set whose
[hard constraints](../../AGENTS.md) open with "no unbounded cache". At the 500,000 messages NFR-5 is
stated over, the index alone is not a rounding error against a 2 GB body budget.

Two budgets rather than one widened cap, because the two tiers are evicted on different principles and
merging them would let a large attachment evict a year of envelopes. NFR-14's is least-recently-used over
things the provider will hand back on demand; NFR-52's is oldest-first over the cheap summary that makes
the client usable offline, and it is the one a user should rarely reach.

**Eviction under NFR-52 takes the index entry with the envelope, and eviction under NFR-14 does not.** A
body evicted for space leaves its indexed text in place, which is what keeps a message findable after its
body is gone — the search result is then an ordinary FR-12 "not cached" message that is re-fetched when
opened. This also preserves [D-5](search.md)'s argument that the index "cannot drift" from the messages,
because the index entry and the message row are created and destroyed in the same transaction. Only when
the message row itself goes does its index entry go with it.

Eviction MUST be driven by the budget rather than by a periodic sweep hoping to keep up, and blob
collection MUST run as part of eviction rather than as a separate hoped-for pass.

**The budget is per account, and it is measured rather than estimated.** Each account's store is its own
database and [D-53](../mail/sync-engine.md) makes the budget the bound on *that account's* first sync, so
one account's history does not compete with another's. What counts is the space the account's database
actually occupies, less the bodies NFR-14 already bounds — a per-message estimate would drift from the disk
it claims to describe. The backfill stops writing at the budget rather than writing and then evicting: a
folder's newest-first walk that has reached it can only find mail older than everything that walk has
written, which is what eviction would take first of it. The stop is the folder's, so a folder whose first
walk begins with the account already at its budget — one watched after the rest were synced — holds none of
its history, even mail newer than the oldest held elsewhere: what arrives in it afterwards is held as ever,
and its history is a server search away. Stopping instead at a received-time horizon across the account
would need every listed message's envelope fetched to learn its time, which is the request the stop exists
to save. **Raising the budget resumes the history the stop passed over**: the stop is kept on the folder with
the budget that made it, and once the budget is larger than that and the account has room under it, the
account's next sync — fired by the [single scheduler](../runtime/scheduling.md) like any other — walks the
rest of that history newest-first from where it stopped, fetching only what is not held and marking all of
it discovered, and stops again just under the new budget. Room alone does not resume it: room under the
budget that made the stop was made by evicting the oldest mail held, which is exactly what the walk would
fetch back. Everything else that adds mail — a delivery, a recovery, a server-search hit taken in — is
evicted oldest-first, in a batch after the account's sync and after a server search's ingest, under
D-102's exceptions and its low-water mark; the hits a search is about to show are spared with them. While
[D-81](search.md)'s rebuild holds the index twice, neither the stop nor the pass acts: the second copy is
gone when the rebuild has discarded the index it replaced, some steps after the swap, and history evicted
to make room for it would never be walked again.
The budget has a floor, [L-20](../limits.md)'s eighth: eviction runs down to whatever is configured and an
evicted message comes back only by being searched for, so a mistaken small value is refused rather than
allowed to empty an account's local history.

**What this costs the user is legibility, and it is owed to them.** An account whose oldest envelopes have
been evicted is no longer complete, and local search over it no longer covers everything the provider
holds. That is exactly the confusion [FR-21](search.md)'s labelling by source exists to answer, and this
is the second thing that makes it load-bearing rather than a nicety.
