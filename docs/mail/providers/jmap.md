# JMAP

Capability notes for the JMAP adapter. The abstraction it implements is in
[provider model](../provider-model.md).

JMAP is the best-behaved of the four providers and is therefore the **first provider implemented**, in the
P1 vertical slice — see [roadmap](../../product/roadmap.md). Building against the cleanest protocol first
means the abstraction is shaped by the protocol that fits it, then stretched by the ones that do not,
rather than being derived from an awkward case and generalized upward.

## Declared capabilities

| Capability | Value |
|---|---|
| Location cardinality | one or more — natively many-to-many mailbox membership |
| Tag support | read-write — keywords |
| Tag hierarchy | flat — a keyword is an atom |
| Tag identity | case-insensitive — a server returns a keyword in lowercase, whatever case it was set in |
| Archive semantics | remove inbox from mailbox membership; **none**, refined from the mailbox list, on an account with no mailbox in the archive role — see Mutations |
| Trash semantics | set mailbox membership to trash |
| Permanent delete | supported |
| Thread operations | native |
| Junk reporting | native report — the standard junk and not-junk keywords; **none**, refined from the mailbox list, on an account with no mailbox in the junk role — see Mutations |
| Delta mechanism | changes query |
| Push mechanism | **event stream**, held beside the poll — see below (D-123) |
| ID stability | stable globally |
| Server search | filter conditions in the query, negotiated per server |
| Maximum fetch batch size | **read from the session** — the per-call get limit the server states, published; unknown, and planned conservatively per [Q-9](../../open-questions.md), only until the session has been read |
| Maximum mutation batch size | **read from the session** — the per-call set limit the server states, published, because a mutation batch is one set call; unknown until the session has been read, as above |
| Snippet source | provider-supplied |
| Authentication verdict | with the envelope |
| Attachment presence | with the envelope — the protocol's own attachment-presence property, asked beside the rest of the envelope |

The unsubscribe header ([D-138](../../rendering/link-handling.md)) is asked for with the envelope too, as the
header's own text rather than the server's parsing of it, so one parser and one set of bounds serve every
provider.

## Delta and push

A first-class changes mechanism, plus a changes query for filtered views, resumable from a state
identifier. Push is a long-polled event stream that needs no publicly reachable endpoint — the only
provider of the four where push is both good and practical.

**The stream is held as a doorbell, beside the poll** (D-123). It is asked for at the address the
session names — on the account's own origin, or not at all — for mail changes only, **closing after the
first change and with no keep-alive**: the transport reads an answer whole, and a keep-alive is a socket
wake that NFR-11 counts. Held for at most L-40, it answers whether a change was reported and never what
changed; a ring arms the account's ordinary delta on the scheduler's wheel, and the delta below is what
applies it. The stream is held on a connection of its own, so a sync never waits behind it, and the
[scheduling](../../runtime/scheduling.md) document says when it is held and how often. **The poll carries
on beside it**, so a stream the network dropped, one the server refused, and one never held all cost the
latency push exists to save and never mail. A session that names no stream is polled.

The account's state is taken in the same request as, and before, the first page of a folder's walk;
each later page is anchored on the identifier of the last message the one before it listed, never on a
numeric position: the query is live, so a message leaving the folder mid-walk would shift the rest up a
place and hide the one at the boundary, which, being unchanged, no delta would report either. Where the
anchor itself has left the folder, the walk starts again from the top on the same state. A request never
carries more method calls than the session's per-request limit; one that would is split, in order. The
delta is the account's changes since that state, with the mailbox membership of every created and
updated message fetched in the same request by back-reference — or, where the limit is too small for
that, in a second request naming the identifiers outright: a created message in the folder was delivered there, an updated one still in it is re-read as discovered,
and one that left it is removed. The changes say an update happened, never what it touched, so one still
in the folder is reported both present and state-changed: it may have moved here, or had its keywords —
read state, flag, tags — changed here, by another client or by Sift's own write. Its envelope is
fetched once whether or not it is already held, and its keywords replace the held ones (#331). A state
the server can no longer calculate changes from is D-82's cursor invalidation.

## Origin and credential

The account is a server address the person typed in, a user name, and a password. The address is an
HTTPS origin and it is **the only place the password is sent**. Session discovery starts at the
well-known address and follows a redirect only within that origin; a session that names its API or
download address on another origin is refused rather than followed. Because the person typed the
address, the transport may reach it on their own machine or network — every host a message names is
still held to public addresses only (D-123).

The mailbox's address, for [D-89](../accounts.md)'s duplicate warning, is the session's own user name
where that is shaped like an address, and unknown where it is not. Adding the account discovers the
session before anything is saved ([credentials](../../security/credentials.md)), so it is read then; where
that session states none, it is read again after the first sync that succeeds. A server's sending identities are the
better statement of it, but they belong to the submission capability this adapter never declares.

## No send path

Every request declares the core and mail capabilities and nothing else. The submission capability is
never declared and no submission or identity method is ever named, and the adapter's tests assert both
over every request it can build.

## Mutations

Each intent is a patch that sets a property to a value, so applying it twice is applying it once and a
retry re-issues it. No state precondition is sent: the state is account-wide, and a precondition would
fail every queued intent whenever any message in the account changed. Archive removes the inbox and adds
the archive mailbox, because a message must remain in at least one mailbox. An account with no mailbox in
the archive role has nowhere to land the message, so archive there is refused without a request, as
delete-to-trash is on an account with no trash mailbox: the message stays in the inbox, and no patch that
could leave it in no mailbox is ever sent (#310). Nor is archive offered there: each mailbox list the
adapter reads refines the declared archive semantics to *none* while no mailbox carries the archive role,
and back once one does, so D-98 leaves the action out of the palette rather than offering one that is
refused (#330). Until the first mailbox list has been read, the declared row is in force, as the batch
rows are until the session has been. A reconnect therefore does not replace a restored account's stored
set until the adapter has read both, so archive does not come back between launch and the first sync
(D-127, #354).

A junk report is the standard junk keyword, with its not-junk opposite cleared, together with a move to
the mailbox in the junk role; reporting not-junk is the reverse, with a move to the inbox. The keyword is
what trains the server, and the move is what the person sees happen. An account with no mailbox in the
junk role has nowhere to move the message, and a report that left it in the inbox it was reported from
would hide the row only until the report settled and then bring it back. So a junk report there is refused
without a request, as archive is: the keywords are not sent alone, the row returns to the list once the
refusal settles, and nothing on the server changes (#313). Nor is a report offered there: each mailbox list
the adapter reads refines the declared junk reporting to *none* while no mailbox carries the junk role, and
back once one does, exactly as archive is refined, so report-junk and report-not-junk are both absent rather
than offered and refused (#332). Not-junk goes with it although its own patch needs no junk mailbox, and
a message there can still carry the junk keyword — reported before the role was removed, or marked by a
server filter: D-40 declares the pair through one capability row, so the declaration cannot offer one
without the other, and such a message is taken back out of junk in another client until a mailbox holds
the role again. The refusal stays as the guard for a report queued before the first mailbox list was read.

A tag is a keyword, and a tag name the protocol cannot carry as a keyword is refused rather than
rewritten.

Multiple method calls batch into a single request, which materially reduces round trips and therefore
wakeups. See [scheduling](../../runtime/scheduling.md).

## Special-use folders

Resolved through mailbox roles. See FR-5 in [provider model](../provider-model.md).

## Client

The specification is the schema; the surface is small enough to implement directly.
