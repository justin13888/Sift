# Gmail

**Owns:** D-7.

Capability notes for the Gmail adapter. The abstraction it implements is in
[provider model](../provider-model.md).

## Declared capabilities

| Capability | Value |
|---|---|
| Location cardinality | one or more — system labels are locations except where another axis claims them, see [D-12](../provider-model.md) |
| Tag support | read-write — user labels |
| Archive semantics | remove from inbox |
| Trash semantics | move to trash |
| Permanent delete | **not supported** — see the scope section below |
| Thread operations | native |
| Junk reporting | native report — the spam system label, both directions |
| Delta mechanism | monotonic history cursor |
| Push mechanism | **poll only** — see D-7 below |
| ID stability | stable globally |
| Server search | full query syntax, including operators Sift's own grammar does not expose |
| Maximum fetch batch size | **50 — published.** See below |
| Maximum mutation batch size | **50 — conservative default.** The provider publishes a thousand; see below for why that is not the declared value |
| Snippet source | provider-supplied |
| Authentication verdict | with the envelope |
| Attachment presence | with the body — the metadata form the envelope is fetched in carries no structure |

## Delta

Gmail exposes a true change feed resumable from a monotonic history identifier. This is the delta
mechanism; it MUST be the only path by which change is applied.

The history window is finite. When the stored cursor falls outside it, the account has a cursor
invalidation and MUST recover per NFR-18 in [sync engine](../sync-engine.md).

Envelope fetches MUST request metadata only rather than full messages, and MUST use the batch endpoint.

## Batch sizes

[Q-9](../../open-questions.md) is answered for this provider, and answering it is what split
the capability model's one batch row into two.

The provider publishes **two** limits. The batch endpoint's hard cap is a hundred calls per
request, with its own guidance for this API being fifty to stay inside the rate limit; a
maximum chosen to be throttled is not a maximum worth planning against, so the **fetch** row
declares **50**, published. The label-change endpoint accepts a **thousand** identifiers in one
call.

With one row the two had to share the smaller value. [The capability model](../provider-model.md)
now has a fetch row and a mutation row, so the thousand has somewhere to go — but it is not the
declared **mutation** value. The adapter sends a batch's mutations that make the same label
change as **one** label-change call, so a batch of fifty archives is one request. A call across
many messages succeeds or fails as a whole, so one the provider refuses is asked again a message
at a time, which keeps the per-intent outcome [D-85](../mutations.md) records; every operation
here is idempotent, so asking again is safe. Trashing has no batch form and stays one request per
message, so a batch of a thousand could still be a thousand round trips in sequence on a lent
adapter. A flush drains its queue in back-to-back batches within one wheel fire, so a larger
batch would not bring the last intent to the server sooner. The mutation row therefore declares
**50**, sourced as a conservative default — the size every flush already issued.

The **request budget** stays unknown, and deliberately. The provider publishes it in quota
units per second rather than in requests, and the units differ per method — a history page and
a label change do not cost the same. Converting one into the other would be Sift inventing a
number and calling it published, which is exactly what rule 4 exists to prevent.

## D-7 — Push mechanism

**Chosen:** poll the change feed on the coalesced schedule. There is no doorbell.
**Rejected:** using IMAP IDLE purely as a wake signal, with the delta over the API.

**This decision was amended after the wire protocol was written**, and the thing that changed is a
fact about the provider's authorization model rather than about its protocols.

**IMAP access over OAuth requires the provider's full-mailbox scope, and that same scope authorizes
SMTP submission.** There is no read-only or modify-only scope that admits IMAP. So the hybrid is
reachable only by asking the user, on the consent screen, to grant Sift the ability to send mail as
them over a mail protocol — and [D-88](../../security/credentials.md) refuses any scope wider than
the minimum for read, search and FR-13. The modify scope Sift does hold can already send (see
[Authentication gate](#authentication-gate)), and the no-send constraint is kept there by the send
methods' absence from the committed endpoint list. The full-mailbox scope adds a path that list cannot
bound: a protocol with its own submission channel, outside the schema the drift check reads. So the
refusal stands, and [scope](../../product/scope.md) makes it structural rather than a preference about
which functions exist.

The original decision recorded its own contestability — "a coalesced poll of the change feed on the
order of every 30 seconds may be indistinguishable to the user, at half the code and one connection" —
and noted that the polling path "must exist and be good regardless" because the hybrid was disabled on
cellular anyway. That turns out not to have been a preference.

**What it costs.** Notification latency is a poll interval rather than sub-second, on every account
rather than only on cellular ones. Against that: one authentication path, one connection lifecycle,
and no connection held open, so this provider spends none of L-23's budget.

**Contestable because:** the provider's own push mechanism would give sub-second notification with no
IMAP scope at all — but it delivers to a publicly reachable endpoint, which NFR-24 forbids outright.
If a mechanism ever appears that needs neither a listening socket nor a submission scope, this
decision is the one to revisit, and the delta path is unchanged either way.

## Permanent delete, and why it is absent rather than approximated

Immediate permanent deletion is behind the same full-mailbox scope, for the same reason. So FR-13's
ninth intent is **unavailable on this provider**, and the capability table above says so.

This is the capability model working rather than a gap in it. [Mutations](../mutations.md) requires an
unsupported operation be *absent* rather than approximated — the rule it already applies to junk
reporting on an account that does not support it — so the affordance does not appear, and nothing
silently substitutes a move to trash for a request to destroy something.

**What it costs.** A user who wants a message gone rather than trashed must do it in the provider's
own interface. That is a real loss and it is the second thing this scope decision buys.

## Client

A hand-written subset, per [D-13](../provider-model.md) as amended. The published schema declares 79
methods; Sift uses ten of them, and two of the remaining sixty-nine send mail. The endpoints in use are
committed beside the adapter with the schema revision they were transcribed from, and both halves of
D-13's drift check run against that file.

## Authentication gate

Gmail access requires restricted OAuth scopes, and obtaining them is a **business-level blocker, not a
technical one**. The P0 gate once required it resolved before the adapter was written; the adapter was
written first, and the spike has since passed by being answered rather than granted. The requirements,
cost, timeline and decision — unverified on test users for the release candidate, verification filed
ahead of general availability — are in
[the Gmail verification blocker](../../security/credentials.md#the-gmail-verification-blocker).

The scope set is exactly one scope — the provider's *modify* scope — and it is permanent. It reads,
searches, labels, trashes, untrashes and reports junk in both directions. It cannot permanently delete.
Widening it later would force the entire install base through re-consent, which is why
[D-88](../../security/credentials.md) calls it a minimum rather than a starting point.

**The modify scope also authorizes sending and composing.** The provider's own catalogue describes it
as reading, composing and sending, and its send method accepts it. No narrower scope delivers FR-13:
the read-only scope cannot archive, label or trash, and the labels scope manages label definitions
only. So this is the provider D-88 names whose minimum can send, and the consent screen says so to the
user. The [no-send constraint](../../product/scope.md) is enforced by absence instead: the two send
methods in the published schema are excluded from the committed endpoint list under
[Client](#client), a test fails if either is ever added, and no submission protocol is spoken.

**What it costs.** A reviewer can no longer confirm the no-send constraint from the authorization
screen alone for this provider, and a user reading that screen is told Sift could send as them. The
answer to both is the endpoint list, which is a file rather than a grant. Rejected: the read-only
scope, which would make archive, label, trash and junk reporting absent on the largest provider.
