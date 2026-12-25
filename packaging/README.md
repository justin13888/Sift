# Channel artefacts

D-33 delivers through **Homebrew Cask on macOS and Flatpak on Linux from the first release.**
The Mac App Store is deferred, not rejected, and is reconsidered only together with D-113's
licensing question. Sift implements no update mechanism, and FR-26 requires it
detect that its own bundle has been replaced and surface a restart prompt rather than
continuing against replaced resources.

**Each of these files must have a named owner in this repository before the first release.**
That is not administrative: each carries values that become permanent on publication. The
owner is recorded in [`CODEOWNERS`](../CODEOWNERS), so a change to either file requests their
review.

| Artefact | Owner | What it makes permanent |
|---|---|---|
| [`homebrew/sift.rb`](homebrew/sift.rb) | @justin13888 | The on-disk layout — which fixes D-77's blob fan-out depth — and the Keychain service and access-group names |
| [`flatpak/net.justinchung.Sift.yml`](flatpak/net.justinchung.Sift.yml) | @justin13888 | The application id, which is simultaneously the D-Bus well-known name, the desktop-file name, the portal identity, and the data root |

### What the Cask publishes

`brew uninstall` and `brew upgrade` both run the Cask's **uninstall** stanza, so it removes the
bundle and nothing else: a stanza that deleted the container there would erase every account,
the blob store and the installation secret on each upgrade. User data goes only under **zap**
(`brew uninstall --zap`), which the user asks for explicitly.

| Published name | Value | Where it comes from |
|---|---|---|
| Data root, sandboxed build (D-45) | `~/Library/Containers/net.justinchung.sift` — the account databases, the shared blob index, the installation policy store, and the blob store under D-77's two-level, one-byte fan-out all live inside it | The bundle identifier; the platform places a sandboxed app's Application Support there |
| Data root, unsandboxed build | `~/Library/Application Support/net.justinchung.sift` | Where the same code resolves Application Support outside the sandbox — a build made with signing off, or a development tool such as the harness, and never a release |
| Keychain service | `net.justinchung.sift`, one generic-password item per account and credential kind | `KEYCHAIN_SERVICE` in `sift-foundation` |
| Keychain access group | `854G577S2Y.net.justinchung.sift` | `keychain_access_group` in `sift-foundation`: the team identifier in [the register](../docs/product/platform-baseline.md#the-reserved-identifier-register), prefixed to the bundle identifier |

The zap removes the trees whole rather than naming anything inside them, so the fan-out depth
is permanent because every installed copy's store is laid out by it, not because the stanza
spells it out.

## One version, every channel

D-62: **a single user-facing version identifies a source revision and is the same on every
channel.** A channel's own build counter is a packaging detail and never a version.

Support is a **migration floor** — the oldest schema version a current build can still migrate
forward from — advanced only deliberately and **never past a build that is still plausibly
installed**. Under D-33 there is no way to force an upgrade, and its own section
([platforms and distribution](../docs/product/platforms-and-distribution.md#d-33--platform-channels-only-sift-never-updates-itself))
observes that a build a user under Flatpak or a Cask never upgrades stays installed for what "may be years".

The obligation that creates is real work rather than a note: **a migration chain kept
compiling and kept tested against fixtures of every schema version above the floor.**

## What D-33 costs, stated

No self-update, so **no way to push an urgent fix** faster than each channel delivers it — in a
product whose primary adversary chooses the input. That is R-11, and it has no mitigation in this
directory. Until the App Store is reconsidered, macOS reaches only the users who install through a
Cask; reconsidering it brings back a second macOS build configuration and review-and-release
path, and App Review latency with no bypass.

**Every release carries notes stating what changed, and a release that fixes a security defect
must say so.** That is required rather than good practice, because D-33 leaves no in-app
update surface through which anything else could say it.

## Release notes and QA

| File | What it holds |
|---|---|
| [`RELEASE_NOTES.md`](RELEASE_NOTES.md) | One section per version, newest first, in the five parts its header names. The section is what the release publishes |
| [`QA_CHECKLIST.md`](QA_CHECKLIST.md) | The checks only an installed, signed, sandboxed bundle signed into real accounts can make, each traced to an identifier, with one result column per run |

Neither file is normative. Both sit here, beside the artefacts they describe, and not under `docs/`.

For each release candidate, in order:

1. Write the version's section in `RELEASE_NOTES.md`. For each issue listed under *Known
   limitations*, run `gh issue view N` and remove the ones that have closed. Name every security
   advisory fixed since the previous release. Merge the section to the default branch through a
   pull request before step 2: `release-rc` refuses a dirty worktree and a revision that is not
   on the default branch's first-parent history, and the notes belong to the revision released.
2. `git switch --detach origin/master` after `git fetch origin master`, then
   `mise run release-rc -- <version>`.
3. Publish the pre-release with the commands that task prints, adding the version's section as the
   notes: `--notes-file` with a file holding that section.
4. Run `QA_CHECKLIST.md` against the published artefact, adding a new run column, and file every
   `fail` against the identifier it traces to.

## The published signature, checked

`release-rc` checks the image it makes. This is the same question asked of the file a user downloads:
`Sift-0.1.3.dmg` from the v0.1.3 pre-release, checked on 2026-12-25 under macOS 26.6.1. It answers
D-33, D-45 and D-63 for the Cask channel; App Store signing is deferred with that channel.

| Check | Result |
|---|---|
| `shasum -a 256` against the published `.sha256` and the Cask's `sha256` | All three are `8a16c3506dec173037dd93c14424532d2ecc65ace850d8aac5ba3d64bfac0de5` |
| `xcrun stapler validate`, on the image and on the app inside | Validated, both |
| `spctl`, on the image (`-t open`) and on the app (`-t exec`) | Accepted, both, with `source=Notarized Developer ID` |
| `codesign --verify --strict`, with `--deep` on the app | Valid, both; `TeamIdentifier=854G577S2Y`; secure timestamps of 2026-12-13 |
| Hardened runtime | Flags `0x10000(runtime)` on both the arm64 and the x86_64 slice |
| Sandbox | `com.apple.security.app-sandbox` is true on both slices |
| Debugger attachment | No `com.apple.security.get-task-allow`, and no `com.apple.security.cs.*` exception to the hardened runtime |
| The other entitlements | Outgoing network, user-selected files, the address book, and the Keychain group `854G577S2Y.net.justinchung.sift`, with the application and team identifiers signing adds |
| Executables in the bundle | One, `Contents/MacOS/Sift` |
| Version, build and revision | 0.1.3, 162, `f2f23c1985fb4e6481fd180a508ff489c57f02c3`, which is the commit `v0.1.3` tags |
