# Process model

**Owns:** D-2, D-119, D-145, FR-25, FR-26.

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

**Contestable because:** toolkit residue is not measured anywhere yet. On macOS it has an upper bound; on
Linux it has nothing, and that is the weakest number in this documentation set — GTK4's renderer loads a
graphics driver stack with no clean in-process release path. If measurement shows Linux residue far above
the macOS figure, the two-process design returns as the answer for that platform, and a per-platform
process model would be worse than either uniform answer. What *far above* means is
[stated below](#what-reopens-this-decision-on-linux). See [roadmap](../product/roadmap.md).

The macOS bound comes from the [runs the memory limits were derived from](../runtime/memory-pressure.md#the-derivation).
At L3, once idle, no engine process remained and Sift held between 57 and 125 MB with the scale corpus
open. Over the small fixture corpus alone it had held about 41 MB. The smaller figure is the better bound
on what a second process could have returned, and it still contains the core's own floor. **It is
inconclusive about this decision.** The residue inside a bound of about 41 MB may be 30 MB, or less, or
more, and nothing measured separates it from the core's floor. The trigger quoted above was written for
the earlier two-process decision, where a delta as small as 30 MB was the reason to come back to one
process. So a small residue supports this decision, a large one counts against it, and this figure shows
neither. Separating the two needs the core's floor measured without a toolkit in the process. Linux is
still the platform that decides whether this decision stands.

### What reopens this decision on Linux

The question a Linux measurement has to answer is whether one process can meet NFR-8 there. NFR-8 already
has a limit, 90 MB, so the test uses it instead of a new number. **Like every figure here it is a hypothesis
until somebody measures**, and nothing has been measured on Linux.

Two quantities, each the worst of at least five runs, as PSS, taken
[where a Linux figure counts](../product/platform-baseline.md#d-142--linux-means-gnome-on-x86-64-from-the-flatpak):

- **The residue**: what a program that does nothing but open a GTK4 window, draw it, destroy it, drop its
  caches and collect its allocator still holds, above the same program that never opened one.
- **The core's floor**: what the core holds at idle with the scale corpus open and no toolkit in the process.

| Result | Meaning |
|---|---|
| The residue alone is over 90 MB | **This decision reopens.** No improvement to the core could bring one process under the limit |
| The core's floor is at or under 90 MB, and the two together are over it | **This decision reopens.** A second process is what would bring idle back under the limit |
| The core's floor alone is over 90 MB, and the residue is not | No verdict. A daemon would miss the limit too, so this is a defect in the core, and the test is repeated once it is fixed |
| The two together are at or under 90 MB | It stands. The finished application still has to meet NFR-8 itself |

**The first row can be decided early**, by a small program and before there is a shell. The rows that use the
core's floor wait for the allocator to give freed memory back ([D-20](../runtime/memory-pressure.md), #382).
Until then the floor includes memory a second process would be holding as well.

**Reopening is not reversing.** It means this decision is taken again with a figure in hand, for both
platforms, because a different model on each is the worst of the three. macOS keeps shipping one process
meanwhile, and the Linux build waits ([D-9](../product/platforms-and-distribution.md)). NFR-9 and NFR-56 do
not enter this test: both have a window open, and a second process returns nothing then.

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
open Sift, which is the gap residency exists to close. **On Linux** there is no tray and the platform does not
say whether it is on; [the amendment below](#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back)
says what changes.

The Linux mechanism is the portal rather than a systemd user unit, because
[D-15](../product/platforms-and-distribution.md) distributes through Flatpak, and a sandboxed
application cannot install a unit on the host.

Residency is independent of whether a window exists. The process MUST continue to sync, apply queued
mutations, and post notifications with no window open, and MUST NOT hold a window's resources while none
is visible.

### D-119 on Linux: Settings holds the choice, and Sift cannot read it back

**Amended for Linux.** The choice is still the user's and still off by default. Three things differ, because the
[background portal](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/desktop-portal/background.c)
(its development branch of 2026-12-18, read on 2026-12-25 and not run) works differently from a login item.

**The toggle is in Settings, and is offered once when the first account is added.** There is no tray to put it
in, and [D-144](ui-shell.md)'s places cannot hold a toggle. The offer is not ticked. The same step says that
closing the window leaves Sift running, and how to quit it.

**Sift shows the last answer it was given, not the current state.** The portal has a request and an answer to
it. It has no way to ask what is set now, so another tool can remove the entry without Sift knowing. Sift
records the answer with the installation's own settings and words it as that: *asked for*, *not asked for*, or
*refused by the system*. It does not claim that Sift will start. Sift MUST NOT ask for permission to read the
desktop's autostart folder to find out, because that shows it every other application's entry too.

**A request is a write, so Sift makes one only when the user acts:** adding the first account, changing the
toggle, or trying again after a refusal. Every request to run in the background also sets autostart, and one
that leaves autostart out removes the entry. So **each request MUST carry the user's recorded choice**, and Sift
MUST NOT send one at launch as a check: that could restore an entry the user had removed somewhere else. The one
exception is a login launch under a recorded refusal, below, where the entry has just shown that it exists.

**Consent is Sift's own question.** On the source read, the portal shows a dialog only if the stored permission
says to ask. With nothing stored it grants the request and records it. So the answer to a request is not
evidence that a person agreed to anything.

**A login launch says that it is one.** The entry carries an argument that marks it, and does not use D-Bus
activation, whose request looks the same as the user opening Sift. As on macOS, a login launch opens no window
when an account exists. If Sift is already running, it exits without asking the running one for a window.

**A refusal means closing the last window quits.** Where the user has turned off background running, the portal
kills the process, with no warning to it, within seconds of its last window closing. Being resident is then not
possible, and pretending otherwise is what FR-25 forbids. Once Sift has been told of a refusal, it MUST say that
closing the last window will quit, and then quit in order rather than wait to be killed. **While a sign-in is
waiting for its browser, the same notice MUST also say that quitting ends the sign-in**, because the callback
[cannot be redeemed](../security/credentials.md#when-the-callback-arrives) once Sift has closed. With no portal at all
nothing enforces this, so Sift stays running, and the toggle says starting at login is not available.

**Only the user closing the last window does that. [L3](../runtime/memory-pressure.md) does not.** Memory pressure
is nobody's gesture, so under a recorded refusal L3 keeps one window open, emptied of everything it showed. That
window says its contents were closed to free memory, and that Sift stays open because the system does not let it
run without a window. Its contents come back when the person returns to it. So L3 ends nothing here either.

**For Sift's own rules, that emptied window counts as no window** until its contents come back, because it shows
nobody anything. The new-mail count in [FR-23](ui-shell.md) keeps running, and the
[filter engine](../runtime/memory-pressure.md) does not come back for it when pressure clears. Two things do count
it. Closing it is closing the last window, so that quits. And the desktop sees a window, so its background-apps
list leaves Sift out while it stays; the window is then where to open or quit Sift.

**A refusal does not remove an entry that already exists.** The portal declines the request before it touches
the entry, so turning the toggle off can fail too. The setting then says that the entry may still be there.

**A recorded refusal holds until a request is granted**, because Sift is not told when the user turns the system's
switch back on. Turning it on is therefore only half of the remedy, and Sift MUST say so wherever it reports a
refusal: the setting and the warning before the last window closes both name the switch, say to come back and try
again once it is on, and offer that. Asking again while it is off brings up no dialog and changes nothing. A
request that is granted ends the refusal at once, and closing the last window leaves Sift running again.

**A login launch under a recorded refusal asks once more**, with the recorded choice. It cannot restore an entry
somebody removed, because an entry is what started it. If the answer is still a refusal, or none comes, it exits
quietly rather than run for a few seconds and be killed. If it is granted and the choice is on, it carries on as
any login launch. If it is granted and the choice is off, the request has removed the leftover entry, and Sift
exits. So someone who turned the switch back on and never came to try again is put right at the next login that
has an entry to start from.

**What it costs:** a toggle that can be wrong and says so; and, until a retry or a login finds out, a Sift that
quits with its last window although the system would now let it stay. In the other direction, a refusal made while
Sift runs is not seen until the next request, so the first sign of it is Sift being killed after its windows
close, by the user or by L3. NFR-16 is what makes that safe for the mail; nothing makes it polite.

## D-145 — One name on the session bus, and a short list of what may be asked of it

**Chosen:** on Linux, Sift owns its [application id](../product/platform-baseline.md) as a name on the session
bus, and holds it before it opens any database. Everything that reaches a running Sift from outside arrives
through that name, and only these can be asked for:

- open the window, or open a given message or a given account's sign-in;
- pause sync, or resume it;
- quit;
- take an address on Sift's own URI scheme, which is a sign-in's callback or the test of the route that precedes
  one. [D-36](../security/credentials.md#d-36-on-linux-the-desktop-delivers-the-callback-and-sift-tests-that-first)
  owns what becomes of it. An address on any other scheme is discarded.

**Rejected:** a lock file, with or without a socket beside it; carrying on as an ordinary process when the name
cannot be had; publishing the whole action register on the bus.

**This is not a listening socket, and [NFR-24](shell-boundary.md) is not relaxed for it.** The socket belongs to
the bus, which the user's session runs whether or not Sift is installed. Sift connects to it as a client, and
owning a name asks the bus to pass on messages addressed to it. Sift never binds an address and never accepts a
connection. When Sift is not running, the bus starts it as an ordinary process that then connects in the same
way. **Two neighbouring mechanisms are forbidden**, because each does give Sift a listener: running a private bus
server inside the process, and being started by a service manager that hands over an open listening socket.

**What the rule does not buy is privacy from other programs of the same user.** Any of them can send those
requests. The [threat model](../security/threat-model.md) counts this name as reachable and what arrives on it as
untrusted, and the short list is the defence. **Nothing on it asks for a change to mail, and nothing on it answers
the caller with any.** One change can follow from it: a message opened this way is an open like any other, so if it
renders and stays in a focused window for the dwell, [D-52](../mail/mutations.md) marks it read. That is accepted
rather than prevented. A notification uses the same request, and a message read from one should count as read; the
message is on screen while it happens; and marking it unread puts it back. An identifier Sift does not
recognise opens the window and nothing more. The toolkit publishes an application's actions, and those of its
windows, on the bus unless told not to ([GTK's source](https://github.com/GNOME/gtk/blob/9fae511e7704325280fa6e5a3ad2d48a6bb5ed52/gtk/gtkapplication-dbus.c),
read on 2026-12-25), so an archive or delete bound in the usual way would be callable by anyone. Those MUST NOT be
published, and a check on a running build has to show it.

**A second launch** finds the name taken, asks the running Sift to open its window, and exits without having
opened a database. It MUST NOT be able to take the name over from the running one.

**With no session bus, Sift does not start**, and says why. GLib's default is to carry on as if it were the only
copy ([source](https://github.com/GNOME/glib/blob/3bf410cbd8575c6f6d166c21e06151f4712d45dd/gio/gapplicationimpl-dbus.c),
2026-12-24), which would put two processes on one store.

**Activation after exit** needs the desktop entry and a bus service file with the same name, both exported by the
package. A start caused by a notification or by the launcher is the user acting, so it is an ordinary launch: it
does not depend on D-119's choice and does not change it. Quitting stays quit until then.

**What the package needs** (for #392). No permission beyond Flatpak's defaults is needed for D-144, D-119 or this:
[Flatpak](https://docs.flatpak.org/en/latest/sandbox-permissions.html) already lets an application own its own
name and talk to the portals. Flathub
[never accepts](https://docs.flathub.org/docs/for-app-authors/linter) a manifest asking for the whole session bus,
or for a portal by name. Both pages were read on 2026-12-25. The package does need the desktop entry, with its
two actions and the [scheme it claims](../product/platform-baseline.md), and the service file.

**What it costs:** Sift cannot run in a session without a bus, which a bare window manager may not have.

**Contestable because:** pause and quit are callable by any program the user runs, and a hostile one could keep
sync paused. It could also simply kill the process, so the list gives it nothing it lacked; and the status line
shows a pause, which a kill would not.

## FR-25 — Quitting must be unambiguous

"Close the window, keep syncing" and "quit entirely" MUST be distinct, clearly labelled user actions.
Neither MUST be the silent consequence of the other. A user who believes they have quit the application
and finds it still resident has been misled; this is the single most likely source of user distrust in
the whole design.

A single process makes this easier to express than the two-process design did, because closing a window
on a still-running application is ordinary platform behaviour rather than something to explain. Closing
the window sheds the shell; quitting terminates the process and stops sync. The always-on surface that
expresses both is the menu-bar or tray presence — see [UI shell](ui-shell.md), and
[D-144](ui-shell.md#d-144--on-linux-the-always-on-surface-is-three-places-the-desktop-already-has) for what that
is on Linux. **Where the system does not let Sift run without a window**, closing the last one does quit it, and
Sift says so first: the two actions have become one there, and what this requirement forbids is that happening in
silence.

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
