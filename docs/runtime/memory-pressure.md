# Memory pressure

**Owns:** D-20, D-93, NFR-8, NFR-9, NFR-12, NFR-13, NFR-56.

## D-93 — The governor is one serialized task, shedding is issue-and-forget, and restoring waits

**Chosen:** tier transitions are evaluated by a **single serialized task**; a shed is *issued* to each
owner and never waited on, so NFR-13's deadline is an issue deadline; the governor **holds no lock a shed
target needs**; and a tier is restored only after the pressure signal has stayed clear for L-19, one step
at a time.
**Rejected:** shedding synchronously; evaluating transitions concurrently; restoring the moment pressure
clears.

**Why serialized.** Pressure signals arrive in bursts, and a governor that handled each concurrently
could have an L2 shed and an L3 shed in flight against the same caches. Serializing makes "the current
tier" a value with one writer, and a signal arriving during a transition supersedes rather than
interleaves — so L3 arriving mid-L2 finishes as L3, which is the outcome anyone would want and not the
outcome concurrent handling gives.

**Why "issued" and not "completed", which NFR-13 already says and does not explain.** A shed reaches
caches owned by many subsystems, some mid-use, and at L3 it destroys every window — which under
[D-67](../architecture/view-protocol.md) is a host callback delivered on the shell's main loop, as L2's
destruction of every body view is.
**Waiting for that would mean the governor blocking on a main loop it does not control.** Issue-and-forget
keeps NFR-13's 500 ms a property of the governor rather than of whichever subsystem is slowest, and the
actual reclamation is timed separately by [NFR-46](../rendering/webview-isolation.md).

**The deadlock this avoids, and it is a real one.** [D-48](../architecture/view-protocol.md) makes
cancellation synchronous and called from the main thread, so the main loop can be inside a cancellation
rendezvous at the moment L3 needs it. If the governor waited for window destruction, and cancellation
waited for anything the governor held, the two would deadlock — and L3 is precisely the tier that,
in [D-48](../architecture/view-protocol.md)'s own words, *"generates these races in bulk"*. Two rules
close it: the governor waits for nothing, and it holds no lock a shed target needs, so a subsystem can
always complete the work it is in the middle of before dropping a cache.

**Why restoring waits, and shedding does not.** Shedding is urgent and cheap; restoring is neither. With
no hysteresis, a system oscillating around the pressure threshold reparses the 40 MB filter engine every
time it crosses — spending the largest allocation in the design repeatedly to satisfy a signal that has
not settled. **Pressure must stay clear for L-19 before a tier is released, and tiers are released one
step at a time**, so recovering from L3 passes through L2 and L1 rather than restoring everything at
once into a system that was under pressure a moment ago.

**This is what fixes the filter engine's permanent absence.** [Content
blocking](../rendering/content-blocking.md) says the engine returns *"when pressure clears **and**
the next window opens"*, which for a user who keeps one window open and passes through L1 once means
it never returns for that window's life. One brief passage through the mildest tier would be enough,
however rare that tier is. That was a consequence of having no hysteresis: without a settling rule,
reloading on clearance alone would be the shed undoing itself, which that document correctly
refuses. With L-19 the two are distinguishable. **The engine returns when pressure has been clear
for L-19 and a window is open** — not when a *new* window opens — and the no-reload-on- demand rule
keeps its meaning, because a reload after sustained clearance is not a response to a pressure
signal.

**What it costs:** a delay between a system recovering and Sift behaving fully again, during which
[FR-33](observability.md)'s reason for a withheld image still names the shed. That is honest and it is
slower than it looks to a user watching memory free up.

**Contestable because:** one dwell serves every tier and every cache, and they are not alike — the body
view is cheap to rebuild and the filter engine is not, so a single number is wrong for at least one of
them. Per-cache dwells would be better and are not proposed, because the tiers are defined as
compositions rather than as independent caches and splitting them would undo that.

## Subscribe to pressure; do not poll for it

Sift MUST subscribe to the operating system's own memory-pressure signals rather than polling free memory.
Polling is both a wakeup source and a worse signal — the OS knows about pressure before free memory
reflects it.

| Platform | Signal |
|---|---|
| macOS | the dispatch memory-pressure source, with its normal, warning, and critical levels |
| Linux | cgroup v2 pressure-stall information, pollable with thresholds |

## Shed tiers

| Tier | Trigger | Action | Target |
|---|---|---|---|
| **L0** | normal | steady state | NFR-9 — at or under 150 MB, window open and no message shown; NFR-56 — at or under 197 MB while one is |
| **L1** | mild | drop decoded-image caches, rendered-body caches, the remote fetches messages share ([D-133](../architecture/resource-broker.md)), and prefetch queues; release the filter engine | L0 less the filter engine and those caches |
| **L2** | warning | destroy the body view; drop parsed-MIME caches; release database memory; shrink the search index cache | L1 less the body view and those caches; **never below the NFR-8 floor, because a window is still live** |
| **L3** | critical | destroy every window and every window shell's view hierarchy, leaving the application shell that owns the always-on surface; drop every remaining cache to its floor; collect the allocator; repaint from cold on next activation | toolkit residue plus the resident floor — the NFR-8 state with every cache at its floor |

**Tier targets are compositions, not percentages, and the change is a coherence fix rather than a
measurement.** They once read −30% at L1 and −50% at L2 against L0's 150 MB, which is arithmetically
impossible against the other two numbers on this page. −50% is 75 MB, while NFR-8 puts the floor with **no
window at all** at 90 MB — so L2, which keeps the window, was required to reach a figure below the
window-less floor. It was also required to reach a figure below L3's, since L3's stated target *is* that
floor: the deepest tier had the loosest number, which inverts the ordering the tiers exist to express.

A percentage cannot be a shed target here, because what a tier can release is bounded by what it holds,
and the residue underneath it is not compressible by asking. Each tier is therefore stated as the tier
above it minus the things that tier releases, which is falsifiable in exactly the way the percentages were
not: every term is a declared, reported cache size under [observability](observability.md), so the
subtraction can be checked rather than believed.

L2's largest single win is destroying the body view, which is genuinely out-of-process on both target
engines — see NFR-46 in [webview isolation](../rendering/webview-isolation.md). That reclaim does not
depend on Sift's own process count, which is the reasoning behind
[D-2](../architecture/process-model.md).

**Only a shell holds a body view, so L2 reaches it the way L3 reaches a window**: by a host callback
in [D-67](../architecture/view-protocol.md)'s table, issued on a climb into L2 and never awaited. A climb
into L3 issues L3's alone, because the body views go with their windows. Every window stays open. Each
reader closes its document with its view, so the capability token dies with the view rather than ahead
of it, and a reader that was showing a message keeps that message's envelope and **says the body was
closed to free memory** in place of it — a blank pane would be indistinguishable from a failure to draw.
The body comes back when the person asks for that message again or shows another, never on a list
delivery, which would undo the shed while the tier still holds.

**L3 no longer terminates anything.** Under the earlier two-process design it killed the UI process
outright. With one process it is instead the deepest in-process shed: every window and its view hierarchy
goes, every cache drops to its floor, and the allocator is told to return what it can. What stays is the
[application shell](../architecture/ui-shell.md) — a tier that removed the tray would leave the
application unreachable in the state it is trying to survive, which is why this tier terminates nothing.
On Linux there is one case where a window stays too: where the system has refused to let Sift run without
one, closing them all would end the process, so L3 keeps a single window with nothing in it, under
[D-119's Linux amendment](../architecture/process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back).
Its view hierarchy goes like the others', and the shed reaches its target plus that one empty window.
What cannot be returned is **toolkit residue** — whatever AppKit or GTK4 keeps resident once
initialized. That residue is the honest floor, and it is why L3's target is stated as a composition
rather than a number.

**On macOS, what L3 leaves of the body view is the platform's, and only that.** The body view is made
for the first message a window shows and torn down L-18 after it last showed one, or L-18 after its window
left the screen — minimized, or the application hidden — with the message shown again when it comes
back, so a window open with
nothing selected holds no engine content process, and NFR-9's state exists in the shell rather than only
in this document. At L3 the windows go, the last body view goes with them, and the content process exits.
A window is emptied of its content as it closes, so a toolkit that keeps the window object for longer
keeps nothing of Sift's. One thing outlives the shed itself and is **recorded rather than chased**: the
engine's GPU process, which the engine starts for the first web view and no tier can release. It is not part
of the idle floor: it was still there 30 seconds after L3 in the five launches sampled then, and the
engine had ended it in the three left idle for five minutes. So a shed answers pressure without that
memory at first; that process held 11 to 13 MB beside an open message in the [runs the limits come from](#the-derivation).

**A closed window is freed, and MUST NOT wait for the person's next gesture to be** (#360). On macOS the
toolkit's event loop keeps every window it lists alive from the start of one turn until an event ends
that turn. L3 closes windows without an event, and an application resident in the menu bar may not
receive one for hours, so the last window closed stayed for as long. The shell therefore ends the turn
itself, once for each close and after the close animation, which holds the window too. It is not periodic
work and costs an idle Sift no wakeup. A window that accumulates is a leak, not residue.

Measured on one Mac (arm64, macOS 26.6.1): without that, each of six closes left one closed window in
the toolkit's list and reopening freed it, so there was never a second. With it, twenty closes with a
reopen after each left none, and neither did three launches taken to L3. Every one of those closes was
asked for by signal, through the path the close button takes; a click on the button itself was not
measured. The footprint protocol's instrument repeats the count. Automatic tab groups and window
restoration were not the holder: with both left on, ten closes left none either. They stay off because
Sift has no use for them, not to free a window.

If the operating system needs more than L3 can give, it will terminate the process, and Sift MUST be
correct across that — the store and the mutation queue are crash-consistent under NFR-16 in
[mutations](../mail/mutations.md), so termination costs a repaint and nothing else.

**L1 is rare on the reference rig, and it MUST be designed as though it were not.** The
[reference environment](../product/reference-environment.md) is a machine with 36 GB of memory, where
mild pressure is an incident. On a machine with little memory, with a browser and the rest of the user's
work already resident, it may be nearer a steady state. Nobody has measured how often, because the
project has no such machine, so no figure taken on the rig is evidence that L1 is uncommon for users.

That matters because of what L1 releases. Dropping the filter engine puts
[content blocking](../rendering/content-blocking.md) into its absent-authority state, in which every
remote fetch is denied. That is the failure direction that document chooses deliberately and it is the
right one — but the consequence is that a user under pressure who has allowed a sender's images may still
see them withheld, repeatedly, for a reason that is neither the sender nor the network. The reason MUST be
reported as the shed it is under [FR-33](observability.md), which that document already requires. What is
recorded here is only that the state may be ordinary for some users, so its cost should be weighed at that
frequency rather than at an incident's.

## D-20 — mimalloc, with purge driven by the governor

**Chosen:** mimalloc as the global allocator, with a bounded purge delay, and an explicit collect issued
by the pressure governor as part of L3.
**Rejected:** jemalloc with background purging; the system allocator.

**Why.** NFR-12 is an allocator problem before it is a cache problem. An allocator that does not return
freed arenas to the operating system will ratchet footprint upward over a multi-week uptime no matter how
disciplined the caches are, and the shed tiers need a way to *ask* for that return at a moment of their
choosing rather than hoping decay reaches it eventually.

jemalloc's long-uptime fragmentation behaviour is the best understood of the three, but its background
purge thread is a periodic wakeup, and **NFR-11 counts wakeups**. Disabling that thread moves purging onto
allocation paths, which is exactly the wrong place for it. The system allocator offers almost no purge
control on macOS.

**What it costs:** a non-default allocator in a process that also runs AppKit or GTK, both of which
allocate through the same global. Interposition is total, so an allocator bug is an application bug.

**Contestable because:** the ranking here rests on the claim that a background purge thread is a
meaningful fraction of the NFR-11 budget, which is unmeasured. If it is not, jemalloc's fragmentation
record is the stronger argument and this decision inverts.

## Preconditions

These make the tiers actually work. Without them the governor has nothing to release.

- **Every cache has an explicit byte budget and an eviction policy. No unbounded map anywhere.** This is a
  code-review rule, not an aspiration, and it is the single most load-bearing line in this document.
- **Every cache reports its size**, so the governor acts on declared numbers rather than guesses. See
  [observability](observability.md).
- **MIME parsing streams.** A large attachment goes to the [blob store](../storage/cache-and-blobs.md);
  only headers and structure occupy memory. See [pipeline](../rendering/pipeline.md).
- **The shell owns no authoritative state**, so destroying it at L3 loses nothing that must be recovered
  from the network. See [presentation layer](../architecture/presentation-layer.md).
- **Lists are virtualized with a fixed window.** Rendering 200,000 rows defeats everything above. See
  [UI shell](../architecture/ui-shell.md).

## Targets

Hypotheses, validated against the [reference environment](../product/reference-environment.md). Measured
as `phys_footprint` on macOS and PSS on Linux, never RSS — see [observability](observability.md).

| ID | Target |
|---|---|
| **NFR-8** | Resident idle footprint with no window open at or under 90 MB at the reference corpus, **excluding the filter engine**, which is not loaded in this state |
| **NFR-9** | Full application idle — window open, **no reader visible**, filter engine loaded — at or under 150 MB, **inclusive of NFR-42's 40 MB** |
| **NFR-56** | The reading peak — one window open, one message shown and settled, filter engine loaded — at or under 197 MB across Sift and every engine process it owns, **inclusive of NFR-42's 40 MB**. A launch's own transient is outside it — see [the derivation](#the-derivation) |
| **NFR-12** | Footprint growth at or under 5% over 14 days of continuous uptime: **no ratchet** |
| **NFR-13** | L2 shedding is **issued** within 500 ms of Sift's receipt of the signal, L3 within 1 second — see the note on the two clocks below, and D-93 for what *issued* means and why the governor never waits |

**The filter engine is bound to window lifetime, and NFR-8 and NFR-9 were restated to say so — a
coherence fix, not a measurement.** At 40 MB under NFR-42 it is the largest declared cache in this
documentation set, and it previously appeared in no shed tier at all, which contradicted the first
precondition above in the one case where that precondition mattered most. It is now **loaded when a
window opens and released when the last window closes**, and dropped at L1 under pressure.

The lifetime follows from what the engine is for. Nothing renders a message body while no window exists,
so at the NFR-8 state the engine has no possible caller — it was 44% of a budget spent on a component
that could not be used. Reloading at window open costs a list parse well before any message is selected,
so NFR-3's 80 ms first paint is untouched; the reload is on NFR-1's cold-start path rather than on the
reading path, which is the right place for it.

**NFR-8 absorbs toolkit residue, and on Linux that is still a guess.** It was 60 MB when a window-less
daemon could avoid linking a toolkit at all. Under [D-2](../architecture/process-model.md) it must also
hold whatever the toolkit keeps. The Linux figure is expected to be the worse of the two, because GTK4's
renderer loads a graphics driver stack it cannot unload.

**NFR-9 excludes the body view because NFR-46 does.** It previously read "window open, body view warm", but
NFR-46 in [webview isolation](../rendering/webview-isolation.md) requires the body view to be torn down
after a configured period with no reader visible. The idle state this target names is the state *after*
that teardown, so it cannot hold a warm view.

**NFR-56 names the state between them.** Reading a message means the window, the filter engine and a warm
body view at once, and that view is the largest single allocation in the running application — the one L2
exists to reclaim. [D-54](../rendering/webview-isolation.md) fixes the count at exactly one, so the state
is determinate rather than a function of how a thread is presented. It is what a user sees for most of the
time they are actually using Sift, and a window opens in it, with its newest message selected.

**The three are one budget stated at three lifecycle points, and MUST be derived together.** Moving any
one of them alone brings back the incoherence the tier targets above were corrected for. As they stand
they add up: 197 less the 47 MB a body view may hold is NFR-9's 150, which is where L2's first action
leaves the application, and 150 less NFR-42's 40 MB is 110, which leaves 20 MB for a live window and its
caches above NFR-8's 90.

**NFR-13 and NFR-46 measure different clocks, and the distinction is normative.** NFR-13 bounds the time
from the pressure signal to the governor having *issued* every release the tier calls for — caches
dropped, the body view told to tear down, the allocator asked to collect. NFR-46 bounds the separate,
slower step of the operating system actually returning the body view's pages, at up to 1 second from
teardown. Stated as one clock the pair would contradict each other, because L2's largest action is
precisely the teardown NFR-46 times: a 500 ms budget cannot contain a 1 second reclaim. Stated as two,
they compose — the governor is prompt, the kernel is not instantaneous, and each is separately testable.

**NFR-12 is the hardest requirement in this documentation set.** It is an allocator, fragmentation, and
cache-discipline problem that only appears in long-running soak tests. The soak harness that detects it
MUST exist in **P0**, not P4 — see [observability](observability.md) and
[roadmap](../product/roadmap.md), which state the same phase.

### The derivation

**These three limits were set from a measurement, and this section says so because the
[rules here](../README.md) require it.** They answer [Q-12](../open-questions.md) for macOS on Apple
silicon, under [D-105](../product/roadmap.md) and on the
[reference rig](../product/reference-environment.md).

**The rule.** Each limit is the worst result of at least five complete runs, plus 25%, and is **never
looser than the limit it replaces**. A result over the old limit is a defect to file, not a reason to
raise it. The three are always derived together, from the same runs.

| | Worst result | Plus 25% | Limit before | Limit now |
|---|---:|---:|---:|---:|
| **NFR-8**, no window | 124.5 | 155.6 | 90 | **90**, unchanged. The build does not meet it in every run |
| **NFR-9**, window open, no reader | 123.1 | 153.9 | 150 | **150**, unchanged |
| **NFR-56**, one message shown | 157.9 | 197.4 | none | **197**, new |

So the measurement moved neither existing number. It found that NFR-9's held in all seven runs, that
NFR-8's is broken in three of them, and that the state nobody had budgeted needs 47 MB more than NFR-9
allows. That remainder has to hold the body view, whose three engine processes came to between 35 and
45 MB. All of this is about the commit those runs measured. Later code is over NFR-9 and NFR-56 in some
runs, as **the commit** below says.

**NFR-8 stays at 90 MB and Sift exceeds it.** At L3 the caches go and the memory they held mostly does
not: 18.8 MB was live in the process's main allocation zone in one launch whose footprint was still
112 MB. The allocator keeps freed pages until it chooses to return them, sometimes within five minutes and
sometimes not, which is why this state varies twofold between runs while the others vary by a tenth.
D-20's explicit collect is what should return them, and it is not built. That is #382. Every limit here
is derived again when it lands, because the allocator holds freed memory in all three states.

**The commit.** All seven runs measured the code of `master` at commit `8b1b478`, with only the opening of
the scale corpus added to it. They are not figures for anything later. In particular they come before
#322 (`407c31a`), which moved the running layer into a crate of its own.

**#322 uses no more live memory, and NFR-9 and NFR-56 are still not met in every run after it.** #407 measured
the code just before #322 and the code with it in turn, over one copy of the scale corpus. Totals in MiB,
in the order they ran, with the median and the highest one-minute load during each run:

| Run | #322 | Window open (NFR-9, limit 150) | Message shown (NFR-56, limit 197) | After L3 (NFR-8, limit 90) | Load, median / highest |
|---|---|---:|---:|---:|---:|
| C, earlier | with | **164.8** | **205.2** | 89.0 | about 21 throughout |
| T1 | before | 84.1 | 122.6 | 82.2 | 9 / 31 |
| T2 | with | 117.8 | 153.7 | **92.0** | 14 / 31 |
| T3 | before | 116.0 | 152.8 | 61.0 | 6 / 248 |
| T4 | with | 111.5 | 148.6 | 76.5 | 7 / 8 |
| T5 | before | 117.9 | 155.4 | **114.5** | 9 / 23 |
| T6 | with | **164.0** | 167.6 | 54.6 | 8 / 44 |
| T7 | before | 133.2 | 169.6 | 55.0 | 10 / 63 |
| T8 | with | 131.7 | 169.5 | 56.5 | 10 / 77 |
| T9, inspected, pressure level 2 | before | 113.5 | 154.7 | 53.9 | 28 / 54 |
| T10, inspected | with | 109.1 | 127.3, see below | none, see below | 10 / 121 |
| T11, inspected | before | none, see below | none | none | 6 / 8 |
| T12, inspected, pressure level 2 | with | 114.8 | 154.7 | **109.0**, see below | 11 / 61 |
| T13, inspected | before | 119.5 | 153.1 | **105.8** | 7 / 51 |
| T14, inspected | with | **157.9** | **197.6** | 69.2 | 10 / 29 |

The script reads the system's memory pressure level when it writes its report, after the last state. It was 2
for runs T9 and T12, and 1, which is normal, for the other complete runs from T1 to T14. Sift gives memory up
when the system signals pressure, so those two runs' figures may be lower for it.

In the inspected runs, memory tools read Sift's own process straight after each state was sampled. They
separate what Sift is using from what it has freed and the allocator still holds:

- **What Sift is using is the same on both sides.** With the window open it was 78.6 and 80.9 before #322,
  and 78.8, 79.2 and 80.0 with it. With a message shown it was 79.6 and 80.9 before, and 79.7 and 80.9
  with it.
- **In run T14 the excess is freed memory.** It held 157.9 with 80.0 in use. In run T13 Sift's own process
  held 113.2 with 80.9 in use, and an engine process made up the rest of the total. Between the two are 29.4
  in freed large-block regions and about 17 more in small-block pages, mostly freed space. T14 is the only run
  inspected while it was over NFR-9 or NFR-56. Runs C and T6 have no reading of memory in use, so for them the
  same cause is inferred, not shown.
- **Load alone does not cause it.** Run T3 had the highest load of all, 248 some minutes before its
  window figure, and held 116.0. In run T14 Sift's own process already held 158.5 at launch, while the load was
  between 6 and 12. The load stayed there until about two minutes before the window figure, and had risen to 24
  or more when that figure was taken, so T14 is not a run at low load throughout.

Whether #322 makes the high state more frequent is not settled. In runs T1 to T14 it was two window figures of
seven with #322 and none of six before it, which is too few to tell apart. That count leaves out run C, which
is over with #322 and is the run that raised the question, and the seven derivation runs, which are all under
before it but were of an older commit and not taken in turn with these. With them it is three of eight against
none of thirteen. That leans further towards #322, but it is not a like-for-like count.

A result over a limit is a defect to file, and this one is #461, beside #382 for NFR-8. No limit is raised,
and none of these runs enters the derivation: their worst results are higher for NFR-9 and NFR-56 and lower
for NFR-8, so counting them would tighten nothing. All three are derived again when #382 lands.

Eight earlier attempts gave no figure. The system took minutes to start newly signed programs that day, an
empty one included, and the script gave up before Sift ran or answered. Runs T1 to T14 used the same script
with a longer wait for that first answer, and run T11 still ended the same way. In run T10 the
content process held 8 where every other run held 19 or more, so its message was probably not drawn yet,
and a window was still open at L3, so the script refused that state. The main thread was sampled in slow
store reads around then (#460). In run T12 the engine processes, 34 in total, were still there after L3
with no window open. That was seen once and is not explained, and #461 records it.

**The runs.** Totals in MiB, which is what *MB* means in these limits, on macOS 26 with a 16 KB page:

| Run | Window open, no reader (NFR-9) | One message shown (NFR-56) | No window, after L3 (NFR-8) |
|---|---:|---:|---:|
| 1 | 110.0 | 145.6 | **90.4** |
| 2 | 110.0 | 145.6 | 80.1 |
| 3 | 111.6 | 147.0 | 80.2 |
| 4 | 111.2 | 156.9 | 60.1 |
| 5 | 123.1 | 157.9 | **124.5** |
| 6 | 116.1 | 152.6 | **94.1** |
| 7 | 115.6 | 151.7 | 57.2 |

Both idle states were Sift's own process alone in every run: no engine process remained. In the reading
state Sift itself held 110 to 124, the content process 19 to 28, the GPU process 11 to 13 and the
networking process 4.

Runs that did not complete are not in the table. Neither are one inspected with memory tools while it ran
and two disturbed from outside, most likely by somebody using the machine: in one a window was open again
in the last state, in the other no message was shown. The states of those three that were what they
claimed to be were all below the worst results here. After the disturbed ones the protocol began to count
Sift's open windows in every state and to refuse a run where the count is wrong. The first three runs
above came before that check, and are kept because the engine processes present in each state were the
ones it should have. Run 5 shared the machine with heavy unrelated work. It is kept because it is a
complete run and the rule takes the worst.

**The protocol.** The shipping Release code runs over a scratch session, with no registry and no
credential store, so it needs no permission from anybody. It opens the scale corpus of the
[reference environment](../product/reference-environment.md) beside the recorded fixture inbox, which
supplies the message that is shown. It is a copy under an identity of its own, so a run shares nothing
with an installed Sift. It is driven from outside the process through the states. The reading state is
sampled 30 seconds after the message is shown. The other two are sampled after five minutes with no
input to Sift, because the [reference environment](../product/reference-environment.md#the-protocol)
defines idle that way. L3 is entered from the reading state shown a second time. The figure is the median
of five `phys_footprint` samples under D-16, where each sample adds up Sift **and every engine process it
owns**, found through the application's own launchd domain. The standard filter lists were compiled into
the measured build and loaded, so NFR-9 and NFR-56 include the engine NFR-42 bounds at 40 MB.

**Why the reading figure differs between runs.** Two things move it, and both are in the table.

- **The content process settles at one of two levels, about 19 or about 28.** Just after a message is
  shown it holds a second drawing surface for the pane, of about 8 MB, and usually gives it up within
  seconds. The higher level is most likely that surface not given up. That is an inference: the surface was
  seen being released, and no launch that stayed high was caught under inspection. Earlier sittings
  read 77 to 91 in total for the same reason, over a small corpus.
- **Sift's own process carries what the allocator has not returned.** Run 5 held 11 to 13 MB more than
  runs 1 to 4 in both window states.

The limit is therefore set against the upper level, and one sitting MUST NOT be read as the reading peak.

**What NFR-56 does not bound.**

- **A launch.** For up to two minutes after it starts, Sift's own process holds 110 to 190 MB, because
  building the filter engine frees memory the allocator keeps. With a message shown the total reached 226.
  It is a transient, as NFR-42's build peak is, and the protocol records it with no limit. #382 is
  where it would shrink.
- **A large message.** The one shown is a few words of HTML. A heavier document costs the content process
  more, and nothing here says how much.
- **More than one window.** The figure is for one window showing one message
  ([D-90](../rendering/webview-isolation.md)).

**What it does not cover.** Nothing was searched, so the database caches held only what opening and
listing put in them. **Intel** is unmeasured, and its figure is reported when somebody takes it and blocks
nothing (#381). **Linux** is unmeasured and has no instrument yet (#100). These limits are not evidence
about it, and [D-2](../architecture/process-model.md) still waits on that figure.
