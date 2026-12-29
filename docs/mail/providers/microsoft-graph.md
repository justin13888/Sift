# Microsoft 365 and Outlook.com

Capability notes for the Microsoft Graph adapter. The abstraction it implements is in
[provider model](../provider-model.md).

Consumer and organizational accounts share one code path.

## Declared capabilities

| Capability | Value |
|---|---|
| Location cardinality | exactly one — folders |
| Tag support | read-write — categories |
| Tag hierarchy | flat — categories do not nest |
| Tag identity | exact — a category is added to and removed from a message's list by its exact name |
| Archive semantics | move to the archive well-known folder |
| Trash semantics | move to deleted items |
| Permanent delete | supported |
| Thread operations | native conversation identifier |
| Junk reporting | folder move only — the published API has no report call; see [Junk](#junk) |
| Delta mechanism | delta link, per folder |
| Push mechanism | poll only |
| ID stability | **unstable on move** |
| Server search | search over mail properties |
| Maximum fetch batch size | **20 — published.** Envelope fetches travel as one JSON batch, and twenty is the provider's cap on requests inside one ([Q-9](../../open-questions.md)) |
| Maximum mutation batch size | **20 — published.** Mutations travel as the same JSON batch, under the same cap |
| Snippet source | provider-supplied |
| Authentication verdict | **per message** — see *Authentication verdict* below |
| Attachment presence | with the envelope — the message resource's own attachment-presence property, asked beside the rest of the envelope. It is taken **only where it says yes**: the published property leaves inline attachments out, while an open counts every part that is not body content, so a *no* is not an answer, and an opened message keeps what its open recorded rather than flipping on each sync. An unopened message whose only attachments are inline reads as having none |

## Delta

A per-folder delta link. Delta links expire; expiry is a cursor invalidation and MUST recover per NFR-18
in [sync engine](../sync-engine.md).

## Push

Graph's change notifications require a publicly reachable endpoint, impractical for a desktop application.
Polling the delta is cheap and is the declared mechanism. Poll intervals MUST be coalesced onto the shared
scheduler — see [scheduling](../../runtime/scheduling.md).

## Unstable identifiers

**The message identifier changes when a message moves between folders.** This is the single most important
fact about this adapter, because it breaks the natural assumption that a remote identifier is a durable
join key.

The adapter MUST treat the internet message identifier together with the conversation identifier as the
join key across a move, and MUST NOT assume the remote identifier survives one. Note that internet message
identifiers are not reliably unique in the wild, so this join cannot assume success. Its fallback is
[D-44](../../storage/data-model.md): the conversation identifier is the scope, the fallback digest
corroborates the candidate, and a move that does not resolve to exactly one candidate is presented as a
delete plus an arrival rather than joined on a guess. The join is settled once every watched folder has
been read: a Minimal poll reads the inbox alone ([D-132](../../runtime/network-conditions.md)), so a message
that left it is held until the other half of the move can be seen, and one that may have been moved into it
has the other watched folders read in the same poll.

## Special-use folders

Resolved through stable well-known folder identifiers, never through localized display names. See FR-5 in
[provider model](../provider-model.md). The stable API's folder resource carries no well-known-name
property, so the adapter resolves each well-known name by asking for the folder it denotes; a name the
account does not have resolves to nothing, and FR-5's prompt-once applies.

## Junk

This row was first written as *native report*. Building the wire protocol found that the stable API binds
no report action to a message: the report call exists only in the provider's preview surface, which is not
supported for production use. So the declared value is **folder move only**, and per
[D-40](../mutations.md) the account is offered a move to the junk folder labelled as a move, never a
report that is secretly one. If the report call reaches the stable API, this row returns to *native
report* by amendment.

## Authentication verdict

FR-28's verdict is the service's own `Authentication-Results`, which it writes **without an
authserv-id** — so RFC 8601's rule of believing the header that names the account's server cannot be
applied here, and [sender origin](../../rendering/sender-origin.md) takes a different one. Exchange Online
**renames** every `Authentication-Results` a message arrives with to `Authentication-Results-Original`
before it writes its own, so the one header left bearing the name is the service's. The adapter believes
it only where it is the **only** one and carries **no** authserv-id; a second header bearing the name, or
one naming a server, is no verdict.

**How this was established.** The header blocks of a Microsoft 365 (Exchange Online) mailbox
were read, about 3,500 messages, about 3,050 of them delivered from outside the organisation. Every inbound
message carried exactly one `Authentication-Results`, always without an authserv-id; none carried two. About
2,100 carried one to five `Authentication-Results-Original` headers, from the organisation's own filtering
gateway, from senders' servers, and about a hundred with no identifier at all — so the rename reaches every
header the message arrived with, whoever wrote it, not only those claiming the service's name. Most mail
sent from inside the organisation carries the service's header too. An `ARC-Authentication-Results` naming
`mx.microsoft.com` appeared on about 150 messages only, so it is not a general marker. **A personal Outlook.com mailbox has not been read**; it runs on the same
service, and the rule fails closed if it differs, since two headers bearing the name are no verdict. The
direction it cannot catch — a personal mailbox that neither renames nor stamps, delivering a sender's
lone header — is the one QA on a personal account checks.

**What it costs.** The header block cannot be narrowed to one header, and on this service it is about ten
kilobytes before compression — several times the rest of the envelope. So the envelope fetch does not ask
for it, and the adapter reads the verdict **one message at a time**, as a separate request for the block
and the sender. That request is made **once**, wherever the body is fetched — at a message's first open,
before its body renders, or beside a prefetched body — and what it said is stored; a body opened from the
cache with none stored renders at once and has it read behind it (#269). A message whose body was never
fetched stores no verdict, and its sender's origin stays null until it is. Every envelope this adapter returns says it did not ask, so a later refetch — a flag
change, a search hit — leaves the stored verdict where it is, as
[sender origin](../../rendering/sender-origin.md) requires.

**The same request carries the unsubscribe header**, which [D-138](../../rendering/link-handling.md) reads
from the block and stores beside the verdict, at no further cost. A message whose verdict was stored
before the header was read has the request made for it once more, at its next open.

## Invitations

**This provider exposes no calendar part.** The attachment listing leaves out the part an invitation
arrived with, and the service reads the meeting out of it into fields of its own, kept on the message. So
[FR-45](../../rendering/pipeline.md)'s summary is read from those fields: whether the message is a request,
an update or a cancellation, the start and end, whether they are whole days, the location, and whether the
meeting repeats. The title is the message's subject and the organizer its sender.

**No permission is added.** The fields belong to the message and are read under the mail scope the adapter
already holds. The event *behind* the message belongs to the person's calendar, needs a calendar scope, and
is never asked for.

**The service's own answer decides the kind.** It states an update as such, so the organizer's revision
count is not consulted here. An attendee's acceptance or refusal is a meeting message too, and is not an
invitation. Times are asked for in UTC. A whole day is stated as a midnight, and one the service has moved
into UTC is read back as the day it began, for every zone from ten hours behind UTC to just under fourteen
ahead. **Past that the instant is ambiguous**: a midnight eleven hours behind UTC is the same instant as one
thirteen ahead, and one fourteen ahead the same as one ten behind. The more populous of each pair is read
correctly, so a whole day sent from American Samoa or Niue shows one day late, and one from Kiribati's Line
Islands one day early.

**What it costs.** Neither the body nor the attachment listing says whether a message is a meeting message,
so the fields are asked for with **every** body fetched, as one more request beside it. A refusal that will
not change is kept as *not an invitation*, and never withholds the body.

**Not observed on a live account.** The fields and their types are the published schema's, checked by the
same drift check as every other field. That the service answers a selection naming the derived type's fields
on an ordinary message, and what it puts in them for an invitation from outside the organisation, are read
from its documentation. If the selection is refused, no summary is shown on this provider and nothing else
changes; [QA](../../../packaging/QA_CHECKLIST.md) is where that would be seen.

## Authorization

A public client with PKCE and no secret, per [D-88](../../security/credentials.md), returning through
Sift's own registered URI scheme under [D-36](../../security/credentials.md) — never a loopback,
which NFR-24 forbids. The identity platform lets a mobile-and-desktop client name its own redirect, so
unlike Gmail the scheme is not derived from the client identifier.

**On Linux the redirect and the client registration are the same, and no sign-in has been tried.** The platform's
documentation does not settle it. For a desktop application using the system browser it
[names only a loopback address](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-registration),
and the same page gives custom schemes to macOS applications and to one framework that also runs on Linux
(read on 2026-12-25). Nothing found there ties a registration to an operating system, or forbids a custom scheme on
Linux. If the platform refuses it, Microsoft is left out of the Linux build as Google is, and never moved to a
loopback. How the callback reaches Sift is in
[credentials](../../security/credentials.md#d-36-on-linux-the-desktop-delivers-the-callback-and-sift-tests-that-first).

**One authority serves both kinds of account.** The platform's *common* authority admits personal
accounts and work or school accounts alike, and the platform decides which directory holds the one a
person signs in with. Choosing an authority per account type would be the tenant branch D-12 forbids.

**The scope set is three scopes, and it is permanent:**

- the Graph resource's *read-write mail* permission — read, search, and every FR-13 intent this adapter
  declares, including permanent delete. It carries no submission right: the platform puts sending behind
  a permission of its own;
- the Graph resource's *read the signed-in user's profile* permission — the only place the platform states
  the mailbox's address, which [D-89](../accounts.md)'s duplicate warning and FR-4's narrowed revocation
  read once, at sign-in. The mail permission does not reach the profile. Only the address fields are
  asked for; the permission carries no mail and no submission right, and it is the one a new client
  registration holds by default, so a directory that lets a person consent to the mail permission lets
  them consent to this. A grant made before it joined the set refreshes as it was — a refresh names no
  scope — and its address is unknown, which is the conservative answer;
- *offline access* — the refresh token FR-2's silent refresh depends on. Without it the account stops
  working an hour after it is added.

No send permission is ever requested, and neither is a resource's *default* scope, which grants whatever
the client registration statically lists and so would let a send permission added in a portal reach the
consent screen without a code change. Both are declared to the profile as sending scopes, so asking for
either fails a test rather than a review. Widening the set later forces the entire install base through
re-consent, which is why D-88 calls it a minimum.

The authorization asks the platform to show its account chooser, because the browser session is shared
and a person adding a second mailbox would otherwise be handed straight back as the first.

**Revocation is not offered.** The platform has no endpoint for a public client to revoke its own grant,
so FR-4's erasure — which is local and provable — is the whole of removal on this provider.

## Client

A hand-written subset covering the mail surface, with CI diffing the types against the published schema,
per [D-13](../provider-model.md). Graph's throttling behaviour — rate-limit responses carrying a retry
delay — deserves bespoke handling rather than a generic retry policy, which is part of why the client is
hand-written.
