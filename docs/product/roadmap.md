# Roadmap

Phasing, and what each phase is allowed to leave unproven.

**Owns:** D-105, D-124, D-143.

The ordering principle: **prove the risks that can kill the design before building on top of them.** A
client that becomes fast later never does, so performance and resource targets are gates on every phase
rather than a final-phase activity.

## P0 — Prove the risky parts

Nothing else starts until these resolve. Each is capable of invalidating a settled decision.

| Spike | Resolves |
|---|---|
| Hardened body webview on both platforms against the hostile-HTML corpus | [D-3](../rendering/webview-isolation.md), invariant N-1 |
| Memory soak harness with allocation attribution | [D-1](../architecture/ui-shell.md), NFR-12, and [D-24](../runtime/observability.md)'s attribution overhead against NFR-44 |
| Toolkit residue measured on both platforms, window destroyed and allocator collected; a warm body view measured alongside it | [D-2](../architecture/process-model.md), and the numbers of **NFR-8, NFR-9 and NFR-56**, which are always derived together — see [memory pressure](../runtime/memory-pressure.md#the-derivation) |
| Sandboxed login-item residency on macOS | whether the App Store is a channel at all — [D-33](platforms-and-distribution.md) |
| Google OAuth restricted-scope verification path | the top business risk — see [credentials](../security/credentials.md). **Passed:** answered, and the assessment deferred to general availability |
| Non-script content sizing and find-in-message in the body view | [D-50](../rendering/webview-isolation.md), and FR-24's keyboard reachability of finding text |
| The accessibility tree crossing the body view's process and sandbox | NFR-50, which P1 gates on and which [webview isolation](../rendering/webview-isolation.md) makes normative without establishing that it is reachable |

### Each spike passes on a stated answer, not on being attempted

A spike with no pass criterion resolves whenever somebody says it has. Each of the seven above resolves a
named decision, so each has an answer that decides it. Where an answer names both platforms or both engines,
each platform passes on its own evidence and only for itself
([D-143](#d-143--linux-comes-after-v1-and-a-phase-is-complete-per-platform)):

| Spike | Passes when |
|---|---|
| Hardened body webview against the hostile-HTML corpus | No sample achieves script execution, network egress, or storage shared with another view, on both engines. Any single failure fails the spike, because N-1 and NFR-20 are absolutes rather than rates. **Passed on WKWebView:** [webview isolation](../rendering/webview-isolation.md) records the verdict and what it corrected; the WebKitGTK half is deferred with the Linux shell, and is the first answer of [D-139](../rendering/webview-isolation.md)'s one spike, which needs no shell |
| Memory soak harness with allocation attribution | The harness runs 72 hours unattended, produces a per-subsystem series, and D-24's attribution measures at or under NFR-44's 2% |
| Toolkit residue, and a warm body view alongside it | Figures exist for the platform, and NFR-8, NFR-9 and NFR-56 have been derived from them together — see D-105 below, which is what "passes" means for a spike whose output is a number. An Intel figure is reported when it exists and blocks nothing ([D-136](reference-environment.md)). **Passed on macOS:** the three limits are [derived on the reference rig](../runtime/memory-pressure.md#the-derivation), on Apple silicon. The Linux half is deferred with the Linux shell, and D-2 still waits on it |
| Sandboxed login-item residency on macOS | A sandboxed build registered as a login item stays resident with no window, syncs, and posts a notification. **If it cannot, the App Store is not a channel** and [D-33](platforms-and-distribution.md) and [D-45](platform-baseline.md) both reopen — which is why this is the spike whose failure is most expensive. **Registration half passed:** the sandboxed, hardened, team-signed bundle registers *the application itself* as a per-user login item — no helper executable, no privilege — and the platform records it enabled, observed on macOS 26 on Apple silicon. Registration is the user's choice, from the always-on surface, never made on their behalf. **Open:** a login actually starting that build, and it syncing and notifying with no window from there — one login cycle, which no probe running inside a session can perform. Staying resident, syncing and notifying once the last window closes is already the shipped behaviour of every launch ([process model](../architecture/process-model.md)), so what remains is the launch path rather than the residency. That a launch the login item makes opens no window is the design ([D-119](../architecture/process-model.md)), not an observation, until that cycle is run. The App Store channel is deferred ([D-33](platforms-and-distribution.md)), so this no longer gates the first release's channel; it gates the store's return |
| Google OAuth restricted-scope verification path | The requirements, the cost and the timeline are documented well enough for [R-1](../open-questions.md) to become a budget decision rather than an unknown. It does not pass by being granted; it passes by being answerable. **Passed:** [credentials](../security/credentials.md) records the requirements, both cost branches and a one-to-three-month timeline, and the decision taken on them |
| Non-script content sizing and find-in-message | Both work in a view with script disabled engine-wide, on both engines, through a non-script platform interface. [D-50](../rendering/webview-isolation.md) depends on it and FR-24 requires the second. **Passed on WKWebView:** [D-116](../rendering/webview-isolation.md) records the answer — the body view scrolls itself, so no height is reported, and find is the engine's own — and the body-view probe demonstrates both with script off; the WebKitGTK half is deferred with the Linux shell, and is D-139's third answer |
| The accessibility tree crossing the body view | A screen reader announces body content as part of the reader on both platforms, under all five constraints [webview isolation](../rendering/webview-isolation.md) names. [R-14](../open-questions.md) says this has never been shown to exist, so a negative result is a real outcome and reopens NFR-50's P1 gate. **Passed on WKWebView:** [D-117](../rendering/webview-isolation.md) records the answer — the engine carries the tree into the reader's hierarchy with no bridge of Sift's own, and the accessibility probe reads it from a second process with heading level, alternative text, table structure and reading order intact; the Linux half is deferred with the Linux shell, and is D-139's second answer |

The soak harness and allocation attribution MUST be built here rather than later; they cannot be
retrofitted, and NFR-12 is only observable over weeks. See [observability](../runtime/observability.md),
which states the same phase requirement.

**The toolkit-residue spike is what makes NFR-8 a number rather than a guess.** It is listed here rather
than in P1 because [D-2](../architecture/process-model.md) rests on it, and because the Linux figure is
the one most likely to invalidate a settled decision. It MUST also measure a warm body view — not because
NFR-9 contains one, since NFR-46's teardown means it cannot, but because the state that *does* contain one
is what reading a message costs, which is what NFR-56 bounds. The shed-tier targets are stated as
subtractions from that family of figures, so replacing any one of them alone leaves the tiers describing a
budget that no longer exists.

## D-105 — A phase may be gated on producing a number, and that is a different gate

**Chosen:** two kinds of gate. A **conformance gate** requires a measurement to meet a stated target. A
**derivation gate** requires that a target be *produced*, recorded in its owning document, and derived by
the stated protocol. P0 gates NFR-8, NFR-9 and NFR-56, the reading peak, as derivation; every later phase gates
them as conformance.
**Rejected:** treating P0's gate on those requirements as a conformance gate; removing them from P0's
gates; letting a phase self-certify a number it produced.

**Why.** P0's Gates column names NFR-8 and NFR-9, and when this was decided both were placeholders, to be
re-derived together by the spike P0 contains ([Q-12](../open-questions.md), since answered on macOS). **A phase cannot be gated on
numbers the phase exists to produce** — read as conformance, the gate is satisfied by whatever the spike
measured, which is to say by nothing. Read as "not applicable", the two hardest resource requirements in
the set are gated by no phase at all, which this document calls a defect in its own coverage rules.

The derivation gate is neither. It says what P0 owes on each platform before it is complete there: that
platform's own figures, arrived at
through the [measurement protocol](reference-environment.md), for all three of NFR-8, NFR-9 and the
reading peak **together** — because the shed-tier targets are stated as subtractions
from that family and replacing one alone leaves the tiers describing a budget that no longer exists.
*Amended by [D-143](#d-143--linux-comes-after-v1-and-a-phase-is-complete-per-platform):* it used to owe
figures for both platforms before P0 was complete on either. macOS figures now meet it for macOS, and Linux
still owes its own.

**A derived number is recorded by amendment, which is what makes it accepted.** There is no separate
approval step, because this documentation set already has one: the number is written into
[requirements](../requirements.md) and its owning document, and that is a change somebody reviews. The
same applies to lowering a target later — it is an amendment, visible in history, rather than an
adjustment to a constant.

**The guard against a target that moves to meet a build.**
[Reference environment](reference-environment.md) already states this for the machine — *"a target met by
changing the rig has not been met"* — and the same rule now covers the number: **a target met by
relaxing the target has not been met.** A change to a figure MUST say that is what happened and why, which
is the rule [docs/README](../README.md) already applies to adjusting a number to match a measurement.

**What it costs:** a second gate kind, which is one more thing to know before reading the coverage table.

**Contestable because:** a derivation gate is weak by construction — it can be satisfied by a measurement
that is honest and terrible, and nothing here says what NFR-8 must not exceed for the design to remain
viable. On macOS the derivation answered that with a ceiling: no limit may be looser than the one it
replaced. **Linux takes the same ceiling**: its three limits are derived by the same rule, from its own runs,
and none may be looser than the limit macOS has. That invents no number, because NFR-8, NFR-9 and NFR-56 are
already stated for the product rather than for one platform. It may prove unreachable there, and
[D-2](../architecture/process-model.md#what-reopens-this-decision-on-linux) and
[D-9](platforms-and-distribution.md#what-the-linux-gono-go-decides) say what follows if it does.

## P1 — Vertical slice

One provider (JMAP, the cleanest protocol — see [JMAP](../mail/providers/jmap.md)), one account, read plus
archive, local search, and the shell boundary. Instrument NFR-1, NFR-3, NFR-5, NFR-8, and NFR-10 from the
first commit.

## P2 — Providers

Gmail, Microsoft Graph, and generic IMAP behind the capability abstraction. If the abstraction needs
provider-name special-casing to accommodate them, the abstraction is wrong — see
[provider model](../mail/provider-model.md).

The Linux shell is native — see [UI shell](../architecture/ui-shell.md), which settles this rather than
deferring it to the end of this phase as previously planned.

## P3 — Triage depth

The full mutation intent model, undo, conflict resolution, and bulk operations. This is a first-class
subsystem, not an adapter method. See [mutations](../mail/mutations.md).

## P4 — Scale and polish

Unified inbox, memory-pressure shed tiers L1 through L3, accessibility, and the visual-regression corpus.
Auto-update is absent from this list because [D-33](platforms-and-distribution.md) removed it.

## Alpha — the maintainer's own mailboxes

**Chosen (D-124):** a build may be offered for installation before any phase is complete, and
such a build is an **alpha**. It is a stage of release, not a phase: it has no row in the coverage
table, it ships whatever is built at its revision, and **it declares no phase complete** — P0
included. The first is 0.1.0.

- **macOS only** — the universal, Developer ID signed and notarized build through the Cask
  channel ([D-33](platforms-and-distribution.md), [D-46](platform-baseline.md)). The Linux shell is
  deferred, and so is every Linux half of a P0 spike below. If Linux is ever given a go, its first build
  is an alpha under these same rules, and
  [D-9](platforms-and-distribution.md#the-first-build-is-an-alpha) says what it carries.
- **For the maintainer.** Its one tester is the person who maintains it, testing their own
  mailboxes against the release QA checklist kept with the packaging. It is not offered to
  anyone else, and it makes no claim a stranger could rely on.
- **Google accounts on the test-user list only.** The Google client is unverified, so only the
  accounts listed on it can sign in, and each signs in again every seven days — see
  [R-1](../open-questions.md), answered as deferred to general availability.
- **Whatever providers the build has clients for**, plus every kind added by server address and
  password, which needs none. A provider with no client is absent from the build rather than
  offered and broken, and the release task names it.

**It is held to the Standing gates and to nothing else.** The Standing row is true of every commit,
so it is true of an alpha; the phase gates are not, because no phase is being declared complete.
The requirements an alpha happens to meet are not thereby met for any phase: a phase is still
complete only when its gates are measured against the [reference environment](reference-environment.md),
and a maintainer's QA run on their own machine is an observation, not that measurement.

**P0 items that remain open** at the first alpha. Each still gates every phase after P0 on the platform it
is open on ([D-143](#d-143--linux-comes-after-v1-and-a-phase-is-complete-per-platform)), and an alpha
shipping while it is open is the exception D-124 makes, not a waiver of it:

| Spike | What remains open |
|---|---|
| Hardened body webview | The WebKitGTK half, deferred with the Linux shell |
| Memory soak harness with allocation attribution | The 72-hour unattended run, and NFR-44's figure of record; a shipped build also does not yet attribute its allocations, so it reports no per-subsystem figure |
| Toolkit residue, and a warm body view alongside it | All of it on Linux, deferred with the Linux shell. On macOS the three limits are [derived](../runtime/memory-pressure.md#the-derivation), and the build does not yet meet NFR-8 in every run (#382) |
| Sandboxed login-item residency on macOS | One login cycle actually starting the sandboxed build, and it syncing and notifying with no window |
| Non-script content sizing and find-in-message | The WebKitGTK half, deferred with the Linux shell |
| The accessibility tree crossing the body view | The Linux half, deferred with the Linux shell |

The Google verification spike is the only one passed in full. Of P0's gates, the derivation of NFR-8,
NFR-9 and NFR-56 is met on macOS and not on Linux; NFR-12, NFR-44 and NFR-45, as conformance, are not
met.

**Rejected:** declaring P0 complete, with no platform named, on its macOS halves so that a release could
follow it, which would let a macOS figure stand for the Linux one D-105 still asks for. Declaring it complete
*on macOS* is not that, and D-143 allows it once every P0 gate is met there, which the list above shows is
not yet so. Also rejected: withholding every
installable build until P1's gates are met, which leaves the only person able to test the hostile
and real-mailbox paths on real mail without a signed, sandboxed build to test them on; and giving
the alpha a phase of its own, which would put a row in the coverage table that ships nothing and
gates nothing.

**Contestable because:** a release no phase gate holds can regress any requirement outside the
Standing row without a gate noticing, and the one check left — a QA run by its own maintainer — is
the self-certification D-105 refuses for phases. What bounds it is the audience: one person, who
knows what is unproven because this section lists it.

## D-143 — Linux comes after v1, and a phase is complete per platform

**Chosen:** v1 is a macOS release. Linux has no place in it and no date after it: it follows if and when
[D-9](platforms-and-distribution.md#what-the-linux-gono-go-decides)'s two decisions are taken. **A phase is
complete on a platform when its gates are met on that platform**, and a statement that a phase is complete
MUST name the platform. A P0 spike whose answer covers both platforms passes on each one separately.
**Rejected:** holding v1 for the Linux halves of P0; dropping Linux from P0; a separate set of phases for
Linux.

**Why.** Three of P0's spikes are open on Linux alone, and the memory limits are derived on macOS alone. The
Linux halves are deferred with no date. Read across both platforms at once, no phase could be declared
complete on macOS until that work was done, and D-124 allows only an alpha before then. So v1 would wait on
exactly the work that has been put off. Judging each platform by its own measurements keeps every gate and
removes that wait.

**A gate that compares the two platforms is split, and only the comparison waits.** Whatever one platform can
show alone gates its phase there in full. The comparison itself gates the phase on Linux, the platform that
comes second, because until Linux renders there is nothing to compare. NFR-26 is the only such gate in the
coverage table. P4 on macOS still needs rendering correct across the corpus and the macOS snapshot
comparison, with its own threshold recorded and blocking. The macOS-versus-Linux diff does not hold P4 on
macOS or v1, and Linux is not ready without it ([reference environment](reference-environment.md)).

**What it does not do.** It waives nothing on macOS, where P0 is still open: the soak run, NFR-44's figure
and the login cycle in the table above are macOS items. It does not make a macOS result evidence about
Linux. And Linux inherits no phase: it starts at P0, with the same coverage table and the same gates.

**Linux-shaped work that is not Linux work stays where it is.** A seam in shared code, a document or a check
that needs no Linux shell may land at any time, before v1 or after. None of it blocks v1.

**What it costs:** macOS goes on building on [D-2](../architecture/process-model.md) while the measurement
most likely to overturn it has not been taken. The later that figure comes, the more there is to change if
it is bad. That is the argument for taking #100 first when the deferral lifts.

**Contestable because:** P0 exists to kill a bad design before anything is built on it, and this lets one
platform go ahead while the other could still do that. It is accepted because the design is proven or
disproven separately on each engine and each toolkit, and because the alternative is not that Linux gets
measured sooner.

## Coverage

Every phase gate below is keyed on "what the phase has shipped", so that phrase has to be answerable
without interpretation. This table is where it is answered: **every FR appears exactly once in Ships, and
every live NFR exactly once across the whole table.** A requirement in no row is not deferred, it is
unowned, and that is a defect in this document rather than a decision anyone made.

**Standing is not a phase.** It holds the properties that are true of the first commit and every commit
after, and that no phase can be said to reach. A phase that violates one has not deferred it, it has
broken it — which is why they are gated everywhere rather than somewhere. Four of them are the hard
constraints the project is defined by: NFR-20 no script in bodies, NFR-21 no unrequested egress, NFR-23
credentials only in the OS store, NFR-24 never a listening socket. NFR-14 and NFR-52 are the
no-unbounded-cache rule, which between them cover the whole of disk; NFR-16 and NFR-19 are
crash-consistency and surviving hostile MIME, and NFR-51 says "from the first commit" in its own text.

NFR-54 and NFR-55 are here for the same reason as each other: neither fails loudly. A subject that renders
backwards looks like a subject, and a log line written in the wrong shape cannot be unwritten on a machine
that already ran that build. There is no phase at which shipping without either would be noticed, which is
what makes deferring them different from deferring a feature.

| Phase | Ships | Gates |
|---|---|---|
| Standing | — | NFR-14, NFR-16, NFR-19, NFR-20, NFR-21, NFR-22, NFR-23, NFR-24, NFR-51, NFR-52, NFR-54, NFR-55 |
| P0 | — (spikes only) | NFR-8, NFR-9, NFR-56, NFR-12, NFR-44, NFR-45 — the first three as **derivation** gates under D-105, the rest as conformance |
| P1 | FR-2, FR-5, FR-6, FR-8, FR-9, FR-11, FR-12, FR-13, FR-14, FR-19, FR-22, FR-24, FR-25, FR-28, FR-30, FR-33, FR-34, FR-41 | NFR-1, NFR-3, NFR-5, NFR-10, NFR-11, NFR-15, NFR-25, NFR-28, NFR-40, NFR-41, NFR-46, NFR-50 |
| P2 | FR-1, FR-3, FR-4, FR-20, FR-21, FR-37, FR-43 | NFR-2, NFR-18, NFR-29, NFR-30, NFR-31, NFR-32, NFR-33, NFR-34, NFR-35, NFR-37, NFR-38, NFR-39, NFR-48 |
| P3 | FR-15, FR-16, FR-17, FR-18, FR-38, FR-39, FR-42 | NFR-7, NFR-17 |
| P4 | FR-7, FR-10, FR-23, FR-26, FR-27, FR-29, FR-31, FR-32, FR-35, FR-36, FR-40 | NFR-4, NFR-6, NFR-13, NFR-26, NFR-27, NFR-42, NFR-43, NFR-47, NFR-49, NFR-53 |

NFR-36 is absent because it is struck — see [requirements](../requirements.md).

Ten assignments are not obvious from the phase descriptions, and each is a claim worth disagreeing with:

**FR-13 and FR-14 are P1, not P3.** The slice ships archive, and archive is an intent applied
optimistically through a durable queue. The mechanism cannot be added afterwards without rewriting
how the slice mutates anything. P3 ships the rest of the set — undo, conflict resolution, bulk,
fan-out, junk — which is what "triage depth" means once the mechanism exists.

**FR-33 and FR-34 are P1.** This phase already requires instrumenting NFR-1, NFR-3, NFR-5, NFR-8 and
NFR-10 from the first commit, and the per-message debug view and the runtime panel are the surfaces that
do it.
This is the retrofit argument P0 makes for the soak harness, one phase later.

**FR-28 and FR-30 are P1.** A phase that renders HTML bodies under FR-8 cannot defer synthetic origin or
honest link display, because those are not decorations on the pipeline — they are two of the things that
make its hostile-input claim true. Shipping the renderer without them proves the wrong thing.

**FR-22 is P1, not P4.** The menu-bar or tray presence is not late polish; it is the mechanism two P1
requirements are already specified in terms of. FR-25 in [process model](../architecture/process-model.md)
distinguishes closing the window from quitting, and that document names the tray as "the always-on surface
that expresses both". FR-2 in [credentials](../security/credentials.md) requires a failed token refresh to
raise its re-auth prompt through the same surface, precisely because Sift may be resident with nothing on
screen. A P1 build that is resident and window-less with neither is one a user can neither quit
deliberately nor re-authenticate at all — so the surface ships with the requirements that name it, and P4
keeps only FR-23's notification rules on top of it.

**NFR-50 is P1, and NFR-27 stays P4.** They read as one accessibility requirement and are not.
[Webview isolation](../rendering/webview-isolation.md) states that because the sanitizer strips document
and structural elements under I3 and I4, the accessible name of whatever survives derives from content the
sanitizer preserved — so alternative text, table structure, heading level and reading order MUST survive
sanitization, and their loss is an NFR-50 defect rather than a cosmetic one. That allowlist is authored in
P1, under FR-8. Gating NFR-50 three phases later lets it strip every accessibility-bearing attribute it
likes with nothing to catch the loss until P4, which is this document's own retrofit argument — made for
the soak harness in P0 and for NFR-51 from the first commit — running backwards. NFR-27's screen-reader
support across the list and the reader is genuine P4 work and stays there.

**FR-41 is P1.** The reply handoff looks like polish and is not: it is the answer to "how does a user
reply from a client that cannot send", and a phase that ships reading without it demonstrates the
objection rather than the product. It is also the cheapest requirement in the phase — a platform handoff
with no MIME behind it — so deferring it buys nothing and leaves every P1 evaluation of the vertical slice
running into the same question.

**FR-4 is P2.** Provable erasure arrives with multiple accounts rather than before them; with one account
it is untestable in the way that matters, since there is nothing it must leave behind.

**FR-20 is P2, with FR-21.** Structured operators and the server-search fallback are one feature seen from
two sides: the fallback's whole job is translating the same operators into what a provider will accept, so
splitting them across phases means specifying the operators twice.

**NFR-48 is P2.** It is the first phase in which an installation from a previous phase must survive an
upgrade. In P1 there is no deployed schema to migrate from.

**NFR-45 is P0.** P0's prose already mandates the soak harness and cites only NFR-12 and NFR-44 — but
NFR-45 is the requirement that specifies the harness and its slope gate, so it was being gated on by name
nowhere.

## Phase gates

Every phase MUST, on each platform it is declared complete on (D-143), satisfy every requirement the
coverage table gates it on — performance, resource,
reliability, security, network and quality alike — measured against the
[reference environment](reference-environment.md). The gate was previously stated over performance and
resource targets only, which left four of the seven requirement classes gated by nothing at all. A rule
that lets a phase regress a security or network target without noticing is not a gate.

A phase MUST NOT be declared complete while a requirement in its Ships column is unmet. Deferring a target
or moving a requirement between phases requires amending the table above, in this document, which is the
point of having one place to amend.
