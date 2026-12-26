# Content blocking

Blocking at the quality bar of a serious browser blocker, using a structural advantage a browser does not
have.

**Owns:** D-10, D-29, D-111, FR-27, FR-29, NFR-42, NFR-43.

## The structural advantage

A browser extension intercepts requests it does not control. **Sift owns every byte.** Because the body
view has no network capability at all — invariant N-1 in [webview isolation](webview-isolation.md) — every
candidate load arrives at the resource broker as a question, not as a request already in flight.

The blocker is therefore a decision function inside Sift's own fetch path. That is far easier to reason
about and to test than interception, and it is why per-message blocking decisions can be enumerated
exactly in the [debug view](../runtime/observability.md). The component that path runs through is the
[resource broker](../architecture/resource-broker.md).

## D-10 — A browser-grade filter engine as authority, compiled engine rules as backstop

**Chosen:** an established Rust filter engine — the one powering a shipping browser's native blocker — as
the **authority**, with rules compiled into the web engine's own content-rule format as
defence in depth.
**Rejected:** a bespoke rule matcher, or engine content rules alone.

**Why.** The engine brings uBlock Origin-compatible syntax, which means the mature public filter lists are
consumable directly rather than transcribed. It also converts its rule set into the content-blocking
format that **both** target engines consume — a gift for this platform pair, giving a second in-engine
enforcement layer from the same rule source for nearly free.

The broker is the authority; the compiled rules are the backstop. **If the two ever disagree, that is a
bug**, and the debug view MUST surface the disagreement rather than silently taking either answer.

**NFR-42.** Filter engine memory MUST stay at or under 40 MB with the standard blocking and privacy lists
plus the bundled email list loaded, **in every build, however those lists arrive**: bundled where the
build carries them, and imported as custom rules where it does not (see
[D-112](../product/platforms-and-distribution.md#d-112--bundle-only-what-each-channels-licence-can-carry)). A build that does
not ship a list does not earn a smaller rule set to budget against, because its users can load the same
list themselves. It is a declared, budgeted cache like any other, and it has an
eviction policy like any other: **the engine is loaded when a window opens, released when the last window
closes, and dropped at the L1 shed tier.** No window means no body view and therefore no caller, so
holding it resident with none open would spend the largest single cache budget in the design on a
component nothing can reach. See [memory pressure](../runtime/memory-pressure.md), where NFR-8 excludes it
and NFR-9 includes it.

**NFR-42 bounds the memory held, not the peak of construction.** Building the engine parses each list into
forms larger than the ones it keeps, and frees them before it is installed. That transient is a separate
figure and a hypothesis like every other: **roughly 65 MB with the three lists loaded, for the quarter of a
second a build takes**, on a development machine. Counting it against the 40 MB would make the budget a
statement about a parser's working set at window open rather than about what an open window costs, which is
what NFR-9 adds up. It is still kept down where that is cheap: the conversion to compiled rules, its
largest part, runs in batches rather than over a whole list, which roughly halved it.

Reloading is a list parse on window open, ahead of any message selection. It was previously described as
falling on NFR-1 rather than on NFR-3; [D-69](../architecture/lifecycle.md) moves it off the cold-start
critical path, because a 40 MB parse is a large fraction of that budget spent preparing an authority the
first painted list does not consult. **What was being protected is unchanged and is the obligation that
matters: no body is rendered as though the engine had been consulted when it had not.** Until it is
loaded the tier below applies — the broker blocks by default, so a body reached before the engine is
ready is under-permissive rather than over-permissive. The compiled engine-level backstop rules are
installed with the body view's configuration and follow the same lifetime.

**The engine is built on [D-19](../architecture/overview.md)'s blocking pool, never in the call that opens
a window**, and installed when it is ready. Three rules follow:

- **One build at a time, and its result is judged when it arrives.** Whatever made the engine
  unwanted meanwhile — the last window closing, a shed tier — decides then, and the result is
  discarded. A build is not interrupted, so a shed that lands during one waits for that build's transient
  to pass. A window closed and opened again is served by the build already out.
- **A body does not wait for it.** It is drawn at once with every remote fetch refused, which is the
  absent authority's answer below.
- **A body refused only because the engine was not ready has a way to refresh.** A document that withheld
  something for that reason alone, while a build was out, says so to the reader, and the reader's
  [request](../architecture/view-protocol.md) to hear what changes is answered when the build comes back.
  The body is opened again only where the engine now permits what was withheld: a sender the user has
  allowed gets their images without a gesture, and a body the engine would change nothing in is left
  alone. A body drawn at a shed tier is not in this case, because no engine is on its way; opening it
  again after the engine has returned is what shows its images.

**Being dropped at L1 leaves a window open with no authority loaded, and that state needs a stated
answer.** L1 is a mild-pressure tier, so a user may well open a message while the engine is gone. Sift
MUST NOT silently fall through to the compiled backstop, because the backstop is defence in depth against
a bug in the authority, not a substitute for it — treating it as one converts a memory-pressure event
into a quiet reduction in blocking that no surface reports. Nor may the engine be reloaded on demand: a
40 MB allocation in response to a pressure signal is the shed tier undoing itself.

The rule is therefore that **an absent authority denies.** With no engine loaded, every remote fetch is
refused, exactly as it would be for a sender the user has not allowed, and the reason recorded for
[FR-33](../runtime/observability.md) names the shed rather than a rule. FR-29's heuristics are Sift's own
code and continue to apply; cosmetic filtering is unaffected, having already been baked into the document
at sanitize time. **The engine returns when pressure has been clear for L-19 and a window is open**
— not when a *new* window opens, which is what this said before and which left a user who keeps one
window open and passes through L1 once with no authority for that window's life.
[D-93](../runtime/memory-pressure.md)'s hysteresis is what makes the two distinguishable: a reload
after sustained clearance is not the reload-on-demand this section refuses, because it is not a
response to a pressure signal.

The failure direction is the one this document chooses everywhere else: a message with missing images
rather than a message that quietly fetched something.

## FR-27 — Filter lists

Content blocking with uBlock Origin-syntax filter lists: the standard public blocking and privacy lists,
plus a **bundled email-specific list**. List subscriptions and custom rules MUST be user-manageable.

**Which lists those are is fixed by licence, not preference**, and
[D-112](../product/platforms-and-distribution.md#d-112--bundle-only-what-each-channels-licence-can-carry)
owns the choice. The standard blocking and privacy lists are **EasyList** and **EasyPrivacy**, carried
by the Homebrew Cask and Flatpak builds and absent from the App Store build, whose channel cannot carry
their copyleft terms. The **email list is written by the Sift project** and ships in every build; it is
where email tracking is covered, since the public lists cover it poorly, and it MUST NOT be derived from a
copyleft list. NFR-42's budget covers the same three lists in every build, including the App Store
build where EasyList and EasyPrivacy can only arrive as imported custom rules.

**How the split is enforced.** The two public lists are compiled in only under a build flag, registered
with the other [feature flags](../build/workspace.md#feature-flags-are-a-register-not-a-habit), that
the Cask and Flatpak builds turn on and that no other build may. They are taken into the tree unmodified
at a recorded upstream revision, beside their licence text and the attribution their terms ask for, and
reach a user only as a reviewed change to the tree, as D-111 below requires of every list.

**The compiled rules are held in the form the web engine consumes**, the serialized content-rule list,
rather than as parsed rules. With the three lists loaded the parsed form is several times the serialized
one and would alone exceed NFR-42, while the web engine needs only the serialized form. On a
development machine rather than under the [reference environment](../product/reference-environment.md)'s
protocol, and so as evidence for NFR-42 rather than its validation, the loaded engine holds roughly 26 MB
with the three lists. They compile to somewhat over 137,000 content rules, near the ceiling a single rule
list in the web engine accepts.

Under D-111 below, a *subscription* is the choice of which bundled lists are enabled, and a *custom rule*
is one the user writes or imports from a file they choose. Neither names a remote source: a list Sift does
not bundle reaches the engine as the user's own custom rules, never as an address Sift fetches — which is
also how a user of the App Store build who wants EasyList gets it: they obtain it and import it, and Sift
never distributes it in that build. A subscription to a list the running build does not carry is kept and
shown as inactive rather than dropped or silently satisfied.

**NFR-43.** Filter-list updates MUST NEVER block rendering. A stale list is acceptable; an absent one is
not. Under D-111 an update is a new build rather than a fetch, so it is not network traffic and no
[policy tier](../runtime/network-conditions.md) governs it; a stale list is the one the installed build
carries.

## D-111 — Every list ships in the binary; there is no list-update channel

**Chosen:** every list the filter engine and the broker consume — the standard public blocking and privacy
lists, the bundled email list, and the [sender-infrastructure list](sender-origin.md) — ships inside the
binary, fixed at build time, and changes only when the binary does, through the platform channels
[D-33](../product/platforms-and-distribution.md) names. Sift fetches no list from anywhere at run time.
**Rejected:** a Sift-operated update endpoint serving signed lists; fetching the public lists from their
upstream sources at run time; subscriptions to a list by address.

**Why.** A hostile or compromised list injects CSS into every message body through the generated
stylesheet, and a run-time channel is how such a list would arrive. D-33 removed self-update because a
resident mail client "is the wrong place to put a bespoke code-delivery path", and a list channel is that
shape: operated by or for Sift, reaching every body, carrying content that becomes CSS. Signing the lists
would defend the channel; not having it removes the gap instead. A list then reaches a user the way code
does — as a reviewed change to the source tree, carried inside a binary the platform channel signs,
delivers and can revoke — so the integrity of list content is the integrity of the build rather than a
second mechanism beside it. It also removes the list rows from the [egress table](../security/privacy.md),
and with them the recurring record of when this machine is awake and roughly where that those rows
disclosed, and it leaves no endpoint whose address and format the first release would freeze.

**What it costs.** Staleness, bounded by the user's upgrade habits rather than by Sift: under a Cask or
Flatpak that is never upgraded, the lists are as old as the build. NFR-43 already accepts a stale list, and
the direction of failure is tolerable on both kinds — a blocking list that is behind misses newer
trackers, and remote content being blocked by default confines that to senders the user has allowed; an
infrastructure list that is behind widens *less* than it should. The second cost is
[R-11](../open-questions.md): an endpoint that was already signed and revocable would have been most of the
machinery an urgent-fix path needs, and without it no fix of any kind, list or code, reaches users outside
the platform channel. R-11 stays open, and this decision makes it permanent for lists as D-33 does for
code. The third is the integrity question narrowed rather than closed: a list compromised upstream at the
moment it is taken into the tree reaches the binary, and the defence there is the review that change
receives — the same supply-chain position as any vendored dependency, and no longer a live path an
attacker can reach after release.

**Contestable because:** blocking lists exist to be current, and a blocker updated at the pace a user
upgrades is weaker against new trackers than every browser blocker it is measured against. If R-11 is ever
answered with a signed out-of-band channel, lists are the first content that would reasonably ride on it,
and this decision should be reopened then rather than a second channel built beside that one.

## Where each half of blocking happens

The two halves run at different times against different inputs, and [the pipeline](pipeline.md)'s stage
list is where that split is normative. Stating it here too, from the blocker's side:

| Half | When | Why there |
|---|---|---|
| Cosmetic filtering — element hiding, style injection, procedural selectors | in the core, over the parsed tree, before the document is emitted | it changes the document, and a document is edited once |
| The network verdict — is this resource allowed | at request time, in the [resource broker](../architecture/resource-broker.md) | its inputs are the per-sender allowlist and the active policy tier, both of which change without the message changing |

The per-message pass still *computes* a network verdict for every candidate URL, and that computation is
what [FR-33](../runtime/observability.md) item 5 enumerates. It is a record, not the enforcement.
Enforcement is the broker's, with the compiled engine rules beneath it as the backstop D-10 describes.

## Cosmetic filtering without JavaScript

JavaScript is off, so the usual injection path is unavailable. Filters are split by class:

| Filter class | Mechanism |
|---|---|
| Plain element hiding | a generated stylesheet block — works with zero script |
| Style injection | the same generated stylesheet |
| Procedural selectors | evaluated **in Rust at sanitize time** against the parsed DOM; matching nodes are removed |
| Scriptlets | **not applicable** — there is no script to intercept. These rules are ignored entirely |

Procedural evaluation needs a selector engine over the parsed DOM. Some procedural cases can degrade to
plain CSS where the engine supports the relevant selectors natively — which is version-dependent on Linux
and is part of why the runtime is pinned, see
[platforms and distribution](../product/platforms-and-distribution.md).

## FR-29 — Email-specific heuristics

**Public filter lists target web advertising and cover email tracking poorly.** Heuristic blocking MUST
operate independently of filter-list coverage, and every heuristic block MUST log its reason.

**Tracking pixels.** Declared or intrinsic dimensions of two pixels or fewer; images hidden by display,
visibility, or zero opacity; URLs whose path carries a high-entropy per-recipient token; images with no
alternative text inside a zero-height container. An inline style is read by the tokens an engine reads,
and any hiding declaration in it counts even where a later one shows the image, because which one wins
depends on which values an engine drops.

**CSS-vector tracking.** Background images, font sources, list-style images, cursors, border images, mask
images, and reflection properties are all fetching positions. Every one MUST route through the broker, and
they MUST be **enumerated explicitly** in the CSS transform pass rather than left to the sanitizer's
element allowlist, which does not see them.

**Click trackers** are handled as a display concern rather than a blocking one — the link fetches nothing
until clicked. See [link handling](link-handling.md).

## First-party determination

Filter syntax assumes a document origin, and an email has none. The origin is synthesized — see
[sender origin](sender-origin.md), which owns both that decision (D-11) and the rule that widens it to
known mail infrastructure for attested senders only (D-37).

## D-29 — Decode images only when something needs the pixels

**Chosen:** serve original bytes after bounded structural validation; decode fully only when the
[dark transform](dark-mode.md) needs a classification, cached by content hash. Vector images are
rasterized in the broker or refused. **Every parser, decoder and rasterizer that reads image bytes in the
core MUST be memory-safe**, and a format with no memory-safe decoder is served but never classified — see
[where the bytes are decoded](#where-the-bytes-are-decoded) below.
**Rejected:** decoding and re-encoding every image to a normalized format; passing every type through
untouched; decoding in a separate sandboxed process; accepting unsafe decoders in the core.

**Why.** The transform is **opt-in and default-off** under FR-31, so for most users, most of the time,
nothing needs the pixels of anything. Transcoding universally would spend CPU on every image in every
message to serve a feature that is switched off, and would re-encode losslessly-delivered artwork lossily
in the process. Classification results are cached by content address, so when the transform *is* on, a
given image is decoded once ever — which is the property that makes the expensive path affordable.

Passing everything through untouched was rejected for one format rather than all of them. Vector images
are an XML surface with external references and their own scripting story, and handing them to the engine
means handing over a parser this pipeline never inspected. Rasterizing in the broker puts them back under
the same bounded-decode rule as everything else; refusing them is the honest fallback where rasterizing is
not practical.

"Bounded" is load-bearing in both paths: dimensions and resource limits MUST be checked before a decode is
attempted, because a decode bomb reaching Sift is a denial of service on the user's mail under
NFR-19.

**What "bounded structural validation" is.** The leading bytes of what arrives must identify one of the
common raster formats — PNG, GIF, JPEG, WebP — and the dimensions that format's own header states are
held to L-12 before a single byte is handed to the engine, which is the component that will decode it.
The search for the header is itself bounded: a JPEG's frame header follows whatever metadata the sender
put first, and a sender who could make the broker read without limit to find it would have found the
buffering [D-91](../architecture/resource-broker.md) rejects. Anything else is refused as a deterministic
blocked answer — a format the broker cannot bound is one whose decode it cannot bound.

**Vector images are refused today.** Rasterizing in the broker needs a vector renderer inside the core,
facing hostile input, and none is in it; D-29 names refusal as the honest fallback for exactly this
case. A vector image the reader allowed is therefore reported blocked, with its reason, rather than
handed to the engine's own parser.

Every byte that arrives is counted against L-10 and L-13 as it arrives, whatever length was declared,
and a resource that crosses either is refused rather than truncated.

**What it costs:** two paths through the broker instead of one, and metadata in original bytes is passed
to the engine rather than stripped. The latter is acceptable because the body view has no network and no
script, so metadata is inert there.

**Contestable because:** universal transcoding would give one decoder path facing hostile bytes, one
format to test, and metadata stripped by construction. It would also have to decode every format mail
carries, which the memory-safety constraint below does not permit. If the fidelity corpus shows the
engine's decoders are the weak point rather than Sift's, that argument wins.

**The placement question is separate from the transcoding question, and it is the sharper of the two.**
Decoding "in the broker" means decoding in the core, and under [D-2](../architecture/process-model.md) the
core is the single resident process holding every account's sync state, its mutation queue, and credential
material read out of the OS store to be used. The path this decision declined — letting the engine
decode — puts the same hostile bytes in WebKit's own content process: sandboxed, out of process, and
destroyed on teardown under NFR-46.

Read that way the asymmetry in the paragraph above runs opposite to how it reads. The question is not
whether Sift's decoders might turn out better than the engine's. It is that Sift's run **unsandboxed in
the process NFR-19 exists to protect**, while the engine's run in the one component the design is built to
kill and respawn. [D-8](../architecture/overview.md)'s argument for Rust on hostile-input paths applies
here at its strongest, and this is also where mature Rust decoders are least available for the formats
mail actually carries. This was [Q-14](../open-questions.md), and the section below answers it.

### Where the bytes are decoded

**The decode stays in the core, and memory safety is a stated constraint on it rather than a hope.**
Every component that reads image bytes on the broker's path — the structural validation that reads a
container's declared dimensions before [L-11](../limits.md) is checked, the classification decoder, and
the vector rasterizer under [L-12](../limits.md) — MUST be written in a memory-safe language, MUST contain
no unchecked memory access of its own on the path that reads hostile bytes, and MUST NOT call into a codec
written in a memory-unsafe language, **the platform's own image frameworks included**, since those run in
the same process. A dependency that satisfies this does so for its whole decoding path, not for its public
surface.

**A format with no decoder meeting that bar is served and not classified.** Its original bytes still go
to the engine after the same bounded structural validation, and the engine decodes them in its own
sandboxed, disposable content process, exactly as for any image while the transform is off. The dark
transform leaves such an image untransformed, which is the outcome FR-31's asymmetry already prefers when
Sift does not know what an image is. A vector format with no memory-safe rasterizer is refused, which was
already the stated fallback above.

**The narrowing is stated in the interface, not discovered by its absence.** A classification has an
explicit outcome for *not classified because no memory-safe decoder exists for this format*, distinct from
a decode that failed, a decode refused by a bound, a decode that panicked, and a classification that ran.
Each is recorded against
the content hash, so a format is not retried every time it is seen, and each is surfaced with its reason in
the [debug view](../runtime/observability.md). Only a classification that ran is a pure function of the
bytes. Every other outcome is a fact about the build that recorded it, and a build that adds a decoder or
repairs one would otherwise inherit its predecessor's verdict forever. So an outcome other than a
classification is recorded together with the build that reached it, and a different build attempts the
image once more on its next request, with all the same bounds and the same catch boundary, before its own
outcome replaces the old one. The set of classifiable formats is therefore whatever the
build can decode safely, and it is a property a reader can inspect rather than infer.

**A decoder defect is then a degradation, which is what the threat model requires of every other layer.**
Memory safety turns an out-of-bounds read or write into a panic, and something has to catch it. None of
the pipeline's stage boundaries can: the bytes are read while the broker answers the engine's request for
the image, on [D-19](../architecture/overview.md)'s blocking pool under [D-91](../architecture/resource-broker.md),
after the document has rendered, and the structural validation ahead of L-11 runs on every image request
whether or not the transform is on. So the broker's work on one image request is a catch boundary of its
own, the one [D-47](../architecture/overview.md) names outside the pipeline, and it wraps all three
readers above. A panic caught there answers that one request *unavailable*, with a caught panic as its
reason in the [state register](../architecture/state-register.md)'s *resource unavailable* state — never
the bytes, since whatever the abandoned work had validated is discarded with it. It is counted against the
broker's subsystem under [observability](../runtime/observability.md), and it is recorded against the
content hash as the *decode panicked* outcome above, which is never folded into *decode failed* or *not
classified*, since D-47 forbids absorbing a caught panic as an ordinary parse failure. The rest of the
message renders; only that image is missing. Because the outcome is recorded, a later request for the same
content hash does not repeat the work that panicked: where structural validation had completed, the image
is served unclassified and left untransformed, and where validation itself panicked, the request is
answered *unavailable* without the bytes being parsed again. The panic is paid once per image per build,
not once per render, and it never reaches the process NFR-19 protects as memory corruption.
The bounds above remain what stops a decode bomb, because memory safety says nothing about how much memory
or time a correct decoder is persuaded to spend.

**Why this over a separate process.** Decoding in a sandboxed helper would put the bytes back in the
disposable half of the system, and it costs a process that [D-2](../architecture/process-model.md) is
built to avoid, for a feature FR-31 leaves off by default. The engine's content process cannot be borrowed
for it either: script is off there, so it can compute nothing on Sift's behalf, and
[D-50](webview-isolation.md) leaves no channel out of the body view to return an answer on.

**Why this over accepting the placement.** Accepting it would leave the one hostile input without a
backstop as a known and permanent property of the resident process, when the cost of closing it is a
narrower set of images the transform can reason about — a cost paid only by users who switched the
transform on, only on formats nobody has a safe decoder for, and only as an untransformed image.

**What it costs, and why it is still contestable.** Memory safety is a weaker boundary than a sandbox. It
excludes memory corruption; it does not exclude a logic defect that misclassifies, nor resource exhaustion
the bounds fail to anticipate, nor a defect in the language's own runtime or compiler. If the formats mail
carries in practice turn out to be mostly ones without a safe decoder, the transform degrades toward doing
nothing to images, and the separate-process answer — with the D-2 cost it carries — becomes the one to
reopen.

## Prefetch

**If the broker prefetches remote images, that prefetch *is* the tracking event.** Prefetch MUST be gated
on the same allow decision as display, and disabled entirely under a constrained policy tier. See NFR-32
in [network conditions](../runtime/network-conditions.md).
