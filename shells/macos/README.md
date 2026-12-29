# The macOS shell

D-61: **the platform's own application toolchain owns the bundle**, and the Rust core is
built into a static library it links. The Rust workspace never produces the `.app`.

```
mise run macos           # build it
mise run macos -- --run  # build it and launch it
```

That task is four commands in two toolchains, and the shape of it *is* D-61:

```
cargo build --release -p sift-abi        # produces libsift_abi.a
cargo xtask header                       # asserts the committed header matches the ABI
xcodegen generate --spec shells/macos/project.yml --project shells/macos
xcodebuild ... -allowProvisioningUpdates archive   # then -exportArchive for Developer ID
```

The header step is not ceremony. The project links `-lsift_abi` against a committed header, so
without it a drifted ABI links successfully against a stale declaration.

A Release `Sift.app` lands in `shells/macos/.build/export/`, a Debug one in
`shells/macos/.build/xcode/Build/Products/Debug/`, so `mise run clean-swift` still reclaims the
whole build tree.

## Why the project is generated

`shells/macos/project.yml` is the committed spec; `Sift.xcodeproj` is generated from it and is
not committed. D-61 rejects *"a bespoke script assembling the bundle from parts"*, and nothing
here assembles one — XcodeGen emits a project, and Xcode compiles, links, assembles, signs and
stamps the bundle. What D-61 protects is that the Info.plist, the URL types, the entitlements
and the signing posture live in the platform's own format and are enforced by its own
machinery, and they do. What it buys is a spec a reviewer can read instead of four hundred
lines of UUID-keyed plist.

`Info.plist` is committed beside it, because it is the file every one of those obligations
eventually lands in.

## Every build is signed under the team, sandboxed and hardened

D-45. The bundle is signed under team `854G577S2Y` with the entitlements in `Sift.entitlements`
— the sandbox, outgoing network, user-selected file access, the Keychain access group
`854G577S2Y.net.justinchung.sift`, and the address book — and the hardened runtime, in **both**
configurations. What differs is the identity:

| | Debug | Release |
|---|---|---|
| Identity | Apple Development | Developer ID Application, timestamped |
| How | `build` | `archive`, then `-exportArchive` with `ExportOptions.plist` |
| `get-task-allow` | yes, so a debugger attaches | never |

The access group is a restricted entitlement: a process claiming it without a provisioning
profile that authorises it is killed at launch. So the build needs the developer account signed
in to Xcode (Settings → Accounts), and passes `-allowProvisioningUpdates` so Xcode fetches the
profile — and, on a Mac's first Debug build, registers that Mac with the team.

`mise run macos` then reads the bundle back: `codesign --verify --strict`, the entitlements
**exactly** as declared (plus the application and team identifiers the profile stamps, and
`get-task-allow` on Debug), the hardened-runtime flag, the signing identity, and on Release the
timestamp. A bundle that lost an entitlement fails the task rather than a user's Keychain.

**A machine with no identity** — CI first — builds with `--ad-hoc` (implied when `CI=true`):
the same entitlements and runtime, with only the identity overridden. That checks the bundle
builds and carries the right set; the platform will not launch it, so `--ad-hoc` refuses
`--run`.

**Accounts added by an earlier, ad-hoc build must be added again.** Their credentials sit in
the login keychain under the old ad-hoc signature, which the team-signed bundle neither reads
nor migrates; it keeps its own in the data-protection keychain, in the access group above. The
same goes for `~/Library/Application Support/net.justinchung.sift`: a sandboxed build keeps its
data inside `~/Library/Containers/net.justinchung.sift` instead, and starts empty.

An ordinary build is one architecture: `cargo` produces the host's, and the project builds the
one it has. D-46's universal artefact is `mise run macos -- --universal`, which builds the core for
both, joins the two with `lipo`, and links that archive by its path.

## What `--run` gives you

Sift launches as an accessory — `LSUIElement`, no dock icon — and the menu-bar envelope is the
always-on surface FR-22 requires. But it **opens a window and joins the dock**, because the
account-less state *is* the add-account flow rather than an empty inbox, and the shell raises
Sift to a regular application while any window is open. So it appears in the dock and the
application switcher, and `--run` prints the bundle path and the pid rather than asserting a
launch it never confirmed.

On a first run that is the add-account screen. On any later run it is the mail: the layer is
asked how many accounts the container holds, so an account added once is found again, its store
opened sealed and its queue rebuilt from its journal. The window-less accessory state is reached
by closing the window, not by starting.

`--run` quits whatever is already running under the bundle identifier before launching, because
`open` resolves a running application by that identifier — so without it you would be looking at
the previous build, or at an installed copy, with nothing to tell you. It asks for a quit rather
than signalling one, so D-70's teardown runs.

Closing that window does not quit — FR-25 — it lowers Sift back to the menu bar. "Quit Sift
entirely" is the deliberate act, worded the same in the tray and in the application menu
because neither may be the silent consequence of the other.

## The OAuth client, and the two things that must agree about it

There is one client per provider kind, each per-installation configuration and none committed.
`mise run macos` reads them from `oauth-client.<kind>.txt` or `$SIFT_OAUTH_CLIENT_ID_<KIND>`
(`oauth-client.txt` and `$SIFT_OAUTH_CLIENT_ID` still configure the Google one), derives the
callback scheme the Google client requires, and writes all of it into `OAuthClient.xcconfig`,
which the generated project reads. The bundle carries the clients as a `SiftOAuthClients`
dictionary keyed by the core's opaque kind strings; the shell copies it across the boundary
without reading it, and asks the core which providers it can offer. **In a file rather
than in the environment, and that is not stylistic.** The spec used to set these to
`${VAR:-default}`; XcodeGen implements no such operator and passed the token through verbatim,
so the values reached a bundle only because `xcodebuild` inherits the environment this task had
exported. Every other way of building produced a bundle with no client and no derived scheme,
silently — an Info.plist key whose expansion is empty is *removed* rather than emptied.

So the task reads the built `Info.plist` back and fails when the client or the scheme is not in
it. It used to print what it intended and never look at what it made, and the difference was
paid by a user who granted consent in a browser and came back to nothing.

Sift checks the same thing at runtime, and this is the part that matters: it reports the client
and the schemes its bundle claims, and the **core** decides whether the one this client requires
is among them. Where it is not, the sign-in is refused before a browser opens, naming both. A
shell that asserted the answer instead is what let the failure through.

A sign-in started in Sift returns through the platform's authentication session rather than
through the launch services database — same system browser, same cookies, and the callback comes
straight back to the process holding the PKCE verifier. `application(_:open:)` stays wired
because the bundle still registers the scheme under D-109.

**Which matters more than it sounds, once both configurations exist.** Debug and Release are the
same bundle identifier claiming the same derived scheme from two paths, so the launch services
database resolves the scheme to whichever registered last — build Debug and a callback routed by
the operating system reaches the Debug copy, whichever one you are looking at. D-45 gives Sift
one identity deliberately and this is a development-only consequence of it, but it is not
fixable from here, and it is one more reason a flow started in this process comes back to it.

## What this costs, from D-61

- The macOS build is **not reproducible from `cargo build` alone**.
- A contributor needs the platform toolchain.
- **CI needs a macOS host for even a smoke build.**
- A build-time concern — a feature flag, a vendored source path, an embedded asset — has to
  be expressed **twice**, and can drift the way D-17 refuses to let the shells drift. The
  mitigation is that the list is short and enumerated in `docs/build/workspace.md`.

## Two channels, one identity

D-45 gives the App Store build and the Homebrew Cask build **one bundle identifier, one team
identifier, and sandboxing for both**. Two identifiers would mean two containers, two
per-installation secrets, and under D-43 a channel switch that destroys the blob cache and
re-authenticates every account. The cost accepted is that the two builds cannot be installed
side by side.

The Cask build is not reviewed by the platform, so it needs its own path: a distribution
certificate under the same team identifier, the hardened runtime, and **notarization with
stapling** — so a first launch does not depend on the user being online.

`mise run release-rc -- <version>` is that path, on the release machine and nowhere else. It
refuses a dirty worktree, a revision not on the default branch, a failing `mise run deny`, a
missing Developer ID identity, or a missing `sift-notary` notarytool profile, naming each. A
missing OAuth client is a warning, not a refusal: it names the provider the build will not
offer, and repeats it in the closing summary. It then builds universal, notarizes and staples the app, wraps it in
`Sift-<version>.dmg` (itself signed, notarized and stapled), keeps the dSYM, and writes the DMG's
sha256 into `packaging/homebrew/sift.rb`. The build number is the revision's position on the
default branch's first-parent history, so it is never reused. **It publishes nothing**: the
tag, the GitHub release and the Cask commit are printed for a person to run.

**The hardened runtime is load-bearing rather than hygiene.** The threat model puts an
in-address-space attacker out of scope *because the platform prevents it*; an entitlement
re-permitting debugger attachment would move a whole class of attack into scope silently.

## Entitlements

The app sandbox itself; outgoing network connections; user-selected read-write file access
for FR-10's save; Keychain access groups for NFR-23; and the address-book entitlement **with
its usage description**, without which FR-40 is silently absent rather than degraded.

## What each file is

D-151 in `docs/architecture/ui-shell.md`: a shell holds views, words, facts only the platform can
tell it, and the state of its own windows. Every other choice is the core's, or is in the next
section with the reason it is still here. This is how the sources sorted when that was decided. It
is not checked, and a new view needs no line in it.

| Kind | Files |
|---|---|
| Views, menus and windows | `AccountStatusPopover`, `AddAccountWindow` and `+Password`, `AttachmentBar`, `BlockedContentBar`, `BodyView`, `CommandPalette`, `ImageProxyForm`, `InvitationCard`, `MainWindowController` and its extensions, `MenuBar`, `MessageRowView`, `ReaderViewController` and its extensions, `ReconciliationBar`, `RuntimePanel`, `SearchStatusBar`, `SettingsPane`, `SettingsWindow` and its extensions, `SidebarCell`, `StandaloneReader`, `UndoBar` |
| Words | `Announce`, `DiscardWords`, `ImageWords`, `InvitationWords`, `QueueWords`, `RemovalWords`, `SearchWords`, `UnreachableWords`, `UnsubscribeWords`; and beside a view or a platform service, `ActionRegister`, `Annunciator`, `NewMailNotifier` |
| The platform, the boundary and the process | `ApplicationShell` and its extensions, `HostCallbacks`, `LoginItem`, `MessageRow`, `NetworkReport`, `Provenance`, `SavedSearch`, `WindowHolders`, `WindowTeardown`, `main` |
| Checks and measurement | `AccessibilityProbe`, `AccountStatusProbe`, `BodyViewProbe`, `Diagnostics`, `KeychainProbe` |

## Decisions the shell still makes

*Moves* names the issue. *Stays* means it is about this window or was decided to be the shell's.
*Waits* means the core could own it, and moving it would do nothing for macOS alone, so it moves
when the Linux shell needs it.

`cargo xtask invariants` requires a line here for every Swift file that imports only Foundation or
CryptoKit and is not named `*Words.swift`. It fails on a line whose file is gone, on an empty cell,
and on an outcome that is not one of the three words with a reason or an issue after it. A file is
named by its path under `Sources/SiftShell`. A file in `Generated/` there needs no line, because what
a tool writes from the core decides nothing here. It must carry the comment
`GENERATED FROM crates/abi/sift-abi. Do not edit.`, as `sift.h` does, and the gate fails on one that
does not. The other lines are kept by hand.

| File | What it decides | Outcome |
|---|---|---|
| `Account.swift` | Why an account needs attention, and what is said first when it is also offline or syncing | Moves: the reason, #453. The order of words and the button offered stay: they are one shell's wording of one condition |
| `AddAccountWindow.swift` | The name an account gets when none is typed ("Mail"), and the number added to one already in use | Waits. The core already refuses a name in use, and the numbering works on macOS. The word itself stays, because it is the shell's |
| `ApplicationShell+Accounts.swift` | Which account's sign-in prompt is shown when several need one | Waits. It works, and it is mostly about which window can hold a sheet |
| `ApplicationShell+Invoke.swift` | The recipients and subject handed to the mail app for a reply | Moves: #451 |
| `ApplicationShell+Windows.swift` | Whether everything is paused, and pausing every account | Moves: #453 |
| `MessageListViewController.swift` | Which row is selected first | Waits. It is about this list |
| `MessageListViewController+Search.swift` | When to ask for the next page of a search and how the server's half joins it; what stays drawn while a search is made | Waits. The core ranks and merges the hits; what is left is when this list asks |
| `PaneHold.swift` | What the reader keeps on screen while the message chosen next is on its way, when it says that one is loading, and that each message is said to have loaded once | Stays. It is the state of one pane: the layer answers the newest request, and only the reader knows what it is still showing |
| `QueueList.swift` | Which of the selected changes each action takes, and what is asked first | Waits. It is tested here, and the layer already says which can be retried |
| `ReaderViewController+Document.swift` | When to ask again for a message the provider throttled | Moves: #454 |
| `SearchAssistant.swift` | What completes the word being typed in a search | Moves: #452. The words for each operator stay |
| `SettingsTopic.swift` | Which tab a setting is on | Stays. D-101 assigns the tabs in its table and has each shell carry them |
| `SidebarModel.swift` | Which rows are open, what a filter keeps, where the arrow keys go, when a refresh is worth drawing, what an account's rows are drawn from until they have been read, and when another mailbox's rows leave the list | Stays. It is the state of one sidebar, and a toolkit's own tree may supply part of it |
| `SidebarModel.swift` | How a collapsed tag is remembered without its name, which comes from mail, reaching plaintext preferences (D-22), and when a remembered tag is forgotten, such as once its account is removed (FR-4) | Waits. The rule is the same on any toolkit, so a second shell must not write its own. It is right and tested on macOS, where moving it would change nothing |
| `SidebarViewController.swift` | Which folders have to be shown so that a watched one has its parents | Waits. The core already gives the order and depth, and nothing is wrong with it on macOS |
| `StaleAnswer.swift` | Which layer a late answer's document is closed against | Stays. It follows the lifetime of one reader |
| `UnsubscribeArrival.swift` | What a late answer does to the unsubscribe button on screen | Stays. Only the reader knows what it is showing |

## Not built here

`mise run harness` drives the whole application with no window at all (D-65), and the Linux
shell is an ordinary Cargo binary — `mise run linux` (`crates/shells/sift-gtk`).
