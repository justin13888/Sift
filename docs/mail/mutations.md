# Mutations

The only writes Sift performs, and the subsystem that performs them.

**Owns:** D-38, D-40, D-51, D-52, D-85, D-86, FR-13, FR-14, FR-15, FR-16, FR-17, FR-18, FR-38, FR-39,
NFR-16, NFR-17.

Budget for this as a first-class subsystem, not a thin adapter method. It is where "read-only plus triage"
quietly becomes expensive, and it is the only place in Sift where a bug can lose a user's mail.

## FR-13 — Mutations are intents, never wire operations

The permitted mutations are: archive, delete to trash, **permanently delete**, move to folder, mark read
or unread, flag or star, add or remove a tag, and report junk or not-junk (FR-39). Each is expressed as a
**provider-agnostic intent** — for example, *archive this thread* — and resolved to wire operations
inside the adapter.

The reason is that the wire operations diverge violently for identical user meaning:

| Intent | Gmail | Graph | JMAP | IMAP |
|---|---|---|---|---|
| Archive | remove the inbox system label | move to the archive well-known folder | remove inbox from mailbox ids | move to the archive special-use folder |
| Delete | add the trash system label | move to deleted items | set mailbox ids to trash | move to trash, or set deleted and expunge |
| Permanent delete | delete, bypassing trash | permanently delete | destroy | set deleted and expunge |

Modelling these as wire operations at the call site would put a provider `match` in the UI, and every new
provider would then edit every call site. See [provider model](provider-model.md).

## Permanent delete is an intent because a capability already promised the affordance

[Provider model](provider-model.md) declares a **permanent delete** capability whose stated meaning is
"whether a destructive delete affordance is offered at all", and all four adapters declare it supported.
An affordance that no intent realises is a capability nothing reads — the row would be decoration, and a
future adapter declaring it unsupported would change nothing. Naming the intent is what makes the
capability load-bearing.

It is the one mutation FR-15 cannot cover, and that is a property of the operation rather than a gap in
the undo model: there is no compensating intent for destruction, because the message is gone from the
server. **Permanent delete MUST therefore be confirmed before it is issued rather than undone after**, and
it MUST NOT be optimistically applied ahead of the server under FR-14 — the whole point of optimism is
that the local state can be corrected when the server disagrees, and here it cannot. This is the single
exception to FR-14, and it is stated here rather than as a footnote because it inverts that requirement
rather than qualifying it.

It is deliberately not offered as a bulk operation over search results under FR-17. Bulk destruction over
a result set the user has not read is the one place where a wrong query and a wrong click compose into
unrecoverable loss, and the product this documentation set describes has no reason to make that cheap.
The exclusion covers a selection of **more than one** search result, whether the query's every hit or
several picked from the list: the action is absent there under D-98, not offered and refused. A single
hit stays eligible, because it is one message the user can see and the confirmation names it, exactly
as in a folder. Whether a selection was made over search results is a fact the shell reports with the
selection, since only the shell knows what its list is showing, and the rule itself lives in the
presentation layer so every shell applies it the same way.

## D-40, FR-39 — Reporting junk is an intent, and it is not a move

**FR-39.** Report-junk and report-not-junk MUST exist as intents wherever an account declares support for
them, and MUST be absent from the UI where it does not — the ordinary capability rule from
[provider model](provider-model.md), not a special case.

**Chosen:** model junk reporting as its own intent pair, resolved per account against a declared
**junk reporting** capability with three values: *native report*, *folder move only*, or *none*.
**Rejected:** treating "report spam" as a move to the junk location; omitting it from the mutation set
entirely.

**Why.** Modelling it as a move is wrong in the only way that matters to the user: a move relocates one
message, while a report **trains the provider's classifier** so that similar mail is caught before it is
ever delivered. Those are different operations with different durable effects, and every provider Sift
targets exposes the second as something other than a folder change — a system label on Gmail, a report
call alongside the move in Graph's preview surface (not its stable one, so a Graph account declares
*folder move only* — see [Microsoft Graph](providers/microsoft-graph.md#junk)), `$junk` and `$notjunk` keywords in JMAP, junk keywords or a special-use
move on IMAP. A client that quietly downgrades a report to a move gives the user a worse mailbox forever
and reports success while doing it.

Omitting it entirely was the other option, and it fails the product statement. Triage is the whole
product, and on most real mailboxes junk is the second most common triage action after archive. A client
whose mutation set is weaker than the web interface it replaces gives the user a reason to keep the web
interface open, which is the outcome this product exists to avoid.

**Not-junk matters as much as junk**, and is the half clients usually skip: rescuing a false positive
without telling the provider leaves the classifier just as wrong tomorrow. It is also what makes FR-15's
undo work here with no new machinery: the two intents compensate each other, which is exactly the
compensating-intent model rather than an exception to it. What undo cannot do is un-train the classifier,
so the undo window returns the message and reports not-junk, and does not promise more than that.

**Where it does not exist, it is absent, not approximated.** An account declaring *folder move only*
offers a move to the junk location under FR-13, labelled as what it is; it MUST NOT present a report
affordance that silently does something else. An account declaring *none* offers neither.

**What it costs:** one more capability, one more intent pair through the queue, undo, bulk and thread
fan-out paths, and the acknowledgement that reporting is the one mutation whose effect Sift cannot verify
— the classifier's response is invisible to a client.

**Contestable because:** it widens FR-13's mutation set, which this documentation set otherwise treats as
closed, and it is the one place the scope boundary moved rather than being clarified. A reader who thinks
triage means only "where does this message go" should argue for the *folder move only* value applying
everywhere and this decision reducing to a label.

## The intent set is closed today and has already grown once — here is how it grows again

FR-13 calls its set closed, and D-40 above widened it anyway. That is not a contradiction so much as a
missing rule: [provider model](provider-model.md) wrote three normative rules for growing the capability
table and this document wrote none for growing the intent set, even though the two grow together and
D-40 grew both at once. The rules below are that omission closed, and they are deliberately the same
shape, because an implementer who has read one should not have to guess at the other.

**A new intent arrives with a capability that gates it.** Never as an intent every adapter is assumed to
support. The capability follows [provider model](provider-model.md)'s first rule — absent means
unsupported, so the affordance is absent — which is what let D-40 add junk reporting without touching an
adapter that does not offer it. An intent with no gating capability is a claim that all four providers,
and the fifth nobody has written yet, can realise it.

**A new intent declares its compensation, and whether it gets a timed window.** FR-15 below is keyed on
exactly these two answers, and permanent delete shows what the first one costs when it is *none*: no undo,
confirmation instead, and an explicit exclusion from FR-14 and NFR-7. An intent that quietly answers
neither is how the undo window stops covering part of the product without anyone deciding that it should.

**A new intent is a schema change to the queue, and behaves like one.** Serialized intents outlive
upgrades under [NFR-48](../storage/data-model.md), so a build predating an intent can meet one in a queue
it otherwise reads. That document already requires such an intent to be quarantined and surfaced rather
than dropped or guessed at; naming the coupling here is what makes it a step in adding an intent rather
than a rule someone has to remember.

**Widening the set is a scope change and says so.** [Scope](../product/scope.md) lists the permitted
mutations, so the two documents move together or they disagree. D-40 is the precedent: it argued the case
in the open, recorded that it moved the boundary, and amended both.

Together these mean a sixth intent lands as a new capability row, a new intent, and a compensation — with
no migration for queues that already exist, and no adapter changed that does not offer it. That is the
same property the capability model is for, applied to the other half of the pair.

## FR-14 — Optimistic application, durable queue

Intents MUST be applied to local state immediately, giving UI feedback before any network round trip
(NFR-7, see [UI shell](../architecture/ui-shell.md)), and MUST be enqueued in a **durable queue that
survives process death and offline periods**. Permanent delete is the one exception, for the reason given
above: an optimistic state that cannot be corrected is not optimism.

The queue is part of the store, not memory. See [data model](../storage/data-model.md). The intent is
durably enqueued **before** it is applied locally, which [failure model](../runtime/failure-model.md)
orders and explains.

## D-51 — Optimistic state is an overlay, and a delta applies underneath it

**Chosen:** a message's local state is a **base**, which the authoritative delta writes, plus a **pending
overlay** contributed by intents that have been enqueued and not yet resolved. Everything the user sees
reads through the overlay; the delta never writes through it. An overlay entry is retired when its intent
is compensated or reconciled under D-38, and, for an intent that succeeds, **not at the success but once
a delta walked after it has written the base**: success leaves the queue, and the entry stays until the
base has caught up with it.
**Rejected:** one materialized state that both the delta and the optimistic apply write to.

**Why this needed deciding at all.** FR-14 applies an intent to local state immediately; the
[sync engine](sync-engine.md) calls the delta "the authoritative change feed" and says "there is exactly
one code path that applies change". Both are right, neither yields, and nothing said what happens when
they meet. They meet constantly: a delta describing the state *before* an archive routinely arrives after
the archive, because the request that produced it was in flight when the user acted.

The materialized answer is the one an implementer reaches for, and it loses triage. The user archives, the
row leaves the list, a delta computed before the archive lands, the row returns — and D-38, reading a
divergence it did not cause, classifies it as **concurrent change** and corrects it *silently*. So the
archive silently undoes itself. D-38's own text calls that outcome "how a client loses a user's trust in
exactly the operation it exists to perform"; it would be reached not because the reconciliation policy is
wrong but because the ordering rule underneath it was missing.

The overlay makes the two writers non-competing. The delta is free to be authoritative about what the
server says, which is what NFR-18's recovery and every adapter's applier need. The overlay is free to be
authoritative about what the user did, which is what FR-14 and NFR-7 promise. Divergence becomes a
comparison between them at a defined moment rather than a race between two writers to the same field.

**It is also what makes D-38 implementable.** That decision requires distinguishing "this changed under
me" from "my own operation did not land", and records the cost as "the queue must retain enough about each
intent to distinguish" them. The overlay is where that is retained: an intent whose overlay entry is still
present and **not yet applied** when the server reports a conflicting state failed, and one that the
provider already applied, or whose entry was already retired, describes a change made elsewhere.

**Why success does not retire the entry.** The provider applying an intent is not the base learning of
it: only the delta writes the base, and the next one may be a whole poll interval away on an account with
no push. An entry retired at the success shows the server's old state for that whole gap — the message the
user read reads unread, the archived row returns to the list — which is the silent undo above, reached
from the other side. So an applied intent keeps its entry, marked applied, and the entry is retired once a
sync of the account has walked its delta after the apply — every watched folder's, so not a Minimal
poll that read the inbox alone ([D-132](../runtime/network-conditions.md)): whatever that delta reported
is the base the row then shows. The alternative, writing the base on success, was rejected because it
makes Sift's own guess about the provider's effect a second writer to the base — the race this decision
exists to remove. An applied entry is held in memory and not journalled: what it protects is a gap of one
whole sync, so a restart inside that gap shows the base until the restarted account's first sync.

**Amended (#469): the overlay of a long gesture grows a step at a time** (FR-17). Each step's entries are
laid over the base once they are durable, so a list gives up its rows in parts while the gesture runs, and
what it shows at any moment is what a restart at that moment would show.

**Amended (#498): where no sync reads a message, a read of it by identifier writes the base.** A message
that a server search found is in no folder a sync walks, so no delta ever reports what became of a change to
it. Its entry was still retired after a sync, and the list went back to the state from before the change.
Now, once the provider has applied a read, flag or tag change to a message in no watched and live folder,
Sift asks for that message by its identifier, as [D-129](../storage/data-model.md) does, and writes the
read, flag and tag state it is told. It writes nothing else of the message, so its folders and thread stay
the delta's. This is the provider's word and not Sift's guess, so a change the provider altered, or one
another device has made since, is what is shown. A read that fails writes nothing and removes nothing: the
list goes back to the old state, and a gesture is sent all the same
([FR-15](#fr-15--undo)). **Rejected: writing the applied change into the base**, for the reason above.
**Rejected: keeping the entry for good**, which would hold a change made elsewhere out of sight and be lost
at a restart. **What it costs:** one more request for each batch that changes such messages. A change
another device makes later is still not seen until something reads the message again.

**What it costs.** The [data model](../storage/data-model.md) has to represent it, and a read of a message
is a read of two things rather than one — on the path NFR-2's 50 ms folder switch and NFR-6's scrolling
both run through. Every read path in the [presentation layer](../architecture/presentation-layer.md) reads
through the overlay, so a path that forgets to is a bug that shows the user the server's opinion instead
of their own.

**Contestable because:** the overlay is small and short-lived in the ordinary case — most intents resolve
in under a second — so a reader may reasonably argue that a materialized state plus careful sequencing at
the applier would do, at less cost on the read path. The answer is that "careful sequencing" is a property
nothing can test for, and its failure mode is silent and indistinguishable from ordinary reconciliation.

## D-52 — A message is read when the user reads it

**Chosen:** read is set when the user selects a message in the reader and it remains selected past a short
dwell. Never on list traversal, never on hover, and never on a message whose body was not rendered —
opening a thread marks read only the messages actually shown. The dwell defaults to L-21 in
[limits](../limits.md) and is configurable, including off.

**Rendered means the whole document finished loading** in the body view — every subresource the broker
answered included, and one it held under [D-134](../architecture/resource-broker.md) only once it was let
go and answered — for the document the reader is showing now. Not the request for the body, not the
handover of its HTML, and never a load that failed, was cut short, or was superseded by a later one. A
message whose open failed, was refused, or is still on its way has not been rendered, and the dwell does
not start. The dwell starts at that point and only while the reader's window is focused; it pauses when the
window loses focus and resumes its remainder when focus returns; moving to another message or closing the
reader cancels it. A message already read gets nothing. The plain-text view counts as rendered; a sealed
message and the raw source view do not, because neither shows the body. A message the list selected on its
own rather than one the user chose is shown and never marked.

**The dwell is the core's, not a shell's.** A shell reports four facts — rendered, left, unfocused,
focused — and the core arms a one-shot on [D-25](../runtime/scheduling.md)'s wheel for what remains. When
it fires the message gets the ordinary FR-13 mark-read intent: queued, applied through the overlay at once,
and issued by the account's flush under the write-permission gate. The wheel may fire late by up to L-31
and never early, so a message is never marked before the full dwell.
**Rejected:** marking read immediately on selection; never marking read automatically.

**Why this belongs here rather than in a shell.** Marking read is an FR-13 intent, so its trigger decides
how many intents the highest-frequency mutation in the product generates. That number sets the queue's
write rate, the flush wakeup rate against NFR-11 and NFR-15, and the data-cap burn under FR-36. A rule
invented per shell would give the two platforms different resource profiles for the same user behaviour.

**Why not immediately on selection.** FR-24 requires every action to be keyboard-reachable, so users
traverse the list with the arrow keys — and under immediate marking, walking past forty messages marks
forty messages read, each a durable queued intent and a provider call. FR-15 deliberately gives mark-read
no timed undo window, on the reasoning that the message stays in front of the user; that reasoning holds
for one deliberate mark and not for forty incidental ones. The result is a mutation that is individually
unnoticed and collectively hard to reverse.

**Why not manual-only either**, though it is the most defensible-sounding option for a triage-first
client. Unread counts are how most people decide whether to open a mail client at all, and a client whose
counts only fall when the user says so has redefined the number rather than served it.

**What it costs:** a preference, and a dwell timer that MUST NOT run while the window is unfocused — a
message left selected while the user is elsewhere has not been read.

**Contestable because:** the dwell is a guess about attention, and any specific duration is wrong for
someone. If measurement or complaint shows it wrong more often than right, the retreat is manual-only
rather than immediate marking, because the failure directions are not symmetric: failing to mark read is
visible and correctable by the user, while marking read wrongly hides mail they never saw.

## FR-15 — Undo

**Every intent except permanent delete has a compensating intent, and MUST be reversible through it.**
Reversal is executed as that compensation, never as a queue retraction.

**An undo reverses the messages its gesture changed, and no others.** Marking a selection read, flagging
it, or adding or removing a tag, and the opposite of each, changes only the messages not already so.
Whether a message is already so is what the user sees, the stored state with the pending overlay over it
(D-51), so a change still on its way counts, on a message the list no longer shows as on any other, and
one that expired or was quarantined does not. The undo leaves the messages that were already so as they
were before the gesture.

- **What is sent is a separate question** (#498). Nothing is enqueued for a message that is *known* to be
  as asked, and in every doubtful case the change is sent, as for a move below: one that was not needed
  does no harm, and leaving out one that was needed loses the user's change. The state is known where a
  pending change sets it, or where a sync keeps the message current: the store has it in at least one
  folder that is watched and live. One such folder is enough, because a sync of it reports a change to a
  message's read, flag or tag state wherever else the message is. A message that a server search found in a
  folder no sync reads is therefore sent every change, even one it seems to have already, and after a
  restart so is every message until a sync has read every watched folder to its end. A message that was
  sent a change it seemed to have already is not one the undo reverses.
- **The undo is held to the same rule.** A message known to be as it was before the gesture is sent
  nothing, and an undo of nothing but those is done, not refused.
- **A gesture that changes nothing is not a failure**, and the undo of the gesture before it stays.
- **Whether a message carries a tag is asked by the account's own rule.** A server may return a tag in
  another case than it was given, so two names are one tag where the account's
  [tag identity](provider-model.md#capabilities-an-adapter-declares) says so.
- **Where the state is not known, the gesture does as it was asked and the undo reverses it.** That is a
  message the store does not hold or cannot read, or one carrying a tag that differs only in case from the
  one named, on an account that has not yet declared its tag identity. The undo then takes the tag from
  that message although it was there before, which lasts until the account's first sync after an upgrade.
- **An archive, a delete to trash or a move of a message already where it would go changes nothing**
  (#482), and is held to the same rule. That is where the gesture would leave the message in exactly the
  locations it is in now, read through the overlay. What a gesture leaves it in follows from what the
  account declares. On most accounts a move leaves a message in its destination alone. Where locations are
  labels, which is where archive only removes the inbox and there is no archive to put the message in, a
  move takes away the inbox, trash and spam and leaves the rest, so a sent message in the inbox is already
  in the inbox. **It is already there only where Sift knows it, and in every doubtful case the gesture is
  sent**, because a move that was not needed does no harm and leaving out one that was needed loses the
  user's change. Three things follow:
  - A location is known where a pending change put the message there, or where a sync keeps that folder
    current: it is watched and live. A location stored for any other folder is not enough. A server search
    records where it found a message, and nothing removes that when the message leaves.
  - A message held in one folder may be in the inbox, trash or spam too, until that folder has been read
    to its end. A gesture that would take it out of one of them is sent until then.
  - The stored locations are not relied on after a restart, or after a sync that left a watched folder with
    more to read, until a sync has read every watched folder to its end. This is the rule
    [D-86](#d-86--the-undo-window-withholds-nothing-and-it-belongs-to-the-layer) has for a pair of
    opposite changes.
- **Junk reports are always enqueued**, because a report has an effect at the provider of its own.

**An intent that removes a message from the view the user is looking at MUST additionally offer a
timed undo window** — L-22 in [limits](../limits.md). Today that is archive, delete to trash, move,
and report junk. These are the actions where the user loses sight of what they did and has nothing
left to click, which is what a window is for; mark-read, flag and tag leave the message in front of
the user, where the affordance that applied the change is also the affordance that reverses it.
Offering a countdown toast for every message the reader marks read would make the mechanism
worthless by making it constant.

**A compensation that moves a message puts it back where the gesture took it from.** Archive, delete
to trash and move are reversed by a move back, and "back" is captured at the gesture, per message,
because once the change is applied nothing records it. It is where the user last had the message: the
stored locations with every pending change carried out over them (D-51), so a second move made before the
first has synced is undone to where the first one put it. The origin is:

- **the inbox, where the message was in it.** On an account whose archive semantics are remove from
  inbox, that is the one location archive takes away; on any account it is where triage happens. A
  message in the inbox is often in another location as well — an inbox tab is one — and restoring it
  to that other location leaves it out of the inbox, so an undone archive that reports success would
  have left the message archived;
- otherwise, a location the gesture takes the message out of before one it leaves it in;
- among those, a location with no special use before one with a role, since that is a place somebody
  filed the message; archive, sent and drafts after those; trash and spam last;
- among locations of the same rank, a stable choice, never the deciding rule.

**An origin need not be known to be current.** Where the only location held for a message is one no sync
keeps, such as the folder a server search found it in, that is where the undo puts it back, and the undo
is sent even though the store may never have stopped saying that the message is there. If the message had
left that folder on another device before the gesture, the undo returns it to where Sift last had it.

It is never "the lowest folder identifier": that is an artefact of the order the provider listed its
folders in. A bulk gesture captures each message's own origin, so messages taken from different folders
each return to their own. A message with no captured origin is reported as not undone rather than moved
to a folder nobody chose. Where locations are labels, that includes a message archived and then deleted:
no location stands for *archived* there, whether or not the archive has been sent yet. The undo restores
one location, so a message that a move took out of several returns to the first of them by this order.

Junk reporting is the exception, and deliberately: its compensation is report-not-junk, whose
destination is the inbox. A message reported from another folder therefore comes back to the inbox
rather than to that folder.

Stating a rule rather than a list is deliberate. The list was previously "archive, delete, and move",
which D-40 falsified the moment it added an intent whose whole argument is that report-junk and
report-not-junk compensate each other. A rule keyed on the property that decides the question cannot go
stale the next time the set grows — and the growth rules above require a new intent to answer both halves
of it before it lands.

Compensation rather than retraction is the correct model because the original may already have reached the
server. A design that tries to cancel in flight has two outcomes to reason about; a design that always
compensates has one.

**What a compensation restores is local state, never a remote side effect.** Reporting not-junk returns
the message and tells the provider it was wrong; it cannot un-train the classifier. Undo promises the
first and MUST NOT be described as promising the second.

## D-86 — The undo window withholds nothing, and it belongs to the layer

**Chosen:** an intent under FR-15's timed window is enqueued and flushed on the queue's ordinary
schedule, with **no special withholding**; undo within the window is a compensation like any other, and
the existing coalescing rule collapses the pair where it can. The undo record lives in the presentation
layer, keyed by D-85's undo-group identifier, and survives a window closing but not a quit.
**Rejected:** holding the intent back from the network for the duration of the window; giving the undo
stack to the shell.

**Why nothing is withheld.** Withholding is the obvious optimization — wait ten seconds, and an undone
archive costs no traffic at all. It reintroduces exactly what FR-15 above rejects: *"a design that tries
to cancel in flight has two outcomes to reason about; a design that always compensates has one."* A
withheld intent has a race at the end of every window, against a flush that may already have started, on
the single most frequent destructive action in the product.

**The saving arrives anyway, through a rule that already exists.** Intents flush on the scheduler's tick,
not instantly, and coalescing is permitted *"where the collapsed sequence has the same effect at the
server as the sequence it replaces"*. A mark-read and its compensation within one flush interval have no
net effect at the server and therefore collapse to nothing. An archive and its compensation collapse to
the move back alone, one request rather than two. So an undo that happens before the next flush costs
little or no traffic, without any mechanism that knows what an undo window is. Where the flush already
went out, the compensation is a second round trip, which is the honest cost of having actually done the
thing the user asked for.

**Why the record cannot live in the shell.** [View protocol](../architecture/view-protocol.md) lets a
shell use local identity *"for the undo stack"*, which reads as the shell owning it — and a window shell
is destroyed when its window closes, in a product that runs with no window at all. A user who archives a
message and closes the window has a countdown that dies with the view, which is not a decision anyone
made. The layer holds the record; a shell renders it, and the always-on surface can present it when no
window exists, through the [D-67](../architecture/view-protocol.md) host callback that already carries
core-initiated events.

**The window is session-scoped and general reversibility is not.** The timed window expires, and after it
the message is still reversible — FR-15 gives every intent but permanent delete a compensation, reachable
through the ordinary interface for as long as the message exists. Only the *countdown* is transient.
**It does not survive a quit**, because a compensation offered at the next launch would act on a gesture
the user has lost the context for, and an undo affordance whose subject the user cannot see is a worse
promise than no affordance.

**Amended (#469): a gesture carried out in steps has its window from the last of them.** Until then there
is nothing to undo and no second gesture to make, because a compensation of half a gesture still being
made has no single answer to what it covers; the undo of the gesture before it is put away for as long, and
comes back if this one records nothing. **The flush does not wait for the last step.** It sends what has
been recorded, so a long gesture's first messages may reach the server before its last are recorded here,
and an undo compensates them as it would any other. Holding the flush until the end would be the
withholding this decision rejects, for the gestures that take longest. There is no control that stops a
gesture part way: the undo, moments later, is the one answer to a gesture made by mistake.

**Amended (#476): a gesture enqueues, and the undo record holds, only the messages the gesture changes.**
What that means for a person is [FR-15](#fr-15--undo)'s. **Rejected: enqueuing every message and leaving
the unchanged out of the record alone.** The coalescing rule above drops a pair that cancels out, which
has the same effect at the server only where the first of the two changed something. Marking a read message
read and then unread, before a flush, left nothing to send and the message read. An intent that changes
nothing must therefore never be enqueued, and that also saves its journal row and its request.
**Rejected: failing the gesture, or saying it was refused**, where nothing needed changing: what was asked
for is so. A gesture made in the call then says nothing; one carried out in steps said that it began, so it
says that nothing needed changing.

What it costs: where the server differs from what is shown in a folder a sync keeps current, a gesture
asking for what is shown sends nothing to settle it, and the next delta shows the difference. A repeated gesture no longer starts the
first one's L-17 again. If the provider later refuses the first, the second is not behind it as a second
try, and D-38 shows the correction. The state is read once, before the gesture is recorded, so a delta that
lands between the steps of a long one can leave a message in or out that would now be the other.

**Amended (#483): a pair of opposite changes is dropped only where nothing need be sent.** The first of
the two may have changed something when it was made, and the server have come to the same state by itself
since: a message marked read here, read on another device too, and then marked unread. Dropping that pair
lost the mark-unread. So when the second change is made, the pair goes only where the stored state, without
the overlay, already is what the second asks for, and no other change to the message that a request has
carried or still may asks for the opposite. Otherwise the second takes the first one's place and is sent.
It is one request in either case, and it sets a value, so one that was not needed does no harm. Where the
stored state is not known, the second is sent. **After a restart no pair is dropped until the account's
first whole sync:** an applied change that no sync had recorded is not journalled (D-51), so nothing says
that the stored state is behind it. The same holds after a sync that left a watched folder with more to
read. **Rejected: recording with each intent the state it was made over.**
What matters is where the server is when the second is made, not where it was at the first. **Rejected:
always sending the second**, which gives up the saving above for every undo.

**Amended (#482): the same holds of an archive, a delete to trash and a move**, and what an undo of one
goes back to is read through the overlay ([FR-15](#fr-15--undo)). Archiving a message already in the
archive used to be sent, and its undo moved the message to another folder it was in. **Rejected: taking
every stored location as known.** A server search stores where it found a message and no sync removes that,
so once a delete had synced, its undo found the message already back and left it in trash. **What it
costs:** most folders are not watched, so a gesture on a message already in one is still sent. And the
overlay is taken to come true, so where the provider refuses the first of two moves, the undo of the second
puts the message where the first would have.

**Amended (#498): a read, flag or tag state is believed on the same terms as a location.** Both rules above
asked the store without asking whether anything keeps it current. A message a server search found, in a
folder no sync reads, was marked read, and a sync ended. The store still said unread, so marking it unread
sent nothing and the server kept it as read. Now the stored state keeps a change from being sent, or lets a
pair cancel, only where a watched and live folder has the message and nothing says that the store is behind.
So "an intent that changes nothing is never enqueued" holds of what Sift knows, and the undo record holds
what the user saw change ([FR-15](#fr-15--undo)). **Rejected: recording everything that is sent.** Marking
every search result read would then make those that were read already unread when it was undone. **Rejected:
asking for each folder of the message to be current.** Most folders are not watched, so nearly every message
with a tag or a second folder would be sent what it has. **What it costs:** requests that change nothing, for
messages in folders that are not watched, and for every message after a restart until a whole sync. Where two
devices disagree about such a message, the undo reverses what this one showed.

**What it costs:** an undo that misses the flush interval costs two provider round trips and doubles that
action's contribution to [FR-36](../runtime/network-conditions.md)'s accounting. That is a real cost on a
metered connection, and it is bounded by how often users undo rather than by how often they archive.

**Contestable because:** withholding is genuinely cheaper for the common case and the race it introduces
is small and well understood. The argument against is not that the race is unmanageable but that the
design already chose compensation over cancellation once, deliberately, and having two answers to "did it
reach the server" in one subsystem is worse than paying for one of them.

## What the queue guarantees about order

FR-17 batches, FR-38 fans out, and D-51 above lets intents accumulate against a message before any of them
reaches the server. None of that is safe without an ordering rule, and there was none.

**Intents against one message apply in the order they were issued.** Always, including through batching
and retry. This is the rule FR-17's batching must be built around rather than discover: *archive* then
*move* and *move* then *archive* put the message in different places, so a batcher that groups by
operation type and loses the per-message order produces a wrong final location — silently, without an
error, and unreproducibly.

**Intents against different messages are unordered**, which is what makes batching possible at all.

**Coalescing is permitted only where the collapsed sequence has the same effect *at the server* as the
sequence it replaces.** Marking read and then unread within one flush collapses to nothing where the
message is still unread at the server as far as Sift knows, and to the mark-unread alone where it may not
be ([D-86](#d-86--the-undo-window-withholds-nothing-and-it-belongs-to-the-layer)). Reporting junk and then
not-junk does **not** collapse, even though the message ends where it started, because D-40 above
establishes that a report trains the provider's classifier — the two reports have durable remote effects
that the pair of local states does not describe. That is the test: coalescing reasons about final state,
and an intent whose point is a side effect has no final state to reason about.

**An intent expires.** An intent that has not succeeded within L-17 in [limits](../limits.md) stops
being retried, and
the account enters the *attention* condition in [failure model](../runtime/failure-model.md) with the
intent still in the queue and still visible under FR-34. It is neither dropped nor retried forever.

Both alternatives are worse in the same direction. Retrying forever means a queue drained after weeks
offline replays archives onto messages the server has since deleted, handing FR-16 hundreds of conflicts
to adjudicate at once, on a schedule the user did not choose. Dropping silently loses a mutation the user
watched succeed, which is the single failure [data model](../storage/data-model.md) says the queue exists
to prevent. Surfacing is the only option that loses nothing, and it is the same answer NFR-48 already
gives for an intent that cannot be executed for a different reason.

**The account's own flush does the sweep (#374).** Each flush first expires what has run out, before
anything that could end it early, because a provider that throttles or cannot be reached is exactly what
an intent runs out of time against. It costs no wakeup: the flush is already on
[D-25](../runtime/scheduling.md)'s wheel. An intent whose request is out is left until its answer is in.

**An account whose writes are held expires nothing, and the clock starts when the hold is lifted.** An
intent held because writes are not yet authorised (D-110), or because the user paused the account, has not
failed and is not being retried: it is waiting for a person. Authorising the account or resuming it gives
everything still waiting the whole of L-17 from that moment, durably, so a week of triage on an account
being watched does not expire the moment it is allowed out. If the journal refuses the restart, the hold
stays. A gesture that replaces a pending one under the coalescing rule also has the whole of L-17, since
it is the later gesture the user is waiting on. **What it costs:** pausing and resuming an account extends
what it holds, so L-17 bounds the time an intent could have been sent in rather than its age.

**A refused sign-in is not a hold: the queue expires under it.** An account whose password or grant the
provider refused gets nothing through until the user signs in again, and its intents run out of L-17 as
they would against a server that cannot be reached. The two holds above are choices the user made and Sift
records; a refusal is the provider's answer, and *needs authentication* already carries it to the user
with no window open. Exempting it was rejected on two grounds. The refusal is kept for the life of the
process ([D-88](../security/credentials.md)), so an exemption would end at the next launch, before the
password had been tried again. And a queue released weeks later is the replay onto changed mail that L-17
exists to prevent. **What it costs:** someone who leaves a refused account for longer than L-17 signs in
to find those changes expired. They are still in the queue and still visible, and *attention* says so
once the sign-in no longer outranks it.

**An intent whose message is gone is settled, not expired.** Where a sync has deleted the message from
the store, the next flush takes the intent out of the queue without sending it and without a notice.
Waiting out L-17 was rejected: a message that comes back is given a new local identity, so nothing can
make the intent sendable, and while it waited it would hold a place in every batch and end by raising
*attention* about a message the user cannot look at. It is silent because FR-16 below asks for silence
where the outcome is unambiguous, and a message deleted elsewhere leaves nothing to adjudicate. Only a
message the store no longer holds counts: one that is held without a provider identifier, as a departure
[D-44](../storage/data-model.md) has not yet settled is, keeps its intent waiting. **What it costs:** a
message moved into a folder Sift does not watch is deleted from the store in the same way, so a change
queued against it is dropped without a word.

## D-85 — The queue's states, and what a crash mid-flight means

**Chosen:** an intent occupies one of six states; retry is exponential with a cap and jitter under the
scheduler's own rule; an intent whose request was issued is durably marked **before** it is sent, so a
crash resolves to *reconciling* rather than to a blind replay; and every intent carries a client-assigned
identifier and an optional undo-group identifier.
**Rejected:** a state column with no enumeration; retry counted but unscheduled; distinguishing sent from
unsent by inference at startup.

**Why.** [Data model](../storage/data-model.md) gives the queue row *"state, attempt count, creation
time, per-message sequence, expiry"* and the set of states was written nowhere. Four separate rules in
this document — ordering, coalescing, expiry, and D-38's reconciliation — are all statements about
transitions in a machine nobody had drawn.

| State | Meaning | Leaves to |
|---|---|---|
| **Pending** | durably enqueued, overlay applied, not yet issued | Issued, Coalesced, Quarantined, Expired; Settled where its message is gone |
| **Issued** | a request carrying this intent has been sent | Settled on success; Pending on a retryable failure; Reconciling on an unknown outcome |
| **Reconciling** | the outcome is unknown and the adapter is establishing server state | Settled, Pending or Expired |
| **Quarantined** | unrecognised, or its gating capability is gone | Pending, when the user tries it again once the capability is back, or when a later build recognises it; Settled when the user dismisses it, or where it is recognised and its message is gone |
| **Expired** | not succeeded within L-17 of being enqueued, or of its account's writes last being let go | terminal until the user acts: Pending when tried again, Settled when dismissed; Settled where its message is gone |
| **Settled** | applied, compensated, or reconciled away | terminal; the row is removed |

**A crash while Issued is the case that had no answer.** NFR-17 requires the adapter to *"reconcile
against server state before retrying rather than blindly replaying"*, which is only possible if something
distinguishes "never sent" from "sent, outcome unknown" — and nothing in the row did. **The transition
into Issued is durable and happens before the request leaves**, so a restart finds Issued intents and
moves them to Reconciling. The cost is one durable write per issue, on the journal
[D-74](../storage/data-model.md) separates for exactly this kind of traffic.

Getting this wrong is not symmetric. Assuming unsent replays an archive at once onto a message the server
already moved, against an identifier the move may have changed, which FR-18 forbids; assuming sent drops
a mutation the user watched succeed, which is the failure [data model](../storage/data-model.md) says the
queue exists to prevent. Reconciling is the only state that assumes neither.

**How each state is left while the process runs (#335).** No answer leaves an intent Issued: an
unanswered request moves to Reconciling; a failure the provider calls permanent settles every intent of
the batch as refused, with D-38's notice; and any other answered failure — a throttle, a transient
fault, a refused credential — returns the batch to Pending, because the server answered and processed
none of it. **Reconciling resolves once a sync of the account has completed after the request went
out:** the walk has read current server state, including any identifier a move changed, and the intent
returns to Pending to be issued again. Re-issuing is how server state is confirmed rather than a blind
replay, because every operation an adapter sends sets a value — applying one that already took is a
no-op, so nothing double-applies and FR-18 holds. **What it does not preserve is a change made elsewhere
inside the window:** a message the request did archive, moved back to the inbox from another client
before the sync completed, is archived again by the re-issue. That is the cost accepted in place of an
adapter query for each operation's outcome; it is bounded to intents genuinely left without an answer,
and the re-issue enacts what the user asked for rather than anything they did not. **An intent a request
has carried never coalesces** with one enqueued after it, because it may already have applied: a read
reconciled and then cancelled by a later unread would send nothing, leaving the message read. Each
outcome is written to the journal in the same step as the settle: an intent the provider applied or
refused leaves it, and one it still holds carries its new state, so a restart reconciles only
what was genuinely in flight. Journals written before this was so held every write ever issued as
Issued; the upgrade drops those rows rather than reconcile the account's whole history, at the cost of
the one a crash may have left in flight.

**Every intent carries an identifier the client assigned**, which is what makes D-38 implementable: that
decision's own cost line is *"correlating a server-side state to the intent that failed is the work"*,
and a queue with no correlation key leaves it to be inferred from message and operation, which is
ambiguous exactly when several intents against one message are in flight. Where a provider accepts a
client-supplied idempotency key, this is the value to send, which converts Reconciling from an
enumeration into a question the server can answer.

**Retry is the scheduler's, not the queue's.** [Scheduling](../runtime/scheduling.md) already requires
exponential backoff with a cap and jitter for reconnection and prohibits per-account sleep loops; a
retrying intent is periodic work and goes through the same timing wheel, with the same curve. Attempt
count drives the backoff and does not itself terminate anything — **L-17 does**, on elapsed time rather
than on attempts, because an intent that failed twice in a week offline and one that failed two hundred
times in a minute are not the same situation and attempt counting cannot tell them apart.

**An expired or quarantined intent retires its overlay.** D-51 retires an overlay when its intent
succeeds and the base has caught up, is compensated, or is reconciled, and neither of these matches — so on a literal reading
the user sees an archive that will never happen, permanently, with no rule saying whether that was
intended. **It was not.** The overlay is retired when the intent leaves the
executable set, the base state shows through, and the user is told through the *intent expired* or
*intent quarantined* state in the [state register](../architecture/state-register.md). Showing the truth
plus a notice is strictly better than showing a comfortable lie, and it is the same choice FR-16 makes
for conflicts.

**Flush concurrency, bounded by the ordering rule already stated.** Intents against different messages may
be issued concurrently and batched; intents against one message are issued **strictly in sequence**, and
a batch MUST NOT contain two intents for the same message. That is the rule above about order, expressed
as a constraint on the batcher rather than left for it to discover — which is what that section asks for
when it says batching must be built around the ordering rule rather than meet it by accident. The
sequence reaches past one batch: **a message with an intent Issued or Reconciling contributes nothing to
the next batch**, so a later intent — an undo's compensation, say — never goes out ahead of one whose
outcome is not yet known.

**A wheel fire's flush drains the queue in back-to-back batches.** Each batch is sized by the
account's declared mutation batch size, and the next goes out as soon as the last is answered, inside
the fire already being taken — so a bulk gesture reaches the server in about as many requests as it has
batches, rather than one batch per wheel interval. The drain is not a loop of its own: nothing waits
between batches, every batch takes the same durable Issued marker first, and the drain stops at the
first batch that neither sends nor settles anything, fails, or has an intent sent back as transient. A
throttle stops it too, and returns the throttled batch to Pending, because the server answered and
applied none of it; the stated delay is a floor under the account's next batch that the first fire at or
after it honours ([D-87](provider-model.md)).

**The user ends what has stopped, by trying it again or dismissing it (#406).** FR-34's queue offers
both on an *Expired* or *Quarantined* intent, and neither on one still in play, whose reversal is FR-15's
compensation. Each is durable in the journal before the queue follows it, so a refusal leaves the intent
stopped.

- **Trying again** returns it to Pending with the whole of L-17, under the identifier it always had. The
  account's next flush sends it, behind the same write authorisation as any other. It is offered only
  where the account can carry the intent now, since otherwise the next flush would only quarantine it
  again, and never for one this build does not recognise. A permanent delete is confirmed again: FR-14's
  confirmation was given at least L-17 ago for an expired one, and sending it is no less final.
- **Dismissing** settles it unsent. The message stays as the server has it. An unrecognised intent can be
  dismissed too: NFR-48 forbids Sift dropping it, not the user.

**A retry is a new gesture for the order rule.** It goes behind everything already queued against its
message, and what the list shows follows the same order. Keeping its old place was rejected: an archive
the user undid while it was stopped, then asked for again, would be sent before the undo and so do
nothing. For the same reason as an intent a request has carried, it never coalesces: the server may have
changed since it was made. **What it costs:** a retry overrides whatever was done to the message in the
meantime, here or elsewhere, which is what asking for it again means.

**A quarantine is journalled like every other transition**, so a capability that comes back does not
release what it stopped: the user does, from the queue. Releasing it unasked was rejected, because it
would act on a choice of unknown age.

**A stopped intent whose message is gone settles silently**, as a pending one does above, once a sync has
removed the message; otherwise it would hold its account in *attention* over a message nobody can look at.
A store that cannot be read is not evidence of that. An intent this build does not recognise is the
exception, and stays until a later build or the user decides it.

**An undo-group identifier makes FR-17's promise expressible.** *"A bulk operation is one undoable
unit"* is unimplementable if five hundred intents carry nothing linking them; the group identifier is
assigned at the gesture and is what a compensation acts over.

**Amended (#469): the intents of a gesture are enqueued together.** An account's share is one durable
write however many messages it is over, and what each intent coalesces with is found without searching
the queue for it, so what a message costs does not grow with the selection. One durable write for each
message was rejected: it made a gesture over a few thousand take as long as the disk needs for as many
commits, and left part of it recorded where one was refused. A gesture past
[L-60](../limits.md) is one durable write for each step of an account's share instead (FR-17), under the
one undo group.

**What it costs:** two identifiers and a durable write per issue, on the highest-frequency mutation path
in the product, which is the write rate D-52 already warns sets the flush wakeup rate against NFR-11 and
NFR-15.

**Contestable because:** the durable Issued marker buys correctness for a crash window that is
milliseconds wide, at a cost paid on every single intent forever. A design that accepted blind replay and
leaned entirely on server-side idempotency would be simpler and would be right on the providers that
supply it — and wrong, silently, on the ones that do not.

## Undo is a compensation, which is why FR-15 and FR-38 do not conflict

Read together, FR-15 offers to reverse any intent but permanent delete, and FR-38 forbids rolling back a
partially applied thread mutation. They look like a contradiction and are not, but the reconciliation was
never written, so two implementers would build opposite behaviours from the same two paragraphs.

**Undoing a partially applied thread mutation compensates what landed and leaves what did not.** Seven of
ten archived and three pending becomes seven un-archived and three cancelled where cancellation is still
possible — never ten un-archived, which would be the rollback FR-38 refuses, and never a refusal to undo,
which would be FR-15 not applying to the case it is most needed in.

The general form is already in FR-15 and is worth naming here: **a compensation acts on what is true, not
on what was intended.** That is what makes it safe to offer against an operation whose outcome is partly
unknown, and it is the same property that lets a compensation run after the original has already reached
the server.

**A bulk operation under FR-17 is one undoable unit.** A user who archives a selection of five hundred
undoes the gesture they made, not five hundred gestures they did not.

## An intent whose capability has gone

[Provider model](provider-model.md) requires a probed capability that disappears to be surfaced under
NFR-29, and [data model](../storage/data-model.md) requires an intent the build does not *recognise* to be
quarantined. Neither reaches the case in between: an intent that is recognised, was legal when it was
enqueued, and whose gating capability has since gone away — a queued tag-add against a server that stopped
advertising arbitrary keywords, or a junk report on an account whose junk-reporting capability has dropped
to *none*.

**Such an intent MUST be quarantined and surfaced under NFR-48's existing rule, never executed against a
capability the account no longer declares and never discarded.** The mechanism already exists and needed
only to be pointed at this case; executing it anyway would be a write to the user's mail on the strength
of a declaration that has been withdrawn.

## D-110 — An account is watched before it is written to, and authorising writes is a deliberate act

**Chosen:** a newly added account is **read-only**. Every intent is built, checked against declared
capabilities, written durably to the journal and applied optimistically exactly as it would be — and the
one step that cannot be taken back, issuing it to the provider, does not happen. Writes are authorised
per account by an explicit act, the authorisation is durable, and withdrawing it takes effect immediately
for anything not yet issued.
**Rejected:** an account that writes from the moment it is added; a global read-only mode; a confirmation
on each first mutation; keeping the flag in the account's own store.

**Why it exists.** The first sync against a real mailbox is the moment a person has the most to lose and
the least reason to trust a new client. FR-14 makes triage optimistic, so archiving something *looks*
identical whether or not it was sent — and "nothing was sent" is a claim the user would otherwise have to
take on faith about the one operation they cannot reverse from inside Sift. Under this decision it is
instead something they can check: the intents are visible in [FR-34](../runtime/observability.md)'s
runtime surface, every one of them reads `Pending`, and the count is a number rather than a reassurance.

**Why per account rather than per installation.** A person adding a second mailbox to a client they
already trust should not have to re-decide, and a person adding a work account to a client they use for
personal mail may want exactly the opposite. The unit of trust is the mailbox.

**Why the authorisation is durable, and where it lives.** [D-108](../storage/data-model.md) puts it in
the installation registry rather than in the account's own store: the store is discardable, and a
security flag whose safe state can be restored by deleting a file is not a flag. Durable, because an
authorisation that a restart withdrew would leave a user who turned it on, closed the window and came
back to find their triage silently held again, with nothing saying why.

**What withdrawing does not do.** Intents already issued are not recalled. A request that has left cannot
be unsent, and a design that claimed otherwise would be the one lie a mutation queue must not tell — so
they settle or move to `Reconciling` like any other.

**Where the control is.** Beside the queue it releases, in FR-34's runtime surface, rather than in the
settings window: the act is meaningful only after a person has looked at what is waiting. It is
deliberately **not** in [D-98](../architecture/ui-surface.md)'s action set, which does not grow an entry
for it — this is a posture rather than a gesture, and an action would make it bindable to a key that
silently changes what Sift may do to a mailbox.

**What it costs:** a user who does not find the control has a client that appears to accept triage and
never performs it — which is the failure this decision creates in exchange for the one it prevents. The
mitigation is that the queue's own surface says so in a sentence and D-49 raises *attention* on an
account holding intents it cannot issue, so the state announces itself rather than waiting to be found.

**Contestable because:** it puts a step between a user and a working mail client, and most users will
authorise writes immediately and remember only the friction. The argument for keeping it is that the cost
is paid once per account and the failure it prevents is unrecoverable and silent.

## FR-16 — Conflict resolution

When server state has diverged — the message was already moved or deleted elsewhere — Sift MUST resolve
silently where the outcome is unambiguous, and surface a **non-blocking** notice where it is not.

Blocking on a conflict in a mail client is worse than the conflict. The user is triaging; stopping them to
adjudicate a message that another client already archived is a failure of the design, not diligence.

## FR-17 — Bulk operations

Bulk operations MUST work over both selections and search results, batched to the provider's declared
maximum mutation batch size — or, where that is unknown, to the conservative default the
[magnitude-capability rule](provider-model.md) requires. Permanent delete is excluded from the
search-result form, as stated above.

**The search-result form is every hit, not the hits on screen.** A search's results are shown a page at a
time, and selecting all of them selects every message the query matches, however many pages that is,
together with the results the provider's own search contributed. It is still a selection: one gesture
over it is one undo group (D-85), and the flush cuts it into batches exactly as it does any other, so
the search-result form adds nothing to batching, undo or the capability gate, and cannot diverge from
the selection form in any of them. A hit the user has already acted on since it was drawn is not
selected again.

**Nor is a drawn hit that no longer answers the query's operators (#484).** Results are not redrawn as mail
changes, so one found under `in:inbox` may have been moved elsewhere before all of them are selected. A hit
Sift's own index found is asked the operators again, and the folder the search was narrowed to. Its text is
not asked again: it does not change, and evicting a body would make a message stop matching. A hit only the
provider's search found is not asked the operators, because it may match in ways the store does not know.
One of those that has since left the folder an `in:` names is therefore still selected.

**A gesture is recorded for the whole of an account's share of it, or for none (#469).** Each account has
a journal of its own, and nothing commits to two of them at once, so one account's share is what can be
made all or nothing. A row the journal refuses, or a disk with no room for the commit, leaves that
account's queue as it was, and the other accounts are still tried. Everything a gesture has to read is
read before the first of them is written. What comes of it is then one of two things:

- **Nothing was recorded.** The gesture is refused. The queue is as it was, and so is the gesture before
  it, which can still be undone.
- **Something was.** The gesture happened to that much. The rest is reported to the user as not changed,
  and the undo covers exactly what was recorded. What was recorded is not reversed on its own: it may
  already be on its way to the server, and FR-38 says why undoing what the user watched happen is worse
  than leaving it.

An undo is refused in part by the same rule. What it reversed leaves the undo record and what was refused
stays in it, so asking again reverses the rest and nothing twice.

**A gesture over more than [L-60](../limits.md) messages is recorded a step at a time (#469)**, because the
whole of it would hold the window still
([D-156](../architecture/view-protocol.md#d-156--a-gesture-over-a-long-selection-is-begun-and-carried-out-in-steps)).
Then **one step of one account's share is what is all or nothing**. Every message is read, and the
capability gate and the exclusion of what cannot be undone are asked over all of them, before the first
step is recorded, so a gesture that may not be made changes nothing. A step an account refuses ends that
account's share: its earlier steps stand, its later ones are not tried, and the other accounts go on. It is
still one gesture and one undo group, and the undo covers every step that was recorded.

**What a quit or a crash leaves** is what had been recorded, and the next launch sends it. No undo is
offered for it then ([D-86](#d-86--the-undo-window-withholds-nothing-and-it-belongs-to-the-layer)); each
message can still be put back by hand.

## FR-18, NFR-16, NFR-17 — Crash safety and exactly-once behaviour

**NFR-16.** No data loss on abrupt termination at any point. The mutation queue and the store MUST be
crash-consistent, with a write-ahead log and a durable commit.

**FR-18, NFR-17.** A mutation replayed after a crash MUST NOT double-apply, and mutations MUST be
**exactly-once observable from the user's perspective**.

The phrasing is deliberate. Exactly-once delivery is not achievable against a remote server that may have
applied an operation before the connection dropped. What is achievable is that the *observable outcome* is
correct: intents are idempotent where the provider permits, and where it does not, the adapter reconciles
against server state before retrying rather than blindly replaying.

## FR-38 — Thread fan-out and partial failure

Where an account declares client fan-out for thread operations, one thread-level intent expands into N
message-level operations. Partial failure MUST have defined semantics:

**A partially applied thread mutation is reported as partially done, and the remainder is retried. It MUST
NOT be rolled back.**

Rollback on mail is worse than the failure it corrects: un-archiving seven messages the user already
watched leave the inbox is a more confusing outcome than seven archived and three pending.

## D-38 — Reconciliation is silent for concurrent change, animated when Sift was wrong

**Chosen:** two paths, not one. Where the divergence is a **concurrent change made elsewhere** — another
client archived the message, the server moved it — the correction is applied **silently**. Where **Sift's
own action failed**, the correction is **animated** and accompanied by a non-blocking notice naming what
did not take effect.
**Rejected:** reconciling silently everywhere; animating every correction; blocking until the server
confirms.

**Why.** These are two different events wearing one name, and the user's model of each is different. A
message that leaves the list because another client moved it is *news*: the user did not act, nothing of
theirs failed, and an animation plus a notice would report a non-event on every device the user owns. A
triage action that visibly took effect and then silently reverted is the opposite — the user acted, they
watched it succeed, and the state they are looking at is now a lie. Reverting that without saying so is
how a client loses a user's trust in exactly the operation it exists to perform.

Blocking until confirmed was rejected on the same grounds as FR-16: it converts every slow network into a
stalled triage session, and it defeats FR-14 and NFR-7, which exist to put feedback ahead of the round
trip.

Animating everything was rejected because it makes the common case — ordinary multi-device convergence —
noisy, and a correction the user learns to ignore is not a correction.

**The animation is carrying meaning, so it needs a non-animated form.** Both platforms let a user ask for
reduced motion, and honouring that request would delete the distinction this decision exists to draw —
the animation is not decoration here, it is the signal that separates "your action failed" from "something
changed elsewhere". A reduced-motion user would get the silent path for both cases, which is the outcome
this decision rejects.

So the distinction MUST have an expression that does not depend on movement: under reduced motion the
correction is accompanied by the same non-blocking notice, and the row is marked as changed by a means the
platform's own accessibility settings do not suppress. What may not happen is the correction becoming
silent because the animation was suppressed. Stating it here rather than in a shell is deliberate — a
shell that quietly dropped the animation would drop half of D-38 without anyone deciding to.

**Implementation is not per shell.** This policy MUST live in the
[presentation layer](../architecture/presentation-layer.md), which owns optimistic state, so the two
shells cannot diverge in behaviour. A shell that implemented its own reconciliation would make the two
platforms differ on the one surface where a difference reads as a bug.

**What it costs:** the queue must retain enough about each intent to distinguish "this changed under me"
from "my own operation did not land" at reconciliation time, which is a real distinction to carry rather
than a flag to set. Correlating a server-side state to the intent that failed is the work.

**Contestable because:** it assumes users perceive the two cases differently. If they do not — if a row
moving unexpectedly reads the same either way — the second path buys nothing and the honest answer is to
reconcile silently everywhere and let the mutation queue surface failures in its own surface under FR-34.
Related but distinct is R-8: even the best policy here is visible when the server disagrees often.
