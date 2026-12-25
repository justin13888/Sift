# Verification

The gates, the machines that run them, what a pass means, and the harnesses that cannot be added later.

**Owns:** D-63, D-64, D-65, D-120, D-128.

[Reference environment](../product/reference-environment.md) fixes the rig, the corpora and the
measurement protocol. [Sanitizer invariants](../rendering/sanitizer-invariants.md) fixes how I1–I10 are
tested. Between them they cover one subsystem thoroughly and leave three questions the
[roadmap](../product/roadmap.md) depends on: which machine runs a gate, what number it passes at, and
what instrument exists to run it at all.

## D-63 — Gates are tiered by the machine they need, and only the cheapest tier blocks a change

**Chosen:** three tiers. **Per-change** gates run on ordinary hosted runners and block a merge.
**Per-integration** gates run on dedicated macOS and Linux machines on a fixed cadence and block a
release. **Continuous** gates — the [NFR-45](../runtime/observability.md) soak above all — run
indefinitely on the reference rig, report a series rather than a verdict, and block a **phase**.
**Rejected:** running every gate on every change; treating the soak as a pull-request check.

**Why tiering rather than one gate set.** NFR-45 requires a slope *"over at least 72 hours"*. A 72-hour
job cannot gate a change; attaching it to one either blocks work for three days or is quietly made
advisory, and an advisory memory gate is how [NFR-12](../runtime/memory-pressure.md) — which
[R-2](../open-questions.md) calls the hardest requirement in the set — stops being enforced without
anyone deciding that. Separating what a gate blocks from how often it runs is what lets a slow gate stay
mandatory.

**The machines, because they are a cost nobody had accepted.**
[Reference environment](../product/reference-environment.md) requires that *"both architectures and both
platforms report separately, and neither is averaged into the other"*. That is **three dedicated hosts** —
an Intel Mac, an Apple-silicon Mac, and a Linux machine — each occupied for the length of a soak run, none
of which a hosted runner supplies. They are part of the project's standing cost in the same way the
corpora are, and a phase gated on a measurement no machine can take is not gated. **Only the reference rig
exists, and it is not dedicated**: it is the machine Sift is developed on
([D-136](../product/reference-environment.md)), so it takes measurements somebody runs on it rather than a
fixed cadence. Intel and Linux performance and resource figures are reported when a machine takes them and
block nothing until then; a Linux one, once taken, can block the Linux build and nothing else
([D-9](../product/platforms-and-distribution.md#what-the-linux-gono-go-decides)).

**Until the hosts are owned, the per-integration tier runs on hosted runners as a scaffold**, one
Intel and one Apple-silicon, on the same cadence and blocking the same thing. It exists so the tier
runs and fails loudly rather than being absent, and it buys exactly one property the per-change tier
lacks: every build and test runs **natively on each architecture**, where per-change runs one
architecture's tests translated on the other. Each leg MUST establish that it is on the architecture
it names, untranslated, before running anything — a runner label that resolves to the other
architecture would pass every step and prove nothing, which is the silent failure this section keeps
naming. What the scaffold does **not** supply is stated so its pass is not read as more than it is:

- **It compounds [R-13](../open-questions.md).** A hosted image is re-imaged on the provider's
  schedule, moving the macOS version and its engine under every gate with no Sift commit. Each run
  MUST record the host it ran on — image, OS build, architecture, page size, platform toolchain — so
  a moved figure can be set beside a moved host, but a baseline taken on the scaffold is a baseline of
  an image rather than of a machine, and is never promoted to a reference baseline.
- **It is not a dedicated host.** No soak (NFR-45's 72 hours exceed what a hosted job may run), no
  footprint figure that counts for NFR-8, NFR-9 or NFR-12 (a shared virtual machine is not the
  [reference environment](../product/reference-environment.md)), and no Linux leg beyond the
  per-change tier's. It does run Q-12's footprint protocol on both architectures, because it is the
  only Intel machine the project has. That figure is an image's, recorded as evidence and gating
  nothing, like any other baseline taken here.
- **It is not a real session**, so the three gates below remain absent from it.

The dedicated hosts remain this decision's cost; the scaffold defers paying it and does not discharge
it.

**The continuous tier has a hosted scaffold too, for a gate that needs none of what the rig
supplies.** A continuous gate that needs no real session, no dedicated host, no network, no credential
store and no more time than a hosted job may run — today only [NFR-5](../storage/search.md)'s
full-size search-latency benchmark — runs on a hosted runner on a fixed cadence rather than waiting on
the rig. It keeps the tier's contract rather than the per-integration scaffold's: it **reports a series
rather than a verdict**, and the run history is the series. A breach of the bound is written into the
run's record as a figure; it does not fail the run and blocks nothing, because a hosted image is not
the [reference environment](../product/reference-environment.md) and a verdict taken on one would
either block a phase on a machine nobody chose or be quietly ignored. Only the instrument failing —
the benchmark not building, or not completing — fails the run, since that is the series going absent.
Each run records the host it ran on, the same as the per-integration scaffold, and its figures are
never promoted to a reference baseline. The bound is never adjusted to the runner. The verdict that blocks
a phase is a full-size run on the reference rig, recorded in the benchmark's owning document; the
per-change tier's reduced-size run of the same benchmark is an ordinary per-change gate and blocks a
merge.

**Three per-change gates need a real macOS session rather than a runner image**, and are called out
because each fails silently on the wrong host rather than erroring:

- **Keychain behaviour.** [D-45](../product/platform-baseline.md) binds item access to the creating
  code's designated requirement, so a credential test proves nothing when run against an unsigned binary
  in a headless session.
- **Entitlements and sandbox behaviour**, including NFR-49's provenance marking, which
  [platform baseline](../product/platform-baseline.md) already requires to be *"verified on both macOS
  channels rather than once"* because the mechanism differs between them.
- **Login-item residency**, which [P0](../product/roadmap.md) makes a spike deciding whether the App
  Store is a channel at all.

**Signing credentials live with the machines that need them**, and the release path is the only job that
holds them. This is stated because the alternative — a signing identity available to every job — makes
every gate a supply-chain surface in a project whose [dependency policy](workspace.md) treats that
seriously.

**What it costs:** hardware nobody wants to own, three environments to keep in step, and a release gate
whose feedback arrives long after the change that broke it.

**Contestable because:** a project this size would normally accept hosted runners and blended figures,
and would be right to until the first time a target passes on one architecture and fails on the other
with a single number hiding it. [R-13](../open-questions.md) already describes the neighbouring problem —
a macOS engine version that moves under the rendering gate on somebody else's schedule — and owning the
machines does not fix that one.

## D-120 — Fuzzing runs reproducibly per change, and unbounded in the continuous tier

**Chosen:** [NFR-40](../rendering/sanitizer-invariants.md)'s method 4 is coverage-guided fuzzing with
libFuzzer, one target for the sanitizer and one for the MIME parser, each seeded from the fidelity corpus
on every run. It runs in two tiers. **Per change**, each target runs a fixed number of executions from a
fixed random seed and the seed corpus alone, with nothing that steers it drawn from the clock or from
where memory happens to be laid out, so the same commit built by the same toolchain for the same target
explores the same inputs, and the leg blocks a merge. **Continuously**, on a dedicated host, each target
draws a fresh seed, keeps the corpus it discovers between runs, and runs until stopped; a finding there is
minimized, fixed, and admitted to the corpus as a fixed vector. The targets build on a dated nightly compiler, in workspaces of
their own beside the crates they exercise, while everything else builds on the latest stable toolchain.
**Rejected:** a per-change run bounded by wall-clock time; fuzzing as a continuous-tier gate only;
fuzz targets as members of the main workspace.

**Why a fixed seed per change.** A time-bounded run explores as far as the runner is fast. A finding that
has existed for months then surfaces on whichever change happened to land on a quicker runner, blocking
work that did not cause it, and the obvious response to that is to make the leg advisory — which is how a
fuzzing gate stops being one. A fixed seed and a fixed execution count make the per-change leg a
regression gate: it fails because of the change under review, and it fails the same way when rerun. That
holds for one toolchain and one target. A different target is a different instrumented binary, so a finding
on one platform is reproduced from the input it saved rather than by rerunning the leg on another.
*Not yet met by the sanitizer's target*, whose hashing is randomly keyed on every run (#421); until it
is, a finding there may belong to an earlier change, and the saved input is what reproduces it. Finding what has always been there is the continuous tier's job, which has the time the per-change tier
lacks.

**Why a workspace of their own.** Coverage instrumentation and the address sanitizer need a nightly
compiler. A fuzz target inside the main workspace would put the fuzzing runtime in every build and in the
dependency graph gate 3 reviews, for a harness no shipped binary contains, and would ask the floor check
to build it on a toolchain that cannot. Each fuzz workspace commits its own lockfile, so a fuzz run is as
reproducible as the build beside it.

**What it costs:** a second toolchain to keep, pinned by date because the per-change leg is a fixed-seed
gate that blocks a merge — a compiler that moves under the harness changes which inputs the seed reaches
and makes a new finding indistinguishable from a new compiler — and a per-change leg that proves only the
inputs its seed reaches, without the comparison guidance the continuous tier keeps. The stable toolchain
everything else builds on floats; the dated nightly is the one exception.

**Contestable because:** a fixed seed explores the same neighbourhood on every change, so the per-change
leg finds regressions near the seed corpus and little else; everything it misses waits for the continuous
tier, and that tier waits on the dedicated host D-63 costs. Until that host exists, the continuous run is
a contributor's command rather than a schedule.

## D-64 — Every gate states its metric and its threshold, and a failing run may not move either

**Chosen:** a gate is not a gate until three things are written down: what is measured, what value
passes, and how that value was arrived at. A threshold is recorded here or in the requirement's owning
document, and **changing one requires the same amendment a requirement change requires** — never as part
of the change that is failing it.
**Rejected:** thresholds chosen at the call site; thresholds tuned until the suite is green.

**Why the rule is about *when* a threshold may move.** Three gates in this set specify a procedure and no
value, and the failure mode is not that they are unmeasured — it is that the first number will be chosen
by the engineer whose build is failing, which selects for the number that makes it pass.
[Reference environment](../product/reference-environment.md) already guards the neighbouring case for the
rig — *"a target met by changing the rig has not been met"* — and this is the same rule one column over.
[R-13](../open-questions.md) names the mechanism by which it goes wrong quietly: snapshot regeneration
*"is exactly the operation that can absorb a real regression without anyone seeing it"*.

The three that were procedure without a value:

**NFR-45's slope** is derived rather than chosen, and derives from [NFR-12](../runtime/memory-pressure.md).
NFR-12 permits 5% footprint growth over 14 days, so the soak passes when the fitted slope — least-squares,
first hour discarded, per the measurement protocol — extrapolated over 14 days stays within 5% of that
run's own post-first-hour baseline. Expressing it as a fraction of the run's own baseline rather than as
an absolute byte rate is deliberate: NFR-8 and NFR-9 are derived from measurements on one architecture,
and a gate keyed on an absolute number would have to be re-derived every
time they move, which is exactly when nobody would notice it had been loosened.

**NFR-26's perceptual diff** needs a metric as well as a number, and the metric is the harder half: a
pixel-difference count fails on font hinting and passes on a colour inversion, which is backwards for
what this gate is for. The metric MUST be perceptual, MUST be recorded here once chosen, and its
threshold MUST be calibrated against pairs from the [fidelity corpus](../product/reference-environment.md)
that are already agreed to render acceptably — so the number describes the corpus rather than the current
build. Until both are recorded the gate reports a figure and blocks nothing, and that state is a
[roadmap](../product/roadmap.md) obligation rather than a permanent option.

*The metric is recorded; the number is not.* [Q-22](../open-questions.md) is answered as far as the
metric and the rule that derives the number, and stays open on the number itself:

- **Metric: ꟻLIP**, the published perceptual difference for rendered images. Each pair — a message's
  macOS render and its Linux render, at the same layout width and device scale — produces a per-pixel
  error map in which a difference counts by how visible it is at a fixed viewing distance, not by how
  many pixels it touches. That is the inversion the gate needs. Hinting and anti-aliasing move glyph
  edges by a fraction of a pixel, which the metric's contrast-sensitivity filtering attenuates at the
  viewing distance; an inverted colour, a missing block or a reflowed column changes colour and
  structure over an area, which it does not. Colour is compared in a perceptual space, so a hue swap at
  equal lightness is an error, which a luminance-only structural measure would not see.
- **Statistic: the 99th percentile of each message's error map**, gated per message. A mean over the
  map lets a localised regression — a dropped button in a long marketing message — dilute to nothing
  across the surrounding white space; a percentile fails whenever at least one per cent of the message
  is visibly wrong. The percentile is itself a hypothesis, fixed here so that it is not chosen by a
  failing build, and it moves only by the same amendment the threshold does. The mean is reported beside
  it and gates nothing.
- **Viewing condition: the reference implementation's default**, fixed and recorded with the threshold,
  because the attenuation above depends on it. Changing it changes every figure, and is the same
  amendment a threshold change is.
- **Both of NFR-26's comparisons use it.** The per-platform snapshot comparison uses the same metric and
  statistic, with its own threshold, so that it measures render nondeterminism and nothing else. Its
  calibration set is every fidelity-corpus message rendered repeatedly by one build on one machine, each
  pair of those renders being one comparison. No person reviews those pairs: one build rendering one
  message is by definition the intended output, so every such pair is agreed without review. What carries
  over from the rule below is the rest of it — the threshold is the largest statistic over the set, with
  no margin, and the same negative controls, qualified the same way, MUST exceed it.

**How the threshold is derived.** The calibration set is the fidelity-corpus messages whose render pair
a person has reviewed and agreed renders acceptably on both platforms, each agreement recorded with the
two engine versions it was made against. The threshold is the **largest statistic over that set**, with no
margin: every agreed pair passes by construction, and a pair worse than the worst one anybody accepted
fails. A margin would be a second number chosen by judgement, which is what D-64 exists to remove. A
failing pair is resolved by fixing the render or by a person agreeing to it — which adds it to the set,
and so moves the threshold, by amendment and never in the run it failed.

**The derivation carries its own falsifier.** Calibration renders also yield negative controls of two
types — a colour inversion and a hue rotation at equal lightness — and, **for each control type**, the
smallest statistic over the renders that qualify for it MUST exceed the threshold. If it does not, the
metric cannot separate what the gate is for from what it is not, and this choice reopens rather than the
threshold moving. Every render qualifies for inversion. A render qualifies for hue rotation only when its
chromatic area is larger than the share of the message the statistic reads — more than one per cent at
the 99th percentile — because a hue rotation leaves achromatic pixels unchanged: a plain-text message
rotates to itself, scores nothing, and says nothing about the metric. What counts as a chromatic pixel is
fixed with the threshold and moves only by the same amendment. A control type no calibration render
qualifies for leaves the falsifier unperformed, which is recorded as such and never read as a pass.

**Rejected:** a pixel-difference count, for the reason above; a luminance-only structural similarity,
which is blind to hue and, having no viewing distance, reads sub-pixel glyph shifts as structure; the
difference measures tuned for image compression, whose purpose is to detect differences at the
threshold of visibility, so that every hinting difference — which is visible, close up — fails; a mean
over the error map, for dilution.

**What is still missing is the number**, and the run that produces it cannot happen yet: it needs render
pairs from both platforms, and the Linux shell is deferred. Until that run is recorded here the diff still
reports and blocks nothing. The remainder is #95; recording the number strikes
Q-22.

**The snapshot comparison does not wait for that run.** Its threshold is not recorded yet either, but its
calibration set is one platform's own renders. So the macOS value can be derived with no Linux shell, and P4
on macOS needs it recorded and blocking ([NFR-26](../product/reference-environment.md)). The diff does not
hold that phase or v1 ([D-143](../product/roadmap.md)), and NFR-26 says what it blocks after that.

**NFR-47's contrast threshold** was deferred by its owning document to the same corpus and registered
here as an outstanding gate value, so that the set of gates with no pass condition was enumerable rather
than discovered. *Amended: it is no longer outstanding.* Its metric, its two thresholds and the chroma
threshold beside them are recorded with their derivation in [dark mode](../rendering/dark-mode.md), and
the gate **blocks**: at least 95% of the fidelity-corpus messages the transform runs on must meet the
threshold, at both the ordinary and the increased-contrast value, and a run on which the transform ran on
no message fails as unperformed. The thresholds are the metric's own published levels rather than a corpus
statistic, because the corpus's senders are not a set anybody agreed renders acceptably — the reason is
recorded there. As recorded, the corpus presents the repair with no pair to measure, so the gate passes
without discriminating; that is written down beside the figure rather than read as evidence.

**What it costs:** a gate can exist, run, and block nothing for a period, which is uncomfortable and is
still better than a threshold that means whatever the last failing build needed it to mean.

**Contestable because:** it front-loads calibration work onto corpus pairs that do not exist yet, so in
the short term it converts two silent gates into two loud absences. That is the intended trade and it is not obviously the right one if the corpora
slip.

## D-65 — Three harnesses are P0, for the reason the soak harness is

**Chosen:** a fault-injection harness, a provider fixture-and-replay harness, and a command-driven shell
harness are built in P0 alongside the soak harness, before the subsystems they test.
**Rejected:** building each when its phase arrives.

**Why.** [The roadmap](../product/roadmap.md) makes this argument once and applies it to one thing: the
soak harness and allocation attribution *"MUST be built here rather than later; they cannot be
retrofitted"*. The argument is not about memory. It is about instruments that must exist before the code
they measure, and three more requirements have exactly that shape — two of them **Standing** gates,
asserted on the first commit and every commit after, with no instrument specified anywhere.

**The fault-injection harness** serves [NFR-16](../mail/mutations.md), NFR-17 and FR-18: crash
consistency, exactly-once observable behaviour, and replay that never double-applies. Those are not
assertions a unit test makes; they need controlled termination at chosen points, interrupted and
reordered writes, and a restart that inspects the result. It is the only thing that can catch
[failure model](../runtime/failure-model.md)'s durability ordering — *"an intent MUST be durably enqueued
before it is applied optimistically"* — because the violation is invisible in every run that does not
crash at the one instruction between the two. It is compiled only into test builds, per
[workspace](workspace.md)'s flag register.

**The provider fixture-and-replay harness** serves all four adapters and the capability model. Recorded
exchanges are what make an adapter testable without an account, what make NFR-29's *"graceful, surfaced
degradation on limited IMAP servers"* assertable against servers nobody has, and what turn
[D-31](../mail/providers/imap.md)'s own warning — that *"small subset of IMAP"* has defeated
better-resourced projects — into a growing corpus rather than a hope. Fixtures are captured from real
servers and **MUST be scrubbed of addresses, subjects and content before they are committed**, which is
[NFR-22](../security/privacy.md)'s rule reaching the test tree; a fixture set that carries correspondence
metadata is a privacy defect that outlives every release. A shell adds an account over **any** kind's
recorded corpus rather than only the first kind's, and over named variants that present a shape no single
recording has (an account with no archive or junk role mailbox, for example), so each adapter's
triage is driven end to end and not only through that adapter's own replay suite.

**The command-driven shell harness** is [FR-24](../architecture/ui-shell.md)'s own claim taken
seriously. That requirement says full keyboard operability *"is also what makes the app testable without
UI automation"* — which is an assertion that a test can drive the application through its action
vocabulary. That is only true if the action registry is a real surface reachable from a test, so the
harness and the registry are one thing, and the registry crosses the boundary under
[D-56](../architecture/presentation-layer.md) like every other identified thing.

**The soak harness stands on two of these.** It drives the assembled application through the surface
the command-driven harness drives, over the replay harness's recorded corpus, so a 72-hour run needs no
account and no network and measures nothing but Sift. Its slope gate is the derived value above, fitted
once and reused for the per-subsystem decomposition, and it runs in the continuous tier and nowhere else.
Its companion, NFR-44's overhead benchmark, has a pass, a failure, **and a no-verdict band**: a machine
too noisy to resolve 2% says so rather than reporting whichever side of the line the noise landed on,
which is what keeps it off the hosted scaffold for the same reason the soak is. The method is in
[observability](../runtime/observability.md#nfr-45--soak-harness).

**What it costs:** three harnesses in a phase that ships no features, on top of the two the roadmap
already puts there. P0 is now most of the project's testing infrastructure and none of its product.

**Contestable because:** front-loading five harnesses before a vertical slice exists risks building them
against a design that then moves, and the honest counter-argument is that a harness written after the
subsystem fits it better. The answer is the roadmap's own: fitting better is worth less than existing at
all, for properties that are unobservable in any single run.

## D-128 — No source file over 800 lines, and the list of files already over it only shrinks

**Chosen:** a per-change gate refuses any tracked source file longer than **800 lines**. Source means
every Rust and Swift file and every executable project script, and tests count as source: a test module
inside a file and a file of tests beside a crate are both held to the limit. Tracked means under version
control, so build output and scratch files never count. **Only a generated or vendored file may be
excluded**, by an explicit list in which each entry states which of the two it is; adding an entry is
reviewed like any other change. The files that were already over the limit when the gate arrived are
recorded on a checked-in list, each at the count it had then, and that list **can only shrink**: a listed
file that grows fails, and so does an entry whose file is back within the limit or no longer exists, so
the change that splits a file also removes its entry. The list is edited by hand and is never regenerated
from the tree. It MUST be empty before the release it was seeded for ships.
**Rejected:** no limit, leaving size to review; a limit that warns and blocks nothing; a per-language or
per-crate limit; excluding tests; splitting every oversized file before the gate exists; a command that
rewrites the over-limit list from the current tree.

**Why a limit at all.** When the gate was seeded, 41 tracked source files were over 800 lines, 23 of them
over a thousand, and the largest held more than eleven thousand. A file that size cannot be reviewed as a
unit: unrelated changes collide in it, and a change to one concern drags the rest of the file into its
diff. Review is what every other gate in this document leans on to catch what the gate cannot, so a file
too large to review weakens all of them at once.

**Why tests count.** A test file grows by accretion — each fixed defect adds a case beside the last —
and is reviewed less carefully than the code it exercises, which makes it the likeliest file to cross
the limit unnoticed. Excluding tests would exempt exactly the files that grow fastest.

**Why only generated or vendored files are excluded.** Those are the two kinds of file nobody reviews
line by line, because their content is decided elsewhere. Any other exclusion is a limit waived for one
file by the change that wanted it waived, which is the move D-64 forbids for thresholds.

**Why a list that only shrinks, and why it is never regenerated.** The gate arrived before the oversized
files were split, so it must pass on a tree that does not yet meet it without passing on one that gets
worse. Recording each file at the count it had makes growth a failure from the first day, and failing a
stale entry means the list cannot outlive the files on it. A command that rewrote the list from the tree
would let any growth through as a regeneration — the mechanism [R-13](../open-questions.md) names for
snapshots — and a hand edit that raises a recorded count is visible in review as exactly that.

**What it costs:** a file that would be clearest whole — a long table, a wire format with many cases — is
split anyway, and the split costs navigation and some duplication of imports and context. The number
itself is judgement rather than measurement: about one tracked file in six was over 800 lines when it
was chosen, which describes the tree as it was rather than any property of review.

**Contestable because:** line count is a proxy for reviewability, and a poor one at the edges: an
800-line file of declarations is easier to review than a 300-line file of dense control flow, and a limit
invites splits along line count rather than along concern. The defence is that the proxy is cheap,
mechanical and uncontroversial to apply, and that a split forced at the wrong seam is still reviewed as a
change of its own.

## Traceability

**A requirement is verified by tests that name it.** [docs/README](../README.md) already says
identifiers exist to be referenced *"in commits, reviews, and tests"*; this makes the consequence
explicit, so that "which tests prove NFR-17" is answerable by search rather than by memory.

**A gate the coverage table names for a phase MUST have an instrument before that phase is declared
complete.** The [roadmap](../product/roadmap.md) forbids completing a phase while a requirement in its
Ships column is unmet, and a requirement with no instrument is unmet in the only sense that matters —
nobody can say whether it holds.

## The schema-diff job

[D-13](../mail/provider-model.md) requires CI to diff hand-written Graph types against the published
schema. That job depends on a third party's document at a third party's address, which makes it the one
gate that can fail for reasons unrelated to any change.

**It runs on a cadence rather than per change, its failure blocks a release rather than a merge, and an
unreachable schema is reported as unavailable rather than as a pass.** The last clause is the one that
matters: a fetch failure silently treated as "no diff" turns the gate off permanently the first time the
address moves, which is the failure D-13 exists to prevent, arriving through the mechanism meant to
prevent it.

## Related

- [Reference environment](../product/reference-environment.md) — the rig, the three corpora, and the
  measurement protocol these gates apply
- [Observability](../runtime/observability.md) — NFR-45 and the instrumentation the soak samples
- [Sanitizer invariants](../rendering/sanitizer-invariants.md) — NFR-40's five methods, the one
  subsystem that already had a taxonomy
- [Roadmap](../product/roadmap.md) — the phase gates these serve
- [Workspace](workspace.md) — the dependency gates, and the flag the fault-injection harness lives behind
