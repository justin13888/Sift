# Generic IMAP

**Owns:** D-31, D-148, NFR-29.

Capability notes for the generic IMAP adapter. The abstraction it implements is in
[provider model](../provider-model.md).

This is the only adapter whose capabilities are **probed rather than known**. Two IMAP servers can differ
more from each other than Gmail differs from JMAP, so the adapter's first job on connect is to determine
what this particular server can do and declare capabilities accordingly.

Probed declarations are held under the rule
[provider model](../provider-model.md) states for them: a probe that fails leaves the last successful
answer standing, and does not silently write the account down to *unsupported*. A capability that really
has gone away is surfaced under NFR-29 below, like every other degradation on this adapter.

## Declared capabilities

| Capability | Value |
|---|---|
| Location cardinality | exactly one — folders |
| Tag support | read-write **only if** the server advertises that it accepts arbitrary keywords; otherwise none |
| Tag hierarchy | flat — a keyword is an atom |
| Tag identity | case-insensitive — a server may return a keyword in another case |
| Archive semantics | move to the archive special-use folder |
| Trash semantics | move to trash, or set deleted and expunge, depending on the server |
| Permanent delete | supported — set deleted and expunge |
| Thread operations | client fan-out — see [mutations](../mutations.md) |
| Junk reporting | **probed** — native report where the server advertises the junk keywords; otherwise folder move only, or none where no junk special-use folder resolves |
| Delta mechanism | modification-sequence deltas where supported; otherwise full scan |
| Push mechanism | NOTIFY, else IDLE, else poll |
| ID stability | stable per folder, keyed on folder validity plus UID; globally stable only where the server offers object identifiers |
| Server search | the base search command, extended where the server advertises it |
| Maximum fetch batch size | **20 — conservative default.** Nothing is published: a fetch names its messages as one identifier set in one command line, the protocol sets no limit on the set, and its implementation guidance asks a client to keep a command line to about a thousand octets. Twenty identifiers sharing no range stay far inside that on any server. A larger value is a measurement against real servers ([Q-9](../../open-questions.md)) |
| Maximum mutation batch size | **20 — conservative default**, for the same reason: a store, copy or move names its messages the same way |
| Snippet source | **client-derived** — no preview field exists; derived only from a body already fetched, never by fetching one |
| Authentication verdict | none — no verdict is read, so every sender's origin is null |
| Attachment presence | with the body — the envelope fetch asks for no structure |

## D-31 — A hand-written IMAP client

**Chosen:** a hand-written client covering the read-and-triage subset of the protocol.
**Rejected:** an existing Rust IMAP crate, used as published or forked.

**Why.** This is the same reasoning [D-13](../provider-model.md) applies to Microsoft Graph, and it applies
more strongly here. This is the only adapter whose capabilities are **probed rather than known**, and
NFR-29 requires that the resulting degradation be surfaced to the user with enough specificity to act on.
A general-purpose client abstracts away precisely the detail that requirement needs to expose — which
extensions were advertised, which were tried, and what the server actually did.

The parts that must be exactly right are also the parts a general client is least likely to get right for
this use: the NOTIFY-else-IDLE-else-poll preference, IDLE re-issue before server and NAT timeouts, and the
connection budget in [scheduling](../../runtime/scheduling.md) that decides how many folders may be
watched at all.

A server's responses are also **remote input from a host the user chose but Sift does not trust**, so the
response parser needs the same hardening posture as the rest of the pipeline, and needs it to be
auditable.

**What it costs:** IMAP's grammar is large and its dialects are many, and this is the adapter most likely
to meet a server that is wrong in a way no specification predicts. Hand-writing it means owning every one
of those encounters.

**Contestable because:** the read-and-triage subset is small, but "small subset of IMAP" has defeated
better-resourced projects than this one, and P2 is where that would show up as schedule rather than as
design. Starting from a crate and replacing it incrementally is a legitimate reading of the same facts.

## D-148 — TLS always, and the strongest proof both ends have

**Chosen:** TLS from the first byte, on port 993, unless a person chooses STARTTLS; no plaintext mode and no
way past an untrusted certificate. A password account signs in with SCRAM-SHA-256, bound to the TLS
connection where both ends can; failing that with PLAIN; failing that with the LOGIN command. An account
with an OAuth grant uses OAUTHBEARER, or XOAUTH2 where that is all the server has. What worked is
remembered, and a weaker offer is refused until a person accepts it.
**Rejected:** a plaintext mode; an "ignore certificate errors" setting; trying STARTTLS and carrying on
without it; falling back to a second mechanism when the first is refused; SCRAM-SHA-1, client certificates,
Kerberos and NTLM.

**Built as a policy, and nothing uses it yet.** What decides each step of a sign-in exists and is tested
against written conversations. The client that carries those steps out over a connection, and the screen
that adds such an account, do not. **No real server has been signed in to.**

### The connection

**The certificate is verified before anything is sent that matters.** It goes through the platform's trust
store as [D-30](../provider-model.md) requires, with the cryptography [D-125](../provider-model.md) names,
and a sign-in that is not told the certificate was good has no path to sending a credential.

**STARTTLS is one person's choice for one account, never a guess.** It asks a server in the clear whether it
would like to be private, so whoever is on the path can answer. Sift therefore treats that conversation as
nobody's. A server that does not offer it, or refuses it, ends the connection. Whatever arrived before the
handshake is thrown away, and the capabilities are asked for again after it. A server that greets Sift as
already signed in is refused, before TLS as the protocol requires and after it too, because nothing Sift
sent says whose mailbox that would be.

### The mechanisms

| | Sent to the server | Used when |
|---|---|---|
| SCRAM-SHA-256, bound to the connection | a proof that is no use on any other connection | the server offers it, and the connection has a value to bind to |
| SCRAM-SHA-256 | a proof that is no use to anybody else later | the server offers it |
| PLAIN | the password | no SCRAM Sift can use is offered |
| The LOGIN command | the password | nothing above is offered and the server does not forbid it |
| OAUTHBEARER, then XOAUTH2 | an access token | the account has a grant, and only then |

**Most accounts will use PLAIN or a token, and that is a fact about servers.** Seven large hosted services
were asked for their capabilities in December 2026, without signing in. None offered SCRAM; all but one
offered PLAIN, and that one took tokens only. SCRAM is for the self-hosted server, which is the account this
adapter is most for.

**SCRAM proves both ends.** A server that knows the password can prove it, and one that does not cannot, so
a sign-in counts only once that proof has been checked. A server that claims success without it is not
signed in to.

**The binding is honest about what Sift has.** The value is the one defined for TLS 1.3, and over an older
version there is none. The client tells the server which of three things is true: it bound the sign-in, it
could have and the server did not offer to, or it cannot. The second is what lets a server notice that its
offer was removed on the way, so saying it when it is false, or not saying it when it is true, would each
hide something. Where an account signs in without binding, SCRAM without it is what is sent.

**The server states how much hashing the password gets, within [L-56](../../limits.md).** Too little makes
the proof cheap to guess a password from, and too much is a stall. Outside the bounds no proof is sent.

### What is remembered, and the way out

**The account keeps when TLS began and how strong the last successful sign-in was**: the secret itself was
sent, a proof was sent, or a bound proof was sent. A later offer below that is refused before anything is
sent, and the account says so, because a server that loses its stronger mechanism looks exactly like
somebody removing it. PLAIN, LOGIN and the two token mechanisms are one strength: each hands over the
secret, so refusing one in favour of another would protect nothing.

**A server can change for good reasons, and only a person can say that it did.** Accepting the weaker
sign-in forgets what was remembered, and the next success is remembered instead. A new password does not
do it, and neither does time or a restart. The choice is told apart from a wrong password, which it is not.

**A sign-in without binding is a person's choice too.** A network that inspects TLS with a certificate the
machine trusts, which D-30 allows for, puts two connections where there was one, and a bound sign-in
through it fails. So does a server that offers binding and does not know this kind. Neither is retried
unbound by itself, because an attacker would want precisely that. **It is suggested only where the server
named the binding as its reason**, so nobody is led to a weaker sign-in by a mistyped user name. The choice
is kept with the account and forgets what was remembered, as accepting any weaker sign-in does.

### What a refusal means

**The reason the server names decides, whenever it names one**: a response code, or SCRAM's own error. It
decides on every mechanism alike, whether or not the password had been sent, and whether the server refused
the command or called it bad, since the protocol lets either answer carry a code. A server that answers a
user name it does not know with "authentication failed" has refused what was typed, even though no password
had reached it, and even where the sign-in was to be bound.

**With no reason named, what had been sent decides.** Once the password, the token or a proof has been sent,
a refusal is of that, which is what the protocol says a refusal means. Once the server has proved that it
knows the password, it is the account that is refused. Before either, nothing is blamed: Sift says that the
server refused without saying why, and MUST NOT call it a wrong password or a binding problem, because it
may only be that the server did not know the user name. A command the server calls bad without naming a
reason is in that last group at any point, because it was not judged, and so is any SCRAM error that is
about neither the password, the binding nor the server being busy. A response code that names no reason
counts as none.

**A dropped connection, a goodbye and a server that says it is unavailable are never a refused password.**

**Each reason either is tried again on the schedule or stops the account asking.** It stops where the way
out is a person's choice in Sift, or where trying again would hand a proof to a server that failed to show
it is the account's. Everything else is tried again, because only the server or the network can change it
and nobody would tell Sift when they had.

| Why the sign-in ended | What Sift does next |
|---|---|
| The connection dropped, or the server said goodbye | tries again on the schedule |
| The server said it is unavailable, busy or limiting | tries again on the schedule |
| The certificate is not trusted | tries again on the schedule; no credential was sent |
| TLS could not be agreed | tries again on the schedule; no credential was sent |
| STARTTLS was chosen and is not offered, or is refused | tries again on the schedule; anybody on the path can cause it, and stopping would let them switch the account off |
| What answered did not speak the protocol, or passed a limit | tries again on the schedule |
| The server greeted Sift as already signed in | tries again on the schedule, for the reason STARTTLS gives |
| The server knows the account and refuses it access | tries again on the schedule, as *access refused* does under [D-49](../../runtime/failure-model.md), which only a sync that succeeds clears |
| The server offers no mechanism Sift has | tries again on the schedule; no credential was sent |
| The server asked for too little or too much hashing | tries again on the schedule; no proof was sent |
| The password or token was refused | sends nothing more until there is a new one, as [credentials](../../security/credentials.md) requires |
| No mechanism on offer can carry this user name and password | sends nothing more until there is a new one |
| The server refused without saying why before judging anything, or called a command bad without saying why | sends nothing more until a person checks the user name and the settings, or asks for another try |
| The server offers less than it did | sends nothing more until a person accepts it |
| The account is set to STARTTLS and last signed in over TLS from the first byte | sends nothing more until a person accepts it, or changes it back |
| The server named the binding as its reason | sends nothing more until a person chooses to sign in without it, or asks for another try |
| The server claimed success and did not prove it knows the password | sends nothing more until a person looks, and asks for another try |

The schedule is every account's, so [D-137](../../runtime/scheduling.md) lengthens the wait where nothing
answered. Which [condition](../../runtime/failure-model.md) each reason sets is for the client that carries
this out.

**No second mechanism is tried in the same sign-in.** A refusal that led to a weaker attempt would be a
downgrade the server, or somebody in front of it, could ask for.

**The server's own words are read and dropped.** They are bounded by [L-54 and L-55](../../limits.md), and what
leaves is one of a fixed set of reasons, so there is no text to log and none to show. The protocol asks
clients to show an alert's text. Sift does not: before a sign-in it is a stranger's sentence in Sift's
window, and [D-56](../../architecture/presentation-layer.md) has the shell say what happened. No part of the
exchange reaches a log either.

### What is left out

- **SCRAM-SHA-1.** Its successor replaced it to move off that hash. A server that has only this one and
  PLAIN is signed in to with PLAIN, which sends the password where SCRAM-SHA-1 would not have. That is the
  strongest case for it. Against it is a second hash to carry for servers that are a setting away from the
  first, and none of the seven services offered it.
- **Client certificates, Kerberos and NTLM.** Each belongs to a managed organization's network and needs a
  platform integration of its own: a certificate chosen from the system's store, or a ticket from the
  domain. NTLM is also deprecated by its own maker. A server that accepts nothing else cannot be added.

**What it costs.** An account whose server was honestly reconfigured stops until somebody looks at it. SCRAM
asks a client to prepare a password that is not plain ASCII or refuse it, and Sift refuses: such a password
goes by PLAIN, or not at all where the server has no PLAIN or the account has done better before. A
server that cannot bind the way Sift does, or sits behind a network that inspects TLS, and does not say that
binding was the reason, is reported as a wrong password or as a refusal without a reason. Sift does not
guess at the binding there, so the person has to know to choose signing in without it.

**Contestable because:** the protection falls mostly on accounts that need it least. An attacker who can
remove a server's offer has already passed certificate verification, so what is being guarded against is an
inspecting network or a misissued certificate, and the price is a stopped account whenever a server changes.

## Delta

Where the server supports modification sequences and quick resynchronization, deltas are cheap and
resumption after disconnect is exact. **Without them, resynchronization cost is proportional to mailbox
size**, not to change volume.

A change in a folder's validity identifier invalidates every UID in that folder and is a cursor
invalidation per NFR-18 in [sync engine](../sync-engine.md).

## Push and the connection budget

IDLE watches one mailbox per connection and MUST be re-issued at L-27 in [limits](../../limits.md) to
survive server and NAT timeouts. NOTIFY watches many mailboxes over a single connection and MUST be
preferred where available.

Where neither is available, or where the connection budget in [scheduling](../../runtime/scheduling.md)
forbids it, Sift watches only the inbox and refreshes other folders lazily on user navigation.

On cellular connections IDLE is dropped entirely in favour of long aligned polls — see
[network conditions](../../runtime/network-conditions.md).

## Special-use folders

Resolved through the special-use extension, with the legacy listing extension as a fallback. Never through
display names. See FR-5 in [provider model](../provider-model.md).

## NFR-29 — Degradation is surfaced, not hidden

Sift MUST degrade gracefully on servers lacking efficient resynchronization or push, **and MUST surface
the degradation to the user**.

A server that forces full-scan resynchronization makes the account structurally slower and more
data-hungry than the others. Hiding that produces an unanswerable support question; showing it lets the
user act — by switching servers, by accepting the cost, or by narrowing which folders are watched.

The account's *degraded* condition is where this reaches the user, and
[failure model](../../runtime/failure-model.md) owns it along with the rest of what can be wrong with an
account.
