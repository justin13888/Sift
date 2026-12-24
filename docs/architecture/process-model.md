# Process model

**Owns:** D-2, D-119, FR-25, FR-26.

## D-2 — One resident process, with a disposable web engine content process

**Chosen:** a single resident application process holding both the core and the native shell, with the
web engine's content process created on demand and destroyed when no message is being read.
**Rejected:** a long-lived core daemon plus a separately launched, disposable UI process.

**Why.** This reverses an earlier position, and the reasoning that produced the original answer is what
tells a future reader when to revisit. The two-process design rested on the claim that a single process
could hide its window but "cannot return the web engine's address space". **That claim is false on both
target engines.** WebKit is multi-process: a body view's content runs in its own process, and destroying
the view returns that memory regardless of how many processes Sift itself has. This document
contradicted [webview isolation](../rendering/webview-isolation.md) and
[memory pressure](../runtime/memory-pressure.md), both of which already said so.

What a second process would actually have bought is the ability to return **toolkit residue** — whatever
AppKit or GTK4 leaves resident after its window is destroyed, once caches are dropped and the allocator
is purged. That is a real quantity, but it is far smaller than a web engine, and it falls near the
revisit trigger the earlier decision wrote for itself: a delta "on the order of 30 MB rather than 150 MB".

Removing the second process also removes a local socket and its wire contract, schema versioning across
that socket, peer-credential verification, daemon activation and supervision, and **version skew as a
category**. That is a subsystem's worth of machinery deleted, not a simplification at the margin.

**What it costs:** the deepest shed tier can no longer terminate anything, so the idle floor is set by
toolkit residue rather than by a process that never linked a toolkit — see
[memory pressure](../runtime/memory-pressure.md). A crash in shell code now takes sync down with it,
bounded by NFR-16 in [mutations](../mail/mutations.md).

**Hostile image bytes do not add a process.** The resource broker reads image bytes in this process to
classify them for the dark transform, which puts attacker-controlled input in the half of the system that
holds sync state and credential material. That was [Q-14](../open-questions.md), and one of its answers
was a sandboxed decode helper — this decision's second process, arrived at from the rendering side. It is
answered instead by a constraint on [D-29](../rendering/content-blocking.md#where-the-bytes-are-decoded):
every decoder on that path is memory-safe, a format without one is served to the engine unclassified, and
a decoder panic is caught per image request under D-47. The process count stays one; the backstop is
weaker than a sandbox, and if the formats mail carries turn out to be mostly ones without a safe decoder,
that answer reopens here.

**Contestable because:** the toolkit-residue figure is measured on one of the four platform and
architecture pairs P0 owes, and only provisionally. The Linux figure is still the weakest number in this
documentation set — GTK4's renderer loads a graphics driver stack with no clean in-process release path.
If P0 measurement shows Linux residue far above the macOS figure, the two-process design returns as the
answer for that platform, and a per-platform process model would be worse than either uniform answer. See
[roadmap](../product/roadmap.md).

The first figure is macOS on Apple silicon, from the provisional interim rig in the
[reference environment](../product/reference-environment.md), and so it passes no gate. At L3 the whole
process held about 45 MB, and the one engine process that outlived every window about 12 MB. See
[memory pressure](../runtime/memory-pressure.md#provisional-figures). That is an upper bound on what a
second process could have returned, because it contains the core's own floor as well. **It is inconclusive
about this decision.** The residue inside a bound of about 57 MB may be 30 MB, or less, or more, and
nothing measured separates it from the core's floor. The trigger quoted above was written for the earlier
two-process decision, where a delta as small as 30 MB was the reason to come back to one process. So a
small residue supports this decision, a large one counts against it, and this figure shows neither.
Separating the two needs the core's floor measured without a toolkit in the process. Intel and Linux are
unmeasured, and Linux is still the platform that decides whether this decision stands.

## Lifecycle

Background residency, where the user turns it on, MUST use the platform's own per-user mechanism — a
login item on macOS, the desktop portal's autostart request on Linux. It MUST NOT be a system-wide
service, and MUST NOT require elevated privileges.

**D-119 — Starting at login is the user's choice, off by default.** Sift MUST NOT register itself to
start at login without the user asking it to: registration is a standing claim on the user's machine,
the platform announces every one, and a claim the user did not make is the distrust FR-25 is written
against. The choice lives where the process is reachable with no window open — the tray — because
residency is a fact about the process rather than about any account, and the platform, not Sift, holds
whether it is on. A launch the login mechanism made opens no window when an account exists; with none,
there is nothing to be resident for, and it opens the add-account flow as any other launch does.
Contestable because a user who never finds the toggle gets no notifications after a restart until they
open Sift, which is the gap residency exists to close.

The Linux mechanism is the portal rather than a systemd user unit, because
[D-15](../product/platforms-and-distribution.md) distributes through Flatpak, and a sandboxed
application cannot install a unit on the host.

Residency is independent of whether a window exists. The process MUST continue to sync, apply queued
mutations, and post notifications with no window open, and MUST NOT hold a window's resources while none
is visible.

## FR-25 — Quitting must be unambiguous

"Close the window, keep syncing" and "quit entirely" MUST be distinct, clearly labelled user actions.
Neither MUST be the silent consequence of the other. A user who believes they have quit the application
and finds it still resident has been misled; this is the single most likely source of user distrust in
the whole design.

A single process makes this easier to express than the two-process design did, because closing a window
on a still-running application is ordinary platform behaviour rather than something to explain. Closing
the window sheds the shell; quitting terminates the process and stops sync. The always-on surface that
expresses both is the menu-bar or tray presence — see [UI shell](ui-shell.md).

## FR-26 — Updates

Updates MUST be delivered by the platform's own channel, signed by it. Sift MUST NOT implement a
self-update mechanism.

Because Sift ships as one binary, an update cannot leave two components at different versions — the skew
that the earlier two-process design had to detect and prevent does not arise. What remains is that the
application is resident while its bundle is replaced underneath it. Sift MUST detect that its own bundle
has changed on disk and MUST surface a restart prompt rather than continuing indefinitely against
replaced resources.

Channels are per platform and are described in
[platforms and distribution](../product/platforms-and-distribution.md).
