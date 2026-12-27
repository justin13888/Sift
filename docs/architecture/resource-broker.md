# Resource broker

The one component every byte the body view loads must pass through.

**Owns:** D-91, D-133, D-134, D-135. Its other rules are stated by the documents that own the requirements they
serve, and this page gathers them in one place because they are otherwise spread across five. Where this
page and an owning document appear to disagree, the owner wins — see
[docs/README](../README.md) on one owner per identifier.

## Why it exists as a component rather than a code path

The [body view has no network capability](../rendering/webview-isolation.md) — invariant N-1. Only an
internal scheme is registered; every other scheme is rejected at the engine's policy layer. The
consequence is the structural advantage the whole blocking design rests on: a browser extension must
intercept requests it does not control, whereas **every candidate load in Sift arrives at one place as a
question, before anything is in flight**.

That place is the broker. Blocking is therefore a decision function inside code Sift owns, not an
interception of somebody else's fetch path, which is why per-message decisions can be
[enumerated exactly](../runtime/observability.md) rather than inferred.

The broker sits in the core, below the [shell boundary](shell-boundary.md). Resource loads do **not**
cross that boundary: they arrive from the engine's scheme handler and the broker answers them directly.
No shell is in the path.

## What arrives, and what the broker decides

Every request carries the [capability token](../rendering/webview-isolation.md) of the view that made it
(D-28), which is what scopes it to one message and makes revocation on teardown wholesale.

| Question | Decided by | Owner |
|---|---|---|
| Is this address valid for this view at all? | the per-view capability token; a fabricated or stale address resolves to nothing | [D-28](../rendering/webview-isolation.md) |
| Is this resource allowed? | the filter engine as authority, with compiled engine rules as an independent backstop | [D-10](../rendering/content-blocking.md) |
| Is it first-party? | the synthetic origin, widened to known infrastructure only for attested senders | [D-11, D-37](../rendering/sender-origin.md) |
| Does a heuristic block it regardless of list coverage? | the tracking-pixel and CSS-vector heuristics, each logging its reason | [FR-29](../rendering/content-blocking.md) |
| May it be fetched *now*? | the active network policy tier, and the byte ceiling on a single fetch | [NFR-32, NFR-39](../runtime/network-conditions.md) |
| What bytes are handed over? | original bytes after bounded structural validation; decode only when a classification is needed, and only with a memory-safe decoder — a format without one is served unclassified; vector images rasterized or refused | [D-29](../rendering/content-blocking.md) |

**Disagreement between the authority and the backstop is a bug**, and the
[debug view](../runtime/observability.md) MUST surface it rather than silently taking either answer. That
requirement is what makes the debug view load-bearing rather than a convenience.

## The broker is the enforcement point, and that is a placement decision

Every fetching position in a message reaches the broker, because [the pipeline](../rendering/pipeline.md)
rewrites all of them to the internal scheme at sanitize time — condemned ones included. The blocker's
per-message pass records a verdict for [FR-33](../runtime/observability.md); it does not decide the fetch.

**The decision has to live here rather than in the markup**, because its inputs outlive the document. The
per-sender allowlist under FR-8 changes when the user says "show this sender's images", and the
[network policy tier](../runtime/network-conditions.md) changes when the user walks out of the building.
A verdict baked into a rewritten document at sanitize time could only be revised by re-running the
pipeline, and a per-message decision cache would then need invalidating on both of those events.

**A denied address resolves to a deterministic blocked answer, not to nothing.** The two are different: a
fabricated or stale address resolves to nothing under D-28, and that is a defect being caught, whereas a
denied load is ordinary policy and the reader is entitled to know it happened. Conflating them would make
"this sender is blocked" and "this view has been torn down" the same event.

**The placeholder is inert, and every affordance for acting on it is native reader chrome.** This was
previously written as "a placeholder it can act on", which invited an in-document control — and there is
no channel for one, because [D-50](../rendering/webview-isolation.md) leaves no script and every
navigation is intercepted.

The deeper reason is that the channel should not be built even if it could be. **A clickable control
inside the document is one a sender can counterfeit.** I9 forbids Sift from inventing visible text, and
nothing forbids a sender from authoring a convincing imitation of Sift's own "show images" affordance —
next to which the genuine one would be indistinguishable. The genuine control writes the per-sender
allowlist, which [data model](../storage/data-model.md) calls security state on the grounds that write
access to it is write access to Sift's egress policy. A counterfeit that merely *looks* like it would
train the user to click the one that is not.

So the document shows that something was withheld and shows nothing that responds to a click, and the
reader's own chrome — outside the body view, where the sender cannot draw — carries the count, the reason,
and the two affordances below.

## D-91 — The request path: never block the engine, bound the concurrency, answer everything

**Chosen:** a scheme request is accepted on whatever thread the engine delivers it and **immediately
handed off**; the broker never performs blocking work on that thread. Requests are answered by streaming.
Per-document concurrency is bounded, and requests beyond the bound queue rather than fail. **Every
request receives exactly one of three answers** — the bytes, a deterministic blocked answer, or an
*unavailable* answer — and the third is new. A request in flight when its document's token is revoked is
cancelled and answered *unavailable*.
**Rejected:** doing the work inline on the engine's callback thread; unbounded concurrency; buffering
each resource whole before answering; leaving a failed or timed-out load with no answer.

**Why the thread rule comes first.** Answering a resource can require the blob store, a
[D-42](../storage/encryption.md) page decryption, a [D-29](../rendering/content-blocking.md) decode, and
sometimes a network fetch. Every one of those is blocking work, and [D-19](overview.md) puts blocking
work on a separate pool for exactly this reason. Doing it inline on the engine's own delivery thread
stalls the engine that is trying to lay out the document — the visible symptom is a body that paints in
pieces, blamed on the renderer, caused here.

**Why streaming rather than buffering.** [L-10](../limits.md) permits a 32 MB image and
[L-14](../limits.md) a 2 GB blob, against NFR-9's whole-application budget. Buffering a resource before
answering it makes the peak a function of what a sender chose to attach.
[D-77](../storage/cache-and-blobs.md)'s chunked blob format exists to make this possible, and this is the
consumer it exists for.

**Why concurrency is bounded, and why over-limit requests queue.** A message with several hundred fetching
positions is ordinary in marketing mail, and each one may want the blocking pool. Unbounded, one hostile
message saturates the pool that the store, the queue and search also use — a denial of service on the
whole application, from a message, which is [NFR-19](../rendering/pipeline.md)'s concern arriving through
resource loading rather than through parsing. **Queuing rather than failing** matters because the
alternative is a message whose images load or not depending on how quickly the engine happened to ask.

**The third answer, which this document's own distinction was missing.** The section above separates two
outcomes carefully — *"a fabricated or stale address resolves to nothing under D-28, and that is a defect
being caught, whereas a denied load is ordinary policy"* — and then has nowhere to put a third case that
is neither: the broker tried and could not. A decryption failure under
[D-77](../storage/cache-and-blobs.md), a blob whose file is gone, a fetch that timed out, a request that
hit its bound and was then abandoned.

Left unanswered, those are indistinguishable from the fabricated-address case, which means **a defect and
an ordinary cache miss produce the same silence** — and the document's own argument is that conflating
two outcomes here is what must not happen. *Unavailable* is a distinct answer, it is the
[FR-12](../storage/cache-and-blobs.md) not-cached state seen from inside a document, and it is
recorded for [FR-33](../runtime/observability.md) as its own reason rather than as a block.

**Every load has a deadline.** A resource that has not been answered within it is answered *unavailable*
and the work behind it is cancelled. Without one, a stalled fetch holds a slot in the bounded set forever
and a message renders permanently incomplete with nothing to report — which is the failure mode the
bound was introduced to prevent, arriving from inside.

**Revocation cancels rather than races.** [D-90](../rendering/webview-isolation.md) revokes the token when
navigation away from a document begins, and NFR-46 tears views down routinely, so in-flight requests
against a dead token are the ordinary case rather than the exception. They are cancelled and answered
*unavailable*; the answer is discarded by the engine along with the document it was for. This is the same
generation discipline [D-66](view-protocol.md) applies at the shell boundary, and it is here for the same
reason: the alternative is completing work into a context that has been destroyed.

**A panic answers too.** The work behind an image request reads hostile bytes in the core under
[D-29](../rendering/content-blocking.md#where-the-bytes-are-decoded), and no pipeline stage is on the
stack when it runs, so that work is a [D-47](overview.md) catch boundary of its own. A panic caught there
is answered *unavailable* with a caught panic as its reason, never with bytes the abandoned work had
touched, and the request still receives its one answer.

**Every request has an identity, and it is what makes the debug view possible.**
[FR-33](../runtime/observability.md) requires enumerating *"every candidate URL, its verdict, the matching
rule"*, which is not expressible without a per-request record. That record is per document and is
discarded with it, so it costs nothing at idle — a property NFR-8 requires and a per-view table that
outlived its view would break.

**What it costs:** a queue, a deadline and a cancellation path in the component every byte passes
through, and a third answer that every shell that ships and the debug view must render.

**Contestable because:** the bound is a number nobody has measured, and set too low it serializes image
loading on legitimate mail while set too high it fails to protect the pool it exists for. It also cannot
distinguish a hostile message from an ornate one, so the protection is against resource exhaustion
generally rather than against an adversary specifically.

## What an allowed fetch is held to

The broker decides a fetch and the application layer performs it: the rendering layer may not reach the
network, so the broker defines the fetch it needs and the layer above supplies the transport. The
decision, the slot, the validation and the bounds stay in the broker; only the socket is elsewhere.

**Decided under the lock, performed outside it.** Answering a request grants the fetch — the remote
address and a claim on one of the document's L-29 slots — and nothing more. The connection, the wait
for a slot and the header validation all happen after the grant has left, on a thread that is neither
the engine's nor the one holding the application's state, so a slow image host stalls neither the
document's layout nor the store, the queue or search.

**The tier decides it the way it decides every on-demand fetch.** An allowed image in the message a
person is reading is a fetch that person asked for, so it follows the same rows as
[server-side search](../runtime/network-conditions.md): permitted in Unrestricted, Conservative and
Minimal, and refused while paused, behind a captive portal, and with no path. Paused means what it means
for search: the tier, or the message's own account paused by the user under D-95, which the tier does not
carry. Prefetch is a separate
question with a separate answer — only Unrestricted, under NFR-32 — and the broker holds the two apart
rather than letting a tier that permits the one imply the other. A refusal by the tier is a deterministic
blocked answer, and the reader's withheld count says so.

**Only the address, over TLS, to a sender's host.** A fetch carries no cookie, no referrer, and nothing
naming Sift or its version, because each would let an image host tell one reader from another beyond
what fetching the image already discloses. A cleartext address is fetched over TLS at the same host and
path rather than in the clear, and fails rather than falling back. An address naming credentials, an
address literal, a local name, or a port other than the scheme's own is refused: each reaches something
on the reader's own network rather than a sender's image host, and a message is not permitted to aim the
reader's machine at their printer.

**Only the resource itself.** A redirect names an address none of the checks above has seen, so it is
answered *unavailable* rather than followed — following it would be a fetch the broker never decided.
The same holds for any answer that is not the resource: an error status, or a content coding that was
not asked for.

**What the engine is told the bytes are comes from the bytes.** The broker's
[D-29](../rendering/content-blocking.md) validation identifies the format, and that identification — not
the server's stated type — is what the engine receives, so the engine is never left to sniff past what
the broker validated.

**A load that ends without all its bytes fails rather than finishes.** Bytes already handed over are
discarded by the engine with the failure; a truncated image drawn as though it were whole is a lie told
to the reader.

## D-133 — One fetch is shared by every message that asks for the same address

**Chosen:** the bytes of an allowed fetch are shared with every allowed request for the **exact same
address** that arrives within L-47 of the fetch beginning. They are held in memory only, within L-48, and
reach every request as they arrive. The decision is never shared: each request is decided under its own
document's token, sender and account before it can join anything.
**Rejected:** a fetch per message; a disk cache of remote images; matching addresses after normalising
them; a window that use extends.

**Why.** Two messages from one sender usually carry the same logo, and opening a conversation asked for
it once per message. Every one of those requests tells the image host that this reader is reading, at
that second. One request says it once, and the second message draws sooner.

**The key is the address, untouched.** Two addresses that differ in one byte are two resources until a
server says otherwise, and a message handed bytes it did not name is worse than a second request. A
sender who puts a recipient's identifier in every address therefore gains and loses nothing here.

**Allowed means allowed for this message.** A request reaches the window only by way of its own grant, so
an address fetched for a sender the user allowed is still refused to a message from a sender they did
not, and that message learns nothing of the bytes being held. Withdrawing an allowance needs no purge for
the same reason: what is held can only be reached by asking again, and asking again is refused.

**The window, L-47, counts from the start of the fetch and is never extended.** An image the sender
changes is then seen changed within that long, however often it is drawn. It ends at the next request or
the next fire the [wheel](../runtime/scheduling.md) takes anyway, whichever is first; it has no timer of
its own.

**The budget, L-48, bounds memory rather than what can be fetched.** Where the next bytes do not fit, room
is made in one order: finished fetches nobody is reading, oldest first; then the bytes that every message
reading a fetch has already had, after which nobody new may join it, because its beginning is gone. What
is left is unread by somebody, and the fetch waits for them. An image larger than the budget is therefore
streamed as it was before this decision, and shared with nobody new. An address longer than any image
host accepts is answered *unavailable*, because addresses are held within the same budget.

**It is released whole** at the first [shed tier](../runtime/memory-pressure.md), and when the last window
closes. A fetch still being read finishes for the messages reading it.

**Revocation is per message.** A message torn down is answered *unavailable* at once and leaves. The fetch
goes on while any other message waits on it, whichever of them asked first, and is cancelled when the last
one leaves. Each message keeps its own L-29 slot and its own deadline.

**A failure answers everyone waiting and is not kept**, so the next message to ask makes its own attempt.

**What it costs:** up to L-48 of memory while a window is open and a component with several readers of one
connection, where the slowest reader can hold back the others once the budget is full.

**Contestable because:** both numbers are guesses, and an image host that means to answer two messages
differently at one address will be seen to answer once.

## D-134 — A message's images can wait one random time before they are asked for

**Chosen:** an installation setting, **off by default**, holds a document's allowed fetches for one delay
drawn uniformly between zero and L-49, shared by every fetch that document makes. The broker holds them;
the application's one [timing wheel](../runtime/scheduling.md) ends the hold. D-91's deadline runs from
the release, and the document counts as rendered only once the held fetches are released and answered.
**Rejected:** on by default; a delay for each image; holding the document's text as well; a timer for each
message.

**What it is for, and how little that is.** An image request tells the sender's host when the message was
opened, to the second. With the delay it says a time that is late by an amount nobody can subtract. **It
blurs the open time and hides nothing else**: the request still says that the message was opened, by which
address, and roughly when. Anyone who needs more than that leaves the images blocked.

**One draw for the document, not one for each image.** With independent draws the first request to arrive
is the smallest of many, and a message with many images would have almost no delay at all. One draw also
means the message fills in at once rather than over half a minute.

**The wheel adds to the draw and never shortens it.** The hold ends on the wheel's next fire after the draw,
up to L-31 later, so the images leave within L-49 plus L-31 of being asked for. The same slack means the
moments of release are coarser than the draws are. The broker ends the hold itself at that sum if the
wheel has not, because a fire waits behind whatever work is already under way, and a reader who was told
a longest wait has to be told the truth.

**Being held is not being unavailable.** A held fetch has not begun, so the time it is given to arrive in
has not begun either, and it holds none of the document's L-29 slots. The delay alone never fails an image.

**The hold is not a second decision.** What was allowed when the request came is let go when the delay ends.
Tearing the document down cancels it: the held requests are answered *unavailable*, nothing is sent, and
nothing is left on the wheel.

**[D-52](../mail/mutations.md)'s dwell needs no new rule.** It starts when the body view has loaded the
whole document, and every request it made has been answered by then — a shared one at once, a held one
after its release. So a message whose images are held is marked read later, and one the reader leaves
before they come is not marked read at all.

**The reader's chrome says the images are held, and for how long at most.** Never the document, for the
reason every other affordance is native: a sender could draw the same sentence.

**What it costs:** with the setting on, every message with allowed images takes up to L-49 plus L-31 to
finish loading, and up to L-29 waiting threads for each message on screen.

**Contestable because:** the bound is a guess at what a reader will put up with, and a longer one would
blur more.

## D-135 — Images can go through a proxy the user set, or not at all

**Chosen:** one installation setting, **empty by default**, holds the address of a SOCKS5 or HTTP `CONNECT`
proxy. While it is set, every image fetch goes through that proxy. The proxy looks up the image host's
name, its login lives only in the OS credential store, and a proxy that cannot be used makes the image
*unavailable*. Nothing else Sift does uses it.
**Rejected:** taking the system's proxy settings or discovering one; resolving the name on this machine;
falling back to a direct fetch; one proxy for all of Sift's traffic; a proxy for each account.

**What it is for.** An allowed image tells the sender's host the reader's network address. Behind a proxy
the host sees the proxy's address instead. The proxy in turn learns which image hosts were asked and how
much came back. It does not learn which image, because the connection it carries is encrypted end to end
between Sift and the host. The user chooses whom to tell.

**Only what the user typed is used.** A system setting or a discovered one can be put there by a network
the machine happens to join, which would hand the image hosts of the user's mail to whoever runs it.

**The proxy resolves the name, and Sift does not.** A lookup made here would tell the reader's own resolver
every host the proxy was set to hide. The cost is one check: where Sift connects itself it refuses a name
that leads to a private address, and here it never sees the address. **Whether a name may reach a private
address is then the proxy's to decide**, on the proxy's network. What a message may *name* does not change:
an address literal, a local name and any port but the default are refused before the proxy is asked, even
where the proxy itself is on this machine.

**The proxy's own address is the one destination exempt from the public-address rule.** A proxy is commonly
run on the user's own machine or network, so its address may be a private one. That is safe for the reason
the rule exists at all: it stops a *sender* from choosing where the user's machine connects, and no message
can name the proxy. The address comes from the settings registry, is typed by the user, and is never taken
from a document, a link or a server's answer.

**The setting is read when a fetch leaves, not when it was allowed.** An image can wait out
[D-134](#d-134--a-messages-images-can-wait-one-random-time-before-they-are-asked-for)'s delay or a slot
between the two, and a proxy set meanwhile carries it. A fetch already connected when the setting changes
finishes on the connection it has.

**It never falls back.** A direct fetch made because the proxy is down would show the sender the address the
user set the proxy to hide, at the moment the user is least likely to notice. A setting or a login that
cannot be read stops the fetch in the same way.

**The reader is told why.** An image the proxy did not deliver joins the count of what was not loaded, with
a reason that names the setting. Without it the user sees missing pictures and no cause. An image whose own
host failed is not counted there, because the proxy did its part.

**A login belongs to one address.** It is saved with the address it was entered for and is sent to no other,
so changing the proxy never gives the new one the old one's password. An address that contains a login is
refused, because the address is a setting and settings are not where [credentials](../security/credentials.md)
may be. A login sent to an HTTP or SOCKS5 proxy is not encrypted on its way there, which is a property of
both protocols; it is why a proxy belongs on this machine, on a trusted network or behind a tunnel.

**Mail does not use it.** Synchronization, sign-in and token requests go to hosts that already know who the
user is, so a proxy hides nothing from them and could only fail or observe. The proxy is an argument of the
one call an image fetch makes, not a property of the transport, so no other request can pick it up.

**No shell takes part.** A shell shows the setting and hands over a login once. The core reads both and
makes the fetch ([D-17](shell-boundary.md)).

**One thing goes round it that Sift does not control.** The operating system checks each host's certificate
([D-30](../mail/provider-model.md)), and may ask the certificate's issuer whether it was revoked. That
request is the system's own and does not use this proxy. It tells the issuer which certificate was
checked, never the image or the message.

**What it costs:** another party the images depend on, and a setup a user can get wrong.

**Contestable because:** a user who sets a system-wide proxy may expect Sift to use it, and Sift does not.

## Three rules that are easy to get wrong

**Prefetching is the tracking event.** If the broker fetches a remote image ahead of display, that fetch
*is* the disclosure the blocking exists to prevent. Prefetch MUST be gated on the same allow decision as
display, and disabled entirely under a constrained tier. The same trap applies to link unwrapping:
resolving a click-tracking wrapper by following it is the same mistake in a different position — see
[link handling](../rendering/link-handling.md).

**Bounded means bounded before the decode, not during it.** Dimensions and resource limits are checked
before any decoder is handed bytes, because a decode bomb reaching Sift is a denial of service on the
user's mail under NFR-19. The bounds are L-10 through L-12 in [limits](../limits.md), and a resource that
exceeds one resolves to the same deterministic blocked answer a denied load does. The broker is where the
hostile-input posture of the [pipeline](../rendering/pipeline.md) continues after sanitization, not where
it relaxes.

**Nothing here is a cache exemption.** The in-memory classification cache and
[D-133](#d-133--one-fetch-is-shared-by-every-message-that-asks-for-the-same-address)'s shared fetches are
declared, budgeted, and sheddable like every other — see [memory pressure](../runtime/memory-pressure.md).
What makes an image classified *once ever* is not that cache but the durable record beneath it in the
shared blob index, which the cache reads through to — see
[cache and blobs](../storage/cache-and-blobs.md).

## Egress

The broker is the only component that fetches remote content, and it does so **only** for resources the
user has explicitly allowed. That row of the [egress table](../security/privacy.md) is this component; a
fetch from anywhere else in the core for a message resource is a defect. Where
[D-135](#d-135--images-can-go-through-a-proxy-the-user-set-or-not-at-all)'s proxy is set, the proxy is the
only host the broker's fetches connect to.

## Related

- [Body view isolation](../rendering/webview-isolation.md) — N-1, and why the broker is the only channel
- [Content blocking](../rendering/content-blocking.md) — the decisions the broker applies
- [Sender origin](../rendering/sender-origin.md) — how first-party is determined without a document origin
- [Network conditions](../runtime/network-conditions.md) — when a permitted fetch may actually happen
- [Observability](../runtime/observability.md) — where every decision is enumerated
