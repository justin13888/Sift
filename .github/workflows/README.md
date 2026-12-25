# Gates

D-63 tiers gates by the machine they need, and only the cheapest tier blocks a change.

| Tier | Machine | Blocks | Where |
|---|---|---|---|
| Per-change | ordinary hosted runners | a merge | [`per-change.yml`](per-change.yml) |
| Per-integration | dedicated macOS and Linux machines, on a fixed cadence | a release | [`per-integration.yml`](per-integration.yml) — a hosted scaffold, weekly; the dedicated machines are not yet owned |
| Continuous | the reference rig, indefinitely, reporting a series rather than a verdict | a phase | [`continuous.yml`](continuous.yml) — NFR-5's full-size benchmark only, weekly on a hosted runner; the soak needs the dedicated hosts and #3 |

**"Blocks a merge" is a rule this project keeps, not one GitHub enforces.** `master` has no branch
protection and no required checks, and changes may be pushed to it directly, in which case
per-change first runs after the change has landed. The rule is therefore: a red per-change run
on `master` is fixed before anything else merges. A newer push to the same branch cancels the
run in progress, so a commit can end with no verdict of its own; the newer run tests a tree that
contains it, and a failure there may belong to either. `mise run ci` runs the same tasks before a
push, on the one host it is run on.

## NFR-5's benchmark

`mise run bench-search` builds the scale corpus in a scratch directory of its own — sealed, with
no credential store and no network — and replays typed queries against the application's search
a keystroke at a time, over five fresh launches, failing when a p95 exceeds 100 ms (#296).
Per-change runs it at a hundredth of the size (`search-latency`); [`continuous.yml`](continuous.yml)
runs it at full size and writes the figures to the run summary. The smoke blocks a merge; the
full size reports a series and no verdict (D-63's continuous scaffold), so a breach there is a
warning in the summary and only the benchmark failing to build or complete fails the run. Both figures are the runner's,
printed with the machine they came from: NFR-5 is stated on the reference environment, and a
hosted runner is not it.

## The per-integration scaffold

Until the dedicated hosts exist, [`per-integration.yml`](per-integration.yml) runs the tier on
hosted runners — one Intel, one Apple silicon — on a weekly schedule and on demand. Each leg
refuses to run unless it is on the architecture it names and not translated, then runs the
tests, the fault-injection tests, and the macOS shell build natively. A separate job runs D-13's
schema-diff gate, one leg per provider: Gmail against its live discovery document and Microsoft
Graph against its live published metadata. A failure in one leg does not stop the other.

**What it cannot stand in for**, stated so that its green is not read as more than it is:

- **R-13, compounded.** A hosted image is re-imaged on the provider's schedule, moving the
  macOS version under every gate with no Sift commit. Each run writes the image, OS build,
  page size and Xcode it ran on to its summary, so a moved figure can be put beside a moved
  host — but a baseline taken here is a baseline of an image, not of a machine.
- **No dedicated host.** No soak, no Linux leg beyond per-change's, and no footprint figure that
  counts for a target: the `footprint` job runs Q-12's protocol on both architectures and
  records an image's figures, which gate nothing.
- **No real session.** The three gates below still need a signed build in one.

"Blocks a release" is policy rather than mechanism until a release path checks this
workflow's latest run on the commit it releases.

**Every gate states its metric, its threshold, and how the threshold was derived (D-64),
and a threshold moves only by amendment — never in the run that is failing it.**

Two gates currently report a figure and block nothing, and that state is a roadmap
obligation rather than a permanent option:

- **NFR-26**'s perceptual diff, whose metric is recorded and whose number is not — #95.
- **NFR-47**'s contrast threshold — #26.

## Toolchain

**Every gate builds on the latest stable Rust, and no file names a release.**
`rust-toolchain.toml` names the `stable` channel and mise.toml's `rust` names the same one, so
a new release reaches every job without a commit. Rust 1.x is forward-compatible; what a new
stable can bring is a new lint under `RUSTFLAGS=-D warnings`, and that is fixed in the repository
when it lands rather than held off by a pin. A per-change failure that appears on a commit that
did not touch the code it names is that case: fix the lint, do not pin.

Two toolchains are deliberately not that one:

- **The floor.** `toolchain-floor` builds on Cargo.toml's `rust-version`, derived by
  `mise run check-floor`, so the minimum Sift promises is checked on every change.
- **The fuzz nightly** stays dated (D-120): the per-change `fuzz` job is a fixed-seed gate that
  blocks a merge, and a moving compiler would move the inputs that seed reaches. When it fails
  on a crash, the crashing input is the run's `fuzz-artifacts` artifact.

R-13 applies to the compiler as well as the image: a stable release moves the toolchain under
every gate with no Sift commit. `Swatinem/rust-cache` keys on the `rustc` version, so a new
release starts a fresh cache rather than reusing an incompatible one.

## What is deliberately not here

**Three per-change gates need a real macOS session rather than a runner image**, and each
fails *silently* on the wrong host, which is worse than not running: Keychain behaviour
(D-45 binds item access to the creating code's designated requirement), entitlements and
sandbox behaviour including NFR-49's provenance marking — **verified on both macOS
channels rather than once** — and login-item residency, which P0 makes a spike deciding
whether the App Store is a channel at all (#35).

**Signing credentials live with the machines that need them, and the release path is the
only job that holds them.**

## Traceability

A requirement is verified by tests that name it, so "which tests prove NFR-17" is
answerable by search. A gate the roadmap's coverage table names for a phase must have an
instrument before that phase is declared complete; **a requirement with no instrument is
unmet**, not deferred.
