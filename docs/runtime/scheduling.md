# Scheduling and wakeups

**Owns:** D-25, D-94, D-137, FR-43, NFR-10, NFR-11, NFR-15.

## The enemy is wakeups, not cycles

Battery cost at idle is dominated by **timer wakeups preventing the processor from entering deep sleep
states**, not by the work performed once awake. An app that does almost nothing, twenty times a second, is
worse for battery than one that does a little, once a minute.

Every rule below follows from that.

## Rules

**One scheduler, coalesced.** All periodic work MUST funnel through a single timing wheel with jitter and
slack, so the processor wakes once per interval rather than N times. **Per-account or per-folder sleep
loops are prohibited.** This is a code-review rule.

**Push over poll, except on cellular.** Where a provider offers practical push it MUST be preferred. The
exception inverts on cellular links and is described in [network conditions](network-conditions.md).

**The poll's interval is the tier's; the flush's is not.** An account polls every L-30, and every L-46
in the Minimal tier, where [D-132](network-conditions.md) also narrows what the poll reads. The flush stays
at L-30 in both, because mutations flush in Minimal and a flush with nothing queued reaches no network. One
nothing answers waits longer in either, under D-137 below.
L-46 is a whole multiple of L-30, so the poll joins a fire the flush already takes.

**A stream rings the wheel; it is not a loop of its own** (#176). Where a provider declares an event
stream, the account's stream is opened only from a wheel fire, after its work, and held **once**: it
blocks on the server's answer, taking no wakeups, until a change is reported or L-40 runs out. A ring
arms the account's ordinary sync on the wheel, now, and the platform timer is brought forward to it; the
next fire decides whether to hold the stream again. **The poll is armed regardless**, so a stream is an
improvement in latency and never the only way mail arrives. An account's stream is opened at most once
per L-30, so a server that rings at once on every hold costs at most one extra sync a minute; one that
ends in under L-30 without a change is a failure, and each in a row doubles the wait before the next
opening to L-24's cap, never shorter than a delay the provider stated (D-87); one the server settles it
does not offer is not opened again that run. Nothing is opened with no path, where the tier does not
prefer push, for a paused account, or past L-23 once every account's own conversation and one for
on-demand work are counted. **A held stream is hung up on a path change or a pause** (NFR-33, #327),
from outside its thread, by severing its socket: every stream on a path change, and on a pause, a tier
that no longer prefers push, or no path, each that may no longer be held. It still counts against L-23
until its thread reports back, which a severed socket makes at once. That end is neither a failure nor
a ring: the opening is forgotten, so the next fire on a usable path opens the stream again rather than
waiting out L-30, never before a delay the provider stated. A ring for a paused account arms nothing.
The rules are in [network conditions](network-conditions.md).

**Connection budget.** Five accounts watching three folders each is fifteen sockets and fifteen
keepalive timers; the bound is L-23 in [limits](../limits.md). Sift MUST prefer mechanisms that
watch many mailboxes over one connection where the provider offers them; otherwise it watches only
the inbox and refreshes other folders lazily on user navigation. See
[IMAP](../mail/providers/imap.md).

**FR-43.** The set of watched folders MUST be per account,
user-selectable, and persisted as account policy. The default is the inbox plus the special-use
folders FR-5 resolves; every other folder is refreshed lazily on navigation, and FR-12's "not
cached" state carries the difference honestly. The watched-folder count is the multiplier on NFR-11
and NFR-15, both of which are stated per account, so leaving it unstated meant every idle target was
measured against a configuration nobody had chosen. It is also an affordance the set already
promised without creating: NFR-29 in [IMAP](../mail/providers/imap.md) tells a user on a degraded
server that they can act "by narrowing which folders are watched", and until now nothing let them.
**Platform integration.** Sift MUST use each platform's coalescing-friendly scheduling facilities
rather than raw timers, and MUST respect low-power and metered states. The mechanism is D-25 below.

**Backoff on failure.** Reconnection after network loss MUST use exponential backoff with the cap
and jitter of L-24 in [limits](../limits.md). Hot-looping reconnect is the classic "the mail client
ate my battery on a flaky hotspot" bug and MUST NOT be possible by construction. An account's poll and
its flush follow it under D-137 below, and a change stream under the rule above.

## D-137 — A poll or a flush nothing answers is made less often

**Chosen:** consecutive polls of one account that end with no answer lengthen the wait before its next one,
doubling from L-30 to L-24's cap with L-24's jitter. The first failure is not backed off. Any answer to a
sync ends the wait, and so does a change of network path. A sync a person asks for is never held back.
**Amended (#404):** the wheel's flush waits by the same curve, in a wait of its own that a new change ends;
and an answer to a flush, to a read of a message or to a server search ends both waits, as an answer to a
sync does.
**Rejected:** polling at the tier's interval whatever happened last; going straight to the cap for a
handshake or a certificate the two ends will not agree on; counting the wait from
[L-37](../limits.md)'s failures; one wait for the poll and the flush; letting a new change through once and
then resuming the old wait.

**Why.** An account whose server refused every connection was asked again every L-30 for as long as the
application ran (#369). It costs a radio wake and a handshake each time, on both machines, and tells nobody
anything after the second.

**What counts as no answer** is every way an exchange ends before the server says anything about the
account: the name did not resolve, nothing accepted a connection, no secure connection could be agreed, the
certificate was not trusted, or the connection was lost first. A token endpoint that neither grants nor
denies is one too, for an account that has to ask it before it can sync: at a launch, or once the mail
server has refused an expired token, whose refusal is then not the answer that counts. Any other refusal, a throttle and a server
error are answers, and end the wait. L-37 decides separately what the person is told.

**One curve for all of them.** A refused handshake or an untrusted certificate is unlikely to clear in a
minute, but an unreported captive portal, an inspection proxy and a server half-way through a renewal all
look like one and do clear. The curve reaches the cap about a quarter of an hour after the first failure, so
skipping it would save about three attempts and cost a transient fault a quarter of an hour.

**The first failure keeps the ordinary interval**, so L-37's two failures are still counted within two
polls, and one dropped poll costs nothing.

**The wait is whole L-30 instants on the one wheel.** The poll lands on a fire the flush already takes, so an
account backing off adds no wakeup (D-94), and jitter spreads accounts across fires rather than adding
fires. Only that account's poll moves. In the Minimal tier the later of the wait and L-46's own poll wins.
The wait is counted on the wall clock, because the monotonic one stops in sleep: a wait slept through is
over at the next fire, and one whose clock was set back to before it began is over too.

**Behind a captive portal the wait does not apply.** The offline-portal tier reattempts an account's own
operation every L-28 ([D-96](network-conditions.md)), and the ordinary poll is that reattempt: a portal ends
when the person signs in to it, and a wait would leave mail stale long after. A portal the platform has not
reported does not put Sift in that tier, can look like an untrusted certificate, and follows the curve.
macOS reports none, so there any portal on a path it calls online does. Unless signing in to one is also
reported as a path change, the account then waits out the curve, up to L-24's cap with its jitter, or until
the person syncs it.

**A path change ends every wait**, and each account whose last poll went unanswered is polled at the wheel's
next fire, as a change stream is opened again. That holds in the Minimal tier too, where a poll nothing
answered does not use up L-46's interval on the new path; an account whose last poll was answered keeps its
interval, or moving between metered networks would spend [NFR-31](network-conditions.md)'s budget. None is
polled between fires: every account would dial at the instant the path changed, which is NFR-38's storm, on
a path whose names often do not resolve yet. The failures are forgotten with the wait, because they were the
last path's.

**A person's own sync that fails does not lengthen the wait.** Asking repeatedly while a server restarts
would otherwise put off the poll that finds it back.

**The flush has a wait of its own.** One queued change had a server out of reach dialled every L-30 for as
long as the change waited (#404). Its attempts are counted apart from the poll's: both often fall in one
fire, where a shared count would climb twice, and in the Minimal tier a flush each minute would set the
wait of a poll made every L-46. The fire itself stays at L-30, because other work joins it; a flush that is
waiting sends nothing from it, and still [expires](../mail/mutations.md) what L-17 has run out for. The
captive-portal rule and the path-change rule above hold for it too.

**A new change is never held by it.** Making one, trying a stopped one again, and letting held writes go
each end the flush's wait, so the change goes out at the next fire and the curve starts again from there: a
person who has just archived a message does not inherit the wait of an older change. Activity therefore
costs an attempt a minute at most, only while it lasts. A change that only cancels a queued one leaves
nothing new to send and ends nothing. Sending now goes at once, and like a person's sync does not lengthen
the wait.

**An answer outside a sync counts.** A flush the server took, a message it served and a search it answered
each show that it is back, as does its refusal of one, so each ends both waits, and
[*server unreachable*](failure-model.md) with them. The next poll is then the tier's ordinary one. A
**refused credential** is the exception: only a sync renews an expired token, and what the sign-in server
says to that is what counts. Taken as an answer, it would have every flush clear what every sync sets. For
the wheel's flush it is no answer, and the next sync that is answered ends the wait it begins.

**What was settled here is not an answer.** An adapter can settle a change or a search from what it already
holds, or refuse one its provider could not take, and send nothing. That says nothing about the server, so it
ends no wait and begins none. Whether an exchange was answered is counted where the exchange is made, not
read from the result it led to.

**What it costs:** a server that comes back while nothing else changes is noticed up to L-24's cap, jitter
included, after it does, unless the person asks for something or changes something. A change already queued
when the server went away can wait as long to be sent.

**Contestable because:** a server that is down for ten minutes a week now delays mail by up to twice that,
and the person sees *server unreachable* for longer than it is true.

## D-94 — NFR-11 is an application bound wearing a per-account label

**Chosen:** NFR-11 is met when the **total** number of wakeups the application takes at idle is at most
two per minute, regardless of how many accounts are configured. The per-account wording stands, and this
states what it composes to.
**Rejected:** reading it as two per minute per account, which permits ten at five accounts; changing the
attribution rule so that a coalesced fire counts once.

**Why it needed saying.** [Observability](observability.md) requires that *"a coalesced fire is
attributed to every account whose work it served, not to the one that happened to set the deadline"*,
because counting it once *"would let five accounts share a wakeup and report a fifth of one each, which
is the arithmetic by which a budget is met on paper"*. That rule is right. Composed with NFR-11's
per-account phrasing, it means a single coalesced fire spends one wakeup against **every** account's
budget at once — so five accounts sharing two fires per minute is exactly at the limit, and a third fire
puts all five over. **The budget is therefore two fires per minute for the whole application**, and the
per-account reading that permits ten is arithmetically excluded by the attribution rule rather than by
anything NFR-11 says.

**Two consequences, and both are wanted.** An additional account costs **nothing** as long as its work
joins existing fires — which is the strongest possible statement of what
D-25's shared wheel is for, and a far better property than "each account may add two". And a
third fire per minute fails the gate for every account simultaneously, which is correct: at idle, a third
fire is a coalescing regression and it does not matter which account provoked it.

**Why not fix it by changing the attribution instead.** Counting a coalesced fire once would make NFR-11
read naturally as ten fires at five accounts, and would make the wheel's central benefit
*arithmetically invisible in the only metric that measures it* — a design that coalesced nothing and one
that coalesced perfectly would report the same per-account figure. The attribution rule exists precisely
to prevent that, so the wording is what gives way.

**This is not [R-3](../open-questions.md).** That risk asks whether two per minute is *achievable* with
fifteen live connections. This asks what the number means, and the two are independent: if R-3 proves the
target unreachable and it is raised, the composition stated here is unchanged.

**What it costs:** a requirement whose plain reading is wrong, which is why the row above now points
here. It also means the gate is insensitive to *which* account regressed, and the per-subsystem and
per-account attribution [observability](observability.md) requires is what recovers that for diagnosis —
the gate says the application failed, the counters say where to look.

**Contestable because:** an application bound that does not scale with accounts is unusually strict, and a
user with ten accounts is asking for more work than a user with one. The defence is that idle is defined
as no work outstanding, so what is being bounded is the cost of *waiting*, and waiting for ten things
should not cost more than waiting for one — that is what a timing wheel is.

## D-25 — A Sift-owned timing wheel on platform timers

**Chosen:** one timing wheel owned by Sift, armed through the platform's own coalescing-capable timer —
a dispatch source with an explicit leeway on macOS, an absolute-mode timer file descriptor on Linux.
**Rejected:** the async runtime's built-in timer; handing periodic work to the operating system's job
scheduler outright.

**Why.** The runtime chosen in [D-19](../architecture/overview.md) ships a perfectly good timer wheel, and
it is the wrong one for this purpose. A general-purpose runtime timer schedules at millisecond granularity
with no way to tell the kernel "this may fire late, batch it with something else" — and **that hint is the
entire mechanism by which wakeups coalesce**. Using it would mean measuring NFR-11 against a timer that
structurally cannot meet it.

Handing periodic work to the platform job scheduler instead gives the best possible idle behaviour, but it
is coarse, awkward to test deterministically, and it splits scheduling policy across two places — Sift's
own rules for tiering and backoff would then live somewhere other than the thing that decides when work
runs.

Owning the wheel keeps one place that knows about jitter, slack, alignment, and per-subsystem accounting,
and lets the platform do the one thing only it can do. The runtime's timer is still used, but only for
short I/O timeouts, where coalescing is meaningless.

**What it costs:** a timing wheel is a real data structure with real edge cases — clock jumps, suspend and
resume, and cancellation among them. NFR-38's "no retry storm on wake" is a property of this component
specifically, and it MUST handle a system wake as an explicit event rather than discovering it through
expired timers.

**The wheel runs on a monotonic clock, and that is normative rather than incidental.** A wall clock moves
when the system corrects its time or the offset changes, and every deadline armed behind the new reading
fires at once — five accounts' worth, simultaneously, from the component whose own requirement forbids
exactly that. NFR-38's retry storm would arrive from the ordinary operation of time synchronization rather
than from a network event.

Where an interval must align to wall-clock instants — NFR-37's aligned polls, which exist so that several
accounts wake together — the alignment is computed against the wall clock and the resulting deadline is
armed on the monotonic one, so a correction moves the *next* alignment rather than firing every deadline
already set. A system wake re-derives deadlines from the current time as the explicit event above
requires, rather than letting a monotonic clock that did not advance during sleep decide nothing is due.

**Contestable because:** it is a component built rather than used, in a project that elsewhere argues
against that. The justification is narrow — the platform hint is unavailable any other way — and if
measurement shows the runtime's timer meets NFR-11 regardless, this decision does not earn itself.

## Targets

Hypotheses, validated against the [reference environment](../product/reference-environment.md).

| ID | Target |
|---|---|
| **NFR-10** | Idle CPU at or under 0.1%, averaged over 5 minutes with no network events |
| **NFR-11** | At most 2 wakeups **per minute** per account at idle — timer fires and socket wakes alike — coalesced onto the shared scheduler. D-94 below states what that means once coalescing is accounted for, because the two compose to something narrower than the wording suggests |
| **NFR-15** | Network at idle at or under 1 KB per minute per account, steady-state keepalive |

**NFR-11 counts socket wakes as well as timer fires, and that too is a coherence fix.** It previously said
"timer wakeups" while [observability](observability.md) instruments both, so the requirement named half of
what its own instrument measured — and a socket wake prevents deep sleep exactly as a timer fire does,
which is this document's opening argument. Counting only timers would have let fifteen keepalive-bearing
connections meet the budget on paper. See [reference environment](../product/reference-environment.md) for
the protocol.

**NFR-11 previously read "per second", and was restated for internal coherence — not adjusted to match a
measurement.** Nothing has been measured. At the five accounts the
[reference corpus](../product/reference-environment.md) specifies, the old figure permitted ten wakeups a
second, sustained, with no work to do — which is the pathology the opening section of this document
describes and rejects, and which cannot coexist with NFR-10's 0.1%. A budget that licenses the behaviour
its own document forbids is a defect in the specification whatever the hardware later says. The
per-minute figure is a hypothesis on exactly the same footing as every other number here.

**These may be unachievable at five accounts.** Holding fifteen encrypted connections alive means periodic
renegotiation, NAT keepalives, and re-arming timers; "idle" is not free even with zero work. If measurement
says so, the resolution is to drop secondary folders to polling, not to quietly restate the target. This
is [tracked as a risk](../open-questions.md).

## Measurement

Wakeups MUST be counted and reported, not inferred — **per subsystem and, because NFR-11 is stated per
account, per account as well.** The two axes answer different questions and neither substitutes for the
other; [observability](observability.md) owns how a coalesced fire is attributed across both, which is the
part that is easy to get wrong in the direction that flatters the budget.
