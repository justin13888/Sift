# UI shell

**Owns:** D-1, D-144, D-151, FR-6, FR-22, FR-23, FR-24, NFR-1, NFR-2, NFR-6, NFR-7, NFR-27.

## D-1 — Native shell per platform; a web engine only for message bodies

**Chosen:** Swift and AppKit on macOS, GTK4 and libadwaita on Linux, with a shared Rust
[presentation layer](presentation-layer.md) beneath both. WebKit is used only to render message bodies.
**Rejected:** a web UI hosting the entire interface in a web engine.

**Why — and note that memory is the weakest of the three arguments:**

1. **Idle energy.** A native view hierarchy with nothing invalidated does *nothing* — no wakeups, no draw.
   A web engine with any CSS transition, animation callback, intersection observer, or timer keeps a
   compositor and an event loop alive. A web UI can be disciplined into near-zero idle, but that discipline
   must be maintained forever, across every dependency, and one careless transition on a hover state
   reintroduces the cost. For an app whose primary requirement is background residency on battery, this
   asymmetry outweighs the footprint difference.
2. **Scroll at scale.** Native list-view cell reuse is decades-mature and yields momentum, rubber-banding,
   and live resize for free. Virtualizing 100,000 rows in a web engine is achievable but is a continuous
   fight, and it degrades under precisely the conditions that matter here: memory pressure and background
   throttling.
3. **Memory.** Roughly a 30–40% reduction while the window is open. Meaningful, not order-of-magnitude —
   and a hypothesis to be validated against the [reference environment](../product/reference-environment.md),
   not a measurement.

Native input handling, text composition, RTL and CJK text, system text services, drag and drop, and screen
reader support all work by default in a native toolkit and are a permanent approximation project in a web
UI.

**What it costs:** two shell implementations. That cost is halved by putting list windowing, selection,
sort and filter, formatting, thread collapsing, and search-result assembly in the shared Rust presentation
layer, so the shells bind and lay out rather than decide.

**Contestable because:** it is roughly 2× the UI work, and this document reverses an earlier decision that
went the other way. Revisit only if P0 measurement shows the memory delta under ~50 MB *and* a genuinely
zero-wakeup web UI can be demonstrated.

## The scaffold this decision rejects is abandoned, not merely disfavoured

D-1 rejects a web UI as an *option*. That is not the same as removing the one that exists, and the
distinction cost the project nothing while no code was being written.

**The repository's Tauri, React and Vite application is abandoned outright**, along with the Bun
toolchain and lockfile beside it and the Linux GTK3 development container that was the only declared
environment for a macOS-first product. None of it is a starting point, a reference, or a prototype to
migrate from. It is removed, and the documentation says so here rather than leaving an implementer to
infer it from a rejected alternative.

Saying it explicitly matters because the scaffold is not merely off-strategy — it breaks three things at
once, two of them gates that admit no phase in which they are allowed to fail:

- **D-1**, directly. It is the rejected option, running.
- **NFR-24**, which [shell boundary](shell-boundary.md) makes absolute with no carve-out. The
  development server binds a listening socket, and NFR-24 is a *Standing* gate — true of the first
  commit and every commit after — so a build that starts there is in violation before it does anything.
- **NFR-20**, whose disabled-at-the-engine-level guarantee a null content-security policy contradicts in
  spirit, in the one component the product's central claim is about.

What survives is the bundle identifier, and only because
[platform baseline](../product/platform-baseline.md) has since reserved it deliberately. Nothing else in
the scaffold is inherited.

## The Linux shell is native too

**GTK4 and libadwaita, natively, on Linux.** This was previously left open, to be settled at the end of
P2. [D-2](process-model.md) settles it earlier and in one direction, because a single process changes the
arithmetic: the chrome now lives in the process that must stay resident. A web UI there would hold a web
engine in memory permanently, for the interface, in an application whose central claim is that the engine
is disposable — see [overview](overview.md). The option is not merely worse than it was, it contradicts
the premise.

What remains true is the cost. A second native shell is a second full UI implementation rather than a
recompile, and GTK4's renderer sets the Linux idle floor through the toolkit residue D-2 accepts. Neither
is a reason to host an engine instead.

## D-151 — A shell draws, words and reports, and the core decides

**Chosen:** a shell holds four things: views, words, facts only its platform can tell it, and the state of
its own windows. A choice that would come out the same on another toolkit belongs in the core. One already
in the macOS shell moves when moving it is worth doing for macOS alone, and otherwise waits with its reason
written down. What Linux has yet to draw is not listed item by item.
**Rejected:** moving every decision now; moving none until the Linux shell needs it; a parity column or
backlog kept per state and per action; a rule that a macOS change must also touch the Linux shell.

**Why a rule is needed when D-1 already says it.** D-1 has the shells *"bind and lay out rather than
decide"*, and the macOS shell still accumulated decisions, one at a time and each reasonable. The second
shell pays for every one: it is written again in another language, and the two copies then disagree
silently. Several of the copies already disagree with the core on macOS alone, which is why the ones worth
moving are worth it without Linux.

**The test is whether the answer depends on the toolkit.** Which of two reasons an account needs attention
does not. Whether a row stays expanded while a filter is showing is about this window and stays, although
the second shell may want the same behaviour. *Words* stay under [D-56](presentation-layer.md) however much
logic picks between them, because the choice of words is the shell's.

**What a macOS change must do**, which is all that is asked of it:

- Put a new decision in the core. If it has to be in the shell, put it in a file of its own that uses no
  toolkit, and give that file one line in the macOS shell's own list of decisions, saying why it is there.
- Give a new state its row in the [state register](state-register.md), a new action its entry in
  [D-98](ui-surface.md)'s list, and a new setting its row in [D-101](ui-surface.md)'s tables, in the same
  change.
- Handle each of them in the macOS shell, because it ships. Every shell that ships MUST handle every one.
- Do nothing for Linux. Those three lists already are what the Linux shell owes, and it owes nothing that
  is not in them, apart from the states the register names as still having no row.

**What is checked.** A gate requires a line in the list for every file of the macOS shell that uses neither
the toolkit nor the core's boundary and is neither a file of words nor generated. It refuses a line whose
file is gone, and one that does not say what is decided, what becomes of it and why. Such a file is a
decision nearly by construction: with the views and the data taken away, the logic is what is left. It
exists because somebody lifted it out to test it, so the gate asks at the one moment the question is cheap
to answer.

**What it costs:** a line of prose with each such file, and a list that a person has to keep honest, since
the gate can tell that a reason is there and not whether it is a good one.

**Contestable because:** the gate cannot see a decision written inside a view, which is where most of them
are, and an author who wants to avoid the line can leave it there. A check that looked inside the views
would have to guess, and one that guesses wrong on ordinary work is switched off. Review covers the rest,
with the list to compare against.

## Requirements

**FR-6.** The message list MUST be virtualized, showing sender, subject, snippet, date, flags, an
attachment indicator, and thread count. Sorting by date is required; grouping by thread MUST be
toggleable. How an opened thread is then presented — native rows over a single body view — is
[D-54](../rendering/webview-isolation.md), which decides it on isolation and memory grounds rather than
presentational ones.

**FR-22.** A menu-bar or tray presence is the always-on surface, offering at minimum: open, quit, and
pause sync. See [process model](process-model.md) for the quit semantics it must express, and
[D-58](../runtime/network-conditions.md) for what pausing does — which is defined once, as a policy tier,
so that this requirement and FR-36's cap three phases later cannot mean different things by one word. On macOS
it is a menu-bar item. What it is on Linux, where the supported desktop shows no tray icons, is
[D-144](#d-144--on-linux-the-always-on-surface-is-three-places-the-desktop-already-has).

**The shell has two lifetimes, and FR-22 is the requirement that proves it.** A menu-bar or tray presence
must exist when no window does — that is what "always-on surface" means, and FR-2 and FR-25 are both
specified in terms of it. But a shell described as *created with a window and destroyed with it* has no
state in which it can hold one, so on the previous reading the tray either does not exist when it is
needed or is held by the core, which would put AppKit in the layer
[presentation layer](presentation-layer.md) requires to have no widget toolkit in it. Neither is
acceptable and the choice between them was never made.

**The resolution is that "shell" names two things with different lifetimes, and they are separated here.**

- The **application shell** is resident for the life of the process. It owns the menu-bar item, or on Linux
  the status line and the actions the desktop may call (D-144), the application menu, notification
  delivery, and the [D-67](view-protocol.md) host callbacks. It holds no view hierarchy, no window, and
  nothing authoritative.
- A **window shell** is created when a window opens and destroyed when it closes, and is what every
  existing statement about the shell being disposable is about.

This costs nothing structurally and it is not a new component: the application shell is the small amount
of native code that must already exist for a process to be an application at all on either platform. What
changes is that it is named, so that "the shell is destroyed" has one meaning. **L3 in
[memory pressure](../runtime/memory-pressure.md) destroys every window shell and not the application
shell** — which is what that tier already intended, since a tier that removed the tray would make the
application unreachable in the state it is trying to survive, and its own text says L3 *"terminates
nothing"*. On Linux, where the system has refused to let Sift run without a window, one emptied window
stays as well, [for the same reason](process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back).

**The application shell is still shell code, and the toolkit boundary is unmoved.** The core does not
link AppKit; the resident native code sits above the C ABI like the rest of the shell. That is the whole
point of separating the two lifetimes rather than moving the tray downward.

**Windows are plural, and several requirements already assume it.** NFR-42 releases the filter engine when
the *last* window closes, and L3 in [memory pressure](../runtime/memory-pressure.md) destroys the shell
view hierarchy — which is every window, not one. Stating it here rather than leaving it implied matters
because the two read differently on a single-window reading and identically on a multi-window one, and the
resident layers beneath are shared by all of them: a window is a view onto the
[presentation layer](presentation-layer.md), never an instance of it. Anything scoped to "a window" that
is really scoped to "any window open" MUST say the latter.

**FR-23.** Native notifications for new mail, with per-account and per-folder rules and a global quiet
mode.

**"New mail" needs a definition, and the obvious one is wrong.** A message is new when it was
**delivered** — discovered by a delta as an arrival — **and was unread at that moment**, and not
otherwise. A message
merely *discovered* is not new: [D-53](../mail/sync-engine.md)'s backfill discovers half a million of
them, NFR-18's cursor recovery rediscovers a mailbox, and the IMAP full-scan path rediscovers everything
every time. Without the distinction the first thing a new account does is post fifty thousand
notifications, and it does it worst on the server that was already degraded.

**That distinction is a property of the delta path and MUST be recorded from P1**, even though this
requirement is gated in P4. It cannot be reconstructed later: knowing whether a message arrived or was
merely seen for the first time requires having been there, and recovering it after the fact would mean the
resynchronization NFR-18 exists to avoid.

Notifications are coalesced per account on the [scheduler](../runtime/scheduling.md)'s existing tick
rather than posted per message, which costs no wakeups beyond the ones already being taken.

**Across accounts, the same message is announced once.** The
[presentation layer](presentation-layer.md) deliberately shows cross-account duplicates in the list and
marks them as such, by comparing the [D-44](../storage/data-model.md) fallback digests at display time.
The same comparison decides notification duplicates, and it is legal for the same reason that document
gives: marking is not joining, nothing durable is written, and no candidate crosses an account boundary. A
list that explains a duplicate is honest; two banners for one message is just noise.

Activating a notification opens that message, which under FR-25 may mean opening a window on a process
that has none.

**On Linux, notifications go through the desktop's notification portal**, under D-144. Read from its
[interface](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/data/org.freedesktop.portal.Notification.xml)
on 2026-12-25, and not run:

- **The rules are Sift's, decided before anything is posted.** The portal has no idea of an account or a folder.
  Per-account rules, per-folder rules and quiet mode are the same shared code macOS uses, and quiet mode posts
  nothing rather than posting silently. The desktop's own do-not-disturb and per-application switches apply on
  top, and Sift neither reads nor overrides them.
- **One notification per account for new mail, one for signing in, and one for a change the provider refused**
  ([D-38](../mail/mutations.md)), each with a fixed identity. A later one replaces the earlier one of its kind.
  Sift itself has one more, for what D-144 says must reach a person and belongs to no account. A fixed identity
  also means Sift can always withdraw it, even one posted by an earlier run: removing an account under
  [FR-4](../mail/accounts.md) withdraws all three, and signing in withdraws its own. Quiet mode does not hold back
  the sign-in notification or Sift's own, since neither is about new mail.
- **The new-mail count is a running one, and the Linux shell keeps it.** The layer still delivers what one
  scheduler tick brought in, on both platforms ([D-67](view-protocol.md)'s seventh entry). macOS posts that number
  as it comes, because its notifications stack. On Linux a later one replaces the earlier one, so the tick's number
  alone would erase mail the person was never shown. The resident application shell therefore adds each delivery to
  one number per account, and starts it again when that notification is opened, while any window is open, and when
  the account is removed. The [emptied
  window](process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back) L3 can leave
  does not count as open here: it shows no mail, so the count runs on until its contents come back. The number is
  held in memory only and is lost when Sift exits. The notification stays up, and the next run's first delivery
  replaces it with a count that starts from that delivery. So the wording says how many messages *arrived*, never
  how many are unread. Rejected: storing the count, a durable write per tick for a number the message list makes
  exact as soon as it is opened; and keeping it in the layer, which would change what macOS receives.
- **A notification outlives the process.** Activating one after Sift has exited starts it, on that message or
  that account's sign-in. It carries identifiers and nothing else. If the message or account is gone, Sift opens
  its window and says so.
- **A refusal may be invisible.** The portal reports it when it refuses a notification itself. Whether it reports
  a desktop's own per-application switch is unverified, and nothing says it does. So a notification is never the
  only place a needed sign-in appears; the status line and the account's condition carry it too. Linux shows no
  permission prompt for notifications, so Sift does not say it is about to.

## D-144 — On Linux the always-on surface is three places the desktop already has

**Chosen:** on Linux, FR-22's "tray presence" is not an icon Sift draws. It is these three together, none of
which needs a window or an extension:

| Place | What it carries |
|---|---|
| **The desktop's background-apps list**, with one status line Sift supplies | open, quit, and what Sift is doing or what is wrong |
| **The application's own menu in the launcher**, from its desktop entry | pause sync, resume sync |
| **A notification** | what must reach the person rather than wait to be looked for: an account needs signing in again, the credential store cannot be read, or Sift was updated and needs restarting |

Whatever is there, **starting Sift again opens its window**, and the window's own menu holds pause, resume and
quit. That is the fallback on a desktop with no background-apps list.
**Rejected:** a StatusNotifierItem as the surface, alone or beside these; a notification that stays up for as
long as Sift runs; asking the user to install a GNOME extension; dropping pause from Linux.

**Nothing here has been run.** No Linux build exists. What follows was read on 2026-12-25 from the projects' own
source and documentation, and each statement about a desktop's behaviour is a hypothesis until the packaged
application shows it. So [D-9](../product/platforms-and-distribution.md#go-to-build)'s question about quitting and
signing in with no window open has a designed answer, and still needs a demonstrated one.

**What GNOME's list does** ([source](https://github.com/GNOME/gnome-shell/blob/119761e55a61a56d1098ef1bb402cd7da60bf3cf/js/ui/status/backgroundApps.js),
GNOME Shell's development branch of 2026-12-21; the quit and lock-screen behaviour is also in release 50.7).
It lists sandboxed applications that are running with no window. Each entry has a name, an icon and the
application's status line. Pressing the entry opens the application. Its close button asks the application to
run an action named *quit*, and ends it by force if that request fails. **An application cannot add an action
of its own to the entry**, so pause has to live somewhere else. The list is hidden while the screen is locked.

**Why the launcher menu for pause.** GNOME Shell shows a desktop entry's own actions when the application's icon
is right-clicked, whether or not it has a window
([source](https://github.com/GNOME/gnome-shell/blob/119761e55a61a56d1098ef1bb402cd7da60bf3cf/js/ui/appMenu.js)).
[The specification](https://specifications.freedesktop.org/desktop-entry/latest/extra-actions.html) is shared
by other desktops. The entries are fixed text, so both *pause* and *resume* are always offered. Each is
[D-95](../runtime/network-conditions.md)'s gesture and is harmless when there is nothing for it to do. Quit is
not repeated there: GNOME adds its own while a window is open, and starting Sift only to quit it is no use.

**Why not a StatusNotifierItem.** The supported desktop does not show one
([D-142](../product/platform-baseline.md)), so it could only be a second surface for a desktop nobody tests.
It would also need a permission the three places do not. If Plasma is ever supported it is the first thing to
reconsider, because Plasma shows one and it can hold a real menu.

**Why not a standing notification.** The
[notification portal](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/data/org.freedesktop.portal.Notification.xml)
allows one that cannot be dismissed only while the application has a window, which is the reverse of what is
needed. One that can be dismissed is gone after the first time it is.

**The status line says one thing**, because the
[background portal](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/data/org.freedesktop.portal.Background.xml)
allows a single line of at most 96 characters. **It has no list of faults of its own.** It is a rendering of the
two sets that already exist, [D-49](../runtime/failure-model.md)'s account conditions and
[D-71](lifecycle.md)'s process conditions. Each member of either MUST have a line, checked when the shell is built
as [D-66](view-protocol.md) requires, so a condition added later cannot be left out. The first of these that
holds is shown:

1. *needs authentication*, the one condition D-49 says MUST reach a person with no window open;
2. a process condition whose answer is to refuse, because Sift then cannot do part of its job whatever each
   account says: with no scheduler nothing syncs, and with no URI scheme nobody can sign in;
3. the worst remaining account condition, in D-49's own order. Being offline is no condition of an account, and
   goes just above *recovering*, since a backfill with no network is not progress;
4. a process condition whose answer is to degrade;
5. Sift was updated and needs restarting, FR-26;
6. Sift is checking for mail, or has no account to check.

**So "checking for mail" is said only when every account is healthy, the network is up, and nothing is wrong with
Sift itself.** An account that is unreachable, refused, degraded or waiting on the person can never read as working.
A line about accounts says how many of them it covers, which is also how D-95's *some accounts are paused* is told
from all of them. Where something else on the list holds as well, the line ends by saying there is more to see in
Sift, so a paused account does not hide an unreachable one. Both have to fit in the 96 characters.

It names no account, address, sender or subject, because the desktop publishes it to every program in the
session. It is sent when it changes and never on a timer. A failure to send it changes nothing else.

**Each thing a person needs, with no window open:**

| Need | On GNOME | With no background-apps list |
|---|---|---|
| Open | the list, the launcher, or a notification | the launcher |
| Quit | the list's close button | open the window, then its menu |
| Pause, resume | the launcher icon's menu | the same menu where the desktop shows one, or the window |
| Sign in again | the notification; the status line says so too, and opening Sift shows the account's condition | the notification, or opening Sift |

Signing in opens a window. FR-2 requires that the person is *reached* with none open, not that they finish there.

**Everything [UI surface](ui-surface.md) gives the always-on presence has a place here, except undo:**

| What | Where on Linux, with no window open |
|---|---|
| Account conditions, D-49 | the status line; opening Sift shows which account, why, and what to do. *Needs authentication* also has its notification |
| Process conditions, D-71 | the status line; opening Sift explains it. A credential store that cannot be read also has a notification, because [failure model](../runtime/failure-model.md) requires it to be raised as a failed sign-in is |
| The FR-26 restart prompt | a notification, and the status line; opening Sift shows the prompt |
| Quarantined and expired intents | the status line, as D-49's *attention*; opening Sift shows the queue |
| FR-16 conflict notices | the notification for a refused change, above |
| Undo | **nowhere: it needs a window** |

The credential store and the restart share **one notification that belongs to Sift rather than to an account**. If
both hold it says the first. It is withdrawn when neither does, and a start withdraws one an earlier run left if it
is no longer true. Pressing it opens the window.

**Undo is a Linux exception.** A button on a notification would have to call Sift over the session bus, and
[D-145](process-model.md) lets nothing there ask for a change to mail. What the person loses is undoing from outside
a window. Closing the window does not end the countdown, since [D-86](../mail/mutations.md) keeps it in the layer,
so opening Sift again in time still offers it. After that the message can still be put back by hand.

**With no background-apps list there is no status line either.** There, what has a notification still reaches the
person, and everything else waits until they open Sift. That is a loss on a desktop
[D-142](../product/platform-baseline.md) does not support, and it is not hidden: nothing there says all is well.

**What it costs:** pause is a right-click away on an icon, which is harder to find than a menu that is always on
screen, and it cannot show whether sync is paused. The list's close button is an unlabelled cross, so FR-25's
clear label rests on the status line above it and on the wording in the window. The list also takes a few
seconds to show Sift after its last window closes, because the portal checks twice before it believes it.

**Contestable because:** three places are harder to explain than one icon, and the person this serves worst is
the one who wants to pause. If GNOME ever lets an application add an action to its entry, pause moves there. If a
trial shows people do not find the launcher menu, the honest answer is pause in the window alone, not an icon
most of them would never see.

## First run

Nothing else specifies what happens before an account exists, and one requirement already depends on a
screen that was never described: FR-3 in [accounts](../mail/accounts.md) says "the setup interface MUST
say which lookups it will perform before performing them".

**The account-less state is the add-account flow**, not an empty inbox with a hint in it.

**No permission is requested before the action that needs it.** Contacts access is requested when a name
would first be resolved under [D-41](presentation-layer.md), not at launch; notification permission when
the first account is added; background residency is asked for explicitly, in FR-25's own terms, rather
than assumed by a client that intends to keep running after its window closes. The reason is that a
platform records a refusal persistently and D-41 already accepts that a refused permission means the
feature is absent — so a prompt asked at the wrong moment is not a bug to fix later, it is a cohort of
users who will never have that feature.

**First run states that Sift does not send mail**, and what [FR-41](../product/scope.md) does instead. It
is the product's largest adoption objection and the answer is one sentence; a user who discovers it by
looking for a reply button has already formed the wrong impression.

**FR-24.** Every action MUST be reachable from the keyboard without a pointer, including a command
palette. This is a hard requirement, not a power-user affordance — it is also what makes the app testable
without UI automation.

**NFR-27.** The message list, the reader, and message body content MUST all be navigable and announced by
a screen reader. Body content is rendered in a web engine, so this requirement crosses into the
[rendering pipeline](../rendering/pipeline.md).

**NFR-27 covers the chrome around them, not only the three panes.** A shell meets it when:

- **every interactive control a shell draws itself** has a role, a name, help that says what it does,
  and a press action a screen reader can invoke — a badge that only a pointer can open is a badge a
  screen-reader user cannot read;
- **a change of state the user did not cause from where the keyboard is, is announced once**: a
  search's outcome replacing the list behind the field, a condition arriving, the undo toast appearing,
  an account's status changing into or out of a condition, and the reader failing or finishing a load.
  What changes per keystroke or per tick, and an account's routine turns between syncing and synced,
  is not — a screen reader that speaks every one of them is one the user turns off;
- **every piece of text is sized from the platform's text styles**, never a fixed point size, so the
  system's text-size setting reaches the chrome as the larger-text bullet below requires it to reach
  the body;
- **the Tab order is stated, not derived from geometry**: sidebar, list, reader, search, and round
  again. A search field in the window's toolbar sits above every pane, and a derived order visits it
  first.

**A search's status belongs beside the search field, not in the pane it replaced.** The field says
what was asked, so its neighbour says the answer at a glance — the scope and the count — and opens
the rest on demand: how the query was read, what in it was not understood, what the search could not
look at, and the retry. The list itself says at most one quiet line when a search finds nothing.
Sentences stacked in the list's column read as a wall of text in the middle of the window, a pane away
from the question.

**The system's other accessibility preferences are honoured too, and two of them reach decisions made
elsewhere.** [Dark mode](../rendering/dark-mode.md) says the shell follows the system light or dark
appearance natively and calls that free in both toolkits; that is true of light and dark and not of the
rest.

- **Reduced motion** is the one with a design consequence rather than a presentational one, because
  [D-38](../mail/mutations.md)'s animation carries meaning. That document owns the answer.
- **Increased contrast** applies to the shell natively, and MUST also raise the threshold the dark
  transform's contrast repair targets — a user who asked the system for more contrast has not asked for it
  everywhere except inside the message.
- **Larger text** must reach the message body as well as the chrome. The body is a separate document that
  inherits nothing from the platform's text-size preference, so the scaling is applied through the base
  stylesheet [platforms and distribution](../product/platforms-and-distribution.md) already requires — the
  same place the font fallback chain is pinned. Without that, "larger text" enlarges everything except the
  mail, which is the part the user was trying to read.

This is the argument the [roadmap](../product/roadmap.md) already makes for NFR-50 against NFR-27, applied
to a third case: the *structural* half — a body that can scale, a reconciliation that reads without
motion, a contrast target that can move — is a P1 shape decision, even though the screen-reader work it
sits beside is genuine P4.

## Performance targets

Hypotheses, to be validated against the [reference environment](../product/reference-environment.md).

| ID | Target | Method |
|---|---|---|
| **NFR-1** | Cold start — process launch to interactive list — under 400 ms at p95. Opening a window on an already-resident process is bounded by NFR-2, not this | instrumented trace |
| **NFR-2** | Warm folder or account switch under 50 ms at p95 | frame timing |
| **NFR-6** | List scroll sustains 60 fps, 120 where available; zero dropped frames over a 10,000-row fling | frame capture |
| **NFR-7** | Triage action reflected in the UI within 16 ms, optimistically, before any network round trip. **Permanent delete is excluded**, for the reason below | trace |

NFR-7 is a consequence of the [optimistic mutation model](../mail/mutations.md), not an independent
achievement — and it therefore inherits that model's single exception. Permanent delete is confirmed
before it is issued and is **not** applied optimistically, because there is no compensating intent for
destruction; [mutations](../mail/mutations.md) owns that reasoning. Stated without the exclusion, NFR-7
reads as a promise over every FR-13 intent that one of them cannot keep by construction, and a test
written from this row alone would fail on the one mutation the design deliberately made slow.
