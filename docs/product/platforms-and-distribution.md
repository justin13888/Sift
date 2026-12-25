# Platforms and distribution

**Owns:** D-9, D-15, D-33, D-112, D-113.

## D-9 — macOS first, then Linux. Windows is out of scope.

**Chosen:** macOS ships first; Linux second, behind an explicit go/no-go decision point, whose criteria are
[below](#what-the-linux-gono-go-decides).
**Rejected:** simultaneous macOS + Windows + Linux; a go decided on judgement alone, with no criteria
written down first; one decision at the end, once the shell is written.

**Why.** Narrowing to two platforms collapses the rendering problem to a *single engine family*: WKWebView
and WebKitGTK are the Cocoa and GTK ports of WebKit, sharing WebCore, the CSS engine, and the HTML parser.
Layout behaviour converges strongly in a way it would not with Chromium in the mix. This narrowing is what
makes [D-1](../architecture/ui-shell.md) — native shells with WebKit only for message bodies — affordable,
and it removes WebView2 from the toolbox entirely.

**Contestable because:** it forgoes the largest desktop market, and it makes the Linux shell a second full
UI implementation rather than a recompile. That second shell is native — GTK4 and libadwaita, settled in
[UI shell](../architecture/ui-shell.md) — so the cost is real and accepted rather than open. The criteria
below have their own weakness: the person who decides is the person who wrote them.

### What the Linux go/no-go decides

**The Linux work is deferred, and nothing here starts it or promises a release.** This section says what
would have to be true. The maintainer decides, by amending this section with the outcome and the figures it
rests on. Criteria that are met permit a go; they do not make one.

There are two decisions, because the expensive mistake is a second shell written around a design that does
not hold on Linux:

- **Go to build** is taken before any of the shell is written.
- **Go to release** is taken before a build is offered to anyone but the maintainer. *Linux-ready* means the
  criteria for this one are met.

**A no-go stops the Linux build and nothing else.** macOS ships on its own gates either way
([D-143](roadmap.md)). The Linux build is the one thing a Linux performance or resource figure can block,
which is the exception [D-136](reference-environment.md) makes. NFR-26's macOS-versus-Linux diff is a separate
check on rendering, and [NFR-26](reference-environment.md#nfr-26--rendering-correctness-gate) says what it
blocks and when. It holds no macOS phase and not v1.

#### Go to build

Every row needs its answer, and a run that gives no verdict is not one. None of them needs the shell.

| Question | Go | No-go, and what it reopens |
|---|---|---|
| Does the hardened body view hold on WebKitGTK (#104)? | The first answer of [D-139](../rendering/webview-isolation.md)'s spike passes | Any failure. [D-3](../rendering/webview-isolation.md) reopens on Linux |
| Does the accessibility tree cross the body view (#116)? | The second answer passes | A failure. NFR-50 reopens on Linux |
| Do sizing and find work without script (#111)? | The third answer passes | A failure. [D-116](../rendering/webview-isolation.md) reopens on Linux |
| What does GTK4 keep after its window is gone (#100), and what does the core hold without it (after #382)? | One process can still meet NFR-8 | It cannot, by [the test D-2 states](../architecture/process-model.md#what-reopens-this-decision-on-linux). D-2 reopens |
| Can credentials be stored (#388)? | A mechanism that satisfies NFR-23 as written | None does. The constraint is not relaxed to get a go |
| Can a person quit, and sign in again, with no window open (#387)? | FR-22 and FR-25 have a mechanism on the [supported desktop](platform-baseline.md#d-142--linux-means-gnome-on-x86-64-from-the-flatpak) as it is installed, with no extension added | They have none |

**The memory figure is a hypothesis, like every number here.** It is NFR-8's existing limit, not a new one
for Linux, and nothing has been measured on Linux yet.

If a provider's sign-in cannot return to Sift without a listening socket (#389), that provider is absent
from the Linux build, as D-124 treats any provider with no client. It is not a no-go for the others.

#### The first build is an alpha

It is an alpha in [D-124](roadmap.md)'s sense: for the maintainer's own mailboxes, declaring no phase
complete, and held to the Standing gates. It carries at least:

- **everything P1 ships**, in the [coverage table](roadmap.md#coverage);
- **FR-4**, because an account whose credentials go into somebody's keyring has to be removable from it;
- **FR-15**, because it acts on real mail, and archiving without undo is not a fair test of anything.

Anything further is whatever is built at that revision. #394 breaks the shell into issues and may take
smaller steps on the way; a smaller step is not offered for installation.

#### Go to release

Linux is ready when all of these hold, on the packaged application and the
[supported platform](platform-baseline.md#d-142--linux-means-gnome-on-x86-64-from-the-flatpak):

- **It does what the macOS build of the same revision does.** Every FR that build ships, the Linux build
  ships. The exceptions are the ones a document records with a reason, as
  [D-141](../storage/cache-and-blobs.md) does for attachment marking. A gap nobody recorded is a no-go.
- **It meets the two rows of the [coverage table](roadmap.md#coverage) that ship no requirement**, measured on
  Linux. The Standing row applies in full, so NFR-20, NFR-21, NFR-23 and NFR-24 are among its gates. So does
  P0's: NFR-8, NFR-9 and NFR-56 are derived there, under the ceiling [D-105](roadmap.md) sets, and NFR-12,
  NFR-44 and NFR-45, the 72-hour soak, are met.
- **It meets every NFR that gates the phases the shipped FRs belong to**, measured on Linux.
- **D-139's run has been repeated on the packaged application**, as D-139 requires.
- **The package builds with no network and the channel has accepted it** (#20).

**Missing NFR-9 or NFR-56 is a no-go but does not reopen D-2.** Both are measured with a window open, and a
second process gives nothing back while its window is on screen. The answer is to fix the excess, or to
amend the limit in the open under D-105.

#### When the deferral lifts, and in what order

It lifts when the maintainer says so, and not before. Planning that writes no Linux code was never deferred
and does not wait. After that, the order puts first whatever could stop the rest:

1. **#100, in its smallest form**: a GTK window that opens and closes, with no mail client around it. It is
   the cheapest run that can overturn a settled decision.
2. **#412, then #104, #116 and #111**, the order D-139 fixes. #100's figures with a warm body view are taken
   once #104's view exists.
3. **#382, then the core's floor on Linux**: what the core holds at idle with the scale corpus open and no
   toolkit in the process, read with the instrument #100 builds. [D-2's test](../architecture/process-model.md#what-reopens-this-decision-on-linux)
   cannot say *it stands* without this figure, so a small residue from the first step is not yet a go. #382
   is a defect in shared code and is not deferred: it may land long before the rest of this list.
4. **Go to build.**
5. **The shell**, in the order #394 gives, with #411 alongside its attachments. #108 can be done at any point
   from here, because the fallback it replaces is a permitted one.
6. **The Linux half of #410, then #95**: fonts before the first Linux baseline, and the diff's threshold once
   Linux can render. The macOS half of each needs nothing on this list.
7. **#20, then go to release.**

Generic IMAP (#41) is deferred separately, on both platforms, and nothing here lifts it.

**What it costs:** a rejected design is found early only if somebody builds a probe and a measuring program
that never ship. Parity with macOS also means that each macOS feature moves the Linux release further away.

**Contestable because:** a smaller Linux release could be useful sooner. It is refused because a person
choosing Sift on Linux has no way to know which half of the documentation applies to them.

## D-15 — Distribute Linux builds via Flatpak

**Chosen:** Flatpak as the primary Linux distribution channel.
**Rejected:** distro packages against the system WebKitGTK.

**Why.** Version skew is the dominant Linux rendering risk: WebKitGTK on a conservative stable distro can
trail a rolling distro by a year or more. The [dark-mode transform](../rendering/dark-mode.md) and
[cosmetic filtering](../rendering/content-blocking.md) both depend on selector support that varies across
that range, and compiled content-rule storage requires a recent-enough engine. Flatpak pins the runtime,
which converts an unbounded compatibility matrix into one known version.

**The minimum is the engine series the pinned runtime carries**, and moving the runtime moves the minimum in
the same change. The oldest engine that merely has the interfaces Sift calls is not enough: it would admit an
engine nothing was tested on, and one that no longer receives security fixes. The shell reads the version of
the engine it is running on, not the one it was built against, before it creates the first body view.

A **minimum WebKitGTK version MUST be declared and enforced at startup**; running below it MUST fail
loudly rather than degrade silently.

Flatpak constrains more than the engine version, and two of those constraints reach decisions made
elsewhere. [D-14](../runtime/network-conditions.md) reads network state from NetworkManager over D-Bus,
which requires a permission Flathub may resist; the desktop portal's network monitor is coarser and
supplies neither the metered flag nor the link class D-14 depends on. That is
[tracked as a risk](../open-questions.md) rather than assumed away. Credential access needs a permission too: it
goes to the Secret Service on the session bus, and not through the desktop's Secret portal, for the reasons in
[D-146](../security/credentials.md#d-146--on-linux-credentials-are-items-in-the-secret-service).

## D-33 — Platform channels only; Sift never updates itself

**Chosen:** deliver through each platform's own channels — Homebrew Cask on macOS, Flatpak on Linux — from
the first release. Sift implements no update mechanism. **The Mac App Store is a deferred channel, not a
rejected one:** it does not ship with the first release, and it is reconsidered only together with the
licensing question D-113, below, reopens.
**Rejected:** a signed delta self-updater; the App Store from the first release, which would require a
contributor agreement now (see D-113).

**Why.** An application that is resident on a user's machine and reads their mail is the wrong place to
put a bespoke code-delivery path. Platform channels bring signing, transport, rollback and revocation that
are maintained by people whose job that is, and they are what users already trust for everything else.

**One path once survived this reasoning without ever having been measured against it.** Filter lists and
the sender-infrastructure list were to update from a source Sift operates, and what arrives becomes CSS
injected into every message body. That is content delivery rather than code delivery, but the gap between
the two is narrower than the words suggest, and the sentence above applies to it more nearly than to
anything else Sift does. [D-111](../rendering/content-blocking.md) measures it against this decision and
removes it: every list ships in the binary and reaches users through these same channels.

**Every address a shipped build calls is permanent.** Nothing here can make a user upgrade, so a build
keeps calling the addresses it shipped with for as long as it stays installed — and under Flatpak or a
Cask a user never upgrades, that may be years. An endpoint Sift operates is therefore a commitment to
answer at that address, in that payload format, for the life of the oldest build still in the field. It
is cheap to shape before the first release and impossible to reshape after it. The list endpoint was
where this first applied, and D-111 answers it by not building the endpoint: the first release fixes no
list address and no list payload. Two obligations stand in its place:

- **Reinstating a list endpoint reopens D-111, and the permanence returns with it.** An endpoint of that
  kind MUST carry a version in its address from the outset and serve a payload that states its own
  version, both fixed before the first build that calls it ships. Neither can be added afterwards,
  because the builds already in the field would never request the versioned form.
- **The same argument applies to every other address a build calls.** The crash-report endpoint
  [D-114](../security/privacy.md#d-114--a-crash-report-is-a-file-the-user-sends-themselves) declined, by
  making a report a file the user sends themselves, and the connectivity probe
  [D-96](../runtime/network-conditions.md) declined, are both permanent for the same reason.

The two macOS channels reach different people, and neither reaches the other's audience: Homebrew Cask is
how technically-inclined macOS users install software, while the App Store is where everyone else looks.
They differ only in packaging and entitlements, not in the process model — a consequence of
[D-2](../architecture/process-model.md), which replaced a background agent with an ordinary login item,
the sandboxed path the App Store supports. That is why deferring the store costs no architecture: the Cask
build is already sandboxed under one identity ([D-45](platform-baseline.md)), so adding the store later is a
packaging and review path, not a redesign. One difference is in what they carry rather than how they are
packaged: [D-112](#d-112--bundle-only-what-each-channels-licence-can-carry) leaves the copyleft filter
lists out of the App Store build, because that channel cannot carry their terms.

**What it costs:** until the App Store channel is reconsidered, Sift on macOS reaches only the
technically-inclined half of its audience. Under Flatpak, updates arrive when the user's system decides, so
a security fix lands on the platform's schedule rather than Sift's. Reconsidering the store later brings
back what deferring it saves: a second macOS build configuration and review-and-release path, and App
Review latency with no way to bypass it for an urgent fix.

**Contestable because:** giving up self-update means giving up any ability to push an urgent fix, in a
product whose primary adversary sends attacker-controlled input by design. If a serious vulnerability ever
needs to reach users faster than the slowest channel allows, this is the decision that prevented it.

## Licensing is a distribution constraint, and the only one that cannot be undone

Distribution through the App Store requires that Sift's copyright holder be able to license it under the
terms the store imposes, which a copyleft licence does not permit a mere licensee to do. The repository is
licensed AGPL-3.0, so this is live rather than hypothetical: the copyright holder can dual-license today
because they hold all of the copyright, and that stays true only for as long as every contribution arrives
under an agreement preserving it.

**It is the only irreversible item in this documentation set.** Every other decision here can be revisited
by amending a document. This one cannot: a contribution that lands uncovered cannot be covered afterwards
once its author is unreachable or unwilling. D-33 defers the channel that creates the constraint, and D-113
accepts that loss for every external contribution merged while it is deferred: each one is a contribution a
store build can later carry only with its author's consent or by replacing it. What D-113 keeps open is the
store for the holder's own work, and it states when the question must be answered again.

## D-113 — AGPL-3.0 only; no contributor agreement while the App Store is deferred

**Chosen:** the public licence stays AGPL-3.0, and contributions are accepted under it, inbound as outbound,
with no contributor licence agreement, no relicensing right, and no commit trailer. The Mac App Store
channel that would need more is deferred by D-33. **The agreement question reopens if and when that channel
is reconsidered, and it MUST be answered before the first external contribution that channel would need**
— that is, before the store build would contain any contribution not the copyright holder's own.
**Rejected:** requiring a contributor licence agreement now; relicensing permissively; keeping the App
Store in the first release.

**Why.** The App Store is the only thing that asks the copyright holder for more than AGPL-3.0 grants
everyone, and the first release does not use it. An agreement required now would buy a relicensing right
for a channel that is not shipping, at the price every contributor agreement carries: some contributors
decline any agreement on principle, and the rest carry a formality the first time they contribute.
Relicensing permissively is irreversible outright — every release made under it stays under it — and it
gives up the one thing the copyleft licence was chosen for: that nobody ships a modified mail client that
reads their users' mail without publishing what it changed.

**What it costs:** the store is deferred, not free. Every external contribution merged under AGPL-3.0 alone
is one the holder cannot ship under the store's terms without that contributor's later consent. So
reconsidering the channel after external contributions have landed means obtaining each author's consent
or replacing their work, and that cost grows with every contribution. While all of the copyright is the
holder's own, reconsidering costs nothing.

**Contestable because:** it trades the reach D-33 names — the macOS users who look only in the App Store —
for contributor goodwill that has not yet been tested, in a project whose [R-1](../open-questions.md)
escape hatch assumes a contributor community. If the store turns out to matter before any external
contribution lands, the agreement can still be adopted at no loss.

Whatever the answer when it reopens, it governs Sift's own copyright only. No contributor agreement can
relicense somebody else's work, so the artefacts Sift bundles but does not own and the dependency tree it
vendors — D-112 below, and [Q-21](../open-questions.md) — stand against the same channel on their own.

The versions, architectures, entitlements and permanently-consumed identifiers those channels commit Sift
to are in [platform baseline](platform-baseline.md), which owns D-45 and D-46.

## D-112 — Bundle only what each channel's licence can carry

The section above is about Sift's own copyright. This one is about the artefacts Sift ships and does not
own — the public filter lists, the fonts, and anything a list is derived from — which **no contributor
agreement can relicense**, so a single copyleft or share-alike artefact defeats the App Store channel with
that agreement fully in place. Naming them is the decision, because the names are what carry the terms.

**Chosen:**

| Artefact | What ships | Terms | Channels |
|---|---|---|---|
| Public blocking list | EasyList | dual GPL-3.0-or-later and CC BY-SA 3.0-or-later; taken under the GPL | Homebrew Cask, Flatpak |
| Public privacy list | EasyPrivacy | as EasyList | Homebrew Cask, Flatpak |
| Bundled email list | written by the Sift project, in the tree | Sift's own | every channel |
| Sender-infrastructure list | curated by the Sift project, in the tree | Sift's own | every channel |
| Application icon | original artwork made by the Sift project, in the tree; no third-party mark, symbol or template | Sift's own | every channel |
| Fonts | the set named under [font and colour divergence](#font-and-colour-divergence) | SIL Open Font License 1.1, every face | every channel |

**Rejected:** shipping the public lists in every channel and relying on the share-alike licence's
permission; dropping the App Store channel so that every build carries the same lists; replacing the public
lists everywhere with permissively licensed ones; lists whose terms forbid commercial use.

**Why the public lists split by channel.** The mature uBlock-syntax lists that FR-27 was written for are
all copyleft: EasyList and EasyPrivacy as above, uBlock Origin's own lists and AdGuard's under GPL-3.0. The
widely used list that is not, Peter Lowe's, forbids any use that makes anybody money, and a list Sift may
ship only while nobody is paid is not one it can build a channel on. The GPL option is the right one to take because
Sift itself is AGPL-3.0, which the GPL's own terms allow to be combined with GPL-3.0 work — so the Cask and
Flatpak builds carry these lists on the same footing as Sift's own code. The App Store build cannot:
the store's usage rules add restrictions that GPL-3.0 forbids a distributor to add, and the share-alike
option does not escape it, because CC BY-SA forbids applying technological measures that restrict what a
recipient may do with the material, which the store's delivery does. Dropping the channel to keep one
list set would have decided [Q-16](../open-questions.md), since answered by D-113, as a side effect of a
question about somebody else's lists; replacing the public lists everywhere would degrade the two channels
that can carry them to match the one that cannot.

**The App Store build is not left without the lists; it is left without Sift distributing them.** FR-27's
custom rules are imported from a file the user chooses, so a user who wants EasyList in that build obtains
it and imports it, and the licence governs their copy, not Sift's distribution. A subscription carried over
from a Cask installation — the two builds share one identity under D-45 — to a list the running build
does not carry is kept and shown as inactive, never silently dropped and never silently satisfied.

**Sift writes the other two lists itself.** The email list and the
[sender-infrastructure list](../rendering/sender-origin.md) are authored in the tree, so they are Sift's
own copyright and fall under D-113 — AGPL-3.0, with the contributor-agreement question deferred with the
App Store channel — rather than under this section. **Neither may be derived from a copyleft list**, since that would import the terms this
decision exists to keep out of the App Store build; an entry is justified from the provider's own
documentation or from observed mail, and records which.

**Is the compiled form an adaptation?** Treated as one, and it does not matter where it ships. The rules
compiled for the engine and the content-blocking backstop are derived from a list at build time, so they
ship in exactly the builds that carry that list, under its terms and with its notices. The stylesheet
generated from cosmetic rules is produced on the user's machine and injected into a body there; it is
never conveyed to anyone, so neither licence's distribution conditions reach it.

**Every build carries the notices of what it bundles** — each artefact's licence text and the attribution
its terms ask for, EasyList's included — and **a font is shipped unmodified**. Subsetting or otherwise
altering a face makes it a modified version under the Open Font License, which may not use a reserved font
name; shipping the published files avoids renaming them and the obligation with it.

**What it costs.** The App Store build's blocking is weaker than the other two by default. Remote content
is off until a sender is allowed, FR-29's heuristics are Sift's own and run everywhere, and the email list
is where email tracking is actually covered, so the loss falls on senders the user has already allowed —
but it is a real difference between two builds that otherwise look identical, and the one reaching the
less technical audience is the weaker one. Unmodified fonts cost install size, the CJK faces above all, and
Sift has no install-size budget that says whether that is acceptable.

**Contestable because:** a channel whose blocking is weaker by construction is a product difference the
user cannot see from the store listing. If a permissively licensed list of comparable coverage appears, or
EasyList's authors grant an exception, the split should close; if the App Store channel, which D-33 now
defers, is ever dropped outright, it closes by itself. While the channel is deferred the split is dormant:
it governs the App Store build if and when that build is reconsidered.

## Per-platform surface

The platform-specific surface MUST stay confined to the layers below. Everything else is portable Rust.

| Concern | macOS | Linux |
|---|---|---|
| App shell | AppKit | GTK4 + libadwaita |
| Body rendering engine | WKWebView | WebKitGTK |
| Background lifecycle | login item | desktop portal autostart |
| Credential storage | Keychain | Secret Service |
| Memory-pressure signal | dispatch memory-pressure source | cgroup v2 PSI |
| Network conditions | system path monitor | NetworkManager over D-Bus |
| Memory metric | `phys_footprint` | PSS |

See [UI shell](../architecture/ui-shell.md), [process model](../architecture/process-model.md),
[memory pressure](../runtime/memory-pressure.md), [network conditions](../runtime/network-conditions.md),
and [observability](../runtime/observability.md).

## Font and colour divergence

Fonts will cause more visible cross-platform difference than layout will. The same family list resolves
through different font stacks to faces with different metrics; different metrics change line wrapping,
which shifts table-based email layouts. Emoji and CJK fallback chains differ likewise.

Sift MUST bundle a font set and pin the fallback chain explicitly in the base stylesheet injected into
message bodies, rather than inheriting the platform default. The set is chosen for metric
compatibility, because a face with the metrics of the family an email names wraps the way its author saw
it, and that is what keeps a table layout from shifting:

| Family an email names | Bundled face |
|---|---|
| Arial, Helvetica, and the generic sans-serif | Liberation Sans |
| Times New Roman, Times, and the generic serif | Liberation Serif |
| Courier New, Courier, and the generic monospace | Liberation Mono |
| Calibri | Carlito |
| Cambria | Caladea |
| Georgia | Gelasio |

The fallback chain after the named face is pinned in this order: Noto Sans for any Latin, Greek or
Cyrillic character the named face lacks, then Noto Sans CJK, then Noto Color Emoji. Every face is under
the SIL Open Font License 1.1, and [D-112](#d-112--bundle-only-what-each-channels-licence-can-carry) is why that is a
requirement rather than a coincidence. A family not in the table — Verdana and Tahoma are the common ones,
and no metric-compatible face under a licence every channel can carry is known for either — resolves to
the generic family it declares. **A script outside the chain falls through to the platform**, and that is
the divergence left open: it is named here rather than discovered in a snapshot.

**This set is the rendering baseline, so it is chosen before the corpora are built.** Replacing a face
later changes wrapping everywhere that face is used, which invalidates every NFR-26 snapshot at once.
**So the faces are bundled on a platform before that platform's first render is kept as a baseline**, and on
both before the threshold of NFR-26's cross-platform diff is calibrated (#95). macOS snapshots do not wait for
the Linux bundle. NFR-47 does not wait: its metric is a ratio between two
resolved colours, computed without drawing any text, so the figure [dark mode](../rendering/dark-mode.md)
records stands whichever face is bundled. Collecting messages for the corpus (#92) does not wait, because a
message carries no face, and neither does the WebKitGTK spike ([D-139](../rendering/webview-isolation.md)),
whose verdict measures no text.
No build bundles the faces yet, on either platform (#410). The engine lays text out in a process of its own,
so a face counts as bundled only once the body view is shown to use it, not once the application can.

Colour management also differs — macOS is
colour-managed end to end, Linux varies by compositor — which matters because the dark transform's colour
maths assumes a known working space.

Verification is a macOS-versus-Linux perceptual diff over the corpus, gated in CI. See
[reference environment](reference-environment.md).
