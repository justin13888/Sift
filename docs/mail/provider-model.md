# Provider model

The abstraction every provider is reached through.

**Owns:** D-12, D-13, D-30, D-87, D-125, FR-5, FR-37.

## The rule

Sift MUST NOT build IMAP-with-special-cases. It defines one provider abstraction with a **declared
capability set**, and the sync engine, mutation queue, and UI plan against *capabilities* rather than
provider names.

**The UI binds to capabilities, never to provider names.** If an account declares no tag support, the tag
affordance is absent for that account. If an account's location cardinality is exactly one, "add tag"
renders as "move to folder". A `match` on provider identity anywhere above the adapter layer is a defect.
This is the only way the abstraction survives contact with a fifth provider.

## Capabilities an adapter declares

| Capability | Values | Meaning and UI consequence |
|---|---|---|
| Location cardinality | exactly one; one or more | Whether a message can be in several locations at once. Drives move-versus-add affordances |
| Tag support | none; read-only; read-write (limits are L-15 in [limits](../limits.md)) | Whether tags exist and whether they can be edited |
| Tag hierarchy | flat; nested by a declared separator character | Whether a tag's name places it beneath another tag, and by which character. The sidebar's tag tree nests only by what the account declares, so no layer above the adapter assumes a separator — see [ui-surface](../architecture/ui-surface.md). An account that declares none, or whose stored set predates the row, draws its tags flat |
| Tag identity | exact; case-insensitive; undeclared | Whether two tag names that differ only in case are one tag or two. A server whose tags are case-insensitive may return a name in another case than it was given, so whether a message already carries a tag, which decides [what a gesture changes and its undo reverses](mutations.md#fr-15--undo), is asked by this row and never by comparing spelling. *Undeclared* is an account whose stored set predates the row: a name that differs only in case is then not known to be the same tag |
| Archive semantics | remove from inbox; move to special-use folder; none | How the archive intent is realised, and whether it is offered at all. *None* is an account with nowhere to archive to: archive is absent from it rather than offered and refused ([D-98](../architecture/ui-surface.md)), and a selection spanning accounts offers archive only where every account does. An adapter may refine this row from the account's own folder list, as one whose archive needs an archive folder the account lacks does |
| Trash semantics | move to trash; flag and expunge | How the delete intent is realised |
| Permanent delete | supported or not | Whether the permanent-delete intent is offered at all — see [mutations](mutations.md), which owns its confirmation and no-undo rules |
| Thread operations | native; client fan-out | Whether a thread-level intent is one call or N — see [mutations](mutations.md) |
| Junk reporting | native report; folder move only; none | Whether report-junk and report-not-junk are offered — see [D-40](mutations.md). An adapter may refine this row to *none* from the account's own folder list, as one whose report needs a junk folder the account lacks does: the pair is then absent rather than offered and refused ([D-98](../architecture/ui-surface.md)) |
| Delta mechanism | monotonic history cursor; OData delta link; JMAP changes; QRESYNC; full scan | How [sync](sync-engine.md) discovers change |
| Push mechanism | event stream; IDLE; NOTIFY; poll only | How sync learns that change exists |
| ID stability | stable globally; stable per folder; unstable on move | Whether a remote identifier may be used as a join key |
| Server search | per FR-20 operator: free text, phrase, sender, recipient, subject, attachment presence, unread state, location, dates — each evaluated or not | What can be delegated to the server — see [search](../storage/search.md). An account that cannot evaluate free text is not asked at all, because reaching unindexed body text is what FR-21 is for. An operator the account does not evaluate is **applied locally to what the server returns**, and the search says so; it is never sent and never dropped |
| Maximum fetch batch size | integer, or unknown | How many messages one envelope fetch may name. Magnitude-valued: unknown means "plan conservatively", never "unsupported" — see the growth rules below |
| Maximum mutation batch size | integer, or unknown | How many intents one batch of [FR-17](../requirements.md)'s bulk mutations may carry. Magnitude-valued, as above. A row of its own because providers publish the read and write limits separately and they differ: one row would have to be the smaller of the two, and every bulk mutation would pay for the tighter read limit |
| Request budget | integer with a period, or unknown | The rate the provider will accept before throttling. Magnitude-valued, so unknown means "plan conservatively" — see D-87 below and the growth rules |
| Snippet source | provider-supplied; client-derived; none | Where FR-6's list snippet comes from. Three providers return a preview with the envelope and one does not — see [sync engine](sync-engine.md) |
| Authentication verdict | with the envelope; per message; none | Where FR-28's verdict on the sender comes from — see [sender origin](../rendering/sender-origin.md). Only *per message* is ever asked for one message's verdict — at first open, beside a prefetched body, or behind an open from the body cache. Elsewhere nothing asks: the verdict was stored at ingest, or there is none, and a cached open is final. The unsubscribe header ([D-138](../rendering/link-handling.md)) comes by the same route as the verdict, in the same request |
| Attachment presence | with the envelope; with the body | Where FR-20's `has:attachment` is answered from. *With the envelope* is recorded at ingest for every message, so the operator works offline over the whole mailbox; *with the body* is recorded only when a message is opened, from its structure, and a search that uses the operator over such an account says that unopened mail was not judged. An open records it on every account, and an envelope that does not say leaves what an open recorded. An account that comes to declare *with the envelope* while it already holds mail owes that mail's presence: it is asked for again after each successful sync until paid, and until then the account is treated as *with the body* by search |

Adapter responsibilities are: enumerate folders, produce a delta against a cursor, fetch envelopes,
**describe a message's structure and fetch a specific part of it**, apply a batch of mutations, expose
a change-notification stream, and **answer a server-side search with message identifiers**. Nothing more.

The seventh was absent until FR-21 was built, and its absence meant nothing above an adapter could ask a
provider to search — so the body of any message nobody had opened was unfindable, which for a new account
is nearly every body ([D-81](../storage/search.md)). It takes Sift's parsed terms rather than a provider
query string, because the translation is the adapter's and a query string written above the adapter layer
is provider knowledge where D-12 forbids it. It returns identifiers only, bounded by L-32 in
[limits](../limits.md): envelopes for the ones the store does not hold follow through the third
responsibility, and bodies never, because *Sift MUST NOT fetch whole messages* holds for a search as much
as for a backfill. Handed a term its declared capability does not cover, an adapter refuses rather than
dropping it.

The fourth was previously stated as "fetch a specific body part" alone, which named the second half of an
operation and not the first. **A caller cannot ask for a part without knowing which parts exist**, and
structure-first fetching — the rule that makes a message carrying a forty-megabyte attachment cost a few
kilobytes until somebody asks for the attachment — is precisely the claim that the structure arrives
*before* any part's bytes do. [Data model](../storage/data-model.md) already stores it as a column on the
message, so it was a value the design expected an adapter to produce and no responsibility produced.

## The capability set is open, and that is what makes a fifth provider cheap

This table will grow. [D-32](../storage/data-model.md) already anticipates "a stored capability set that
will gain fields", and D-40's junk-reporting row above is the first one added after the fact. Three rules
make that growth non-breaking, and they are normative:

**An absent capability means unsupported.** Never "assume yes", never "probe and hope". A build reading a
capability set written by an older build, or by an adapter that does not declare a given capability, MUST
treat it as declining the capability — so the affordance is absent, exactly as FR-37 already requires for
tags. Defaulting the other way would turn every new capability into a silent claim that every existing
adapter supports it.

**An unrecognised capability is ignored, not fatal.** An adapter MAY declare a capability the planner does
not know about; the planner MUST ignore it and continue, never refuse the account. This is what lets a
newer adapter's declaration outlive a downgrade, and it is the same direction of failure D-32 chose when
it refused to *read* a newer schema — decline the unknown, do not guess at it.

**A new capability value is additive within its own row.** Adding a value to an existing capability — a
third trash semantic, say — MUST leave the existing values meaning exactly what they meant. A value whose
meaning shifts is a renumbering by another name, and the same rule that protects identifiers protects
these.

**A capability that carries a magnitude declares a conservative default, never "unsupported".** The first
rule reads a missing capability as a refusal, which is right for every row that answers *can it*, and
wrong for every row that answers *how much*. The batch sizes are the rows that expose this: absent, they
cannot mean "no batching supported", because batching is not a feature an adapter opts into — it is a
limit the server imposes whether or not anyone has looked it up. So a magnitude-valued capability MUST
declare either a value with its source — published limit, measured, or conservative default — or the
explicit **unknown** state, and the planner MUST treat unknown as the most conservative value it can
operate at rather than as a refusal to plan. This is what let [Q-9](../open-questions.md) sit open in
four adapter tables without any of those tables being ill-typed, what lets an adapter whose limit is
learned at run time declare it unknown until then, and it is the rule a future magnitude-valued
capability — a rate limit, a maximum request size — inherits without further argument.

**A declared value is the one the adapter's own requests can carry, not the largest the provider
accepts anywhere.** Where the provider publishes a larger limit for a call the adapter does not make in
batch, declaring it would plan batches no request uses that limit for, and would hold a lent adapter for
that many round trips. Such a row declares a conservative default, and the provider document records
the published figure and what would let the adapter declare it. Carrying the larger figure is necessary
for declaring it, not sufficient: where a batch that large costs more than it saves — a sibling operation
with no batch form, a throttle that hands back a batch larger than the quota lets through — the row may
declare less, and the provider document says why.

**A probed capability is a cached observation, and a failed probe is not an observation.** The first rule
above reads absence as refusal, which is correct for a capability nobody declared — and wrong for one
that was declared last week and could not be re-checked today. [Generic IMAP](providers/imap.md) is the
adapter where this bites, because it is the only one whose capabilities are probed on connect: a server
that fails to answer once, or answers from behind a proxy mid-upgrade, would otherwise have the account's
tag support and junk reporting silently written down to *none* and left there. So a probed capability set
MUST be stored with the fact that it was probed and when, an unsuccessful probe MUST leave the last
successful answer standing rather than overwriting it, and a capability that genuinely disappears MUST be
surfaced under NFR-29 rather than absorbed. Absence at first contact still means unsupported; absence
after a successful contact means the probe failed, and the two MUST NOT be stored as the same thing.

Together these mean a fifth provider lands as a new adapter and new rows, with no migration for accounts
that already exist. That is the property the whole capability model is for, and it is worth more than any
individual row in the table.

## D-127 — The declared set is stored, and the adapter's word replaces it on every reconnect

**Chosen:** when an account is added, the capability set its adapter declares is stored in that
account's own store. Every time the account is handed an adapter, at a reconnect or when a job gives one
back, the adapter's current declaration replaces the set the account plans against, and a set that
changed is stored again. **An adapter that refines its table from what its server reports does not
replace a declared set until it has made that refinement** (#354): a reconnect builds an adapter that has
read nothing yet, and its bare table would put back a row the stored set already had from the server,
for the whole gap before the first sync. Such an adapter says whether its table is refined yet; until
it is, the account keeps the set it has, unless that is the undeclared set, which any declaration
improves on. An account whose stored set cannot be read plans against the **undeclared
set** until its first reconnect. In the undeclared set every row is at its most conservative: no tags, no
junk affordance, no permanent delete, no server search, no per-message verdict, a single location,
identifiers that do not survive a move, and unknown magnitudes. **A capability shape is never a
fallback for an account with a provider behind it.**
**Rejected:** falling back to a capability shape when nothing is stored; deriving the set at launch
from the account's recorded kind without an adapter; holding the set only in memory and planning
against nothing until a reconnect.

**Why.** An account restored at launch has no adapter until it reconnects, but it is planned against
before then: its affordances are drawn and a search is planned. The set it plans against in that gap
has to be the one its provider declared. Builds before this decision stored the account's kind where
its set belonged, and read that back as the richest test shape. Every restored account then offered
what that shape declares for the whole session, because a reconnect did not replace it. An account
whose provider has no permanent delete offered one, and the queue then quarantined it. A location
search was sent to a provider that refuses one. A junk *report* was offered where only a move exists,
which is the "silently does something else" that FR-39 forbids.

The undeclared set is rule 1 applied to a whole set: what nobody declared is unsupported. It offers
nothing that a declaration would have to grant, so the cost of a missing set is affordances that are
absent for a while, never an affordance that fails. The repair for an account added by an earlier build
is its first reconnect, which every restored account makes on its first sync. Nothing is re-added and
nothing is migrated. Deriving the set from the kind was rejected because it would reach the adapter's
declaration without the adapter, and that declaration can depend on what the server says when asked
(the session's published limits). The adapter is the only thing allowed to state it.

**Why it is contestable.** Between launch and the first reconnect, an upgraded account shows fewer
affordances than it has. Offline, that can last a whole session. A probed set (rule 5) is replaced by
whatever the reconnecting adapter declares once it says its table is refined, so an adapter that probes
has to say when it has probed. The converse cost: a row a new build adds to a refining adapter's table
reaches a restored account only at its first sync, not at its reconnect.

## D-87 — Throttling is scheduled, not slept, and it is degradation before it is a condition

**Chosen:** a throttling response is a first-class outcome with its own handling: any delay the provider
states is honoured **through the scheduler's timing wheel**, absent one the backoff is the scheduler's
existing exponential curve with cap and jitter, and throttling surfaces as *transient degradation* until
it is sustained enough to stop progress, at which point the account enters the existing **degraded**
condition with throttling as its stated reason.
**Rejected:** treating a throttling response as an ordinary transient error; adding a *throttled*
condition to D-49's set; sleeping for the stated delay.

**Why this needed writing at all.** Nothing in this set mentioned rate limiting. The only trace was one
sentence in [Microsoft Graph](providers/microsoft-graph.md) — that its throttling *"deserves bespoke
handling rather than a generic retry policy"* — which says a generic policy is insufficient without
establishing that one exists. Every provider here throttles, and the behaviour that follows a throttling
response is the difference between a mail client and one that gets an account suspended.

**Why it goes through the wheel, which is the part an implementer will get wrong.** A provider that
states a retry delay is handing over a duration, and the reflexive response is to wait for it. That is a
per-account sleep loop, which [scheduling](../runtime/scheduling.md) prohibits outright as *"the dominant
cause of idle battery drain"* — and it arrives disguised as protocol compliance rather than as the
pattern that rule forbids. A stated delay is a deadline; deadlines are the wheel's job, and a throttled
account contributes no wakeups of its own while it waits.

**Why the delay is a floor rather than an instruction.** The wheel coalesces, so a throttled account
resumes on the first tick at or after the stated instant, not at the instant itself. Resuming late is
always safe; resuming early is the thing that compounds a throttle into a suspension.

**Why not a new condition.** [D-49](../runtime/failure-model.md) makes the condition set closed and
precedence-ordered, and it *"reaches the user through one surface"* — so adding a value costs every
shell under [D-56](../architecture/presentation-layer.md), permanently. Throttling does not earn that,
because [failure model](../runtime/failure-model.md)'s own test is whether there is anything the user can
do: a throttle is a transient the user cannot act on, and its correct expression is the episodic notice
that document already defines. **Only when a throttle stops progress does it become a condition, and then
it is the existing *degraded* one with a reason**, which is what that condition is for.

**Throttled traffic still counts.** A throttled request consumed bytes and reached the provider, so it
counts against [FR-36](../runtime/network-conditions.md)'s accounting like any other. Excluding it would
make the burn least visible during the period the client is behaving worst.

**The declared budget is a magnitude, and inherits the rule that already exists.** The capability row
above is magnitude-valued, so **unknown** means plan conservatively rather than "unlimited" — the rule
this document already states for the batch sizes, applied to the second row it anticipated when it
said *"a rate limit, a maximum request size"* would inherit it *"without further argument"*. A declared
budget lets the scheduler pace work before a throttle rather than after it; an unknown one means pacing
against a conservative default and learning from the throttles that arrive.

**What it costs:** one more magnitude row per adapter that nobody has values for — the state
[Q-9](../open-questions.md) left the batch sizes in until it was answered — and a pacing mechanism in
the scheduler that has nothing to do with wakeups and lives there anyway because that is where
deadlines are.

**Contestable because:** pacing against a declared budget is optimization for a client whose steady-state
request rate is deliberately tiny — fifteen watched folders, coalesced — so the throttle that matters is
almost always [D-53](sync-engine.md)'s backfill, which is one burst per account per lifetime. A design
that only reacted, never paced, would be simpler and would be wrong exactly once per account, at the
worst possible moment.

## D-12 — Location and Tags are separate concepts

**Chosen:** model **Location** (where a message is) and **Tags** (many-to-many user labels) as distinct
axes, and map each provider onto both.
**Rejected:** a flat folder model with labels as a Gmail special case.

**Why.** The many-to-many concept exists on effectively every provider; only its name differs. Gmail is
the odd one out not for *having* labels but for **conflating labels with location**.

| Concept | Gmail | Microsoft Graph | JMAP | IMAP |
|---|---|---|---|---|
| Location | system labels | folder (exactly one) | mailbox ids (one or more) | folder (exactly one) |
| Tags | user labels | categories | keywords | custom keywords, where the server permits them |
| Read state | absence of an unread system label | read flag | seen keyword | seen flag |
| Flagged | starred system label | flag | flagged keyword | flagged flag |

**Ruling:** in the Gmail adapter, user labels map to **Tags**, and system labels map to **Location** —
except those the rows above have already spent on another axis. The unread and starred system labels *are*
the read-state and flagged rows of that table, so mapping them to Location as well would make a message
change location when it is read. **A system label is a Location only where no other axis already claims
it**, and the adapter enumerates the claimed ones rather than leaving a reader to infer them from a table
that says both things at once.

With that narrowing the ruling does what it was for: it matches the user's mental model, keeps location
cardinality meaningful, and makes Gmail structurally similar to JMAP rather than a special case.

Two consequences are worth stating rather than discovering. Gmail's category labels are Locations under
this rule, which is right — Gmail presents them to the user as inbox tabs, and a tab is a place a message
is rather than a label it carries. The importance label is the residual awkward case: it is neither a
place nor a user label, and which axis it lands on is an adapter decision this document deliberately does
not make, because the capability table has no per-tag granularity in which to express "a tag the user may
read but not create".

**FR-37.** Tags are a first-class concept distinct from Location, rendered only where the account declares
tag support.

## D-13 — Hand-written client subsets; no additional language runtime

**Chosen:** hand-written request and response types for **every** provider. No shim in another language.
**Rejected:** a Go or other-language sidecar to reuse an official SDK; a generated client for Gmail.

**Why.** Adding a garbage-collected runtime to an app whose primary requirement is idle footprint costs a
GC, a floor of tens of megabytes, pause jitter, and either a third process or a foreign-function boundary.
That attacks the resource targets directly, and it is unnecessary: both proprietary providers publish
machine-readable schemas, so a Rust client is a code-generation or transcription problem, not a
reverse-engineering one.

Between the two Rust paths — generate from schema, or hand-write the subset — the deciding factor is
surface area. A read-and-triage client needs on the order of 12 to 20 endpoints per provider. Graph's
published schema covers an enormous product surface and must be sliced hard before generation is viable,
so hand-writing its mail subset is smaller, faster to compile, and easier to audit, and it gives exact
control over throttling and retry behaviour.

**This decision originally excepted Gmail**, whose published schema is already scoped to one API and
tracks its own revisions, making generation the cheaper path there. Writing the adapter changed the
answer, on a ground surface area does not reach: **that schema declares 79 methods, two of which send
mail.** Generating from it would put `messages.send` and `drafts.send` into the shipped binary —
unreachable, but present — and [scope](../product/scope.md) states the no-send constraint as
"there MUST be no SMTP, JMAP submission, or provider `sendMail` code path **anywhere in any shipped
binary**". That is a structural guarantee rather than a statement about which functions get called, and
a generated client cannot honour it without a slicing step that is itself the hand-written subset.

Sift uses ten of those 79 methods. The other sixty-nine are drafts, sending, settings, filters,
forwarding addresses, delegation, push subscriptions and S/MIME — every one of them outside
[scope](../product/scope.md), and several of them things this product excludes by design.

Where clients are hand-written — which is now everywhere — CI MUST diff the hand-written types against
the current published schema and fail on drift. The schema stays the source of truth for correctness even
when it is not the source of the code.

The diff has two halves, and they run in different tiers because only one of them needs the network. The
**committed endpoint list** — the hand-written side, pinned with the schema revision it was taken from —
is checked against what the adapter actually constructs on every change, offline. The **published
document** is fetched and compared against that list in the per-integration tier, per
[D-63](../build/verification.md). An endpoint that no longer exists is drift; an endpoint that appears
in the list and sends is a defect of a different kind, and is checked for by name.

## D-30 — Rust TLS, verifying against the operating system's trust store

**Chosen:** a Rust TLS implementation, verifying certificates against the platform trust store.
**Rejected:** the platform's own TLS stack on each platform; a bundled root store.

**Why.** Every provider connection carries the user's mail and is authenticated with the user's
credentials, and TLS record parsing is remote-input parsing — the same argument D-8 makes for the core
applies here, and it argues against a large C implementation in the process.

Verification is the half that is easy to get wrong. A **bundled** root store is reproducible and
host-independent, and it breaks generic IMAP immediately: corporate inspection proxies and
enterprise-issued or self-signed certificates are routine on the servers FR-3's manual configuration path
exists to reach. Deferring to the platform trust store means enterprise policy, user-installed roots, and
administrator distrust decisions all work without Sift implementing any of them.

**What it costs:** trust evaluation differs between the two platforms in ways that are visible only on
unusual certificates, so certificate-failure behaviour must be tested per platform rather than reasoned
about once.

**Contestable because:** the platform stack would make trust behaviour exactly right by construction, and
would match what the user's other mail clients do on the same machine. That is a real argument for
consistency; it is outweighed here by keeping a parser of remote input in Rust.

## D-125 — Hybrid key exchange on macOS, classical on Linux

**Chosen:** on macOS, a cryptography provider that offers a post-quantum hybrid key exchange first and
the classical groups after it. On Linux, classical key exchange with forward secrecy, from the provider
the vendored build is known to compile. On both, the provider is named explicitly where a connection is
configured.
**Rejected:** classical key exchange everywhere, this decision's first form; the hybrid provider on both
platforms; inheriting whichever provider the process happens to have installed.

**Why it changed (#333).** A server may accept only hybrid groups, and to such a server classical key
exchange is not weaker security but no connection at all: every handshake is refused, and the account
never syncs. The constraint that kept the hybrid group out belongs to the Linux channel, so macOS was
paying for it without needing it.

**Why Linux waits.** D-33's Linux channel builds from vendored sources with no network, and the hybrid
provider has not been shown to build there. A C compiler is not what separates the two — the classical
provider and the store's engine already need one. What is unproven is the hybrid provider's own, much
larger, native build in that environment. The gap this leaves is confidentiality against an adversary who
records traffic now and can break classical key exchange later; it is not an impersonation or downgrade
anyone can mount today, because certificate and handshake signatures are verified exactly as D-30
requires on both platforms.

The provider is named at the one place a connection is configured and handed to both the trust-store
verifier and the connection, so what a connection negotiates cannot change because some other part of
the process installed a different default. The hybrid provider is always built from the source the
lockfile pins: a copy already installed on the building machine is never linked in its place, so what a
release contains does not depend on who built it.

**What it costs:** two providers to review and follow advisories for, a longer first build on macOS, a
larger first handshake message, and platforms that differ: a hybrid-only server is reached from macOS and
not from Linux.

**Contestable because:** a second provider doubles the cryptography Sift must watch in order to serve
servers that are still rare, and mail recorded in transit from Linux stays exposed for as long as it is
worth reading. **Revisit** when the classical provider gains a hybrid group, or when the vendored Linux
build is shown to compile the hybrid one; either would return both platforms to a single provider.

## FR-5 — Special-use folders resolve semantically

Each account exposes a folder or label tree in which special-use locations — inbox, archive, sent, trash,
spam, drafts — are identified **semantically, regardless of localized display names**.

Resolution MUST NOT use string matching on folder names. It uses the provider's own mechanism: the IMAP
special-use extension with its legacy fallback, Graph's stable well-known folder identifiers, Gmail's
system label identifiers, JMAP's mailbox roles. If nothing resolves, Sift MUST prompt the user once and
persist the answer.

A German Exchange server's localized deleted-items folder must not require a locale table. A locale table
is a bug.

The tree is the provider's own nesting, and its order is fixed rather than the provider's: at each level
the special-use locations come first, in the order listed above; then any other location the provider
declares one of its own standard ones through the same mechanism (a JMAP role with no special use, a Gmail
category tab); then the user's folders by display name, ignoring case. A nesting the provider describes
with a loop in it is drawn with the loop broken, never by losing a folder. Each adapter declares the
nesting and the standard flag; nothing above it reads a provider's naming conventions to infer either.

## Related

- [Accounts](accounts.md) — adding, configuring, and removing accounts
- [Sync engine](sync-engine.md) — planning against delta and push capabilities
- [Mutations](mutations.md) — planning against archive, trash, and thread capabilities
- Per-provider notes: [Gmail](providers/gmail.md), [Microsoft Graph](providers/microsoft-graph.md),
  [JMAP](providers/jmap.md), [IMAP](providers/imap.md)
