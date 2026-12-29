# View protocol

What crosses the shell boundary, and under what contract.

**Owns:** D-48, D-66, D-67, D-152, D-156, D-158.

[Shell boundary](shell-boundary.md) settles *that* the boundary is a narrow C ABI and argues why
([D-17](shell-boundary.md)). [Presentation layer](presentation-layer.md) settles what the layer beneath it
owns, and that observation is windowed and cancellable ([D-18](presentation-layer.md)). Neither states the
contract an implementer needs on the first day: which thread anything happens on, who owns a value that
crosses, what an index in a change notification refers to, and what a shell is entitled to assume about an
identifier it holds.

D-17 says the ownership rules "must be written down rather than inferred". This is that page. It exists
separately because those two documents argue about the boundary and this one specifies it, and mixing the
two would bury a contract inside a rationale.

## D-48 — Main-loop delivery, no reentrancy, synchronous cancellation

**Chosen:** three rules, together.

1. **Every observer callback is delivered on the shell's own main loop.** The layer performs the hop; the
   shell never does.
2. **A shell calls into the layer from its main thread only, and never from inside a callback.** The
   boundary is not reentrant.
3. **Cancellation is synchronous.** When a cancellation call returns, no further callback for that
   observation will arrive, on any thread, ever.

**Rejected:** delivering on whichever runtime worker completed the work and letting each shell marshal;
best-effort cancellation in which a callback may still be in flight when cancellation returns.

**Why delivery is the layer's job.** AppKit and GTK4 both require view mutation on their own main loop,
and [D-19](overview.md) chose a work-stealing runtime, so a completion lands on an arbitrary worker
thread. Something must hop. If the layer does not, both shells grow a hand-rolled marshal — and they will
not be the same marshal, because the two toolkits' idioms for it differ. That is precisely the drift
[shell boundary](shell-boundary.md) calls a defect: "a capability that exists for one shell and not the
other is a defect in this boundary rather than a Linux feature", arriving through the delivery path
instead of the API surface. Doing it once, below both, is also the only place it can be tested once.

**Why reentrancy is forbidden rather than defined.** A shell that calls back into the layer from inside a
change notification — selecting a row in response to an insert, say — either deadlocks against whatever
guards the window's state, or re-enters diff computation while a batch is half-applied and corrupts the
index space the batch is expressed in. Both are possible to define away and neither is possible to test
comprehensively. Forbidding it makes the layer's internal locking straightforward and makes the rule a
shell author can hold in their head: **receive, record, return; act on the next turn of the loop.**

**Why cancellation must be synchronous.** [D-18](presentation-layer.md) says cancellation "is not an
optimization here" because a fast scroll supersedes window requests faster than they can be served and a
search supersedes a query on every keystroke under NFR-5. What that argument leaves out is the failure
mode: a shell cancels an observation because it is about to free the context that observation writes into.
Best-effort cancellation makes that a use-after-free **at a C ABI**, on the one boundary shell-boundary.md
already concedes memory-safety bugs are possible. NFR-6's zero-dropped-frame fling generates these races
at scroll rate, and L3 in [memory pressure](../runtime/memory-pressure.md) generates them in bulk by
destroying every window and its view hierarchy while requests are in flight.

**What it costs.** The hop is a real cost against NFR-2's 50 ms folder switch and NFR-7's 16 ms optimistic
feedback — one main-loop turn per delivery, which is the budget those targets were going to spend anyway
on the frame that displays the result. Synchronous cancellation costs a rendezvous with in-flight work
rather than a flag set, so a cancellation call can block briefly, and it must therefore never be made from
a place that cannot afford to wait.

**Contestable because:** synchronous cancellation from the main thread is a main-thread block, which is
the thing NFR-6 exists to prevent. The bet is that the rendezvous is short because the work being
cancelled is a query rather than a network round trip, and that bet is unmeasured. If it proves wrong, the
answer is an explicit quiescence handshake — cancel, then await confirmation before freeing — and not a
retreat to best-effort, because the retreat reintroduces a use-after-free rather than a slow frame.

## D-66 — The boundary's representation, stated once

**Chosen:** one calling convention for every entry point, one string representation, one aggregate shape,
and build-time exhaustiveness in place of runtime tolerance.
**Rejected:** per-call conventions chosen for each function's convenience; opaque row handles with
per-field accessors; a runtime fallback for a discriminant a shell does not recognise.

[Shell boundary](shell-boundary.md) requires that *"every type crossing the boundary needs an explicit,
stable representation"* and that the ownership rules *"be written down rather than inferred"*. The rules
above do the ownership half. This does the representation half, and it is one decision rather than five
because the argument is the same for all of them: [D-17](shell-boundary.md) keeps the surface narrow so
that its rules can be held in one file, and a boundary with five conventions cannot be.

### Every call returns a status, and results leave through out-parameters

**No entry point encodes failure in its return value's domain.** Every function returns a status; a
result reaches the caller through an out-parameter the caller owns and the layer writes. Sentinel
returns, null-means-error, and a thread-local last-error are all excluded.

A thread-local last-error is the one worth naming, because it is conventional in C and wrong here:
[D-19](overview.md) is a work-stealing runtime, and D-48's rule 2 confines shell calls to the main
thread — so a last-error is *nearly* safe, which is worse than either safe or unsafe. The convention that
is correct only while a rule elsewhere holds is the convention that breaks when that rule is relaxed.

**The status distinguishes three outcomes, and the third is why this is a requirement rather than a
style.** An operation may succeed; it may fail in an identified way, in which case the failure is an
identified state the shell renders — the section below says who owns those; or it may have been
terminated by a caught panic. [D-47](overview.md) requires that a caught panic *"MUST NOT be silently
absorbed as an ordinary parse failure"* and that it be counted per subsystem — and if the boundary
collapses it into the same status as an ordinary failure, the count is unobtainable at exactly the layer
where a shell would otherwise report the defect. A caught panic is therefore its own status value,
everywhere.

**A fourth value is a refusal, not an outcome.** The runtime panel's flush, asked while another job has
that account's adapter, is answered *busy* under [D-122](lifecycle.md): nothing was done, it is not a
failure to render, and the shell asks again when the eighth host callback below says the account is back.
**Amended (#262):** the refusal now arrives as the flush's answer rather than as the call's return, and
a save is no longer refused at all.

**A fifth value is the provider's refusal, with a delay.** A read the provider throttled — asked Sift to
wait, or said it is unavailable for a stated time — is answered *throttled* together with the delay it
asked for. It is not a failure to render either: the shell says it is waiting, and asks again after the
delay, which it does not do after a failure (#258).

### A read that needs a provider is asked, not made

**Opening a body, reading its source, and listing its attachments are requests** (#258) — **and so,
amended (#262), are saving an attachment and the runtime panel's flush**. The call
returns at once with a ticket and never waits on a provider; the answer arrives on the shell's main loop,
under D-48's rules, through a callback the request supplied, **exactly once per ticket** — with what was
asked for, with *throttled* and its delay, or with a failure. A request is answered from the body cache
or from the structure an open document already fetched where it can be, and is otherwise queued for
whoever has the account under [D-122](lifecycle.md). That is why a shell may hand the request a context
it keeps alive until the answer, and release it there.

**A newer request supersedes an older one from the same context for the same kind.** One still waiting
is withdrawn and answered as failed; one already being served is answered as failed when it arrives.
**Amended (#492): a superseded body is answered as failed at once**, even while it is being fetched or
rendered, and no document is registered for it, so moving through messages leaves nothing behind but the
newest. A body that had already come for it is kept, and written to the cache by whatever renders rather
than by the call that superseded it, which writes nothing. FR-8's *load once* ends for the message left as
the next one is asked for, not as it is drawn. One rendered and not yet handed over is revoked, so no
token outlives a reader that never saw it. A shell compares the ticket it is answered with against the
one it is waiting for and discards the rest — the selection moved on while the answer was fetched —
closing any document a discarded answer still carried.

**What a reader shows meanwhile (#492).** The message on screen stays there until the chosen one can be
drawn whole, its envelope and its body together, so a body that is already on this machine replaces it
with nothing in between. After [L-61](../limits.md) the chosen message's envelope is drawn over an empty
body, and it is said, on screen and to a screen reader, to be loading. **What is held is a picture.** Its
token is revoked before the next document is asked for
([D-90](../rendering/webview-isolation.md)), and until the two agree nothing in the reader acts for
either: not a link, not an attachment, not its images, not find, and not the dwell. A screen reader
hears that a message has loaded once for each message chosen, and that one is loading only where L-61
passed. A retry after a provider's throttle is waited for in the same way and said to be loading in the
same way, and what was said of one message is never drawn under another's envelope. Choosing nothing, and
a mailbox that replaces the list, empty the reader at once.

**A save is never superseded** (#262). Each is a file the person confirmed by its path, so a second save
from the same context does not make the first stale: every save is answered with what it did, and a
written file is never reported as failed. A save's plan is resolved first, in the call, from the
structure the open document already holds — no provider is asked — so the path is shown before anything
is written; the request then spends the plan, and a save that failed is asked again from a new plan,
whose path is shown again. **Two asks for one account's flush** before it begins are one flush, answered
to both; one asked once a flush is already out is answered by the next, which sends what was queued
after the first began.

**Amended (#271): the account work that waits is asked, not made, too.** Opening the container at
launch, completing a browser sign-in, removing an account and storing a new password each return at
once with a ticket and are answered once, through the request's callback, with whether the work was done
and the account it added or removed. They run in the order asked, on a lane of the pool of their own, so
none waits behind a sync. The layer a launch hands back holds no accounts until its open is answered;
a shell draws a starting state meanwhile, and calls nothing that changes the application until then,
because the open replaces it. A refused open is a refused launch, as it always was.

**Amended (#269): what a sender's verdict changes is asked, too.** A body opened from the cache before
its sender's verdict was stored says so, and a reader that wants to hear what the verdict — read behind
it — changes asks, and is answered once through that request's callback: whether *always load from this
sender* is now available, and whether the body should be opened again. The read is the one the open
already queued; asking adds none.

**Amended (#120): a body drawn before the filter engine was ready asks the same question.** Such a body
says so where something was refused for the engine's absence alone, and the same request is answered when
the engine has been built, or its build discarded. It is how that body is refreshed: the reader opens it
again only where the answer says more is now permitted. See
[content blocking](../rendering/content-blocking.md#d-10--a-browser-grade-filter-engine-as-authority-compiled-engine-rules-as-backstop).

These callbacks are **answers to calls, not host callbacks**: each belongs to one request, and nothing
in [D-67](#d-67--the-boundary-has-a-second-direction-and-it-is-not-an-observation)'s closed set grows
for them.

### A reader reports attention; the layer owns the dwell

**[D-52](../mail/mutations.md)'s mark-read dwell is the layer's**, and a shell holds no timer for it. A
reader reports four facts about the message in front of it: the body view finished loading its whole
document (*rendered*), it moved to another message or closed (*left*), and its window resigned or became
key (*unfocused*, *focused*). The layer arms and cancels the dwell on its own wheel from those, and a
reader that never reports *rendered* — its load failed, or was superseded — never marks anything read.

### What a call on the shell's loop may wait for

**Amended (#262): a call on the shell's loop never waits on a provider, the network, or a disk write
whose size someone else decides** ([D-19](overview.md) as amended) — **or, amended (#492), on the
rendering of a message**, whose size its sender decided. Everything that does is one of the
requests above, or work the layer's worker does unasked. What a call may still do is bounded local work,
and the boundary states which:

- **Take the session.** [D-122](lifecycle.md) guarantees no job holds it across a provider round trip
  — a sync, a flush and a server search each hold it only for their store steps — nor across the
  sanitizing or transforming of a body, so a selection, a
  thread, a query check or a gesture waits for a store step at most, never for a slow server. A list's
  rows and a sidebar's counts are not read in the call at all
  ([D-152](#d-152--a-read-as-long-as-the-mailbox-is-asked-and-made-in-steps)), and neither is a search
  ([D-158](#d-158--a-search-is-asked-and-the-latest-one-wins)); each holds the session for one step at a
  time.
- **Write a gesture's own rows.** A triage gesture journals its intents before it returns (D-51), as one
  transaction for each account it is over, and *always allow this sender* writes one allowance row. Each
  is a write to an account's own files that nothing outside this machine can lengthen, which is why both
  are answered in the call rather than through a request. That holds for a gesture over at most
  [L-60](../limits.md) messages; a longer one is only begun in the call
  ([D-156](#d-156--a-gesture-over-a-long-selection-is-begun-and-carried-out-in-steps)).
- **Resolve a save's path.** One check that the directory the platform's chooser just returned is one,
  and at most the disambiguation bound's name probes inside it.

- **Read what a key or a stated count bounds.** One message's row, one thread's rows up to the number
  asked for, and the probe that says whether an account's store still answers are each a lookup whose
  length does not grow with the mailbox, and the person is waiting for that answer and nothing else. The
  lists the installation itself holds — its accounts, its saved searches, its settings — are as long as
  the person made them.

**What this does not cover yet is a selection as long as a search** (#468). What is asked of the
selection — the tags it carries, whether a message in it is flagged — is a lookup for each message
selected, which is nothing for the few a person picks and is not for every hit. It is the exception, not
an example of the rule.

**The rule is checked, not hoped for.** The thread that initializes the boundary is the shell's loop
by D-48's second rule, and in a debug build — every test — a provider round trip made on that thread
fails, as does a call the boundary declares blocking (a granted resource's fetch and reads, which a
shell makes off the engine's thread), as does rendering a body, and as does any
of D-152's reads or any step of a search. A release build checks nothing. **Amended
(#271):** there are no exceptions — opening the container, completing a browser sign-in, removing an
account and storing a new password are requests (below), and the guard fails each of them made on the
loop.

**A resource's bytes reach the engine without the loop waiting for them, and without the loop being
what a load waits for.** A shell answers the engine on its main thread, so each chunk of a granted
resource crosses to it; the crossing is posted rather than waited for, and at most one chunk is in
flight to the main thread per load — the backpressure that keeps a slow main thread from accumulating
a load's whole body in its queue.

### Strings are UTF-8 with an explicit length, and are never NUL-terminated

**Every string crossing the boundary is a pointer and a byte length, in UTF-8**, and the length is
authoritative. Nothing on this boundary scans for a terminator.

This is a security property rather than a convenience. [NFR-54](presentation-layer.md) makes the
presentation layer responsible for normalizing attacker-controlled text — display names, subjects,
snippets, folder and tag names, attachment names — *before* it crosses, and a terminator-delimited
representation makes the crossing itself lossy in an attacker-reachable way: a byte the sender chose
truncates the value, and the shell renders a prefix of a subject while the layer believes it handed over
the whole one. Every truncation on this boundary MUST be one the presentation layer performed
deliberately, under a bound in [limits](../limits.md), and none MUST be a property of the encoding.

**Validity is established once, where normalization happens, and is not re-checked by the shell.** The
layer guarantees well-formed UTF-8 on this boundary in the same way the sanitizer guarantees it under
[I10](../rendering/sanitizer-invariants.md); a shell that validated again would be asserting a property
it cannot repair, and a shell that validated *instead* would be the second normalization site NFR-54
exists to prevent.

### Rows cross as a contiguous array, borrowed for the callback

**A batch of list rows crosses as one contiguous array of fixed-layout records, borrowed under the
ownership rule above**, with each record's text fields carried as pointer-and-length into storage the
layer owns for the duration of the delivery.

The alternative — an opaque row handle plus one accessor per field — is what a boundary designed for
safety rather than for this workload would choose, and it is arithmetically excluded. FR-6's list carries
roughly ten fields, and [NFR-6](ui-shell.md) requires zero dropped frames over a ten-thousand-row fling
with cell reuse; per-field accessors turn one delivery into six figures of boundary crossings for a
gesture whose entire budget is frame-shaped. The contiguous array is what lets a shell bind a batch in
one pass.

**What that costs is stated plainly**: fixed-layout records are the part of this boundary that
[D-17](shell-boundary.md) concedes memory-safety bugs are possible in, and D-60's generated declarations
in [workspace](../build/workspace.md) exist precisely so that the two sides' idea of that layout cannot
disagree silently.

### An unknown discriminant is a build failure, not a runtime case

**Every enumerated value crossing this boundary MUST be handled exhaustively by every shell that ships,
checked when the project is built. There is no runtime fallback for an unrecognised discriminant, and one
MUST NOT be added.** A shell that does not ship yet handles none of them and owes what
[D-151](ui-shell.md#d-151--a-shell-draws-words-and-reports-and-the-core-decides) says it owes.

This is deliberately the opposite of the rule [provider model](../mail/provider-model.md) states for
capabilities — *"an unrecognised capability is ignored, not fatal"* — and the difference is that a
capability set is written by an adapter and read by a build that may be older, while **both sides of this
boundary ship in one binary**. D-17 says so in its own argument for a C ABI: there is *"no version skew
to detect, because both sides ship in one binary"*. Nothing here is ever older than anything else here.

So a runtime fallback would not be tolerance; it would be a hiding place. [D-56](presentation-layer.md)
requires that *"every state has a rendering in every shell that ships"*, and the way that rule
fails is not by anyone deciding against it — it is by a shell quietly rendering "something went wrong"
for a state whose real rendering was never written, on one platform, for as long as nobody looks. A build
failure is the only enforcement that cannot be deferred, and it is the same enforcement
[workspace](../build/workspace.md) applies to the boundary's own layout.

**Amended (#456): what is checked, and how.** The boundary is a C ABI, and Swift reads a C constant as a
plain integer, over which no `switch` is ever complete. So the generator that writes the C header also
writes each closed set as a Swift enum, committed and held to the ABI crate by
[D-60](../build/workspace.md)'s drift check. Three things then hold on macOS:

- **A value added to a set stops the macOS build** at each place that decides over the whole set and has
  no answer for it.
- **A set cannot cross unnoticed.** A constant the generator cannot place in a set fails it, and so does a
  C enumeration other than the call status.
- **The shell cannot name a value by its header constant.** A gate rejects one of any set in the shell's
  own code.

A number outside its set stops the shell at once. The two sides ship in one binary, so such a number is a
defect in one of them, and wording it as some other state is the fallback refused above. The other
direction is unchanged: a value the shell hands over arrives as an integer, and the layer refuses one it
does not know.

**Five things are not checked, and review still carries them:**

- A catch-all branch written over one of the enums. The compiler accepts it, and it hides the next value
  as an integer would have.
- An equality test against one value of an enum. It is right where the question is whether this is that one
  value, and wrong where every other value is then given the same words, because a new value takes them
  without stopping the build.
- A raw field compared with a literal number, which names no constant for the gate to find.
- The status every call returns. A shell compares it with the outcomes it acts on and treats every other
  as a failure.
- A set that crosses as a string, such as a gesture's intent or a folder's role (#462).

### The main-loop hop is arranged at initialization, by the shell

D-48 rule 1 requires the layer to deliver on the shell's main loop while
[presentation layer](presentation-layer.md) forbids it to contain a widget toolkit. **The shell therefore
supplies, once at initialization, the means of scheduling work onto its own loop**, and the layer calls
it. AppKit and GTK4 both provide such a primitive natively; neither is reachable from a toolkit-free
layer, and neither needs to be.

**Deliveries are coalesced per observation rather than posted per notification.** A delta applying
thousands of envelopes must not become thousands of main-loop items — that is NFR-6's frame budget spent
on scheduling — so the layer accumulates and posts a batch, and D-48's atomic-batch rule already says
what a shell does with it. Where the shell cannot keep up, the layer coalesces further rather than
growing an unbounded queue: a queue that grows is an unbounded cache by another name, which
[memory pressure](../runtime/memory-pressure.md) forbids outright.

### Cancellation rendezvous with workers, and discards what is already posted

D-48 requires that after cancellation returns, no further callback arrives *"on any thread, ever"*, and
its own contestability note worries only about how long the rendezvous takes. There is a sharper problem
it does not reach: **a delivery already posted to the main loop will still arrive**, and the thread
calling `cancel` is the thread that would have to drain it — so a cancellation that waited for posted
deliveries would deadlock against itself, deterministically, every time.

**Each observation carries a generation, every posted delivery carries the generation it was posted
under, and cancellation advances it.** Cancellation then rendezvous with *worker-side* work only, which
is the short wait D-48 bets on, and a stale delivery that reaches the main loop is discarded by
comparing generations rather than waited for. The guarantee D-48 states is preserved exactly — no
callback for that observation is *delivered* after cancellation returns — without requiring the main
thread to wait on itself.

This is what makes the use-after-free D-48 is about actually closed. The shell cancels because it is
about to free the context the observation writes into; with a generation check, the posted delivery that
would have written into freed memory never reaches the shell at all.

**What it costs:** a generation on every observation and a comparison on every delivery, and the
discipline that no delivery path may skip the check. The check is cheap; remembering it exists is the
part that needs writing down.

**Contestable because:** generations solve the posted-delivery race and do not solve a shell that frees
its context without cancelling first, which remains undefined behaviour that no mechanism here detects.
The honest position is that this boundary depends on the shell obeying a protocol, and narrowing the
protocol is the only defence available at a C ABI.

## D-152 — A read as long as the mailbox is asked, and made in steps

**Chosen:** the rows of a list, the folders' unread counts, an account's tags and the smart folders'
counts are never read on the shell's loop. They are read on a lane of the pool of their own, **a bounded
step at a time**, and the session is let go of after every step. A list's rows arrive as they always did,
through its observation. The sidebar's counts are **asked for**, by a request answered once on the loop,
and the calls that list folders, tags and smart folders then return what was last read, at once. The
number of unread messages in a folder is **kept by the store as mail changes**, in the transaction that
changes it, and is not counted when it is asked for.
**Rejected:** the reads left in the call; the same reads moved to a worker and each made under one hold;
a second, read-only connection to each store; one request for every count; a count computed in memory
and adjusted as mail changes; a timer that refreshes the counts.

**Why off the loop.** D-48 delivers on the shell's loop, and that was read as permission to *read* there.
A disk that is slow, asleep or busy then holds the window still for as long as the read takes, and the
read is longest when nothing is in memory — at launch, and after the shed that [memory
pressure](../runtime/memory-pressure.md) makes on purpose. The delivery belongs to the loop; the read
does not.

**Why in steps.** [D-76](../storage/data-model.md) opens each store exclusively, so there is one
connection and one session to reach it through, and a second connection is not to be had. A read moved to
a worker and made under one hold therefore leaves the loop waiting exactly as long, on a lock instead of
on a disk. So a step examines at most [L-59](../limits.md) rows, and stops sooner once it has held the
session for a frame, because how long a row takes is the disk's to say. Four things are outside both,
and are named at the end of this decision. Between two steps anyone else may
have the session. **The shell's loop goes first**: a step does not begin while another caller is waiting,
because a lock is not a queue and the thread that just let go of one tends to win it back.

**Why the store keeps the unread counts.** Counting them reads every unread message in the mailbox, for a
number that changes by one. A count the store maintains inside the transaction that changed the mail can
never disagree with the mail after a crash, is one row to read, and is right whoever wrote the change —
sync, a gesture's reconciliation, or a retention pass. What a person has done and the provider has not
yet confirmed is still laid over it when it is read ([D-51](../mail/mutations.md)).

**What a shell must honour:**

- **A request is answered once, whatever happens**, and the answer means *ask the listing calls again*.
  It says only whether everything could be read. What a store refused keeps its last value, and the
  answer says something failed. What is gone was read: a smart folder whose account or folder no longer
  exists loses its count, and that is not a failure.
- **Asks are joined.** Those waiting for the same reading are answered by it together; one made while it
  runs is answered by the next, which sees what changed meanwhile. A shell needs no order of its own.
- **Not read yet is not empty.** An account whose folders nobody has read says so, and it is a different
  answer from an account with none. A shell shows the account, keeps drawing what it last drew beneath
  it, and forgets nothing it remembers about rows it was not shown. One that offers a list to choose from
  asks for it first, and says so where it still cannot be listed. A count nobody has made is absent,
  never zero.
- **An observation's first window always arrives**, even where it holds nothing. A person who chose
  another folder is otherwise left looking at the last one's rows with no way to tell an empty folder
  from one still being read. Every window after it arrives only where something changed.
- **The folders and the smart folders are asked for separately**, because one is a row each and the other
  can pass over a mailbox. Asked together, every folder would wait for the slowest search.
- **A shell asks when something may have changed**, and never on a timer.

**Order and stopping.** Lists come before counts, and again between two steps of a count, because a
person who chose a folder is waiting for its rows. Only the latest window of an observation is kept for
the loop, so a loop that was away is handed one delivery. A cancelled observation is delivered nothing,
as D-48 says, though its read may still be in progress. An account removed during a read ends that read,
and a quit waits for no step ([D-70](lifecycle.md)).

**What it costs.** A list shows its rows some turns after it is asked for rather than on the next, and a
long read takes slightly longer in steps than whole. Mail that changes between two steps could be read
half before and half after, so the last step of a list reads its whole window again under one hold — one
bounded read more. Every write that adds, moves, marks or removes a message also updates a count. And the
counts last read are held in memory: one row for each row the sidebar draws, replaced by the next reading
and dropped with the account, so it is the size of what is on screen and not a cache.

**Contestable because:** four things a step can do are bounded by neither the rows nor the frame. The
full-text index answers a smart folder's words for one account in a single statement. A read, whether of
a list or of a count, has to go through everything pending on each account it reads, to know what of it
applies: once, and again only after a change to what is pending, never at every step. An account's tags
are listed whole, with one lookup for each. And a list's last step reads its whole window, as above,
which grows with the window and not with the mailbox. The first grows with the mailbox and is the
longest. If the wait for it is felt, the answer is to bound what a count asks of the index, not to widen
this lane.

## D-156 — A gesture over a long selection is begun, and carried out in steps

**Chosen:** a triage gesture, or an undo, over more than [L-60](../limits.md) messages is only **begun** by
the call that makes it, which answers that it is running and over how many. It is carried out on D-152's
lane, **a bounded step at a time**, under D-152's rule that a step does not begin while anyone else is
waiting for the session. A first pass reads every message and decides whether the gesture may be made at
all; the steps that record it follow. How far it has got reaches the shell through
[D-67](#d-67--the-boundary-has-a-second-direction-and-it-is-not-an-observation)'s eleventh host callback,
and can be asked for by a window that opens meanwhile. At or under the limit nothing changes: the gesture
is made in the call and its answer is what it did.
**Rejected:** every gesture made in the call; every gesture made in steps; one worker job under one hold;
a control that stops a gesture part way; a queue of gestures.

**Why the call cannot do it.** *Select every hit* makes a selection as long as a query matches, and what a
gesture reads and records grows with it. [D-85](../mail/mutations.md)'s single write for each account took
most of that time away, and what is left is still many frames for some thousands of messages in memory and
more for ones that are not. The person has just asked for the largest thing they can ask for, and a window
that stops answering is a poor sign that it is being done.

**Why not every gesture.** The few messages a person picks by hand are recorded inside
[NFR-7](ui-shell.md)'s budget in the call, and the answer the call returns is what a shell beeps, redraws
and offers the undo from. Two turns of the loop would be spent to say what is already known.

**What a shell must honour:**

- **Running is an answer, and it is not a result.** The call reports nothing recorded yet. What the gesture
  did is what the callback says when it ends: finished, with how many messages were changed and how many
  were left, or refused, with nothing changed. **Finished with none changed and none left is not a
  failure**: every message was already as asked ([FR-15](../mail/mutations.md#fr-15--undo)). What is in
  neither count was already so, for a gesture made in the call as well.
- **While it runs, everything that changes mail is unavailable**, undo included, and D-98 makes an
  unavailable action absent. Reading, searching and selecting are as they were. The selection was copied
  when the gesture began, so changing it changes nothing under way.
- **Progress is a state and not a log.** At most one report is on its way at a time, and it says how far
  the gesture had got when the loop came to it. An end is always reported, and once.
- **Progress is drawn where the undo is, and offers nothing to press.** Its end is where the undo appears,
  with its whole window left ([D-86](../mail/mutations.md)). A shell says aloud that a long gesture began
  and how it ended, and not each report between.

**What it is over, when things change meanwhile.** A message that has gone by the time it is read is
counted as left alone. So is the share of an account removed since, and an account added under the same
name is not that account: a share is recorded for the account it was read from. A refused step ends that
account's share alone ([FR-17](../mail/mutations.md#fr-17--bulk-operations)).

**Stopping.** A quit waits for no step ([D-70](lifecycle.md)): the step in progress is recorded whole or
not at all, and none follows it. What was recorded is sent at the next launch, with no undo offered.

**What it costs.** A durable write for each step rather than one for each account. The list is read again a
few times while a gesture runs, for its rows to go as they are recorded. No second gesture can be made
until the first ends, which is felt by somebody triaging quickly behind a very long one. And the first pass
draws no count, because nothing has been changed yet.

**Contestable because:** a queue of gestures would let the second one wait its turn rather than be absent.
It was not taken because what the second is available over depends on what the first did, so it could be
accepted now and refused when its turn came, with nobody looking.

## D-158 — A search is asked, and the latest one wins

**Chosen:** a search of the mail Sift holds, the page after it, and *select every hit* are each **asked
for** by a call that reads no store and returns at once, and answered once on the shell's loop. They are
made on D-152's lane, in its steps. There is **one place** for the three together, and a newer request
takes the older one's, wherever that had got to: the older one is given up between two of its steps and is
never answered. *Select every hit* empties the selection when it is asked and fills it when it is
answered.
**Rejected:** the search left in the call; a search on a worker under one hold; a queue of searches;
interrupting the store from the loop when a newer request arrives; keeping the old selection until the new
one is ready; a selection that grows as it is found.

**Why the latest only.** A person typing asks for a search at every key and wants the answer to the last.
On a slow disk a queue would answer each in turn, and the results would fall further behind with every key.
Nobody is waiting for what was replaced, so nothing is owed for it.

**Why nothing is interrupted.** The engine can be told from another thread to abandon the statement it is
running. The loop would then be reaching into a connection it does not hold, and could as easily stop
whatever took the session next, a sync's write among them. Asking between two steps costs at most the step
in progress.

**What a search is over, when mail changes meanwhile.** The session is let go of between two steps, so mail
can arrive, go or change while a search is made.

- **A match is asked again before it is answered with**, where its account's store has changed since. What
  was deleted, moved out of view or no longer matches by then is not in the answer. A row already read
  stands as it was read, as one in a finished search would.
- **What arrives during a search is not in it.** Every message's identity is later than those before it,
  so a search has an edge it can hold to.
- **A page that came up short is filled from what follows.** Its next page starts strictly after the last
  place looked at, so nothing is repeated between the two and nothing is skipped.
- **An account removed meanwhile** leaves a search of every account, and ends one of that account alone,
  which is then answered as failed.

**What a shell must honour:**

- **Asked is not answered, and is not empty.** Until the answer comes a shell says it is searching. It
  never says that nothing matched, which is a claim about mail nobody has looked at yet. It keeps what it
  last drew, and what it last drew is still the last query's.
- **Nothing is owed for a request that was replaced or cancelled.** A shell that stops waiting for one
  forgets it.
- **Cancelling is synchronous, and covers everything a search can be waiting for**, the servers' half
  included, as D-48 says of an observation.
- **The servers' half is asked after the local one is answered**, and only if nothing newer was asked. A
  newer local search makes an older servers' answer stale when it is asked, not when it is answered.
- **A next page is not asked for while something else holds the place**, because it would take it.
- **A selection of every hit is shown and said while it is gathered.** Nothing is drawn as selected
  meanwhile, which looks like a selection that was lost. A gesture refused for that reason is refused with
  the reason.
- **Results that stand after a newer search failed stop saying that a server is asked.** Asking for the
  newer one gave that answer up.

**Every hit is selected whole or not at all.** Between the asking and the answer nothing is selected, so a
gesture made then finds nothing and is refused, and is never made over part of what was asked for. A long
gesture already under way took its messages with it when it began (D-156), so a selection that arrives
during it changes nothing in it. The selection covers what had arrived **when it was asked**, and the query
whose results are on screen, not one still being made. When the servers' results join a list whose every
hit was selected, the shell asks again with what the list now shows; that adds what it shows and still
nothing that arrived since. A selection the person makes meanwhile takes the place of the one being
gathered. If an account is removed in between, the answer is a failure and nothing is selected, because
part of what was gathered is gone.

**What it costs.** Results are drawn some turns after the key instead of in it, and a search takes slightly
longer in steps than whole. A search during a sync asks the full-text index about its matches again. A
long gesture waits for a search made during it. And mail stored while the machine's clock was ahead can
have an identity later than the edge, and is then left out of a selection of every hit: it does less than
was asked, never more.

**Contestable because:** one statement in a search cannot be divided. The full-text index answers a
query's words for one account whole, and asks again whole where that account changed. It is the longest
thing a search does and grows with the mailbox, so on a slow disk a call from the loop can still wait for
one of them. A frame bounds everything else a step reads; the entries it only passes over are bounded by
that and not by L-59. Making that statement shorter is
[NFR-5](../storage/search.md#nfr-5--latency)'s work, and not this decision's.

## Change notifications

Delivered under D-48's rules, and expressed so that a shell applying them in order arrives at the state
the layer holds.

**A batch is atomic and its indices are in the post-batch space.** The shell applies the whole batch or
none of it, and every index refers to the result. **Moves are expressed as moves**, not as a delete paired
with an insert, because the two are not equivalent to a list view: a move animates and preserves the row's
identity and its cell, while a delete-plus-insert destroys and recreates it, which is visible and which
loses the selection D-18 already requires the layer to own.

This convention is stated rather than inferred because the two toolkits' batch-update interfaces do not
agree about it, and an inconsistent batch is a hard failure rather than a glitch on at least one of them.
Choosing in the layer means one shell translates; leaving it unstated means both shells translate
differently and the flagship [unified inbox](presentation-layer.md) view — the merged, independently
mutating stream D-4 admits is the hard case — is where the disagreement first shows.

**An observation is anchored, not an integer range.** D-4 merges per-account streams that mutate
independently, so a window expressed as "rows 40 through 80" is already wrong by the time it is served.
The shell declares the window it is looking at and the layer maintains it across change.

## D-67 — The boundary has a second direction, and it is not an observation

**Chosen:** the shell registers, once at initialization, a small closed set of **host callbacks** the
layer may invoke on its own initiative; they are not scoped to any view, they are not cancellable, and
they survive the destruction of every window.
**Rejected:** modelling core-initiated events as observations the shell must register; letting the core
reach a toolkit directly.

**Why anything is needed at all.** The protocol as previously stated is entirely shell-initiated: the
shells *"send intents and requests and receive prepared view models"*, and every callback answers an
observation the shell registered. Eleven things in this design are core-initiated and answer no observation,
and each of them is a requirement rather than a convenience:

| Event | Requirement | Why no observation can carry it |
|---|---|---|
| Destroy every window | L3 in [memory pressure](../runtime/memory-pressure.md) | The governor decides; a window cannot observe its own destruction being ordered |
| Re-authentication is needed | [FR-2](../security/credentials.md) | Its own text requires the prompt *"through the always-on surface"* because there may be nothing on screen |
| The bundle was replaced | [FR-26](process-model.md) | The restart prompt has no window to be requested from |
| A notification was activated | [FR-23](ui-shell.md) | *"May mean opening a window on a process that has none"* |
| The account condition changed | [D-49](../runtime/failure-model.md) | The annunciator must reach the user with no window open, by that decision's own rule |
| An authorization callback arrived | [D-36](../security/credentials.md) | The platform delivers it to the process, not to a view |
| New mail arrived | [FR-23](ui-shell.md) | The scheduler's tick brings it in with nobody looking, and a notification exists for exactly the state in which no window is open |
| An account a gesture was refused for is back | [D-122](lifecycle.md) | The refused calls are not observations, and a standalone reader that was refused has none to be told through |
| A write the provider refused | [D-38](../mail/mutations.md) | The scheduler's flush sends almost every intent with nobody looking, and the correction it causes must be announced whether or not a window is open to draw it |
| Destroy every body view | L2 in [memory pressure](../runtime/memory-pressure.md) | The governor decides, as for L3; a body view cannot observe its own destruction being ordered, and the views in standalone readers belong to no observation at all |
| A long gesture got further, or ended | [D-156](#d-156--a-gesture-over-a-long-selection-is-begun-and-carried-out-in-steps) | It is over a selection copied when it began and not over any list, every window draws the same progress, and it goes on when the window it was made in closes |

**The seventh entry was added by amendment**, as this section requires. FR-23's notification had an
activation half from the start and no delivery half: nothing could tell a shell that an account had
received mail outside an observation, and an observation belongs to a window. The entry carries the
account, FR-23's count of delivered-and-unread arrivals, and the newest of them, and it is called once
per account per scheduler tick that brought any in — the coalescing FR-23 already specifies. Because
"delivered and unread at that moment" cannot be reconstructed afterwards, the layer holds what a tick
found until the main-loop hop announces it, merged per account so that what it holds is bounded by the
number of accounts rather than by how long the shell's loop was away. Activation arrives at the shell
from the platform carrying only identifiers, so the boundary also answers a message's list row by
identity alone, which is what makes the reader addressable from a cold start.

**The eighth entry was added by amendment** as well (#233). D-122 refuses a gesture that needs an
account's provider while a job has that account's adapter out, rather than letting the shell's loop wait
for the job; a refusal is only half an answer unless something says when to ask again. **Amended
(#258):** a read — a body, its source, an attachment list — is no longer refused but queued and answered
through its own request, so the entry now serves only the gestures D-122 still refuses: a save, and the
runtime panel's flush. **Amended (#262):** a save is queued like a read, so the entry serves the panel's
flush alone, which is refused on the worker when another job has its account — and with today's single
worker, which runs one job at a time, that does not arise; the entry stays so that a wider pool does not
need a new one. The entry carries
the account, and is called once per refused account on the first main-loop hop that finds its adapter
home — never for an account nothing was refused for, so it costs nothing at idle.

**The ninth entry was added by amendment** too (#316). D-38 requires that when Sift's own action
fails, the correction be accompanied by a notice naming what did not take effect. A provider's
refusal settles the intent at once and retires its overlay, so the row returns to where the server
has it — and the flush that sends almost every intent is the scheduler's, with nobody looking. The
entry carries the account, the intent by its stable identifier, and how many messages it did not
take effect on: the [state register](state-register.md)'s reconciliation notice, with the shell
supplying every word. Like new mail, a refusal cannot be recomputed afterwards, so the layer holds
what a flush found until the main-loop hop announces it, merged per account and intent so that what
it holds is bounded by the number of accounts times the closed intent set. It is called only where a
flush was refused, so it costs nothing at idle.

**The tenth entry was added by amendment** (#359). L2's largest action is destroying the body view, and
only a shell holds one, so a tier that could reach no body view reclaimed none of the allocation it
exists for. The entry carries nothing: it is issued on a climb into L2 — where the governor's own list
sheds the body view and keeps the windows — and never on a climb into L3, whose window destruction
takes every body view with it. Like L3's, it is issued and never awaited. Each reader closes its
document as its view goes and keeps the envelope of the message it was showing, with the reason stated;
the next message shown makes a body view again. A shell-side reading of the tier the pressure call
returns was the alternative, and it was not taken: it would put the decision of what a tier sheds in
each shell, where D-93 puts it in the governor and the first entry already reaches the shell this way.

**The eleventh entry was added by amendment** (#469). D-156 carries a gesture over a long selection out in
steps, and its call returns before most of it has happened. The entry carries where it has got to — still
running, finished or refused — with the intent, whether it is an undo, how many messages are done of how
many, and once it has ended how many were changed and how many were left. A callback made with the call,
answered once as D-48's requests are, was the alternative. It was not taken because every window draws the
progress and the undo that follows it, a gesture outlives the window it was made in, and a window that
opens part way has to join in. At most one report is on its way at a time and none is made while no long
gesture runs, so it costs nothing at idle.

**Why a closed registered set rather than a general channel.** Every one of these is a case where the
core must reach the *application*, not a view, so the natural implementation is for the core to hold
something toolkit-shaped — and that is the one thing [presentation layer](presentation-layer.md) forbids,
since *"the shared logic below them is Rust with no widget toolkit in it"* is the premise D-1's whole
two-shell economics rests on. Registering callbacks inverts it: the shell hands the layer function
pointers, the layer knows nothing about what they do, and the toolkit stays entirely above the boundary.

Keeping the set **closed and enumerated here** is what stops it becoming the general escape hatch that
dissolves the command-and-view-model shape. A twelfth host callback is an amendment to this table, which
is the same discipline [mutations](../mail/mutations.md) applies to FR-13's intent set.

**They are delivered under D-48's rules like everything else** — on the main loop, non-reentrant — with
one difference that must be stated: **a host callback has no observation and therefore no generation**,
so the D-66 discard mechanism does not apply to it. What replaces it is that the set above is
process-scoped: a host callback is valid for as long as the process is, and the shell unregisters only at
shutdown. This is why they are not cancellable, and why cancellability would be meaningless.

**What it costs:** a second shape on a boundary D-17 wants narrow, and a set that will be under pressure
to grow every time something in the core wants to tell somebody.

**Contestable because:** eleven entries is enough that a general event channel with an identified payload
would be a smaller surface than eleven signatures, and would fold neatly into the
[state register](state-register.md)'s identified-and-parameterized shape. That design is
better if the set grows and worse while it is small, because it replaces eleven checked signatures with one
that carries a discriminant — reintroducing exactly the runtime dispatch D-66 refused.

## Ownership

**Every value crossing the boundary is owned by the layer and borrowed by the shell for the duration of
the call or callback that delivered it.** A shell that needs a value beyond that copies it. The layer
frees nothing that a shell might still hold, and a shell frees nothing the layer allocated.

One rule rather than a per-type convention, because per-type conventions are what the boundary cannot
afford: D-17 accepts that memory-safety bugs are possible here and keeps the surface narrow so that the
rules can be held in one file. A borrow-for-the-call rule is checkable by reading a signature; a mixture
of owned and borrowed returns is checkable only by reading every call site in two languages.

## Identifiers a shell holds

**A message's local identity is stable for as long as that message exists in that account**, and a shell
may use it as a key for selection, for rendering the undo affordance, and for notification click-through.
**The undo record itself is the layer's**, under [D-86](../mail/mutations.md), because a window shell is
destroyed when its window closes and a countdown that dies with the view is not a decision anyone made.

The exception is stated because it exists and would otherwise be discovered: under
[D-44](../storage/data-model.md), a move on a provider with unstable identifiers that does not corroborate
to exactly one candidate "presents as a delete plus an arrival". The message under the user's selection
acquires a new identity, and the shell learns about it as a delete and an insert like any other. That is
the correct behaviour — a false join is data loss and a missed one is a display defect — but a shell that
assumed identity survived every provider operation would hold a key to nothing.

## Errors

**A failure crossing the boundary is an identified state, never a message.** The layer reports which
failure occurred and the parameters that distinguish it; the shell decides what to say and in which
language. The states are enumerated in the [state register](state-register.md); the account conditions
among them are owned by [failure model](../runtime/failure-model.md), which the register refers to rather
than restates.

## Related

- [Shell boundary](shell-boundary.md) — D-17, and why the boundary is a C ABI at all
- [Presentation layer](presentation-layer.md) — D-18, and what the layer owns
- [Failure model](../runtime/failure-model.md) — the states an error resolves to
