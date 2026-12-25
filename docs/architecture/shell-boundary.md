# Shell boundary

The contract between the core and the native shells.

**Owns:** D-17, NFR-24.

This document was previously an inter-process contract. [D-2](process-model.md) reversed the process
split, so what remains is a boundary between two layers of one process. The distinction it drew — that
the shells receive prepared view models and never touch the store — survives the reversal and is the
reason the boundary still exists at all.

## NFR-24 — Sift never listens

**Sift MUST NOT open a listening socket of any kind, for any purpose.** Not TCP, not a Unix domain
socket, not an abstract namespace socket.

Under the two-process design this requirement carried an exception it never acknowledged: the local IPC
socket itself, and separately the loopback listener that an OAuth redirect implies. Both are now gone —
the shell boundary is a function call, and authentication returns through a registered URI scheme handler
rather than a socket, see [credentials](../security/credentials.md). The requirement is therefore
absolute, with no carve-out, which is a far easier property to test and to audit than a bounded exception.

A listening socket on a mail client is a local privilege-escalation and cross-application attack surface.
Having no listener at all is the strongest available answer to "what can another process on this machine
reach", and it is now literally true.

### Single instance, and how a callback reaches a running Sift

Two ordinary needs would each be met by a socket if nobody said otherwise, and a requirement stated with
no carve-out is one an implementer can break on the first day without noticing.

**Two copies of Sift MUST NOT open the same account databases.** The store permits one writer
([D-21](../storage/data-model.md)), and a second process would meet lock contention rather than a clear
failure. The single-instance mechanism is the platform's own: on macOS the launch services layer refuses
to launch a second copy of a bundle and hands the request to the running one; on Linux it is ownership of
the application's well-known name on the session bus, which is in any case how a Flatpak application is
addressed.

**The authorization callback of [D-36](../security/credentials.md) arrives by the same route**, which is
why the two are one question. The registered scheme resolves to the bundle, and the platform delivers the
URL to the instance already running. On Linux the desktop delivers it to the bus name, and
[D-36](../security/credentials.md#d-36-on-linux-the-desktop-delivers-the-callback-and-sift-tests-that-first) says
what happens when no instance is running.

**A provider that will only return to a socket is left out, and this requirement is not relaxed for it.** That is
Google on Linux today, so the Linux build has no Gmail sign-in.

**Neither is a listening socket, and the distinction is the requirement's own.** NFR-24 forbids Sift
opening a listener. Connecting to a bus the session already provides, and being handed a message by the
platform's launch machinery, are both Sift acting as a client of something else. **The pattern this rule
exists to forbid is the reflexive one** — a lock file beside a Unix domain socket that the second instance
connects to, which is what most applications do and which would break a Standing gate in the
[roadmap](../product/roadmap.md) on the first commit.

Both mechanisms are nonetheless real local surfaces, and the
[threat model](../security/threat-model.md) names them rather than counting them as absent because they
are not sockets.

## D-17 — A narrow C ABI between the core and the shells

**Chosen:** the running layer — the presentation layer with the worker, the answers and the timer that
drive it — is one safe Rust surface. The C ABI wraps it, and the macOS shell binds that through generated
Swift declarations. The GTK shell calls the same surface directly.
**Rejected:** a serialized message protocol retained in-process; per-language bindings generated from a
schema.

**Why.** With one process, a wire format would mean serializing a view model into bytes and immediately
deserializing it in the same address space. That cost falls directly on NFR-2's 50 ms folder switch and
NFR-7's 16 ms optimistic feedback, and it buys nothing: there is no trust boundary here and no version
skew to detect, because both sides ship in one binary.

A C ABI is the narrowest waist that Swift and Rust both speak natively. The GTK shell needs no boundary
at all — it is Rust — so the ABI exists for exactly one consumer, and keeping it narrow is what stops the
macOS shell's assumptions leaking into a layer the Linux shell also uses. See
[presentation layer](presentation-layer.md), which owns that constraint.

**The ABI is the contract, not the macOS shell's copy of it.** The GTK shell links Rust directly and could
therefore reach presentation-layer API the ABI never exposes; it MUST NOT. Anything a shell is permitted
to use MUST be expressible across the C ABI, and a capability that exists for one shell and not the other
is a defect in this boundary rather than a Linux feature. The failure this forbids is quiet: the ABI
becomes the poorer of two interfaces, the two shells drift apart in what they can do, and the
[presentation layer](presentation-layer.md)'s whole argument — one UI codebase, two view layers — is lost
one convenience at a time. It is the same failure mode that document names for designing against a single
consumer, running in the opposite direction.

**Where the runtime lives.** Between a call and its answer there is a worker, a ticket, a hop onto the
shell's main loop and one coalesced timer, and none of it is about C. It belongs to the running layer, so
there is one implementation of it and both shells hold the same one. **An entry point of the C ABI MUST be
a conversion around what that layer offers**: what the ABI adds is representation — pointers, fixed-layout
records, and the memory a borrowed row lives in — and nothing a shell could observe as behaviour. The GTK
shell reaches the layer without unsafe code.

That is one call into the layer, with three exceptions, each named because a fourth needs its own reason:

- **The images a proxy did not deliver** take two calls: one for the images, and one for the open document
  whose memory the rows are lent from. The second decides nothing.
- **Closing a resource stream** takes none. It releases a value the layer handed out, which a Rust shell
  does by dropping it.
- **The counters a crash report copies** do not come through the layer. A fatal-signal handler reads them
  from the global allocator, because it may interrupt the layer at any point and can neither take its locks
  nor allocate. The GTK shell links that allocator itself, so it can read the same counters.

**Both halves of the rule are checked by the build, because neither is visible in review.** The crate graph
fails if the GTK shell depends on anything of the core but the running layer and the global allocator its
binary has to install. A test of the ABI fails if the running layer offers a call that no entry point
makes. The layer's inside, which holds the session and through it the store, is open to the
ABI's own tests and to nothing that ships.

**What it costs:** every type crossing the boundary needs an explicit, stable representation, and the
ownership rules for anything passed across it must be written down rather than inferred. Memory-safety
bugs are possible at this boundary in a way they are not elsewhere in the core. The rule above adds a
second cost: the Linux shell pays for a narrow C-shaped interface it does not itself need.

**Contestable because:** a serialized protocol would have kept the two-process option open at low cost,
and would have made the boundary auditable by inspection rather than by reading unsafe code. If the ABI
surface grows past what one file can hold, that is the signal this was the wrong shape.

## What crosses the boundary

The contract itself — threading, reentrancy, cancellation, batch index space, ownership, identifier
stability and error representation — is in [view protocol](view-protocol.md), which owns D-48. This page
argues why the boundary exists and what shape it takes; that page specifies what an implementer has to
honour, which is the writing-down D-17 above requires and did not supply.

The interface is a **command and view-model protocol**, not a database-access protocol. The shells send
intents and requests and receive prepared view models. **The shells MUST NOT be given a path to the
store, the index, or a provider adapter.** This keeps the store single-writer, keeps the shell disposable,
and means the layer that can be destroyed on a window close holds nothing authoritative.

The shape of what crosses is defined in [presentation layer](presentation-layer.md).

What a gesture may be given is a view model too. Where an action takes a parameter the register does not
supply (a destination folder for a move, a name for a tag), the layer lists the values to choose from:
an account's folders, the tags the selection carries, and the tags the account already uses. A shell
offers those rather than asking for free text. A removal typed by hand can name a tag nothing carries,
and that settles as success while changing nothing. Adding a tag still accepts a new name, because
creating a tag is part of FR-37.

## Message content on this path

Message bodies cross this boundary post-sanitization only. Raw provider payloads MUST NOT be handed to a
shell to process; parsing, sanitizing, blocking, and transforming all happen in the core. See
[rendering pipeline](../rendering/pipeline.md).

Resource loads requested by the body view do **not** cross this boundary. They arrive from the engine's
scheme handler and are answered by the resource broker directly — the body view has no other way to
obtain bytes, and the shell is not in that path. See
[webview isolation](../rendering/webview-isolation.md).

## Related

- [Threat model](../security/threat-model.md) — which boundaries are trust boundaries, and this one is not
- [Presentation layer](presentation-layer.md) — the view models themselves
