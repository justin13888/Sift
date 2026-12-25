# Link handling

What happens between a click in a message and a page in a browser.

**Owns:** FR-30, FR-42, D-138.

## Navigation never happens in place

All navigation attempts from the body view MUST be intercepted. Nothing navigates within the body view;
the document that renders a message renders only that message. This is part of invariant N-1 — see
[webview isolation](webview-isolation.md).

On an intercepted navigation, Sift MUST show the **real resolved destination** and open it in the system
browser only on explicit confirmation.

## Presenting the destination honestly

The displayed URL MUST be **punycode-decoded and stripped of bidirectional overrides**.

Both defences address the same attack: a URL that renders as one domain and resolves to another.
Internationalized domain names permit homograph substitution, and bidirectional control characters can
reverse the apparent order of a URL's components so that the visible text and the actual host disagree.
Showing the raw string is not enough; showing a naively decoded string is worse. See also NFR-28 in
[the pipeline](pipeline.md).

## FR-30 — Unwrapping click trackers

Marketing mail routinely wraps every link in a click-tracking redirector. Sift MUST display the
**unwrapped final destination**, with the raw wrapper available on request.

This is a **display** concern, not a blocking one. The wrapper fetches nothing until clicked, and when
clicked it opens in the system browser — outside Sift's control entirely. What Sift owes the user is an
honest answer to "where does this actually go" *before* they commit.

Where the destination is recoverable from the wrapper without a network request, Sift MUST recover it
locally. Sift MUST NOT resolve a wrapper by fetching it: following the redirect is itself the tracking
event, which is the same trap as image prefetch — see [content blocking](content-blocking.md). Where the
destination is not locally recoverable, Sift MUST say so rather than guess.

Tracking query parameters MUST be stripped using the removal rules already carried by the filter lists,
rather than a bespoke parameter list. The bundled email list, which Sift curates under
[D-112](../product/platforms-and-distribution.md), carries those rules for the common campaign and
click-attribution parameters, and a public list's rules join them when one is vendored. Only a rule
that holds for every host and names a parameter literally, or by a literal prefix, is applied; one
scoped to a host or written as an arbitrary pattern is skipped rather than approximated, because
removing a parameter a rule did not name can break the destination. The same rules apply to the
address of an allowed remote resource before the broker fetches it — see
[privacy](../security/privacy.md).

## FR-42 — Unsubscribing is shown, never performed

**FR-42.** Where a message declares an unsubscribe destination, Sift MUST surface it in the reader, under
the same display rules as any other link, and MUST open it in the system browser on explicit confirmation.
**Sift MUST NOT issue an unsubscribe request itself**, by any method.

Unsubscribing is among the most common things a person wants to do with the mail a triage client is for,
so leaving it out entirely would be the kind of gap that keeps a web interface open — which
[mutations](../mail/mutations.md) names as the outcome this product exists to avoid.

Performing it is nonetheless out of the question, for two independent reasons. The historical form is a
message, which [scope](../product/scope.md)'s no-send constraint forbids outright. The modern form is an
HTTP request, which would be egress from somewhere other than the
[resource broker](../architecture/resource-broker.md) — falsifying the completeness of the
[egress table](../security/privacy.md) — and the address it goes to carries a high-entropy per-recipient
token, which is precisely what FR-29 in [content blocking](content-blocking.md) treats as evidence that a
resource is tracking the reader. Sift would be issuing the request its own heuristics exist to prevent.

Showing the destination costs nothing and gives the user the action. Opening it in the browser is the same
handoff FR-41 makes for replying, for the same reason: the capability belongs to another application, and
Sift's job is to be honest about where the user is going rather than to go there for them.

A `mailto:` unsubscribe destination is shown and reported as requiring a mail handler, exactly as FR-41's
absent-handler case is. It is not silently omitted, because a user who cannot see it cannot know it
existed.

## D-138 — The header names the destination, and the confirmation says what opening it does

**Chosen:** FR-42's destination is the one the message's own unsubscribe header declares. It is read with
the envelope where the provider gives headers there, and otherwise in the same one-time read as FR-28's
verdict; it is stored with the message, so a body opened from the cache has it. The link found in the body
is the fallback. The confirmation names the host, says when the connection is not encrypted, and warns when
the sender is not attested.
**Rejected:** the body's link alone; one-click unsubscribing; showing every destination and asking which;
refusing an unencrypted address or an unattested sender outright.

**The header outranks the body because it is a declaration and the link is a guess.** Sift finds the
body's link by what its address says, which misses a destination that says nothing and can pick the wrong
link in a message about unsubscribing. The guess stays, because many messages carry no header.

**A secure web address is preferred; otherwise the sender's own order decides.** The browser can finish the
first without sending anything as the user. Between an unencrypted address and a mail one neither is
plainly safer: one shows the token to the network, the other writes from the user's own address. The
header's standard makes the order the sender's preference, so that is what is used. The address chosen is
then unwrapped and stripped under FR-30 as any other link is, so what is shown is what is opened.

**What is refused.** Only secure web, plain web and mail addresses are offered, from the header or from the
body. An address whose host can be read two ways (a user name before it, an escape inside it, a reversed
slash, characters outside the standard's own set) is dropped rather than repaired, because the browser may
repair it differently from the way it was shown. A mail address is dropped too where it names more than one
recipient, or could once an escape in it is decoded: its mailbox may hold only the plain characters a mailbox
needs, with no escapes, and beside the recipient it may fill in only a subject and a body. The header is the
sender's text, so [L-50 and L-51](../limits.md) bound its length and its entries.

**What the confirmation says, beyond the address FR-30 shows:**

- **The host**, on its own, because an address with a long path hides it.
- **That the connection is not encrypted**, for a plain web address.
- **That opening it can tell the sender the address is in use**, where [FR-28](sender-origin.md) attests
  nobody. A message whose sender is unproven is the one where unsubscribing is most likely to be the point
  of the message. It is a warning and not a refusal, because plenty of honest lists do not authenticate.

**Reading the header sends nothing.** Sift asks nothing of the destination before the confirmation, resolves
no name for it, and does not read the header that offers the one-click form, since it would never use it.
The address carries a per-recipient token, so it is kept out of the diagnostic log and out of anything a
crash report could carry.

**Mail already held.** Where the header comes with the envelope, a message stored before this was read has
none until its envelope is fetched again, and offers its body's link meanwhile. Where it comes with the
verdict, one stored without it is asked for once more, at the next open.

**Contestable because:** the header is not visible to the person and the link is. Where the two disagree,
Sift opens the one nobody can see in the message, and relies on the confirmation to say where that is.
