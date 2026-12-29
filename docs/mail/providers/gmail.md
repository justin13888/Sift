# Gmail

**Owns:** D-7.

Capability notes for the Gmail adapter. The abstraction it implements is in
[provider model](../provider-model.md).

## Declared capabilities

| Capability | Value |
|---|---|
| Location cardinality | one or more — system labels are locations except where another axis claims them, see [D-12](../provider-model.md) |
| Tag support | read-write — user labels |
| Tag hierarchy | nested by `/` — a user label named `Parent/Child` sits beneath `Parent` |
| Tag identity | exact — a label is found by the name the provider lists it under, and by no other spelling |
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
The metadata form names the headers it wants, so the unsubscribe header
([D-138](../../rendering/link-handling.md)) is one more name on that list and costs no request.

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
change as **one** label-change call, so a batch of fifty archives is one request.

**A label change that names one message uses the single-message call.** The provider's published
quota table charges the batched call fifty units whatever it names and the single-message call
five, so the batched form pays for itself only from the second message. A lone archive or read
toggle — the common case — and each call of the per-message fallback below go as the
single-message call; two or more messages making the same change stay one batched call.

**What the label-change call answers when one of its messages is gone is not published.** The
provider documents one status for the whole call and says nothing about an identifier that no
longer names a message. The adapter therefore holds for either answer rather than relying on
one. Where the provider refuses the whole call, the call is asked again a message at a time, so
only the gone message's intent settles as refused and the per-intent outcome
[D-85](../mutations.md) records survives the grouping; every operation here is idempotent, so
asking again is safe. Where the provider ignores the gone identifier and answers success, that
intent settles as applied, which is the silent resolution [FR-16](../mutations.md) asks for: the
message is gone, and the delta that removes it is already on its way.

**The mutation row declares 50, sourced as a conservative default, and not the published
thousand.** Coalescing is what the provider-model rule asks for before a published figure may be
declared, and it is in place; the thousand still loses on three counts, each of which grows
with the batch:

- **Trashing has no batch form.** It stays one request per message, so a batch of a thousand
  trashes would be a thousand round trips in sequence on a lent adapter.
- **A throttle hands back the whole batch.** The provider's published per-user budget is six
  thousand quota units a minute, and a trash costs twenty. Draining a selection costs the same
  units at any batch size, since a flush sends its batches back to back; what the size decides
  is what a throttle costs. A rate limit part-way through fails the batch as a whole, and every
  intent in it — those already applied too — goes back to pending to be issued again from its
  first member. A batch of fifty trashes is a sixth of a minute's budget and fits inside it; a
  batch of a thousand is more than three minutes, so every retry would be throttled again at
  about the same member and the batch would re-trash its head without ever reaching its tail.
- **The per-message fallback is paid per member.** A refused group of a thousand would be
  followed by a thousand single-message calls.

Against that, a larger batch buys a bounded saving. A flush drains its queue in back-to-back
batches within one wheel fire, so it would not bring the last intent to the server sooner. On a
bulk label change it would save nineteen calls in twenty — a thousand archives are twenty
label-change calls at fifty and one at a thousand — which is a thousand quota units against
fifty, still a sixth of one minute's budget for the whole selection. That saving does not
outweigh a trash batch that cannot finish. Fifty is the size every flush already issued. These
quota figures are the provider's published ones, read at the time of writing, and are
hypotheses about the account's experience like every other number here.

The **request budget** stays unknown, and deliberately. The provider publishes it in quota
units per user per minute rather than in requests, and the units differ per method — a history
page and a label change do not cost the same. Converting one into the other would be Sift
inventing a number and calling it published, which is exactly what rule 4 exists to prevent.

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

**Gmail is not offered on Linux, provisionally.** The provider documents no return for a Linux application that Sift
may use: the one it recommends needs a listening socket, which NFR-24 forbids. It is read from the provider's
published pages, and no sign-in has been tried. Two things from the provider would change it: a documented return
for Linux that needs no listener, or a written statement that the client type Sift uses on macOS may be used there.
The reasons are in [credentials](../../security/credentials.md#google-is-not-offered-on-linux).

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
