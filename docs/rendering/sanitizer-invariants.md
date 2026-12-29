# Sanitizer invariants

**Owns:** D-26, D-121, D-149, I1–I10, NFR-40.

The sanitizer is asserted, not assumed. These invariants are testable claims, and they are tested — see
NFR-40 below.

Notation: *S* is the sanitizer, *P* the parser, *W* the serializer.

## The invariants

| ID | Invariant |
|---|---|
| **I1** | **No script.** The output contains no script element, no event-handler attribute, no script-bearing URL scheme in any position, no script embedded via foreign content, and no script-equivalent CSS construct |
| **I2** | **No implicit egress.** Every URL in a *fetching* position — image sources and source sets, poster attributes, CSS url references, font sources, imports — uses the internal scheme. No external-scheme URL survives in any fetching position, **including one a filter rule has already condemned** |
| **I3** | **No frames, plugins, or forms.** No frame, object, embed, applet, form, or form-control element |
| **I4** | **No document control.** No base element, no equivalent-header meta, no link element, no title element |
| **I5** | **Containment.** Structural, because the body renders in its own document; additionally, fixed positioning and viewport-unit escapes are rejected |
| **I6** | **Idempotence.** *S(S(x))* is equivalent to *S(x)* |
| **I7** | **Bounded.** *S* terminates within a time bound and produces bounded output for all inputs. Nesting depth, node count, and attribute count are capped — the caps are L-6 through L-8 and L-53 in [limits](../limits.md), held over the tree as it is built, with L-57 over the work of building it, and exceeding one rejects the message to the raw view rather than truncating it |
| **I8** | **Parse stability.** *P(W(S(x)))* is DOM-isomorphic to *S(x)* |
| **I9** | **No content invention.** *S* introduces no visible text that was not present in *x*. Removal is permitted; addition is not |
| **I10** | **Encoding determinism.** Output is well-formed UTF-8 for any input bytes and any declared charset, including malformed and mutually contradictory declarations |

## D-26 — A spec-conformant tree builder, with Sift's own policy over it

**Chosen:** parse to a full DOM with a spec-conformant HTML5 tree builder, apply a purpose-written
allowlist policy to the tree, and serialize with the matching serializer.
**Rejected:** a streaming HTML rewriter; adopting an existing general-purpose sanitizer crate.

**Why.** I8 sets the bar. Asserting that *P(W(S(x)))* is DOM-isomorphic to *S(x)* is only meaningful if
*P* implements the same parsing algorithm the rendering engine does, because the failure this invariant
exists to catch is precisely the case where Sift's parser and the engine disagree. That rules out anything
short of a conformant tree builder. NFR-40's dual-parser divergence method needs the same property from
the other direction.

A streaming rewriter is faster and bounded in memory, which flatters NFR-41. It was rejected because three
separate consumers need a tree that a streaming pass never materializes: I8's round-trip assertion,
procedural cosmetic filters evaluated against the parsed DOM, and the colour graph the
[dark transform](dark-mode.md) builds.

An existing sanitizer crate brings a tested allowlist, which is genuinely valuable. It was rejected
because the policy Sift needs is not the policy those crates implement — they exist to make user-submitted
markup safe to embed in a page, and have no notion of rewriting **every fetching position** to an internal
scheme (I2), nor any CSS pipeline at all.

**What it costs:** the allowlist is Sift's to author and to maintain — elements, attributes, URL schemes
per position, and CSS properties — and it is the kind of artefact that is only ever as good as its last
review.

**Contestable because:** the tree is materialized for every message, including the large hostile ones I7
exists to bound, and NFR-41 is a shared 30 ms budget that the [full cascade](dark-mode.md) also draws on.
If that budget is missed, this is where the pressure lands first.

## I2 is asserted over the sanitizer's output, which is why the sanitizer rewrites

The rewrite to the internal scheme is the sanitizer's own work, in the same pass that enumerates fetching
positions. It is not a later stage, and [the pipeline](pipeline.md) says so in its stage list: an
invariant asserted over *S(x)* cannot be satisfied by something that happens to *S(x)* afterwards.

Two consequences are easy to get backwards.

**A condemned URL is rewritten too.** Rewriting is not a reward for surviving the blocker; it is how the
document is made incapable of naming an external host at all. Whether the address then yields bytes is
the [resource broker](../architecture/resource-broker.md)'s decision at request time, and it has to be,
because the per-sender allowlist and the network policy tier both change without the message changing.

**Rewritten is not the same as bound.** The address *S* emits is view-independent; the per-view
[capability token](webview-isolation.md) of D-28 is applied at the pipeline's bind stage, once a view
exists. I2 is satisfied at *S*, before any token is minted.

**One later stage writes the document again.** Where the dark transform overrides an inline colour, the
sender's `!important` on it is [taken off](dark-mode.md#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page).
That is done by *P* and *W* over the sanitized document and removes nothing else, and its output is held to the
invariants as *S*'s own is: *S* leaves it exactly as it is, which is I6 and I8, and it has the same visible text,
which is I9.

## I7 is a bound on time, so no check waits for the finished tree

The tokenizer compares each attribute of a tag with every one before it, so a single tag costs time in
proportion to the square of its attribute count, and a tag reaches the tree only once that has been paid.
A message refused by a check on the tree has already stalled the application, and stalls it again each
time it is opened.

So L-8 is also held over **each tag as written**, before the tokenizer reads it:

- **Every attribute written counts**, including a duplicate the tree builder would drop, because a
  duplicate is compared like any other. End tags count, and so does a tag the input ends inside.
- **Only tags count.** Text that looks like a tag inside a comment, a quoted value, a stylesheet or a
  character-data section is not one, and MUST NOT cause a refusal.
- **The parser decides what is a tag.** A second reader that guessed would disagree with the parser
  somewhere, and each disagreement is either a stall that gets through or ordinary mail refused. The check
  follows the parser through the document and takes its state from it. Where the two disagree even so, the
  message goes to the raw view.

This bounds what a tag's attribute count can cost the tokenizer, and nothing else about the tag. It covers
every element, including the ones the policy drops or unwraps. The root and the body are the two elements that
gather attributes from more than one tag, one for each repeat of theirs, so **what they gather is held to L-8
as well**, and the parse stops where it is passed.

**Depth and node count are held while the tree is built**, because the finished tree is too late for them
too. The tree builder walks its open elements for most tags, so a deeply nested tree costs time in
proportion to the square of its depth. It also builds formatting elements left open again in each later
paragraph, so a few kilobytes can build millions of nodes. The parse therefore stops at the first piece of
input that takes the tree past L-6 or L-7, and what follows is never read.

- **Every node counts, whether or not the policy would keep it**: comments, template contents, what is
  inside an element that is dropped with its contents, and a body that a later frame set replaces. They cost
  the parse the same. A message that hides more than L-7 nodes, or nests past L-6, inside one of those is
  refused, although what would have reached the reader is small.
- **Depth is the most the tree reached**, not what it settled at. Closing misnested formatting can bring a
  block nearer the root, and a message past L-6 before that is refused.

**Attributes are also bounded over the whole tree, by L-53.** Each copy of an unclosed formatting element
carries all of its attributes. L-8 allows 256 on each and L-7 allows 250,000 copies, which together is
gigabytes, and one long value is written into the output once per copy. So the attributes of every element
are added up as the tree is built, each copy counted as though it shared nothing.

## D-149 — A parse is refused for the work it makes, counted and never timed

**Chosen:** the steps the parser takes over its own lists are counted as it takes them, the tree builder's
over its lists and the tokenizer's over its table of names, and a parse that takes more than
[L-57](../limits.md) is refused to the raw view. Each pass of
[D-121](#d-121--i8-holds-by-construction-the-sanitizer-passes-its-own-output-until-it-settles) is held to it on
its own.
**Rejected:** a lower L-6 or L-7; a time limit; estimating the tree builder's cost from the tags as written;
bounding only the passes over Sift's own output; a separate limit on how many different names a message
uses; dropping attributes before the parser reads them.

**Why.** L-6 bounds what one search of the open elements costs and nothing bounded how many there are. An end
tag that matches nothing looks at every open element and leaves no node, so only L-1 limited it, and 8 MB of
them took seconds. A formatting tag is also compared, attributes and all, with each formatting element still in
effect: a 6 KB message grew into 235,000 such tags in its own output, and a 4 MB one took a minute.

The two causes multiply, so no limit on either is enough unless it is low enough to refuse mail that people
send: long reply chains are deep, and long newsletters have many nodes. Their product is what costs, so their
product is what is bounded.

- **A step is one look at one entry of a list.** The builder asks the tree about nearly every entry it looks
  at, so the count is taken where the questions arrive and is not an estimate.
- **What it does without asking is added, wherever no other limit bounds it.** Comparing two formatting tags
  is charged by how many attributes they hold, and so is copying one. The builder copies an entry before it
  looks at whether the element can be closed, so an end tag that closes nothing can still copy 256 attributes,
  and 8 MB of those took nearly three seconds. Both weights are measured against an ordinary step. Markers
  that some unclosed elements leave in the formatting list are charged for every search that could step over
  them.
- **Names are charged before the parser reads them.** It keeps each long name it was not built knowing in a
  table, and searches part of that table whenever such a name is written and when its last use ends. A message
  of names that are all different therefore took time in proportion to the square of their number, 7 MB of
  them many seconds, before the tree builder saw a tag. So each long tag or attribute name costs steps for
  every different one written so far, itself included, at a weight measured like the others. Repeats are
  charged, because finding a name costs what adding one does.
- **The charge assumes the worst table.** Names are spread over the table by a function with no secret in it, so
  a sender can choose names that all land in one place, and then 1 MB of them costs what 7 MB did. Counting as
  though every name landed there needs no knowledge of the table, and overcharges ordinary names by far.
- **That refuses a message in two ways.** Past about 11,000 different long names it is refused whatever else it
  holds. With fewer that are used over and over, it is refused once the number of different names multiplied by
  how many times long names are written passes about 62 million. With 400 different names that is about 156,000
  writings: just under 4 MB where every short line of text carries ten of them, and more than L-1 allows where
  each carries one. At 1 MB and ten to a line it takes about 1,500 different names.
- **The second refuses some messages that would have been cheap.** Names that are not chosen to share a place
  cost a small part of what they are charged. Uncharged, 8 MB of the ten-to-a-line message takes about 0.3
  seconds, less than L-57 lets other messages take, yet it is refused at half that size. That is accepted: the
  message can still be read as source, no ordinary mail is known to come near it, and charging only for the
  names that do share a place would tie L-57 to how one version of the parser divides its table.
- **It is not a clock.** A time limit would show one message in full on one day and as source on the next, and
  no test could say which.

A limit on different names alone was rejected because it is their product with how often they are written
that costs, and the two would need the same trade made twice. Dropping attributes first would need a second
reader of tags that agrees with the parser everywhere, and would not cover the names of elements.

**Contestable because:** the bound is on hostile mail and does not reach NFR-41. A parse at L-57 takes about
half a second, and a message can spend it in more than one pass, so the slowest found takes about a second and
a half, where it was a minute. L-57 stands four times above the heaviest ordinary shape measured, and lowering
it trades one for the other. The table of names is also shared by the whole process, so parses that run at the
same time lengthen each other's searches, and each is charged for its own names only. What one can add is
bounded by the same 11,000 names, and is gone when it ends. The added charges also describe how the parser
works today, so taking a new version of it means measuring them again.

**What the limits still admit.** Time in proportion to the size of the message, up to L-1 and L-7: an ordinary
8 MB message takes half a second. [NFR-41](../requirements.md)'s 30 ms is for 200 KB, and the limits do not
make it hold for hostile mail of that size.

## I9 says what its name says

I9 was previously stated as a subset relation over visible text, and it was recorded as needing tightening
because it appeared to conflict with legitimate transformations. **The diagnosis was wrong, and it is worth
recording why.** A subset relation already permits removal, so stripping a tracking pixel's alternative
text never violated it; and the [dark transform](dark-mode.md) adds CSS, not text, so it never violated it
either. The stated conflicts did not exist.

What the invariant is actually for is **invention** — text appearing in the output that no sender wrote.
Stating it that way removes the false conflict, needs no carve-out for the later pipeline stages, and lets
I9 keep constraining all of them rather than shrinking to cover the sanitizer alone.

"Visible text" still needs an operational definition before I9 can be encoded as a test under NFR-40, and
that definition MUST be written against the parsed tree rather than against rendered output, since the
sanitizer has no renderer.

## Legacy word-processor markup is stripped, not transformed

Vendor conditional blocks and namespaced markup emitted by legacy word processors are **removed by the
sanitizer** and never reach the [dark transform](dark-mode.md). This was previously recorded as an
assumption; it is a consequence of the allowlist model rather than a special case:

- Conditional blocks parse as **comments** under the HTML5 algorithm, and comments are not retained.
- Vendor-namespaced elements are foreign content and are not on the element allowlist.
- Vendor-prefixed CSS properties fail the property allowlist in the same pass that enumerates fetching
  positions.

Because it falls out of three independent rules rather than one, it MUST be asserted directly as a
regression vector rather than left as an inference. A future allowlist change could reintroduce it
silently, and the transform's input contract depends on it not being there.

## Growing the allowlist is how I2 regresses

The allowlist is not frozen — new elements and CSS properties appear, and refusing to ever extend it
means rendering falls behind the mail people are actually sent. The rule is therefore about *how* it
grows, and it is normative:

**No addition to the element, attribute, or CSS-property allowlist may land without classifying whether
it introduces a fetching position, and adding an NFR-40 vector for it either way.**

I2 is stated over fetching positions, not over an enumerated element list, so it is silently falsifiable
by exactly one kind of change: allowing something that fetches, in a position nobody thought to rewrite.
Nothing else in this document catches that. The invariant still reads as satisfied, the tests still pass
because no vector exercises the new position, and the body view acquires a load that never reached the
broker.

The CSS half is where this is most likely, because [content blocking](content-blocking.md) already
enumerates fetching positions explicitly — background images, font sources, list-style images, cursors,
border images, masks, reflections — and an enumeration is a list that a new property is added *beside*
rather than *into*. A "harmless" decorative property that happens to accept a URL is the whole failure
mode.

The classification is cheap; noticing that it was needed is the expensive part, which is why the coupling
is written down rather than left to review.

### The stylesheet element, classified

`<style>` was admitted after the implementation was found dropping it under **I4, which does not name
it** — the invariant lists a base element, an equivalent-header meta, a link element and a title element,
and a stylesheet is none of those. The cost of the mistake was not cosmetic:
[D-27](dark-mode.md)'s cascade is selector matching, specificity, media queries and inheritance, and none
of those has any meaning over inline `style` attributes alone. So the largest single commitment in this
pipeline had no input, L-9's bound "across all stylesheets and style attributes" bounded a set that was
always empty, and FR-32 could never fire, because the sender declaration it reads was removed before
anything looked at it.

**It introduces fetching positions**, which is the classification this section requires: `@import`,
`@font-face`, and every URL-accepting property already enumerated in
[content blocking](content-blocking.md). All are refused by name so the reason is specific, and the
vectors are in the sanitizer's own tests.

It also carries a hazard no other allowlist entry does, and the rule that answers it is worth stating
here rather than only beside the code. **A `<style>` element's contents are raw text**: the serializer
writes them out unescaped, because the specification requires it, so a stylesheet containing `</style>`
closes the element on the way back in and everything after it is markup nothing examined. That is the
shape of much of the published mutation-XSS corpus, and it is an I8 failure rather than an I2 one.
Escaping is not available — raw text has no entity syntax. So the stylesheet is **regenerated**: rebuilt
from property-value pairs that each passed the same allowlist a `style` attribute passes, from selector
text refused outright if it contains a `<` at all. Nothing the sender wrote is copied through, so there is
no path by which `</style>` reaches the serializer.

**It is judged as an engine reads it, not as text.** CSS lets a comment stand between any two tokens and
an escape stand inside any name, so a check on the text can be walked past: `/**/@import` does not begin
with an at-sign, and an escaped `url(` does not contain one. The stylesheet and the `style` attribute are
therefore read as tokens, by a tokenizer that implements the CSS specification, for the reason D-26 gives
for the tree builder. Two rules follow:

- **No at-rule keyword reaches the output except the two that open a conditional group**, wherever it
  stands, including where an engine would ignore it. I2 then does not depend on Sift and the engine
  agreeing about where a rule ends. A cascade layer of the sender's goes with the rest, which is what lets
  the dark page keep [one of its own](dark-mode.md#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page)
  that nothing of theirs can join or come before.
- **A value that its own text does not close is dropped.** An open bracket or string would take in whatever
  the rebuild writes after it.

I5's viewport units are every unit measured against the viewport, the small, large and dynamic ones
included. The container-query units are among them, because an engine measures them against the viewport
where there is no container, and no allowed property makes one.

**Its nesting is bounded separately.** Conditional groups nest inside one text node, where I7's cap on tree
depth does not see them, and a stage that descends once per group can exhaust its stack. That ends the
process, so nothing is left to show the raw view NFR-19 requires. The rebuild therefore does not descend: it
reads the sheet in one pass, in time proportional to its length however deep it nests. Groups nested past
[L-52](../limits.md) drop the whole element, as a `<` does, and the removal is recorded. Dropping only the
groups past the bound was rejected because the sender would then choose which rules survive, and refusing
the message was rejected because a message without one of its stylesheets is still readable.

**Any future allowlist entry whose content model is raw text or escapable raw text is held to the same
rule**, and there is one other in the language.

### The page's colours, classified

[D-157](dark-mode.md#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it) admits a `body` that has a
colour, with its `bgcolor`, `text` and `link` and a `style` of nothing but a text and a background colour, and the
`bgcolor` of a table's rows. **None is a fetching position**: HTML reads any text in one as a colour and never as an
address. The `background` attribute beside them is one, and stays refused on every element.

**The `background` shorthand stays a fetching property** and is never written. Its colour is, under the longhand's name,
once the whole value has been read as an engine reads it and that colour has been held to what every value is held
to. So no part of a value that names an image reaches the output, however it is spelled, and a value Sift does not
recognise gives nothing. The vectors are in the corpus beside the others.

**The sanitizer does not judge what the colours look like.** Whether they are kept is decided by comparing its output
with the message as sent, after it and outside it. That reads the sender's own markup a second time, under the parse
limits, and only for the answer: nothing it reads is ever written.

## I8 is the one that will bite

Mutation-based cross-site scripting lives entirely in the serialize-then-reparse round trip: elements whose
content model changes when script is disabled, template contents, namespace confusion between HTML and
foreign content, and entity re-interpretation. **A sanitizer that satisfies I1 through I7 and fails I8 is
exploitable.** Prioritize it accordingly.

## D-121 — I8 holds by construction: the sanitizer passes its own output until it settles

**Chosen:** the sanitizer's output is a fixed point of its own policy pass. After the first pass it passes
the output again, and returns once a pass changes nothing; a document that has not settled within a small
fixed number of passes ([L-35](../limits.md)) is refused to the raw view like any document a bound refuses. A later pass reads
the earlier pass's internal addresses rather than the sender's, so the fetching positions it reports are
mapped back to what the sender wrote, and the removals of every pass are kept.
**Rejected:** enumerating each shape that fails the round trip and patching the policy for it; refusing
every document whose first pass does not round-trip.

**Why.** A single pass does not reach I8 on its own, and cannot be made to by listing cases. The tree
builder produces trees that no markup reparses into — foster parenting nests an anchor inside an anchor,
the adoption agency nests a heading inside a heading — and the policy's own unwrapping moves children into
parents they were never parsed beside. Each such tree serializes to bytes the engine builds a different
document from. Method 4's fuzzing found these faster than they could be classified; the round trip itself
is the only complete statement of which trees are stable, so the sanitizer asks it. Refusing on the first
unstable pass instead was rejected because misnested markup is ordinary in marketing mail, and the second
pass settles every case found so far — refusal would send legitimate mail to the raw view for a
difference the reader cannot see.

**What it costs.** Every accepted document is parsed, walked and serialized at least twice, so the
sanitize share of NFR-41's budget roughly doubles; a document that never settles costs the full number of
passes before it is refused. The pass count is a hypothesis in the same sense as every number here: one
re-pass has sufficed for every finding, and the margin above it is for constructions nobody has found.
A document that is not in the colours it was sent in, or does not settle with its page's colours kept, is begun again
without them ([D-157](dark-mode.md#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it)), and the
count with it. That is two passes more for most, and up to twice the count for one that does not settle.
Specific shapes the fuzzing finds are still fixed in the policy where the fix is local (an anchor inside a
kept anchor is unwrapped), because a document that settles in one pass costs less than one that needs two.

## What each invariant is backed by

Defence in depth changes how much each invariant must be sweated, and stating that explicitly tells a
reviewer where to spend attention.

| Invariant | Independent backstop |
|---|---|
| I1 | JavaScript disabled at the engine level — NFR-20, in the engine-wide sense [D-50](webview-isolation.md) settles. The narrower per-page setting would leave this backstop sharing a failure mode with the thing it backs up |
| I2 | The body view has no network capability — invariant N-1 |
| I5 | The body renders in its own document with its own data store — NFR-25 |

An I1 regression is therefore a defence-in-depth degradation, not an incident. I6 through I10 have **no
backstop** and are the ones that carry real risk alone.

See [webview isolation](webview-isolation.md) for the backstops themselves.

## NFR-40 — Verification

I1 through I10 MUST hold for every input, verified in CI by five complementary methods:

1. **Property tests with a grammar-based generator.** Nested elements, attribute soup, entity sequences,
   comments, character-data sections, foreign-content transitions, encoded-word headers, mixed charsets.
   Random-byte generation is supplementary only — it rarely reaches interesting states.
2. **Differential testing against the real engine.** *The highest-value test in the suite.* Load *S(x)*
   into an actual body view whose scheme handler records **every** attempted load and whose bridge records
   **any** execution; assert zero unexpected loads and zero execution. This catches "the sanitizer
   believes it is safe, the engine disagrees", which is the entire mutation-XSS class.
3. **Dual-parser divergence.** Parse *S(x)* with the Rust parser and with the engine; any structural
   divergence is a candidate I8 failure. Run continuously over the whole
   [fidelity corpus](../product/reference-environment.md).
4. **Fuzzing** of the MIME parser and the sanitizer, seeded with the real-world corpus. Per input, the
   sanitizer either refuses under a size bound or produces output whose reparsed tree holds nothing an
   invariant forbids. Parse stability is the sanitizer's own return condition under D-121, so the fuzzer
   asserts it by treating a refusal under [L-35](../limits.md) — an output that would not settle — as a
   finding rather than a raw-view outcome; the parser either rejects to the raw view or returns a
   structure within its bounds and inside the bytes it was given; neither panics. It runs as a bounded,
   reproducible leg on every change and unbounded in the continuous tier
   ([D-120](../build/verification.md#d-120--fuzzing-runs-reproducibly-per-change-and-unbounded-in-the-continuous-tier)).
   A finding is minimized, fixed, and admitted as a fixed regression vector under method 5 or as a
   test beside the parser, so the ordinary suite holds it rather than the fuzzer finding it again.
5. **Fixed regression vectors** — every published mutation-XSS payload as a permanent test case. Each
   is recorded with its source and its expected outcome, and is never removed or renumbered once admitted
   ([D-115](../product/reference-environment.md#d-115--the-fidelity-corpus-admits-nothing-without-a-recorded-provenance)).
   A vector is judged against the tree the engine's parsing algorithm builds from the output, never by
   searching the output's bytes: a correctly neutralized payload often still contains its handler and
   its script as escaped characters in an attribute value, which the engine renders rather than runs.

The fidelity corpus is held to all ten invariants in its own right, not only to I8: every message in it
is accepted rather than rejected by a bound, and loses no visible text, alternative text, heading level,
table or list structure, direction or language to sanitization — NFR-50's survival requirement, verified
here rather than in manual spot checks. That includes direction and language declared only on the document
root or the body: the tree builder's scaffolding is unwrapped, but the direction and language in effect at
the body — the body's own declaration where it makes one, the root's otherwise — are carried onto a
container the sanitizer places around the body's content. The page's colours are the one other thing the
scaffolding says that survives, on a `body` that is kept for them and that this container is then inside
([D-157](dark-mode.md#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it)).

Methods 2 and 3 share code with the [per-message debug view](../runtime/observability.md). Build it once,
use it twice.

## Where review attention belongs

I6 through I10 have no independent backstop, and of those I8 carries the most risk alone. I9's
reformulation above removes an ambiguity but does not add a backstop — it still rests entirely on the
sanitizer being correct.
