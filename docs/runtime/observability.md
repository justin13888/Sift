# Observability

**Owns:** D-16, D-24, D-34, FR-33, FR-34, NFR-44, NFR-45.

Two pieces of this cannot be deferred, because they cannot be retrofitted: **allocation attribution** and
**the soak harness**. Both are **P0** work — see [roadmap](../product/roadmap.md), where they are a
gate rather than a phase item. The user-facing panels can come later.

## D-16 — Measure footprint, not RSS

**Chosen:** `phys_footprint` on macOS and PSS on Linux.
**Rejected:** resident set size.

**Why.** On macOS, `phys_footprint` is what the system's activity monitor displays and what the
memory-pressure system acts on. On Linux, WebKit is multi-process with shared mappings, so RSS
double-counts and PSS does not. The body view is a separate process on both platforms, so **the figure
that matters is Sift's process plus whatever engine processes it currently owns**, and RSS would
double-count exactly the allocation the shed tiers work hardest to release. **Writing the targets against
RSS means arguing about a different number than the one users and the OS are looking at.** The targets in
[memory pressure](memory-pressure.md) are stated against these metrics.

## Allocation attribution

**Explicit cache accounting is the primary mechanism, not the allocator hook.** Every cache MUST report
its name, live bytes, entry count, capacity, hit rate, and eviction count. This is what the
[pressure governor](memory-pressure.md) reads and what a maintainer acts on.

**The allocator hook exists to catch memory that is not in a declared cache** — which is exactly where
leaks live. The residual — total footprint minus the sum of declared caches — is the number a maintainer
chases when NFR-45's slope gate fires, and D-24 is what turns that residual into a lead.

## The subsystems

The [glossary](../glossary.md) defines a subsystem as the unit memory is attributed to and says they are
"named, enumerated, and reported on — see observability". They were never enumerated, here or anywhere.

| Subsystem | Covers |
|---|---|
| **Shell** | the native view hierarchy and everything created and destroyed with a window |
| **Presentation** | view models, windowing, merge and diff — see [presentation layer](../architecture/presentation-layer.md) |
| **Adapters** | provider clients, their connections, and their in-flight request and response state |
| **Sync** | delta application, cursors, and per-folder sync state |
| **Store** | the account databases and the page-encryption layer beneath them |
| **Index** | the full-text index and its query machinery |
| **Blobs** | the blob store, the shared blob index, and the content-addressing path |
| **Mutations** | the durable queue, the pending overlays of [D-51](../mail/mutations.md), and reconciliation |
| **Credentials** | the credential broker and any key material it holds while in use |
| **Scheduler** | the timing wheel and the connection budget |
| **Network** | condition detection, policy-tier evaluation, and data accounting |
| **Parse** | MIME parsing and part selection — pipeline stages 1 and 2 |
| **Sanitize** | the tree builder, the allowlist policy, and the CSS cascade — stages 3, 4 and 6 |
| **Broker** | the resource broker, its classification cache, and the filter engine |
| **Bodyview** | the host side of the body view, and whatever the engine's own processes contribute to [footprint](../glossary.md) |
| **Governor** | the pressure governor of [D-93](memory-pressure.md) and its tier state |
| **Logging** | NFR-55's bounded local log buffer, which is a budgeted cache by its own requirement |
| **Runtime** | the async runtime, thread stacks, and allocator metadata |

**Three placements are not derivable from the rows above and are settled here**, because the partition
claims exhaustiveness and each of these would otherwise be charged differently by two reasonable readers.

- **A decoded image buffer is Broker's.** [D-29](../rendering/content-blocking.md) decodes in the broker
  to classify, so the transient buffer belongs to the component that made it, and the durable
  classification record belongs to **Blobs** because that is where it lives. The dark transform's own
  working state is **Sanitize**, with the rest of stages 3, 4 and 6. This is exactly the asymmetry D-24
  below is about — allocated by one subsystem, used by another — and the rule it gives is that the tag
  follows the allocation, not the use.
- **A caught panic is counted against the subsystem whose tag was current**, using D-24's task-scoped
  tag rather than a counter of its own. [D-47](../architecture/overview.md) requires panics be counted
  per subsystem; a *Panics* row would break exhaustiveness by owning no memory, and the tag is already
  correct at the [pipeline stage boundary](../rendering/pipeline.md) where the catch sits.
- **The application shell is Shell's**, alongside the window shells.
  [UI shell](../architecture/ui-shell.md) separates the two lifetimes, and they are one subsystem for
  attribution because the distinction that matters here is what the memory *is*, not how long it lives.

**The partition MUST be exhaustive and non-overlapping**, and that is a property of this list rather than
of the allocator. FR-34's residual is "total footprint minus the sum of declared caches", attributed per
subsystem; if two subsystems overlap the residual can go negative, and if they are not exhaustive then
everything unowned lands in the residual and the leak signal a maintainer is chasing is buried in noise.
Anything that fits none of the rows above is a missing row, not a reason to widen one.

**The names are stable, and re-partitioning is not a refactor.** NFR-45 below gates CI on a *slope* over
at least 72 hours and NFR-12 is a 14-day property, so these series are the measurement — and splitting
one subsystem into two, or moving a component between them, discontinues a history that cannot be
regenerated by rerunning anything. The gate then either fires on the discontinuity or is re-baselined and
goes blind to the ratchet it exists to catch. Adding a *new* row for genuinely new code is fine and
carries no such cost; that is the difference to watch for.

D-24 below puts the tag in the allocation itself, so this list is in effect a wire format present in every
allocation and re-established at every task poll.

## D-24 — The subsystem tag travels with the allocation

**Chosen:** a tagging global allocator that records the owning subsystem **in the allocation itself**, so
that freeing decrements the subsystem that allocated. The tag is task-scoped and re-established at every
poll.
**Rejected:** tagging on allocation only, reading a bare thread-local; per-subsystem heaps; deferring
attribution to a development-only build.

**Why.** Two things break the obvious implementation, and both are silent rather than loud.

The first is **asymmetry**. Bytes in this application are allocated by one subsystem and freed by another
by design — the [pipeline](../rendering/pipeline.md) hands a buffer from the MIME parser to the sanitizer
to the blocker to the resource broker. If the tag is read only at allocation, every hand-off leaks a
counter, and over the fourteen days NFR-12 measures, the per-subsystem numbers diverge without bound. A
counter that lies about a leak is worse than no counter, because it sends a maintainer somewhere real
looking for something that is not there.

The second is **task migration**. [D-19](../architecture/overview.md) chose a work-stealing runtime, so a
task may resume on a different worker thread than it started on. A thread-local set once per operation is
therefore wrong at every await point. It must be task-scoped and re-established at each poll — which is
sound under work stealing, because a task is not stolen mid-poll.

**What it costs:** a header word on every allocation, alignment care, and per-CPU sharded counters rather
than one contended atomic. This is what NFR-44's budget is spent on, and it is a real gate rather than a
formality.

**Contestable because:** per-subsystem heaps would give symmetry for free with no per-allocation overhead.
They were rejected because a buffer must then be freed to the heap it came from, which constrains exactly
the hand-off pattern above. If the pipeline ends up copying at stage boundaries anyway, heaps become the
better answer.

**NFR-44.** Attribution overhead MUST stay at or under 2% in release builds in counters-only mode, which
is what makes it acceptable to leave **on in release**. Stack-capture mode is development-only behind a
feature flag.

**Where it is installed.** A global allocator is a property of the final artifact, so it is declared by
every artifact a user runs: the core's library that the macOS shell links, and the Linux shell's binary.
An artifact that omits it does not fail — every per-subsystem count it reports reads zero, which looks
like an honest measurement and is not one. It wraps whatever allocator [D-20](memory-pressure.md) puts
beneath it; until mimalloc is a dependency, that is the system allocator, and the attribution is
unchanged by the swap.

**Wakeup accounting.** Timer fires and socket wakes MUST be counted per minute on **two axes: per
subsystem and per account.** Per subsystem is what localises a coalescing regression to the component that
caused it. Per account is what makes NFR-11 in [scheduling](scheduling.md) falsifiable at all, and it does
not follow from the first: NFR-11 is stated *per account*, an account is not a subsystem, and a coalesced
wheel deliberately merges every account's work into one fire — so a per-subsystem count of the scheduler
reports a single number where the requirement needs five. Each armed timer therefore carries the account
it was armed for, and a coalesced fire is attributed to every account whose work it served, not to the one
that happened to set the deadline. Counting it once would let five accounts share a wakeup and report a
fifth of one each, which is the arithmetic by which a budget is met on paper.

## NFR-45 — Soak harness

A long-running instance under synthetic load MUST sample footprint, per-subsystem counters, cache
statistics, and wakeup rates on a fixed interval, and CI MUST gate on the **slope** over at least 72 hours.

This is the only thing that will catch NFR-12 — no footprint ratchet over 14 days — and it catches it
weeks earlier than manual testing would. It also produces the baseline against which
[D-1](../architecture/ui-shell.md) and [D-2](../architecture/process-model.md) are validated in P0.

**What the harness drives.** The assembled application, through the same registry a shell binds to,
with no window. The load is the recorded provider corpus of [D-65](../build/verification.md) — no
network and no credential, so a three-day run measures Sift rather than a provider's latency, and
nothing in it expires. Each round does what a person does with a resident client: sync every account,
list it, open and close every message, search, and triage one message and take the triage back, so the
mailbox ends each round where it began and nothing accumulates but what Sift itself keeps. Between rounds
the process idles on the application's own coalesced wheel, so periodic sync and flush run exactly as
they would under a shell.

**What a sample holds.** Footprint as D-16 requires; D-24's live bytes for every row of the partition;
the sum of declared caches; and the wheel's fires. One row per interval, keyed on the partition's stable
names rather than on position, appended and flushed as it is taken — a run killed on its third day leaves
two days of evidence. A series recorded under a name the partition no longer has is refused rather than
folded into another row, because that is a discontinued history, not a column to skip.

**The harness MUST NOT perturb what it measures.** It retains no series in memory: four thousand rows
held for three days grow the footprint linearly, charged to the shell row, and that alone is enough to
fail the gate. And a load that fails stops the run rather than continuing idle, because a load that
silently stopped doing anything draws a flat line, and a flat line passes.

**The decomposition uses the gate's own fit.** The same least-squares slope that produces the verdict is
fitted to each subsystem's series and to the unattributed remainder — footprint minus everything the
tagging allocator accounts for — and each is expressed in the gate's unit, a fraction of the run's
post-first-hour baseline. The shares therefore sum to the footprint's projection, and the row that moved
is the row to chase. A run shorter than 72 hours may be decomposed early, with a shorter warm-up, and
still cannot pass: the verdict keeps its own warm-up and its own minimum whatever the decomposition used.

**Where the footprint comes from.** On Linux the kernel publishes PSS as a file. On macOS the figure is
reachable only through a system call, and it is made from the tagging allocator's crate — one of the four
places [overview](../architecture/overview.md) permits unsafe code — rather than from a fifth: the
footprint is the other operand of the residual, and it belongs beside the counters it is subtracted
from. The harness owns no engine process, so it has no engine contribution to add; a shell that does
adds it.

**Two gaps, stated so a pass is not read as more than it is.** No cache in the application yet reports
itself, so the declared total is zero and the residual this harness records is the whole footprint;
the residual starts meaning what this document says it means when the first cache declares. And the
series is a plain columnar record read back by the gate, not [D-34](#d-34--trace-output-in-an-established-viewers-format)'s
trace format — which is the case D-34's own counter-argument names, and its emission is outstanding.

**How NFR-44 is measured.** The same workload runs under the tagging allocator and under the system
allocator alone, in separate processes built from one source, alternated and with the order swapped each
trial. It times the reading half of a round — dense allocation and no durable write — because a disk's
latency moves tens of percent between trials and swamps a 2% budget, and because time spent waiting on a
disk allocates nothing: the fraction measured on the reading half bounds the whole load's from above. The
figure is **process CPU time**, not wall time, which on a shared machine charges a trial for everything
else that ran beside it; each trial's two halves are paired, and the median of the paired ratios is the
result. **A verdict needs the median and two standard errors on one side of 2%.** Anything between is
no verdict, because a machine too noisy to resolve 2% reports whichever side the noise landed on — and
a shared development machine measurably does, from one run to the next. The figure of record comes
from the [reference environment](../product/reference-environment.md), like every other number here.

## D-34 — Trace output in an established viewer's format

**Chosen:** emit traces and counter series in the protobuf trace format of an established open-source
trace viewer.
**Rejected:** the JSON trace-event format; a sampling-profiler format; anything bespoke.

**Why.** Emitting a format an existing viewer already reads turns "the app feels slow" into a flame graph
without building a tool. That much was always the intent; what settles the choice between formats is
**NFR-45's soak harness**, which samples footprint, per-subsystem counters, cache statistics, and wakeup
rates on a fixed interval for at least 72 hours. That is a long, dense counter series, and it is the
primary consumer.

The JSON trace-event format is easier to emit and is read by the same viewer, but it is verbose text with
no real representation for long counter series — a three-day recording becomes unmanageable. A
sampling-profiler format inverts the problem: excellent for one slow operation, poor for correlating
wakeups against footprint across days.

**Contestable because:** protobuf emission is more machinery than appending JSON lines, and if the soak
harness ends up consuming counters through a separate channel anyway, the argument that selected this
format no longer applies to the traces themselves.

## FR-34 — Runtime debug panel

Per-subsystem live bytes and the unattributed residual; every cache's statistics; active tasks and
queries; per-account sync cursor and connection state; the mutation queue's contents; wakeups per minute;
current network conditions and active policy tier.

## FR-33 — Per-message debug view

Available in release builds behind a preference. For a single message:

1. Raw source
2. MIME structure with part sizes; which alternative was chosen and why
3. Authentication results and the derived [synthetic origin](../rendering/sender-origin.md)
4. Pre- versus post-sanitize diff, **with a rule identifier next to every removal**
5. Content-blocker decisions: every candidate URL, its verdict, the matching rule, the first-party
   determination
6. Cosmetic filter hits, distinguishing stylesheet-injected from Rust-evaluated
7. Dark transform: generated overrides, the colour mapping table, computed contrast, image classifications
8. Link unwrapping: displayed, raw, and unwrapped
9. **Live invariant check results for this specific message** — see
   [sanitizer invariants](../rendering/sanitizer-invariants.md)
10. Render timing breakdown and body-view footprint

**Item 9, with items 4 and 5, is the same code path as the differential test harness.** Build it once, use
it twice. That shared identity is the reason this view is worth its cost, and the reason it is designed now
even though it is built later.

**All ten items ship in release, behind a preference that is off by default.** The alternative — a reduced
set in release, the full set in development — was rejected because it breaks precisely the build-once-use-
twice economics above: items 4, 5 and 9 would then exist in two configurations, and the release one would
be the untested one.

Two arguments carry this. The view is not telemetry and never transmits, so shipping it costs the user
nothing but a setting they will not find by accident — see [privacy](../security/privacy.md), which argues
that these panels exist so a user can *verify* Sift's claims rather than take them on trust. And
[content blocking](../rendering/content-blocking.md) makes the view load-bearing rather than optional: it
is the required surface for a disagreement between the filter engine and the compiled backstop.

The cost is honest and small. The view enumerates every blocked URL and every sanitizer removal, which is a
convenient oracle for someone probing the sanitizer — but only locally, by a user who already has the
message. Default-off keeps it away from users who have no use for it.

## Privacy

Neither panel is telemetry. Nothing here leaves the machine. See [privacy](../security/privacy.md).
