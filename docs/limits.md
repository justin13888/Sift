# Limits

Every numeric bound Sift enforces at runtime, in one place.

**Owns:** L-1 through L-52.

**"Enforces at runtime" is the boundary, and it is narrower than the old wording.** This page previously
claimed every numeric bound in the project, which reached two populations it does not own and should not.
A **performance or resource target** — 400 ms, 90 MB, 5% over 14 days — belongs to its requirement in
[requirements](requirements.md), because exceeding it is a regression rather than a rule being applied. A
**gate threshold** — the perceptual-diff bound, the soak slope — belongs to
[verification](build/verification.md) under [D-64](build/verification.md), because CI enforces it and
Sift does not. What is here is the third kind: a number Sift itself checks, where crossing it changes
what the running application does.

## Why these are a register rather than constants

Three separate consumers must assert the *same* number, and
[sanitizer invariants](rendering/sanitizer-invariants.md) already says two of them share code: the
sanitizer itself, NFR-40's property generator — which has to generate inputs *at* the boundary to be
worth running — and FR-33 item 9's live per-message invariant check. A bound scattered across those three
is a bound that drifts, and **a property test cannot assert a limit it has to guess**.

I7 states that "nesting depth, node count, and attribute count are capped" and names no cap. The
[resource broker](architecture/resource-broker.md) requires that "dimensions and resource limits are
checked before any decoder is handed bytes" and names no limit. NFR-39 requires a byte ceiling on a single
fetch and gives no default. This page is where those become falsifiable.

**Every number here is a hypothesis** to be validated against the
[reference environment](product/reference-environment.md), on the same footing as every other figure in
this documentation set. They are chosen to be far above what legitimate mail uses and far below what
exhausts the machine, and the gap between those two is wide enough that precision is not the point.

## Exceeding a limit rejects; it does not truncate

**A message that exceeds any parse limit in the table below MUST degrade to the raw source view under
FR-9, and MUST NOT be rendered partially.** A resource that exceeds a resource limit MUST resolve to the
deterministic blocked answer the [resource broker](architecture/resource-broker.md) already defines, and
MUST NOT be handed over partially decoded.

The alternative — truncate and render what fits — is the tempting one and it is wrong twice. It shows the
user a partial message with nothing saying so, which is the class of dishonesty FR-12 rejects when it
insists "not cached" and "not available" stay distinct. And it hands the sanitizer's output contract to
the attacker: a document truncated mid-tree is a document whose structure the sender chose by choosing
where the cap fell, which is a parse-differential primitive of exactly the kind I8 exists to close.

Rejection also costs less than it appears. NFR-19 already requires parse failure to degrade to the raw
view, so the path exists, is tested, and is the one a user already meets on malformed mail.

**One exception, and it is not a message.** The snippet (L-16) is a summary Sift derives for the list, not
content it renders, so it is bounded by truncation rather than rejection. That is consistent with I9,
which permits removal and forbids invention.

## Parse limits

Asserted by the [pipeline](rendering/pipeline.md)'s stages 1 through 3 and by
[sanitizer invariants](rendering/sanitizer-invariants.md).

| ID | Bounds | Value | Notes |
|---|---|---|---|
| **L-1** | Bytes of a single body part decoded into the sanitizer | 8 MB | The part selected at stage 2, after transfer decoding. Larger parts exist and are almost never legitimate HTML |
| **L-2** | MIME parts per message | 1024 | Counted across the whole tree, not per level |
| **L-3** | MIME nesting depth | 32 | A `multipart` inside a `message/rfc822` inside a `multipart` is ordinary; thirty-two levels is an attack |
| **L-4** | Bytes of the header block | 256 KB | Applies before any header is decoded, so an encoded-word bomb is bounded before NFR-28's decoding runs |
| **L-5** | Header fields per message | 1024 | |
| **L-6** | DOM tree depth after parsing | 512 | The HTML5 tree builder's own recovery already collapses much deeper nesting; this bounds what survives it |
| **L-7** | DOM nodes per document | 250,000 | This is the cap NFR-41's 30 ms budget is actually a function of, and the one most likely to move once measured |
| **L-8** | Attributes per element | 256 | Also held over each tag as the sender wrote it, end tags and duplicate attributes included, before the tag is tokenized: the tokenizer compares every attribute of a tag with the ones before it, so [a count taken afterwards](rendering/sanitizer-invariants.md#i7-is-a-bound-on-time-so-one-check-runs-before-the-parse) comes too late to bound the time |
| **L-9** | CSS declarations resolved across all stylesheets and style attributes | 100,000 | The bound on [D-27](rendering/dark-mode.md)'s cascade, which is the pass most likely to miss NFR-41 |
| **L-35** | Policy passes the sanitizer makes before refusing a document whose output will not settle | 4 | The bound [D-121](rendering/sanitizer-invariants.md) requires and does not number: the first pass and the ones over its own reparsed output. One re-pass has settled every instability the fuzzing has found; the margin is for constructions nobody has found. Each pass is a full parse, walk and serialization, so a document that never settles costs this many before it is refused |

## Resource limits

Asserted by the [resource broker](architecture/resource-broker.md), before a decoder is handed bytes.

| ID | Bounds | Value | Notes |
|---|---|---|---|
| **L-10** | Encoded bytes of a single image accepted for rendering | 32 MB | Checked against the declared length and enforced against the transferred length, since a sender controls both |
| **L-11** | Pixels of an image decoded for classification | 40 megapixels | [D-29](rendering/content-blocking.md) decodes only for the dark transform's classifier. This is the decode-bomb bound, and it is checked against the *declared* dimensions in the container before any decoder runs |
| **L-12** | Rasterized output of a vector image | the same 40 megapixels | A vector image declares no pixel dimensions of its own, so the bound is on what it is rasterized into. D-29 refuses what cannot be rasterized inside it |
| **L-13** | Bytes of a single fetch without explicit confirmation | 25 MB | The default NFR-39 in [network conditions](runtime/network-conditions.md) requires and does not supply. User-configurable, like the cache budget |

## Concurrency and connection limits

| ID | Bounds | Value | Notes |
|---|---|---|---|
| **L-23** | Concurrent provider connections per installation | 16 | The budget [scheduling](runtime/scheduling.md) names and does not number. It is that document's own arithmetic — five accounts watching three folders each — plus one for on-demand work, and it is what decides how many folders may be watched at all when a provider cannot watch several over one connection |
| **L-26** | Envelopes fetched per backfill page | 500 | The page size [D-53](mail/sync-engine.md)'s resumable backfill requires and does not state. It is the granularity a resume rewinds to, so it trades round trips against work repeated after an interruption |
| **L-29** | Concurrent resource loads per rendered document | 8 | The bound [D-91](architecture/resource-broker.md) requires so that one message with several hundred fetching positions cannot saturate the pool the store, the queue and search share. Requests beyond it queue rather than fail |
| **L-37** | Consecutive transport failures, while the network path is up, before an account is *server unreachable* | 2 | The count [D-49](runtime/failure-model.md)'s per-account *server unreachable* is set after. A transport failure is a name that did not resolve, no address that answered, a connection refused or timed out, one that could not be secured — a certificate the platform does not trust included — or one closed before the server answered; any exchange the server answers resets the count and clears the condition, and a failure while the path is down is not counted. Two, so one dropped poll is not a condition and a server only a VPN reaches is shown within two polls of L-30 — about two minutes. A hypothesis, like every number here: a server that routinely drops one poll in two would flap, and the count moves if that is what the reference environment shows |
| **L-32** | Messages one account's server-side search returns per query | 50 | The result bound FR-21 in [search](storage/search.md) needs and did not state. Each server hit the store does not hold costs one envelope fetch and one ingested row, so this bounds the bytes and the rows a single search can add; bodies are never fetched for it. Large enough to fill a screen of results after the merge; small enough that a one-word query on a large mailbox is one short request rather than a backfill. A search that reaches the bound says the server may hold more, rather than implying it was exhaustive |
| **L-43** | Matches a smart folder's count reads before it says there are more | 99 | The bound [FR-44](storage/search.md)'s count needs and [D-130](storage/search.md) leaves to this page. A count is a local search, run for every saved search on the refresh that already redraws the folders' unread counts, so this bounds what that refresh costs however large a match set grows. Past it the sidebar says *more than 99* rather than a number, which is the same honesty L-32 asks of a search that reached its bound. Two digits, because a count is read at a glance beside a name and the difference between a hundred and a thousand matches is not something a person acts on from the sidebar. A hypothesis, like every number here: it rises if the reference environment shows a refresh over a person's saved searches well inside a frame at a larger bound, and falls if the refresh is visible |
| **L-38** | Bodies opportunistic prefetch fetches after one sync of one account | 25 | The bound [D-73](storage/cache-and-blobs.md)'s prefetch carries: the newest unread inbox messages received within L-39 whose bodies are not already cached, fetched only in the Unrestricted tier ([NFR-32](runtime/network-conditions.md)), and only while the body cache is under its eviction mark and the memory governor holds no shed tier. Small, so a prefetch is a handful of round trips that ends well inside one poll of L-30, and what it adds to the cache is a sliver of NFR-14's budget rather than a fill. What is beyond it is not queued: the next sync's prefetch reaches it if it is still unread, uncached and inside L-39. **Amended (#287):** this bounds one run and not what the runs reach together, so on its own it walked an unread backlog of any size 25 bodies a poll until the cache or the governor stopped it; L-39 is the bound on that. A hypothesis, like every number here: it moves if the reference environment shows a morning's unread mail routinely exceeds it, or that 25 bodies cost a metered-but-misreported link more than a poll should |

## Storage and display limits

| ID | Bounds | Value | Notes |
|---|---|---|---|
| **L-14** | Bytes of a single blob | 2 GB | Above the cache budget's own default, so in practice NFR-14 binds first; this exists so that a single attachment cannot be the thing that makes the budget unenforceable |
| **L-15** | Characters in a tag name | 256 | The "length and charset limits" the tag capability row in [provider model](mail/provider-model.md) refers to and does not state. The charset is Unicode scalar values excluding control characters, normalized under NFR-54 like every other attacker-controlled string |
| **L-20** | Default envelope and index budget | 1 GB | The value NFR-52 in [cache and blobs](storage/cache-and-blobs.md) calls user-configurable and does not supply, and which [D-53](mail/sync-engine.md) makes the *sole* bound on first sync. At roughly two kilobytes per message including its index entry it lands near the 500,000 messages [NFR-5](storage/search.md) is measured over, so the benchmark and the shipped default describe the same product rather than two. **A configured budget under an eighth of this is refused** (#290): eviction runs down to whatever is configured and an evicted message returns only through [FR-21](storage/search.md)'s server search, so a mistaken small value — a zero, or megabytes typed as bytes — would empty an account's local history at its next sync. An eighth still holds tens of thousands of messages; a value stored under it anyway is read as it |
| **L-25** | Characters in a header-derived display value | 998 | The length bound NFR-54 in [presentation layer](architecture/presentation-layer.md) requires and does not state, over display names, subjects, folder and tag names and attachment names. Chosen as the internet message format's own line bound, which is far above any legitimate value and far below a denial of service against native chrome. Truncation is at a grapheme boundary and follows normalization, per [D-100](architecture/presentation-layer.md) |
| **L-16** | Characters in a snippet | 280 | Truncated rather than rejected, per the exception above. Bounds the envelope, which NFR-52 in [cache and blobs](storage/cache-and-blobs.md) budgets and which is retained far longer than any body |
| **L-33** | Bytes of the local diagnostic log, across both of its segments | 4 MB | The byte budget [NFR-55](product/platform-baseline.md) requires and does not supply. The log is two segments, each bounded at half; appending past that closes the current segment and discards the previous one, so eviction is oldest-first and the files on disk never exceed the budget. Lines carry only subsystems, local identifiers, classes, counts and timings, a few dozen bytes each, so this holds tens of thousands of events — days of ordinary running, which is the window a bug report is filed in. Counted on disk and shown in the runtime panel; the log's memory is the Logging row of the attribution partition, not this |
| **L-36** | Bytes of a message's raw source fetched for FR-9's raw view | 8 MB | The bound [D-126](mail/sync-engine.md)'s one whole-message fetch carries. Checked against the size the store already holds before anything is asked for, where the provider stated one, and against the transferred length after, since a sender controls both. **A source past it is refused, not truncated**: a source cut short is one whose end the sender chose, shown as though it were the message. The same figure as L-1, the most text Sift hands any single view; the plain-text view, the structure and each attachment stay reachable for a message past it |
| **L-45** | Bytes of a message's calendar part read for FR-45's invitation summary | 1 MB | The bound [D-131](rendering/pipeline.md)'s one extra part fetch carries. Checked against the size the structure states before the part is asked for, and against the transferred length after, since a sender controls both. **A part past it gives no summary**: the message renders as it would without one, and the part stays in the attachment list. An invitation is a few kilobytes; what makes one large is a formatted description or a file embedded in it, neither of which the summary shows. A hypothesis, like every number here |
| **L-50** | Bytes of one unsubscribe header read for FR-42 | 4 KB | The length bound [D-138](rendering/link-handling.md) needs on text a sender writes. **A header past it is not read at all**, rather than cut: a list of addresses cut short can end inside one, and an address missing its end is a different address. The message then offers what its body links to, as one with no header does. Real headers carry one or two addresses of a few hundred bytes. A hypothesis, like every number here |
| **L-51** | Entries read from a message's unsubscribe headers together | 8 | The count bound [D-138](rendering/link-handling.md) needs beside L-50. Counted across every such header the message carries, so repeating the header buys nothing; entries past it are not considered. A message lists one or two. A hypothesis, like every number here |
| **L-52** | Conditional groups, `@media` and `@supports` together, nested inside one another in a stylesheet | 8 | The nesting L-6 does not see, because [a stylesheet is one text node](rendering/sanitizer-invariants.md#the-stylesheet-element-classified). **A style element past it is dropped whole**, and the message renders without it: cutting the sheet at the bound would let the sender choose which rules survive. Mail nests one group, sometimes two. It is also the depth [D-27](rendering/dark-mode.md)'s cascade follows groups to, so the cascade never skips a rule the engine applies; the two move together. A hypothesis, like every number here |
| **L-42** | Bytes of page cache one account's databases hold in memory | 4 MB | The byte budget [NFR-5](storage/search.md) requires of the index's memory and does not supply, and the cache [memory pressure](runtime/memory-pressure.md)'s L2 releases as *database memory* and the *search index cache*. Store and journal together, the full-text index's pages included, three quarters to the store because a keystroke's pages are the store's. Near what the database engine holds by default, so search keeps the warm cache it was measured with, and stated so that five accounts cost five times a known figure rather than an engine default nobody chose. Reported live through the cache registry; released at L2 and L3, after which it refills from the file on demand and never past this. A hypothesis, like every number here: it rises if the reference environment shows NFR-5's warm keystroke missing the cache at 500,000 messages, and falls if the idle footprint shows it held and unused |
| **L-48** | Bytes held for remote fetches that allowed requests share | 8 MB | The byte budget [D-133](architecture/resource-broker.md)'s window declares. Whole allocated blocks and the addresses are counted rather than bytes received, so many small images cannot cost more than it says. A bound on memory and not on an image: one larger than this is streamed and shared with nobody new. Released at every shed tier and when the last window closes. A hypothesis, like every number here: it rises if ordinary conversations refetch their images inside L-47, and falls if the reading peak cannot afford it |
| **L-44** | Index entries one step of a full-text index rebuild re-reads | 200 | The step size [D-81](storage/search.md)'s rebuild runs in (#339). Each step is one transaction and one hold of the application, so this bounds how long a shell action waits behind a rebuild, rather than the account's whole text. Entries are read from the live index's stored text into a second one, so a step's cost is the tokenizer's over at most this many entries, a body included. Small enough that a step stays well inside a frame's worth of waiting on the reference rig, large enough that per-step overhead stays a small share of the rebuild. A hypothesis, like every number here: it falls if the reference environment shows a step with full bodies long enough for a shell action to be seen waiting, and rises if the rebuild's total time is dominated by per-step overhead |

## Time limits

Durations Sift enforces. They are bounds on behaviour, not performance targets — a target belongs to its
requirement in [requirements](requirements.md), and appears here only if exceeding it changes what Sift
does rather than how fast it does it.

| ID | Bounds | Value | Notes |
|---|---|---|---|
| **L-17** | Age at which a queued intent stops being retried | 7 days | [D-85](mail/mutations.md) expires on elapsed time rather than attempts, because an intent that failed twice in a week offline and one that failed two hundred times in a minute are not the same situation. Long enough to cover an ordinary offline stretch; short enough that the conflict pile-up FR-16 must adjudicate stays adjudicable |

| **L-18** | Time with no reader visible before the body view is torn down | 30 seconds | The period NFR-46 in [webview isolation](rendering/webview-isolation.md) calls configured and does not supply. Long enough to survive switching folders and returning; short enough that the largest single allocation in the running application does not persist through an interruption. [D-90](rendering/webview-isolation.md) defines what counts as visible |

| **L-21** | Reader dwell before a message is marked read | 2 seconds | The value [D-52](mail/mutations.md) calls "a short configurable dwell" and does not supply, in the decision that argues this number sets the queue write rate, the flush wakeup rate against NFR-11 and the data-cap burn. Longer than arrow-key traversal and shorter than reading, which is the only property it has to have. Counted from the moment the whole document finished loading, and only while the reader's window is focused. Armed on the wheel, so the mark lands up to L-31 after it and never before. May be set to off |
| **L-22** | Duration of FR-15's timed undo window | 10 seconds | Stated in [mutations](mail/mutations.md) since FR-15 was written and never registered here, which is the drift this page exists to prevent. [D-86](mail/mutations.md) explains why the window withholds nothing, so this bounds an affordance rather than a network delay |
| **L-24** | Cap on reconnection and retry backoff | 15 minutes, with ±25% jitter | The cap and jitter [scheduling](runtime/scheduling.md) requires and does not supply, and the number NFR-38's "no retry storm on wake" rests on. The cap matches the longest aligned poll interval, so a backed-off account rejoins an existing wheel fire rather than adding one. An account's poll reaches it by [D-137](runtime/scheduling.md)'s curve, which starts at L-30 and is rounded to whole L-30 instants |
| **L-27** | Interval at which an IMAP idle watch is re-issued | 29 minutes | Stated loosely as "roughly every 29 minutes" in [IMAP](mail/providers/imap.md). It is a bound rather than a preference: it sits below the protocol's own 30-minute expectation and below common network-address-translation timeouts, and exceeding it drops a watch silently |
| **L-28** | Interval between reattempts while a captive portal the platform reports is present | 60 seconds | Never in force on macOS, which reports none. The cadence in [network conditions](runtime/network-conditions.md)'s offline-portal tier. Under [D-96](runtime/network-conditions.md) it is a bounded reattempt of the account's own next operation rather than a probe to a detection host. The L-30 poll is that reattempt, and [D-137](runtime/scheduling.md)'s wait does not lengthen it |
| **L-30** | Aligned interval at which an idle account polls for new mail | 60 seconds | The cadence [scheduling](runtime/scheduling.md) requires and does not number. Aligned to the wall clock rather than to its own arming, so two accounts land on one instant without coordinating — which is how they share a wakeup instead of taking two. [D-94](runtime/scheduling.md) makes NFR-11's budget two wakeups per minute for the whole application, so a minute is the largest interval leaving room for a flush in the same minute and the smallest that does not spend the budget on polling alone. A floor on freshness rather than the only way mail arrives: push is preferred where a provider offers it |
| **L-46** | Aligned interval at which an account polls in the Minimal tier | 15 minutes | The *longest poll interval* [D-132](runtime/network-conditions.md) gives Minimal. Four polls an hour, which leaves NFR-31's 10 KB for them to share and stays under NFR-37's six radio wakes; L-24's cap is the same figure for the same reason. A whole multiple of L-30, so a poll joins a fire the flush already takes and costs no wakeup. It is what L-37's two failures are counted in while Minimal lasts, so an unreachable server is said to be one within about half an hour there rather than two minutes. A hypothesis, like every number here: it lengthens if the reference environment shows four quiet polls over 10 KB |
| **L-47** | How long after it began a remote fetch may be shared with another request | 5 minutes | The window [D-133](architecture/resource-broker.md) needs. Long enough to cover reading one conversation, or several messages from one sender in a row; short enough that an image a sender changes is seen changed, and that the bytes do not outlive the reading they were for. Counted from the start of the fetch and never extended by use. A hypothesis, like every number here |
| **L-49** | The longest delay drawn before a message's allowed images are asked for | 30 seconds | The upper end of [D-134](architecture/resource-broker.md)'s uniform draw, where its setting is on. It only blurs when the message was opened, and L-31 adds to it because the wheel ends the delay, so an image leaves up to 35 seconds after the body view asked for it. Long enough that the open time is not the request time, short enough that the images still come while the message is being read. A hypothesis, like every number here |
| **L-31** | The scheduler's coalescing window | 5 seconds | Deadlines inside one window fire together, so this *is* [D-25](runtime/scheduling.md)'s "this may fire late, batch it" hint expressed as structure, and it is what the platform timer is given as its leeway. Larger means fewer wakeups and later work |
| **L-19** | Time the pressure signal must stay clear before a shed tier is released | 60 seconds | The hysteresis [D-93](runtime/memory-pressure.md) requires. Without it a system oscillating around the threshold reparses the 40 MB filter engine on every crossing. One value serves every tier, which that decision records as its weakest point |
| **L-34** | Age beyond which a line of the local diagnostic log is deleted | 7 days | The retention period [NFR-55](product/platform-baseline.md) requires be stated. A segment is closed once its first line is half the period old and deleted once its last line is, which together keep no line longer than the period; both are checked whenever the log is opened or written. Long enough to cover the days between a failure and the report about it, and short enough that the log does not become a long record of when the machine was in use |
| **L-39** | Age beyond which a message is no longer a candidate for opportunistic prefetch | 7 days | The window [D-73](storage/cache-and-blobs.md)'s prefetch reaches, counted from a message's received time back from now. L-38 bounds one run; this bounds the set every run draws from, so once the unread, uncached inbox mail inside it is cached a run finds nothing and does not begin. Without it a large unread backlog was fetched L-38 bodies per poll, indefinitely, until the cache budget or the memory governor stopped it (#287). A week, so a morning's or a weekend's mail is ready before the signal goes; mail left unread longer than that is fetched when somebody opens it, as any uncached body is. A hypothesis, like every number here: it moves if the reference environment shows people routinely open unread mail older than a week while offline, or that a week of unread mail routinely exceeds the cache's low-water mark |
| **L-40** | Longest a provider's change stream is held waiting for a change | 29 minutes | The hold the [JMAP](mail/providers/jmap.md) event stream is asked for under, and the only thing that ends a stream with nothing to say. The stream is asked for with no keep-alive, because a ping is a socket wake and [NFR-11](runtime/scheduling.md) counts it; so a connection the network dropped silently is noticed only when the hold runs out, and running out is one uncoalesced wake per watched account. L-27's half hour, for L-27's reasons. The L-30 poll carries on beside a held stream, so a stream lost early costs latency and never mail. A hypothesis, like every number here: it shortens if the reference environment shows streams routinely dropped well inside it, where the latency push exists for is lost for most of the hold |
| **L-41** | Least time between two re-checks of one account's messages held in no location | 1 day | The cadence of [D-129](storage/data-model.md)'s re-check, which asks the provider again for every message held in no location — a server-search hit in no folder the account enumerates — and deletes what it no longer answers for. Counted per account from the last pass in this process, and checked only after a sync whose walk succeeded, so the pass rides the L-30 poll and arms nothing of its own; the first sync after a launch runs it. A day, so a message deleted on the server leaves local search within one, for one envelope request per fetch batch per account per day. A hypothesis, like every number here: it shortens if people routinely see search hits for mail they deleted elsewhere that day, and lengthens if the reference environment shows the requests are a measurable share of an idle account's traffic |

## Changing a limit

**A limit MUST NOT be raised to accommodate a single message.** The corpus decides: if the
[fidelity corpus](product/reference-environment.md) contains legitimate mail that a bound rejects, the
bound is wrong and moves with a note saying which message moved it. If it does not, the message is the
adversary this design is for, and rejection is the correct outcome rather than a bug report.

**A new limit arrives here, not beside the code that enforces it.** This is the same rule
[sanitizer invariants](rendering/sanitizer-invariants.md) applies to the allowlist — an addition that
lands anywhere else is invisible to the two other consumers that must assert it, and the failure is
silent in both.
