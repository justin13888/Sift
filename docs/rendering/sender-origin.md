# Synthetic sender origin

**Owns:** D-11, D-37, FR-28.

## The problem

Filter syntax — third-party matching, domain-scoped rules, hostname-scoped cosmetic filters — assumes a
**document origin**. A web page has one. **An email does not.**

Without a defined origin, third-party matching is meaningless and domain-scoped rules cannot apply. This
must be decided explicitly rather than defaulted into.

## D-11 — Synthesize the origin from authenticated sender identity

**Chosen:** derive a synthetic first-party origin at ingest, in strict priority order.
**Rejected:** using the From header alone; treating everything as same-origin; treating everything as
third-party.

| Priority | Source | Confidence |
|---|---|---|
| 1 | The signing domain of a **passing** cryptographic signature | attested |
| 2 | The envelope sender's domain, if the sender policy check passed | attested by policy |
| 3 | The From header's domain | **unauthenticated — marked low-confidence** |
| 4 | Nothing resolves → origin is **null**, meaning everything is third-party and the strictest rules apply | none |

Priority 2 resolves only where the sender-policy check passed **and aligned** with the From domain.
FR-28 records the policy and alignment outcomes rather than the envelope sender's domain, and alignment is
what establishes that the From domain stands for it; a pass that did not align attests a domain the stored
results cannot name, and so attests nothing.

**Priority 3 is not taken.** Where the stored results attest nothing, the origin is **null**, not the From
domain. Priority 3 widens nothing a user can act on — it cannot carry a durable allowance (see
*Consumption*) and D-37 opens only for an attested origin — so its only effect would be to make a
forgeable domain first-party to the content blocker's third-party rules, which is the direction D-11 exists
to refuse. The table keeps the row because the low-confidence origin is still the right input to a future
consumer that can show it as such; none does yet, and an origin no interface marks low-confidence is one the
user cannot tell from an attested one.

**Why.** Only the first is cryptographically attested, and only an attested origin can safely widen what a
message is allowed to load. Deriving the origin from authentication also produces a genuinely good
property: **authentication results directly harden blocking**. A spoofed sender does not get the sender's
allowances.

Falling to null rather than to a permissive default is the correct failure direction: an unauthenticated
message is treated as maximally hostile.

**FR-28.** Message authentication MUST run at ingest, and its results — signing domain, sender-policy and
alignment outcomes — MUST be stored on the message. See [data model](../storage/data-model.md). They feed
both this origin and the [debug view](../runtime/observability.md).

**Where the envelope cannot carry it.** One provider's verdict costs several envelopes to fetch, so its
envelope fetch does not ask, and the verdict is read **once, at first open**, before the body renders —
the only moment the origin is needed. A read that found no verdict is stored as a record that attests
nothing, so it is not asked again; a read that failed stores nothing, renders under a null origin, and is
asked again at the next open. An envelope that **did not ask** is not one that reported none: a later
refetch of it — a flag change, a search hit — leaves the stored verdict as it is, where an envelope that
asked and found none clears it.

**Amended (#269): wherever the body is fetched, and behind a cached open.** An open answered from the
body cache asks no provider, so a body fetched before its verdict was read would otherwise open under a
null origin, out of reach of the sender's durable allowance. So, on an account that declares the verdict **per
message** — the capability the [provider model](../mail/provider-model.md) names, never a provider — it is
read **wherever a body is fetched without one** — at first open, and by opportunistic prefetch beside the body it keeps — and stored
the same way. Where an open from the cache still finds none, the body renders **at once** under a null
origin rather than waiting, and **one** read of the verdict is queued behind whoever has the account. When
it arrives, the open document is judged by it from then on — a document drawn under null takes the
attested origin, and no attested origin is ever replaced by another — and the reader is told what it
changes: whether the sender can now carry a durable allowance, and whether the verdict permits content
the document withheld. The body is opened again **only in that second case**, because only a new
document can load what the body view was already refused. On an account whose verdict comes with the
envelope, or that has none, nothing is read or queued, and an open from the cache is final.

**Whose verdict is stored.** Sift verifies no signature itself: the account's own server did, on delivery,
and wrote its conclusion into the `Authentication-Results` header (RFC 8601). Anybody can write that header,
so an adapter reports it only where it is the **topmost** one in the message and carries an authserv-id the
adapter knows as the account's server — the receiving server adds its header above everything the message
arrived with, so a sender's copy never sits above it. A server that names nobody is believed only where it
**renames** every header the message arrived with, and then only for the sole header left bearing the name,
carrying no authserv-id. Anything else is no verdict, which is a null origin. Which header each adapter
believes:

| Adapter | Believes | Why |
|---|---|---|
| [Gmail](../mail/providers/gmail.md) | `mx.google.com` | The identifier Google's receiving servers write |
| [JMAP](../mail/providers/jmap.md) | The host the account was added at | A self-hosted server writes its own host name; one configured to write another is believed by nothing, which is the strict direction |
| [Microsoft Graph](../mail/providers/microsoft-graph.md) | The sole `Authentication-Results`, with no authserv-id — read one message at a time, once, at first open | The service writes its verdict without an authserv-id and renames every earlier header to `Authentication-Results-Original`, so the one left is its own; two left means the rename did not happen. The header block it sits in costs several envelopes, so the envelope fetch leaves it behind |

Alignment is strict — the policy-checked envelope domain is the From domain
itself — except that the server's own DMARC pass for the From domain stands for a relaxed alignment where
no signature passed, since relaxed alignment needs the public-suffix list the server has and Sift does not
carry.

## D-37 — Known mail infrastructure is first-party when the origin is attested

**Chosen:** a bundled list of known mail-service infrastructure, updated with the binary. A resource host on that list is
treated as first-party when — and only when — the message's synthetic origin was **attested**, meaning it
resolved at priority 1 or 2 above.
**Rejected:** accepting the breakage; treating a service provider as first-party regardless of attestation.

**Why.** Mail service providers legitimately host images on their own infrastructure, so a sender's images
are frequently third-party under D-11. Strict third-party blocking therefore breaks a substantial amount of
legitimate mail *once the user has already chosen to enable remote content* — and mail that stays broken
after the user said "show me this sender's images" reads as Sift being broken, not as Sift being careful.

Gating on attestation is what keeps this from being a hole. An unauthenticated sender cannot reach the
widening at all, so a spoofed message gains nothing, which preserves the property D-11 exists for:
authentication results directly harden blocking.

**The curator is the Sift project.** The list is written in the tree rather than taken from a third
party, so it is Sift's own copyright and no third party's terms travel with it, under
[D-112](../product/platforms-and-distribution.md#d-112--bundle-only-what-each-channels-licence-can-carry).
Each entry records its justification — the provider's own documentation of the hosts it serves images
from, or observed mail — and none may be taken from a copyleft list, which would bring terms the App Store
build cannot carry into every build.

**What it costs:** a list somebody has to curate, forever, and the coarseness of a flat list — any attested
sender is widened to any listed host, not merely to their own provider. The list is also a fingerprinting
surface in the sense that it encodes which providers Sift knows about, though it is bundled rather than
queried.

**Updating it is not network traffic.** The list ships inside the binary and changes only when the binary
does, through the platform channels, exactly as the filter lists do under
[D-111](content-blocking.md) — so it has no row in the [egress table](../security/privacy.md) and no policy
tier governs it. It inherits NFR-43's rule directly: a stale list is acceptable, an absent one is not. The failure direction is the safe one, since a
list that is behind widens *less* than it should and the cost is a broken image rather than an unintended
load — which is the same asymmetry D-11 chose when it made null the fallback origin.

**One case deserves naming.** Where a provider signs with its own domain rather than the brand's, priority
1 attests to the **provider**, not the sender. The origin is then the provider's domain and this rule is
largely redundant for that message — worth knowing before concluding the list is doing more work than it
is.

**Contestable because:** the tighter design is a map of attested-signer to permitted host, so that one
sender's provider does not widen another sender's allowances. That is the most correct answer and the most
work, and it is a strict refinement of this one — the list becomes a map, and nothing else changes. If the
flat list produces a real widening incident, that is the upgrade path, and the pairing MUST be surfaced in
the [debug view](../runtime/observability.md) either way.

## Consumption

The synthetic origin is consumed by [content blocking](content-blocking.md) for third-party and
domain-scoped rule evaluation, and by the per-sender allowlist that governs remote content in
[the pipeline](pipeline.md). A per-sender allowlist keyed on an *unauthenticated* From domain would be
trivially forgeable, so the allowlist MUST key on the synthetic origin, not on the displayed sender.

That rule has a consequence at priorities 3 and 4 which is easier to meet in the interface than to discover
in the code: **a durable allowance can be keyed only on an attested origin**, so a persistent "always
show images from this sender" cannot exist for a message whose sender was not authenticated — neither for
a null origin, which has nothing to key on at all, nor for an unauthenticated `From` domain, which has
something to key on and it is forgeable. The code read this as "not null" and therefore admitted priority 3,
which is the forgeable case this very paragraph rules out. [The pipeline](pipeline.md) states what is
offered instead, and why offering a one-time allowance is what keeps this from reading as a refusal.
