# Failure model

What can be wrong with an account, how the user is told, and what happens when the machine itself fails.

**Owns:** D-49.

## Why this page exists

Ten documents in this set require something to be surfaced to the user. A degraded IMAP server under
NFR-29, a quarantined intent under NFR-48, a disagreement between the filter engine and its backstop under
[D-10](../rendering/content-blocking.md), a bundle replaced on disk under FR-26, a contrast failure under
NFR-47, a failed token refresh under FR-2, a cursor recovering "automatically **and visibly**" under
NFR-18, a conflict notice under FR-16, a partially applied thread mutation under FR-38, and an image
withheld because L1 dropped the blocking authority.

**No document owns the surface they surface to.** Left there, each is implemented by whoever meets it
first, the product ships ten notification idioms, and the one always-on surface FR-22 provides has no rule
for which of them wins when the user has no window open — the situation FR-2 specifically requires a
prompt to reach them in.

Eight distinct account conditions have the same shape: each is implied by a different document, none is
enumerated, and nothing says how two of them compose.

## D-49 — One account condition, one annunciator

**Chosen:** every account has exactly one *condition* at a time, drawn from the enumerated set below and
computed from the independent facts that produce it. It is exposed as one value across the
[view protocol](../architecture/view-protocol.md), and every persistent thing wrong with an account
reaches the user through one surface.
**Rejected:** a flag per failing subsystem, each with its own presentation; a single generic error state.

**Why one value rather than a set of flags.** The shells and the always-on surface need to answer "is
something wrong with this account, and is it my problem" without adjudicating between subsystems. A set of
independent flags pushes that adjudication into two shells, which is the drift the
[presentation layer](../architecture/presentation-layer.md) exists to prevent, and it makes the tray's
behaviour a function of which flag happened to be set last.

**Why not one generic error either.** The conditions differ in what the user can do, which is the only
thing a status is for. *Needs authentication* is an action; *server is degraded* is an explanation;
*paused* is a thing the user did. Collapsing them produces a badge that means "something", which trains
the user to ignore it — the same failure [D-38](../mail/mutations.md) identifies when it refuses to
animate every reconciliation.

**What it costs:** a precedence order has to exist and be defended, and a condition computed from several
facts can hide a second one behind the first. The debug panel under FR-34 is where all the underlying
facts stay visible, which is what keeps the composition from being lossy in practice.

**Contestable because:** it assumes the conditions are mutually exclusive in the user's mind, and an
account that is both over its data cap and pointing at a degraded server has two problems that a single
value shows one of. If that pairing turns out to be common rather than rare, the answer is a primary
condition plus an explicit secondary list, not a return to flags.

## The conditions

Ordered by precedence: the first that applies is the account's condition.

| Condition | Set by | Cleared by | What the user can do |
|---|---|---|---|
| **Needs authentication** | a token refresh that failed non-transiently, FR-2; or an account whose stored credentials are absent, so no refresh or sign-in can be attempted; or a sync the provider refused because the grant does not cover mail — a permission declined at its consent screen | a successful interactive re-authentication | re-authenticate; this is the one condition that MUST reach them with no window open |
| **Storage unavailable** | the credential store or the account database being unreadable, or the credential store refusing to hold a renewed sign-in — see below | the underlying access succeeding, or a sync completing | retry, or unlock the credential store |
| **Paused by the user** | the always-on surface's pause, FR-22 | the user resuming | resume |
| **Paused by the data cap** | cumulative usage reaching the FR-36 cap | the accounting period rolling over, or the cap being raised | raise the cap, wait, or switch networks |
| **Server unreachable** | [L-37](../limits.md) consecutive syncs failing in transport — the name did not resolve, no address answered, the connection was refused or timed out, a secure connection could not be set up, the server's certificate was not trusted, or the server closed the connection before answering — while the network path is up; the condition says which. For an account that has to renew its token before it can sync, the sign-in server is that server | the next exchange the server answers, in a sync or outside one | connect to the VPN or network that reaches the server, check its address, check its certificate or whatever on the network inspects secure connections, or wait for it to come back |
| **Access refused** | a sync the server answered with a settled refusal of the whole account, by a machine reason the adapter states — the provider's API turned off for the application Sift signs in as, or a refusal by policy | the next sync that succeeds | turn the API on for the application, or ask whoever sets the policy; nothing in Sift fixes it |
| **Recovering** | a cursor invalidation under NFR-18, or an initial backfill still running | recovery completing | nothing, and that is the point — it is progress, not a fault |
| **Degraded** | a probed capability that has gone away, or a server without efficient resynchronization, NFR-29; or an account this build cannot reach at all — no adapter or no OAuth client for its kind, or no server recorded | a probe succeeding, or the account being reached | narrow the watched folder set, accept the cost, or change servers |
| **Attention** | a quarantined intent under NFR-48; an intent that [expired](../mail/mutations.md) under [L-17](../limits.md), whether or not it was ever sent; a mutation whose failure FR-16 could not resolve unambiguously; or changes queued on an account Sift is [only watching](../mail/mutations.md), D-110 | the user trying the item again or dismissing it, or a sync finding its message gone; for held changes, writes being allowed | try the queued item again, or dismiss it; allow writes to release what is held |
| **Healthy** | — | — | — |

**A sync that cannot begin is never silent.** An account restored from its container has no connection
until its first sync makes one, and every way that can stop — no stored credentials, a credential store
that refused, a kind or client this build lacks — is both a line in NFR-55's log, by a fixed reason, and
the condition in the table above that it implies. An account nothing can sync MUST NOT read *healthy*.
A reason that passes on its own — a refresh that failed transiently, an adapter already busy — is logged
and changes no condition by itself. A refresh that failed in transport counts towards *server unreachable*,
as below, because one that repeats on every poll does not pass.

**Nor is one that cannot renew its sign-in while Sift runs.** The same reasons set the same conditions when
a token expires after a launch: a credential store that will not hand over the stored tokens, or will not
hold the new ones it was granted, is *storage unavailable*, and one that holds none for the account is *needs
authentication*. Before, only a launch said so, and the account read *healthy* for as long as the store
stayed locked. *Storage unavailable* ends once an attempt gets past the store, whatever the sign-in server
then says, so that a server out of reach is not hidden behind a store that has opened; and it ends when a
sync completes. A store that hands over the old tokens and refuses the new ones has not opened, so the
condition stands throughout. Every poll tries again, with nothing for the person to do but unlock the store
and no wakeup of its own.

**The three pauses are three conditions, not one flag.** A user pause, a cap pause, and
[offline](network-conditions.md)'s absence of a path are distinguishable, they clear differently, and only
one of them is something the user did. Collapsing them means "resume" has three meanings and the surface
cannot say which one applies — and the user who paused sync deliberately gets the same badge as the user
whose train went into a tunnel.

**Whether an account is paused is also stated apart from its condition.** *Needs authentication* and
*storage unavailable* outrank a user's pause and do not lift it, so a paused account that needs a sign-in
does not read *paused by the user*. A surface that took the pause from the condition offered to pause that
account again and never to resume it. The condition stays the one thing the badge draws; the pause is what
the always-on surface reads to know which of its two verbs to offer, under
[D-95](network-conditions.md).

**Offline is deliberately absent from this table.** It is a property of the network rather than of an
account, it is already a [policy tier](network-conditions.md), and every account shares it. An account
that is merely offline is not an account with something wrong with it.

**Server unreachable is per account, and is not offline.** One server can be out of reach while the
network works: a host name only a VPN resolves, a mistyped address, a server that is down. Every poll of
such an account fails in transport, and before this condition it read *healthy* for as long as that went
on. So consecutive transport failures set it — counted only while the path is up, because with no path
every account would fail at once and that is offline's, which the shells already say — and anything the
server answers clears it, a refusal included, since a server that refuses has been reached. It sits below
the pauses, because a paused account asks nothing of its server, and above *recovering* and *degraded*,
because a backfill that cannot reach its server is not progress and nothing syncs at all. Its reason —
which transport failure it was — travels with it, so a shell can say which.

**An answer outside a sync clears it too.** A flush the server took, a message it served or a search it
answered shows it was reached as well as a sync does, and so does its refusal of one (#404). Only syncs are
counted towards the condition: a poll and a flush often fail in one fire, and counting both would set it
after one dropped minute. A refused credential outside a sync neither counts nor clears, because only a sync
goes on to renew the token, and the next paragraph is about what comes of that. Such an answer is not a
sync, so by itself it says nothing about *storage unavailable* or *access refused*. What was settled without
asking the server is no answer, however it ended.

**A sign-in server out of reach is a server unreachable too.** An account that signs in with a token cannot
sync until its sign-in server renews that token, at launch or once the mail server has refused the old one.
Where that exchange fails in transport the sync counts under L-37 with the transport's cause, although the
mail server may have answered a moment before: its refusal of a spent token is not progress, and taken for
an answer it kept such an account *healthy* for as long as nothing synced. A sign-in server that answers
unhelpfully — a server error, a throttle, a page that does not parse — was reached, so it clears the
condition as the same answer from a mail server does, and MUST NOT be called unreachable. So was one that
granted a token nothing could then use, because the credential store would not hold it or no connection to
the mail server could be prepared: that clears the condition and the count too, and is not a completed
sync. A renewal that never reached the point of asking, because one is already out or no connection could
be prepared, or that failed in a way with no cause to name, neither counts nor clears. The condition does
not say which of an account's two servers it was: what the person can do is the same, and the log tells
them apart.

**An untrusted certificate is a server that was not reached.** Something answered, but nothing showed it
to be the account's server, so nothing was sent and it does not count as an answer. A certificate can stop
being trusted long after the account was added — it expires, or the network starts inspecting connections —
and counted as an answer it left the account *healthy* while nothing synced. Its cause is its own, because
it is one the person can act on. Sift knows only that the platform's trust store refused the certificate,
so it MUST NOT say which check failed, and it offers no way to connect regardless.

**Access refused is a server that answered and said no.** A freshly added account can sign in and then
have every sync refused: the provider's API is not turned on for the application the sign-in was made
through, or the person left the mail permission unticked on a consent screen that lets them. Before this
condition such an account read *healthy* while nothing synced. Only a refusal the adapter has matched to
an account-level reason sets it — the provider's machine-readable reason, from a closed table, never its
prose — because a bare status cannot say whether the account or one request was refused, and a rate
limit stated as a refusal passes on its own. A grant that does not cover mail is *needs authentication*
rather than this, because signing in again and granting the permission is its remedy; everything else is
fixed outside Sift, and the condition says which of the two it was so a shell can say where. It sits with
*server unreachable* below the pauses and above *recovering*, for the same reasons; the two never hold
together, because a server that answered is not unreachable. A server error after it says nothing about
whether the refusal was lifted, so only a sync that succeeds clears it.

**Beside the one badge, each account says where it stands.** The annunciator draws the worst condition
across every account; the account list draws each account's own, at a glance: its condition where one
applies, *offline* where the path is down, *syncing* while a job has its server in conversation, and
otherwise when it last synced. It is told by words and a symbol, never by colour alone, and is read as
one sentence by the platform's screen reader. It changes only when a condition does or when a sync ends,
so it is pushed with the condition rather than polled, and costs no wakeup of its own.

**Every account's standing explains itself on demand.** Beside the words, each account carries a
coloured mark for one of five standings — healthy, syncing, warning, error, paused — that repeats the
words and never replaces them. Its colour follows the words' own emphasis: an error for what stops the
account until the user acts, a warning for every other fault and for the cap's pause, which the user is
told to look at, paused only for a stop nothing is wrong with — the user's own pause, and offline. Opening
it, by pointer or from the keyboard, says the cause in the user's terms, when the account last synced, and
offers the one action in Sift that serves the table's last column for that condition: sign in again;
resume; open the settings that hold the cap; show the queue for *attention*, where the queued item is
listed, can be tried again or dismissed once it has stopped ([D-85](../mail/mutations.md)), and, for an
account Sift is only watching, where its changes are released; and try again for storage, an
unreachable server and a refused one — for the last two, once the fix the cause names has been made
outside Sift, rather than waiting for the next poll. Where the remedy is nothing, or lies outside Sift
and the condition cannot say which of its causes applied — recovering, degraded, a sync under way,
offline — the action is to show the log; a healthy account offers a sync now. Offline, though not a condition,
is explained the same way. *Attention* says which of its two causes applies, or that both do,
since a change the server would not take and triage held on a watched account ask different things of
the user. The core states which, and no shell works it out: a shell that did so from the queue's length
said only that changes were held on a watched account whose change had also failed, and NFR-48 requires that
failure be surfaced (#453). A condition is never shown without its cause — *needs attention* alone is the
generic badge this page rejects. The explanation is drawn only while it is open, so it adds nothing to the
idle cost.

**What this document does not own.** The conditions below are the account-scoped set. Failures that
belong to the process rather than to any account — a subsystem that never started — are
[D-71](../architecture/lifecycle.md), which places them in a second scope for the reason D-49 places
offline outside this table: reporting a subsystem's absence as a fault of all five accounts would be
false. Every other
identified state the layer can raise — reconciliation notices, blocking reasons, not-cached versus
not-available, a quarantined intent, a caught panic — lives in the
[state register](../architecture/state-register.md) under [D-68](../architecture/state-register.md),
which refers to this table rather than copying it.

## Transient degradation is a notice, not a condition

A condition is standing: it persists until something clears it, and the user can act on it. The rest of
the "MUST be surfaced" list above is **episodic** — one conflict, one partially applied thread mutation,
one blocked image, one blocker disagreement — and belongs in the non-blocking notice FR-16 already
requires and in the per-message record FR-33 already collects, never in the account's condition.

The distinction matters because it is what stops an account showing a permanent badge for a thing that
happened once. It is the same judgement [D-38](../mail/mutations.md) makes about animation, applied to
status.

**A notice names its cause in the user's terms or it is not worth posting.** An image withheld because L1
dropped the filter engine MUST say the shed rather than naming a rule, which
[memory pressure](memory-pressure.md) already requires and which nothing else would have delivered.

**Provider throttling is the largest member of this category**, and it is here rather than in the table
above for the reason this section gives: there is nothing the user can do about it.
[D-87](../mail/provider-model.md) owns the handling. It becomes a *degraded* condition only once it
stops progress, which is the same promotion any sustained transient gets.

## Durability ordering

**An intent MUST be durably enqueued before it is applied optimistically to local state**, not after.

FR-14 requires both and does not order them, and the order is the whole difference. Apply first and the
user watches the archive succeed; if the enqueue then fails — the disk is full, the store is unwritable —
the queue does not have the mutation and the local state says it happened. That is precisely the failure
[data model](../storage/data-model.md) says the durable queue exists to prevent, arriving through the gap
between two clauses of one requirement.

Enqueue first costs a durable write inside NFR-7's 16 ms budget for feedback. That budget is for the
*local* application before any network round trip, and a write-ahead append to a store already running in
that mode is affordable within it; the requirement was never a promise to skip disk.

A gesture over many messages is one enqueue for each account, taken whole or not at all, and the overlay
follows each account's once it is durable. One past [L-60](../limits.md) is an enqueue for each step of an
account's share, on the same terms, and the overlay follows each step. [FR-17](../mail/mutations.md#fr-17--bulk-operations) states
what a refusal, a quit or a crash part way leaves, and what can then be undone.

## When the machine fails

Four situations are not covered anywhere else in this set, and each needs an answer before the code that
meets it is written.

**The disk is full.** Sift MUST stop accepting mutations and enter *storage unavailable* rather than
applying them optimistically and failing to record them. Sync stops writing; reading from what is already
cached continues. NFR-14's budget bounds Sift's own use and says nothing about the volume, so this is
reachable with the cache well inside its cap.

**An I/O error interrupts a sync.** The affected folder stops advancing and records its reason in the
per-folder sync state [data model](../storage/data-model.md) already carries; the account does not stop.
A cursor is never advanced past changes that were not applied, which that document already requires in one
transaction. Repeated failure on one folder surfaces as *degraded*, because a folder that has silently
stopped syncing while the account looks healthy is the failure this whole page is about.

**A database fails to authenticate.** [D-42](../storage/encryption.md) authenticates every page, so a
failed verification is indistinguishable from tampering and MUST NOT be treated as a recoverable read
error. The two adjacent cases already have rules — [D-32](../storage/data-model.md) refuses to open a
newer schema and drains the queue first, and [D-43](../storage/encryption.md) discards an orphaned blob
store wholesale — and this one takes the same shape: the account enters *storage unavailable*, the queue
is drained or exported before anything is destroyed, and recovery is removal and resync. **Draining first
is not optional**, because a queued mutation is the one thing a resync cannot restore.

**The credential store is unavailable at launch.** Every account key and D-43's per-installation secret
live there, so Sift can decrypt nothing without it — and under
[process model](../architecture/process-model.md) it may be resident with no window in which to ask.
Sift MUST enter *storage unavailable* for every account, MUST NOT retry in a loop, and MUST raise the
request through the always-on surface, exactly as FR-2 requires for a failed refresh and for the same
reason. A retry loop here is both futile and a wakeup
source counted against NFR-11.

This is the ordinary runtime state on both platforms where the mechanism exists and the answer right now is
*not yet* — a keychain the user has not unlocked, a keyring that is locked. On Linux
[D-146](../security/credentials.md#locked-or-missing-when-sift-starts) says what the person sees: a launch raises
no password prompt, the window offers to unlock, and a session with no keyring at all is the same condition with
its own explanation. The store announcing that it was unlocked, or that it has appeared, is one attempt and not a
loop.

## Related

- [Credentials](../security/credentials.md) — FR-2, and the re-auth prompt this page routes
- [Network conditions](network-conditions.md) — the policy tiers, including pause
- [Observability](observability.md) — FR-34, where the underlying facts stay visible
- [View protocol](../architecture/view-protocol.md) — how a condition reaches a shell
