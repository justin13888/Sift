# Rendering pipeline

How an attacker-controlled message becomes pixels.

**Owns:** D-92, D-131, FR-8, FR-9, FR-45, NFR-3, NFR-4, NFR-19, NFR-28, NFR-41.

**Every message body is attacker-controlled input.** Not "may be" — the sender chose every byte, and the
sender is unauthenticated by default. The pipeline is designed on that assumption throughout.

## Stages

All stages run in the core, in Rust. Nothing reaches a web engine until the last one.

```
  raw bytes
      │
  1.  MIME parse           streaming; never materialize a large part
      │
  2.  part selection       prefer HTML from a multipart alternative;
      │                    fall back to plain text, linkified
      │
  3.  sanitize             allowlist over a parsed DOM, and every fetching
      │                    position — inline part reference or remote URL
      │                    alike — rewritten to the internal scheme
      │                                              → invariants I1–I10
      │
  4.  cosmetic filter      element hiding, style injection, procedural
      │                    selectors                 → content blocking
      │
  5.  bind                 each internal-scheme address bound to the
      │                    capability token minted for this document
      │
  6.  transform            optional dark-mode pass, opt-in
      │
  7.  render               isolated body view: no JS, no network
      │
  container sized by the reader pane; the body scrolls itself
```

The last line of that diagram used to be a content height reported back to size the container, and
[D-50](webview-isolation.md) is why it is not: script is disabled engine-wide in the body view, so any
such mechanism had to be a non-script platform interface, and the P0 spike found none needed.
[D-116](webview-isolation.md) records the answer — the body view scrolls itself inside the pane, at
Q-15's pinned layout width, so no height ever crosses back.

Stage ordering is normative. Sanitization precedes cosmetic filtering so the filter operates on a
structure it can trust; rewriting happens *inside* sanitization so that no absolute external URL survives
the stage whose output I2 is asserted over; the dark transform must not be able to reintroduce anything
sanitizing removed, so it adds no address, and what binding covers is every one the sanitizer found.

**The order is what each stage may rely on, not the order of the clock (#492).** The transform reads the
sanitized document and nothing that filtering or binding produces. Those two are also the only stages that
need the application — the sender's origin, the filter engine, the broker — and they are short, while the
sender decides how long sanitizing and the transform take. So the transform and the page's assembly run
straight after sanitizing, with no application held, and filtering and binding follow over the finished
page as the one step that does hold it ([D-122](../architecture/lifecycle.md)). What comes out is the same
page. Until that step the message has no capability token and no live document, so a render given up before
it leaves nothing to revoke.

## D-92 — The pipeline runs off the shared runtime, and one boundary serves three concerns

**Chosen:** stages run on the **blocking pool**, not on the shared work-stealing runtime's workers; a
render is **cancellable at stage boundaries** and is cancelled when its message is superseded; and the
stage boundary is where the subsystem tag changes, where the catch boundary sits, and where cancellation
is observed — one point, three concerns.
**Rejected:** running the pipeline on the shared runtime; a non-cancellable render; separate
synchronization points for attribution, panic containment and cancellation.

**Why not the shared runtime.** NFR-41 budgets stages 3 through 6 at *"under 30 ms at p95 for a
200 KB body"*, and that is 30 ms of uninterrupted CPU rather than 30 ms of waiting.
[D-19](../architecture/overview.md) chose a work-stealing runtime because *"dozens of concurrent
operations … are almost always waiting"*; a task that never yields for 30 ms is the opposite of what that
runtime is tuned for, and it occupies a worker that [NFR-7](../architecture/ui-shell.md)'s 16 ms
optimistic feedback and [NFR-6](../architecture/ui-shell.md)'s frame budget are competing for. Work
stealing does not help, because there is nothing to steal — the work is one long task.

**This broadens what the blocking pool is for, and the broadening is the point.** D-19 describes it as
being for *"database and filesystem calls"*. The property that actually matters is not that a call
touches a device; it is that it occupies a worker long enough to matter. The pipeline is the case that
makes the distinction visible, and the rule going forward is the general one: **work that will not yield
promptly goes to the pool, whether or not it is I/O.**

**Why the render is cancellable, which nobody had said.** [D-18](../architecture/presentation-layer.md)
argues cancellation for list windows because *"a fast scroll supersedes window requests faster than they
can be served"*. Arrowing through a thread under [D-54](webview-isolation.md) supersedes renders exactly
the same way and faster, because a render costs more than a window query — and that argument was never
made for the reader. An uncancellable pipeline means a user traversing ten messages pays for ten full
renders and sees the tenth after nine wasted 30 ms passes, with the pool occupied throughout.

**Cancellation is observed at stage boundaries and nowhere else.** A stage runs to completion or is
abandoned whole; nothing checks for cancellation inside the sanitizer's tree walk. That bounds the
latency of a cancellation to one stage rather than to the pipeline, which is enough, and it keeps every
stage a pure function of its input — which is the property [D-47](../architecture/overview.md) relies on
when it says abandoning a stage *"loses a message"* and *"nothing upstream of stage 1 is invalidated"*.

**Three concerns meet at the stage boundary, and that coincidence is worth making normative.**

| Concern | Why it lands there |
|---|---|
| **Panic containment** | [D-47](../architecture/overview.md) puts a catch boundary at each stage, because that is *"the granularity at which the state is discardable"* |
| **Attribution** | [D-24](../runtime/observability.md) requires the subsystem tag be task-scoped and *"re-established at each poll"*; the [subsystem partition](../runtime/observability.md) splits this pipeline across **Parse** and **Sanitize**, so the tag has to change mid-pipeline, and the stage boundary is the only place that is well defined |
| **Cancellation** | above |

Three mechanisms that each need a synchronization point, all landing on the same one, is what makes the
pipeline implementable rather than a place where three disciplines interleave badly. **An implementer who
introduces a fourth boundary for any of them has made the other two harder to reason about**, which is
worth stating because each would look locally reasonable.

**A shed that destroys the view mid-render cancels the render.** L2 in
[memory pressure](../runtime/memory-pressure.md) destroys the body view and L3 destroys every window,
either of which can arrive while a pipeline is running. The render is cancelled at its next stage
boundary and its output discarded; nothing is left half-applied, because the output is a fresh document
that simply never reaches a view. This is the same property that makes D-47's recovery honest.

**A caught panic produces a state, not just a degradation.** D-47 requires that it not be *"silently
absorbed as an ordinary parse failure"*, and the [state register](../architecture/state-register.md)
carries the state the reader shows and the [C ABI](../architecture/view-protocol.md) its own status. The
degradation to FR-9's raw view is what the user sees; the state is what distinguishes it from a message
that was merely unparseable, which is the distinction D-47 says must not be lost.

**What it costs:** a pool sized for long CPU tasks as well as for blocking I/O, and a cancellation check
that must be at every stage boundary rather than at the ones an implementer remembers.

**Contestable because:** giving the pipeline its own pool rather than sharing the blocking one would keep
a large decode from delaying a database read, and the reason it is not proposed is that two pools are two
things to size against [NFR-9 and NFR-56](../runtime/memory-pressure.md). If contention between rendering
and storage shows up in a measurement, splitting them is the answer rather than reweighting one.

## Rewriting is not the same decision as blocking, and they happen in different places

This is the distinction the stage list above exists to make, because getting it wrong falsifies I2 while
every test still passes.

**Stage 3 rewrites every fetching position, whether or not the resource will ever be fetched.** A position
that a filter rule already condemns is rewritten too. The alternative — leaving a condemned URL in the
document because nothing will load it — puts an external-scheme URL in a fetching position in the
document handed to the body view, which is exactly what [I2](sanitizer-invariants.md) denies, and it
would leave [N-1](webview-isolation.md) as the only thing standing between the message and the network
rather than the second of two.

**Whether a rewritten address actually yields bytes is decided by the
[resource broker](../architecture/resource-broker.md), at the moment the body view asks for it.** It has
to be, because the inputs to that decision outlive the document: FR-8's per-sender allowlist and the
active [network policy tier](../runtime/network-conditions.md) both change without the message changing,
and a decision baked into markup at stage 3 could only be revised by re-running this pipeline.

**Stage 4 is therefore cosmetic filtering plus bookkeeping.** Element hiding, style injection and
procedural selectors are structural edits and belong to the document. The network verdict computed here
is recorded for [FR-33](../runtime/observability.md)'s per-message view — every candidate URL, its verdict
and the matching rule — and is not the enforcement point. The broker is the enforcement point, and the
compiled engine rules of [D-10](content-blocking.md) are the backstop beneath it.

**Stage 5 exists because a capability token does not.** [D-28](webview-isolation.md)'s token is minted
per rendered document — [D-90](webview-isolation.md) explains why it is per document rather than per
view, since a view outlives the messages it renders — so stage 3's rewritten addresses carry no token and
stage 5 binds every one of them to the token minted for the document about to render. Splitting the two
is what keeps the sanitized output token-free: each rendering of a message gets a fresh token, and no
token outlives the document it was minted for.

The ordering is also what makes the pipeline extensible without weakening it. [D-39](../product/scope.md)
defers end-to-end encrypted mail and names its seam as a stage between 1 and 2 — deliberately *above*
sanitization, so that decrypted content is subject to I1–I10 exactly as plaintext mail is. **Any stage
added later must enter above stage 3 for the same reason.** A stage that produced markup after
sanitization would be an exemption from every invariant this pipeline asserts.

Detail lives in [sanitizer invariants](sanitizer-invariants.md),
[content blocking](content-blocking.md), [sender origin](sender-origin.md), [dark mode](dark-mode.md),
[link handling](link-handling.md), and [webview isolation](webview-isolation.md).

## FR-8 — Full-fidelity HTML rendering

HTML bodies MUST render at full fidelity, with **remote content blocked by default** and a per-sender
allowlist.

Every remote image is a tracking pixel until proven otherwise. Blocking by default is the correct default
even before the blocker's heuristics apply — see [content blocking](content-blocking.md).

**Two affordances, and they are not the same decision.** *Show images once* applies to the message in
front of the user and is not written down anywhere; *always show images from this sender* writes the
per-sender allowlist, which is durable [security state](../storage/data-model.md). Offering only the
second would mean every act of curiosity permanently widens what Sift will fetch, which is not what a user
means when they want to see one newsletter.

**"Always" is unavailable for an unauthenticated sender, and the interface MUST say so rather than
quietly doing something weaker.** [Sender origin](sender-origin.md) requires the allowlist to key on the
synthetic origin, and an origin that resolved from nothing better than a From header is **unauthenticated
rather than null** — it has a domain, and that is worse than having none, because the thing there is to key
on is one the sender wrote. Keying on it would be trivially forgeable, which is the whole of D-11's
argument. Both states therefore refuse "always", by different routes: null has nothing to key on, and
unauthenticated has something that cannot be trusted. So an unattested message offers *show once* and an explanation, and the one-time
affordance is what makes that an acceptable answer rather than a refusal.

All body resources MUST route through the resource broker. The body view has no direct network access
whatsoever; this is invariant N-1 in [webview isolation](webview-isolation.md).

## FR-9 — Fallbacks

A plain-text view and a raw source view MUST be available for **any** message, including one that rendered
successfully. The raw view is also the degradation target when parsing fails.

The raw source is the one whole-message fetch the fetch discipline permits, and only when the person asks
for it, under [D-126](../mail/sync-engine.md) and bounded by L-36 in [limits](../limits.md). Both views
are inert text drawn natively and never handed to the body view, so neither reaches the engine.

## FR-45 — The invitation summary

**FR-45.** Where a message is an invitation to an event, an update to one, or its cancellation, the reader
MUST show the event above the body, read-only: which of the three it is, the title, the start and end in
the local time zone, the location, and the organizer. It MUST offer no response and keep no calendar;
[scope](../product/scope.md) says why neither is a gap.

### D-131 — The event is read out of the message, and its times by the message's own rules

**Chosen:** the event is read out of the message's own calendar part — or, from a provider that exposes no
part, out of the meeting fields it keeps on the message itself ([Microsoft](../mail/providers/microsoft-graph.md)).
It is drawn in native chrome, beside the envelope and never in the document. A time is resolved to an instant
by the time-zone rules the part carries, then by the platform's own for a zone name it holds exactly, and is
otherwise shown as written with its zone named.
**Rejected:** a calendar store or sync; asking a provider for calendar access to read the event behind the
message; accept, decline or tentative; a general calendar library; drawing the summary into the body.

**It is a second reading of stage 2's structure, not a stage.** Part selection chooses one part to render,
and this chooses at most one more to read, so it changes nothing about the body: a calendar part that is
absent, malformed, unreachable or past [L-45](../limits.md) leaves the message exactly as it was. Nothing it
produces is markup and none of it reaches the body view. A message whose *only* content is its calendar part
opens with the summary over an empty body, where it would otherwise have nothing to render; one that is
sealed is not read for an event at all.

**Only what an organizer sends is an invitation.** The part's own method decides: a request or a
cancellation is shown, and an attendee's reply, a published calendar and a lone event file are attachments
like any other. A request the organizer has revised is an update.

**Every value is the sender's.** The title, location, organizer and zone name go through NFR-54's
normalization and L-25's bound exactly as a subject does, and the organizer's address is shown beside the
name it is claimed under. The summary says what the message says; it does not say the message is honest.

**Why the part's own zone rules.** An invitation names a zone and defines it, so the definition is what the
sender meant even where the name is one the platform does not know. Where a definition is missing or is
written in a form Sift does not read, a name the platform's own zone database holds exactly is resolved by
that database, and any other time is shown as written, with its zone named, rather than resolved by a guess:
an hour that is confidently wrong is the worst thing this summary could say. A stated end is left out only
where it is known not to come after the start: two times on clocks Sift cannot relate are both shown, even
where the end reads earlier.

**Kept with the body, and only there.** The [body cache](../storage/cache-and-blobs.md) holds what was read
beside the body it was read with, so a cached invitation opens with its summary and no request. A read that
failed for a passing reason is not kept, and the next open asks again.

**What it costs:** one part fetched with an invitation's body. On a provider whose fields must be asked for,
one request with *every* body fetched, because nothing it had already said tells an invitation from any
other message.

**Contestable because** an update is told from a first request by the organizer's own revision count, and an
organizer that counts wrongly has its message named wrongly; and because the per-message request is paid by
mail that is almost never an invitation.

## NFR-19 — Hostile input must not crash Sift

A malformed or hostile message MUST NEVER crash the process. Parse failure degrades to the raw source
view.

Sift is resident and holds every account's sync state and mutation queue, and under
[D-2](../architecture/process-model.md) it also holds the shell — so a remote-crash primitive in it is a
denial of service on the user's mail and takes any open window with it. Streaming parse (below) also
guards against memory exhaustion as a crash vector.

## NFR-28 — Text correctness

Sift MUST correctly handle non-UTF-8 charsets, encoded words in headers, parameter continuations, and
bidirectional text in headers.

This is unglamorous and it is where real mail breaks. Bidirectional text in headers is additionally a
*security* concern, not only a correctness one — see [link handling](link-handling.md).

## Streaming

MIME parsing MUST stream. A 200 MB attachment streams to the [blob store](../storage/cache-and-blobs.md);
only headers and structure land in memory. No stage of this pipeline may materialize a whole large part.

## Performance targets

Hypotheses, validated against the [reference environment](../product/reference-environment.md).

| ID | Target |
|---|---|
| **NFR-3** | Cached message open to body first paint under 80 ms at p95 |
| **NFR-4** | Uncached message open to body painted under 600 ms at p95 on a 50 Mbps link |
| **NFR-41** | Stages 3 through 6 complete in under 30 ms at p95 for a 200 KB body |

**Measured for #492, and no verdict on NFR-3.** On the [reference rig](../product/reference-environment.md),
in a release build, 40 opens of a cached body at a time, from the shell's request to its answer on the
loop. The rig was building other work throughout, and what the engine then takes to paint is not in the
figures, so they are not taken under [the protocol](../product/reference-environment.md#the-protocol) and
neither pass nor fail the target. The ranges are over three runs, each with the dark transform and without.

| Body | Request to answer, median | Request to answer, p95 | The call that asks, p95 | Longest another call waits during one open, median |
|---|---|---|---|---|
| 190 KB newsletter | 33 to 82 ms | 52 to 148 ms | under 0.2 ms | 5 to 20 ms |
| 3 MB newsletter | 403 to 625 ms | 484 to 1146 ms | under 0.2 ms | 11 to 54 ms |

**What they do show** is that the loop no longer waits for a render: the call that asks returns at once
whatever the body's size. What another call can still wait for is the held step, which writes to the
store. The longest single wait was 148 ms for the smaller body and 1.4 seconds for the larger. How much of
that is the store and how much the other work on the machine was not separated.

**Preparing a neighbour's rendering ahead was considered and not built (#496).** The bodies either side of
the message being read are [fetched ahead](../storage/cache-and-blobs.md) and rendered only when opened.
Rendering them ahead too could save at most the render itself, which on ordinary mail is too little to
notice for the memory it would hold. The times below are the figures of the reviews of #490 and #492 and
not runs under the protocol; the memory is estimated from what a rendering holds, not measured.

| Body | Most it could save on one open | What two prepared neighbours would hold |
|---|---|---|
| About an eighth of a 190 KB newsletter | 6 to 8 ms | under 0.2 MB |
| 190 KB newsletter, in the page's own colours, light and dark | 22 to 27 ms | about 1 MB |
| One near [L-57 or L-58](../limits.md) | 0.5 to 1 second | up to tens of MB near L-1, which a sensible budget would refuse |

The mail it would help most is the mail whose rendering it could not afford to keep. It would also render
up to two more messages for each one chosen, most of them never opened, and what a render allocates and
frees is not all given back: the runs of [NFR-56](../runtime/memory-pressure.md) with a message shown
already range from 148.6 to 205.2 MB against 197 (#461). **What reopens it** is a run under the protocol
that fails NFR-3, and then #490 is tried first, because it speeds every open and holds nothing.

NFR-41 constrains the sanitizer, blocker, and transform together, because they are one user-visible delay.
It is also why the transform is a static pass over parsed CSS rather than anything iterative — see
[dark mode](dark-mode.md).
