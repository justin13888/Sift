# Release QA checklist

These are the checks that `mise run check` and CI cannot make. Each one needs an installed, signed,
sandboxed and notarized Sift that is signed in to real accounts. Run the checklist on every release
candidate before it is published to the Cask, and keep each run's results here.

This file is **not normative.** Every check traces to a requirement (FR, NFR), a decision (D), an
invariant (N) or an issue. A failure is filed against that identifier, and the identifier's owning
document in [`docs/`](../docs/README.md) says what is required. If this file and `docs/` disagree,
`docs/` is right and this file is the defect.

## How to record a run

1. Add a row to [Runs](#runs) and a result column headed with its run number (`R1`, `R2`, …) to
   every table below. Keep earlier columns. They are the history.
2. Write one of these in each cell:

   | Result | Meaning |
   |---|---|
   | `pass` | The *Pass when* column held. |
   | `fail #N` | It did not hold, and issue #N is filed against the identifier in *Traces to*. |
   | `known #N` | It failed the way the open issue in *Known open* says it would. Nothing new to file. |
   | `n/a: reason` | It could not be run, for example because no work account was available. |
   | a number | For [Resources](#resources), the figure observed, with its unit. |

3. A `known #N` whose issue has since closed is a `fail`: the fix did not reach the build.
4. Check IDs are permanent. A check that no longer applies is struck through, and its ID is never
   reused.

**Resource figures are observations, not validation.** Every number in `docs/` is a hypothesis until
it is measured on the [reference environment](../docs/product/reference-environment.md). A figure
recorded here says what one machine showed. It neither confirms nor changes a budget.

## Runs

| Run | Version | Build | Revision | Date | Mac (model, chip, macOS) | Tester |
|---|---|---|---|---|---|---|
| R1 | 0.1.0 | | | | | @justin13888 |

## Before you start

- **The artefacts** from `mise run release-rc -- <version>` on the release machine:
  `target/release-rc/<version>/Sift-<version>.dmg` and its `.sha256`. [Cask](#cask) needs the
  pre-release published first, using the commands `release-rc` prints.
- **What `release-rc` warned about.** A provider whose OAuth client was missing is not in the
  build. Mark its checks `n/a: no client`.
- **Accounts:**
  - A JMAP account, such as one on a self-hosted Stalwart server, with an app password. The server
    must answer over HTTPS with a certificate macOS trusts. For JMAP-2, it should also be reachable
    at an address on your own network or VPN.
  - A Google account on the OAuth client's test-user list, and one that is not on it.
  - A personal Outlook.com account.
  - A Microsoft 365 work or school account, if one is available.
  - Every triage action in this checklist is **undone** after it is checked, so real mail ends
    where it started.
- **A second way to see each mailbox**, such as the provider's web client, to confirm what reached
  the server.
- **A way to send yourself test mail** from outside Sift. Sift cannot send. Test mail needs:
  - an ordinary HTML newsletter;
  - a message with an attachment;
  - the hostile message described in [READ-2](#reading-and-rendering).
- **A request-capture URL** that you control and that logs every hit, such as a request bin, for
  READ-2.
- **A clean start.** No Sift data from a development build: delete
  `~/Library/Application Support/net.justinchung.sift` and `~/Library/Containers/net.justinchung.sift`.
  Also remove any Keychain item whose service is `net.justinchung.sift`.

Commands below assume the app is at `/Applications/Sift.app` and `V` is the version under test,
for example `V=0.1.0`.

## Install

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| INS-1 | `shasum -a 256 -c Sift-$V.dmg.sha256` | `OK`, and the digest equals the Cask's `sha256` line | D-62 | | |
| INS-2 | `xcrun stapler validate Sift-$V.dmg` and `spctl -a -t open --context context:primary-signature -vv Sift-$V.dmg` | Validated; `accepted` with `source=Notarized Developer ID` | D-45 | | |
| INS-3 | Open the DMG | A small window opens in icon view with no toolbar and no sidebar: *Sift* with the app icon on the left, an *Applications* folder on the right, level with it, and nothing else. Both icons and both names are whole without scrolling or resizing. Dragging *Sift* onto *Applications* installs it. `mise run dmg-check` asserts the layout's values, so this judges how it looks | D-33, #62 | | |
| INS-4 | `codesign --verify --deep --strict --verbose=2 /Applications/Sift.app` and `codesign -dv /Applications/Sift.app` | Valid on disk, satisfies its designated requirement, `TeamIdentifier=854G577S2Y`, flags include `runtime` | D-45 | | |
| INS-5 | `codesign -d --entitlements - /Applications/Sift.app` | `com.apple.security.app-sandbox` is true, and the Keychain access group is `854G577S2Y.net.justinchung.sift`. No `get-task-allow`, `disable-library-validation` or `allow-unsigned-executable-memory` | D-45, NFR-23 | | |
| INS-6 | `spctl -a -vv -t exec /Applications/Sift.app` and `xcrun stapler validate /Applications/Sift.app` | `accepted`, `source=Notarized Developer ID`; validated | D-45 | | |
| INS-7 | Mark the DMG as downloaded before mounting (`xattr -w com.apple.quarantine "0081;$(printf %x "$(date +%s)");Safari;" Sift-$V.dmg`), install from it, turn networking off, then open Sift for the first time | Gatekeeper shows only its "downloaded from the internet" confirmation. It shows no "cannot be verified" or malware warning, and Sift opens with no network | D-45, D-46 | | |
| INS-8 | `lipo -archs /Applications/Sift.app/Contents/MacOS/Sift` | `x86_64 arm64` | D-46 | | |
| INS-9 | On Apple silicon, `arch -x86_64 /Applications/Sift.app/Contents/MacOS/Sift` (Rosetta). On an Intel Mac, launch normally | The Intel slice launches and reaches its window. Quit it with *Quit Sift Entirely* | D-46 | | |
| INS-10 | *Sift → About Sift* | Shows version `$V` and the build number the run row records | D-62 | | |
| INS-11 | Activity Monitor, with the *Sandbox* column shown | Sift reads `Yes` | D-45, NFR-25 | | |
| INS-12 | While Sift is running, drag the same or a newer `Sift.app` over the installed one | Sift says *Sift was updated and needs to restart* instead of running on against the replaced bundle | FR-26 | | |

### Cask

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| CSK-1 | `brew style --except-cops Style/FrozenStringLiteralComment packaging/homebrew/sift.rb` | No offences | D-33 | | |
| CSK-2 | With the DMG-installed copy removed, install from a local tap holding the release commit's Cask: `brew tap-new --no-git local/sift`, copy `packaging/homebrew/sift.rb` into `$(brew --repository local/sift)/Casks/`, then `brew install --cask local/sift/sift` | The download's checksum verifies against the Cask's `sha256` line, and the installed app passes INS-4 to INS-6 | D-33, D-62 | | |

## First run

With no Sift data present (see [Before you start](#before-you-start)).

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| RUN-1 | Launch Sift | The first window is *Add an Account*, not an empty inbox | [ui-shell First run](../docs/architecture/ui-shell.md#first-run), FR-1 | | |
| RUN-2 | Read the *Add an Account* window | It says *Sift reads your mail. It does not send it.* | FR-41 | | |
| RUN-3 | The add-account choices | *Connect a JMAP Server…* is offered. Gmail and Microsoft are each offered exactly when `release-rc` did not warn that its OAuth client was missing. IMAP is not offered | FR-1 | | |
| RUN-4 | Watch for system permission prompts from launch until an account is added | None at launch. Notifications are asked for only when the first account is added or first syncs. Contacts are asked for only when a name is first resolved, if at all | ui-shell First run, FR-23, FR-40 | | |

## Sign-in

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| AUTH-1 | Add the Gmail test user | The browser opens Google's consent. Continue through *Google hasn't verified this app* using *Advanced*. The consent asks for one Gmail permission. The browser returns to Sift, and the account appears and starts syncing | FR-2, D-36, D-109, D-88, #16 | | |
| AUTH-2 | Try to add a Google account that is not on the test-user list | Google refuses it. Sift is left with no half-added account and can start again | FR-2 | | |
| AUTH-3 | Add the Outlook.com account | Same as AUTH-1, through Microsoft's consent | FR-1, FR-2, D-36 | | |
| AUTH-4 | Add the Microsoft 365 work or school account | Same as AUTH-3, through the same sign-in. No separate work option | FR-1, D-12 | | |
| AUTH-5 | Start adding an account, then close the browser tab or cancel in Sift | Sift returns to where it was, with no account added and nothing stuck waiting | FR-2 | | |
| AUTH-6 | *Quit Sift Entirely*, then relaunch | Every account syncs, with no Keychain password prompt and no browser | FR-2, NFR-23 | | |
| AUTH-7 | In Keychain Access, search `net.justinchung.sift`. Then `grep -rIl -e 'ya29\.' -e 'EwB' ~/Library/Containers/net.justinchung.sift` | Keychain items exist for the accounts. The grep finds nothing: no token is stored outside the Keychain | NFR-23, [credentials](../docs/security/credentials.md) | | |
| AUTH-8 | Leave Sift running for more than an hour, then trigger a sync | It syncs without any prompt, because the refresh happened silently | FR-2 | | |
| AUTH-9 | Revoke Sift's access at the provider (Google: *Third-party apps & services*; Microsoft: *Apps and services you've given access*). Close Sift's windows | The account turns *Needs authentication*, and this reaches you from the menu bar with no window open | D-49, [failure-model](../docs/runtime/failure-model.md) | | |
| AUTH-10 | *Sign In Again…* on that account | Sign-in restores it, and Sift offers to remove the old account it replaces | FR-2, FR-4, #60 | | |
| AUTH-11 | Add a mailbox that is already in Sift, once each for Gmail, Microsoft and JMAP | Sift warns that the mailbox seems to be configured already, and lets you continue | D-89 | #178 (Microsoft and JMAP do not warn) | |
| AUTH-12 | Record `ls -R ~/Library/Containers/net.justinchung.sift/Data/Library` and the Keychain items. Then use *Remove Account…* on one account and confirm | A confirmation appears first. Afterwards the account's database, the blobs only it referenced, and its Keychain items are gone, and the other accounts are untouched | FR-4 | | |
| AUTH-13 | Seven days after AUTH-1 | The Gmail account shows *Needs authentication*. This is expected for a test user and is not a defect. *Sign In Again…* restores it | D-49, #16 | | |

## JMAP

A JMAP account is added by server address and password, not through a browser. Run these before
[Sync and triage](#sync-and-triage), which then applies to the JMAP account as to the others.

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| JMAP-1 | *Connect a JMAP Server…*, then type the server's `https://` address (a host and at most a port, no path), your user name and the app password, and *Add Account* | The account appears at once and starts its first sync. No browser opens | FR-1, D-88, D-123 | | |
| JMAP-2 | Add the server by its address on your own network or VPN (a private IP address, or a name that resolves to one), or use that address in JMAP-1. Then open a message that names an image on a private address, and *Load Once* | The account connects and syncs. The image a message names on a private address is still not fetched | D-123, N-1 | | |
| JMAP-3 | Add the server again with an `http://` address | Sift refuses it before sending anything, and says the address must be an https address. It does not quietly upgrade it | D-123 | | |
| JMAP-4 | Add an account with a wrong password, then give the right one when asked | The account shows *Needs authentication*, and Sift asks for a new password in place rather than adding a second account. Nothing more is sent until you enter it. With the right one, the account syncs | FR-2, D-88, D-49 | | |
| JMAP-5 | *Quit Sift Entirely*, then relaunch | The JMAP account is still there and syncs, with no password prompt. Keychain Access shows its password under `net.justinchung.sift`, and `grep -rIl '<the password>' ~/Library/Containers/net.justinchung.sift` finds nothing | FR-1, NFR-23 | | |
| JMAP-6 | Watch the first sync, then send yourself a message from another client | Folders and mail arrive newest first. The new message appears within about a minute without any action, because Sift polls every 60 seconds | D-53, L-30, [scheduling](../docs/runtime/scheduling.md) | #176 (no push) | |
| JMAP-7 | Search for a word that is only in a message Sift has not downloaded | The server's results are labelled as coming from it, and the message can be opened | FR-21 | | |
| JMAP-8 | WRITE-1 to WRITE-3 on the JMAP account, then archive, trash, flag, mark read and unread, tag, and report junk, undoing each | Each change shows at once, reaches the server once the account may be changed, and shows in another client such as the server's web interface. Undo reverses each in both places | D-110, FR-13, FR-15 | | |
| JMAP-10 | Leave the JMAP account syncing for 10 minutes, then `grep ' sync ' diagnostic.log` in the Diagnostics folder | No `reason=no_answer` line. Any that appears carries a `stage=` naming where the exchange was lost (`tls`, `write`, `reset`, `first_byte` or `answer`), and is filed against #284 with that line. Run before JMAP-9, which removes the account. If the account shows *Server unreachable*, its reason matches that stage | NFR-55, D-49, #284 | | |
| JMAP-9 | *Remove Account…* on the JMAP account | After the confirmation, the account's data and its password in the Keychain are gone, and the other accounts are untouched | FR-4, NFR-23 | | |

## Sync and triage

Every intent is undone after it is checked. Do WRITE-1 before anything else in this section.

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| SYNC-1 | Watch a new account's first sync | Progress is visible, newest mail arrives first, and the account reads *Recovering* until the backfill ends | D-53, NFR-18 | | |
| SYNC-2 | Send yourself a message from outside Sift | It appears on a later poll without any action from you. Record how long it took | [scheduling](../docs/runtime/scheduling.md) | | |
| SYNC-3 | While a large account syncs, click through the list and use the menus | Sift keeps responding | D-19 | | |
| WRITE-1 | Once on the JMAP account and once on the Gmail account, each newly added: archive a message, then open *Sift → Runtime…* | The message leaves Sift's list but is still in the inbox on the web. The runtime window lists the intent as *Pending* and says *Nothing was sent — this mailbox is only being watched* | D-110 | | |
| WRITE-2 | On each of the two accounts, turn on *Sift may change this mailbox* | Within about a minute, with no *Send*, the pending intent is sent to the provider, and the web client shows it archived. Undo it (⌘Z) | D-110, FR-15 | | |
| WRITE-3 | On each of the two accounts, turn the switch off again and triage a message | Nothing reaches the server, and the intent waits as *Pending* | D-110 | | |
| WRITE-4 | With writes on, provoke a refusal: in the web client delete a message for good (delete it, then empty the Trash), then archive it in Sift before the next poll removes it. On a JMAP account whose server has no archive mailbox, archiving any message is refused too. Wait for the next flush without opening *Runtime…*, once with a window open and once with every window closed, once with *Reduce motion* on (System Settings → Accessibility → Display), and once with Sift's notifications turned off (System Settings → Notifications) | The row comes back. With a window open, a notice above the bottom of the window says the provider refused to archive 1 message in that account and that it is back where the server has it, and goes after about twelve seconds or on *Dismiss*; no banner covers it. With every window closed, a notification says the same. With notifications off, the window's notice still appears, and no permission prompt appears. VoiceOver speaks the same sentence once. Nothing animates, and the notice is the same under reduced motion. The account's status is unchanged | D-38, D-110, FR-16, #316 | | |
| WRITE-5 | After WRITE-4 with a window open, look at the row that came back, once with *Reduce motion* off and once with it on, and once with VoiceOver on (⌘F5) moving onto the row. Then open the message in the reader and wait for it to finish loading | The row that came back, and no other, shows *↺ Put back* beside its other marks. Nothing animates, and the mark is the same with *Reduce motion* on or off. VoiceOver begins the row with *Put back: the server refused a change*. Once the message has loaded in the reader, the mark is gone from its row, and it does not come back after the next poll | D-38, D-56, NFR-27, #334 | | |
| TRI-1 | *Archive* (⌃⌘A), once on the JMAP account and once on the Gmail account. On Gmail, use an inbox message that sits in a category tab (Updates, Promotions, Social or Forums), and undo after the archive has reached the server | Leaves the list at once and reaches the server, and stays gone after the next poll. In each provider's web client the message is out of the inbox and still in some folder: Archive on JMAP, All Mail on Gmail. Undo puts it back in both places. On Gmail the web client shows it back in the inbox under the same tab, not only in the tab with the inbox label missing | FR-13, FR-15, NFR-7, #310, #315 | | |
| TRI-2 | *Move to Folder…* (⇧⌘M), and choose a folder from the list it offers, once on the JMAP account and once on the Gmail account. On Gmail, use a message that carries a user label | Same as TRI-1, into the chosen folder. The list offers only the message's own account's folders. On Gmail the message keeps its user label in the web client. Undo puts it back in the inbox in both places | FR-13, FR-15, #312 | | |
| TRI-3 | *Move to Trash* (⌫), once on the JMAP account and once on the Gmail account | Same as TRI-1, into Trash: the trash mailbox on JMAP, Trash on Gmail. Undo puts it back in both places | FR-13, FR-15, #311 | | |
| TRI-4 | *Flag* (⇧⌘L) | The flag shows at once and on the server, and undo clears it | FR-13, FR-15 | | |
| TRI-5 | *Mark as Read* (⌃⌘R) and *Mark as Unread* (⇧⌘U) | Reflected at once and on the server, and undo reverses each | FR-13, FR-15 | | |
| TRI-6 | *Add Tag…* (⌃⌘T) and *Remove Tag…* (⌃⇧⌘T), once on the JMAP account and once on the Gmail account | *Remove Tag…* offers only the tags the selected message carries, as a list to choose from with no field to type in. With no tag on the message it beeps and opens nothing. *Add Tag…* lists the account's existing tags and also accepts a new name. The JMAP keyword or Gmail label is added or removed in the web client, stays that way after the next poll, and undo reverses each | FR-13, FR-15, FR-37, #312 | #329 (a tag removed in Sift may be offered again by *Remove Tag…* between the flush and the next poll); #331 (on the JMAP account, until the message is fetched again) | |
| TRI-7 | *Report Junk* (⇧⌘J), then undo it, then *Report Not Junk* (⌥⇧⌘J) on a message in Junk, once on the JMAP account and once on the Gmail account. Check the Message menu and the palette before each | Both accounts word the pair as a report: the menu and the palette say *Report Junk* and *Report Not Junk*, never *Move to Junk*, and the undo bar says *Reported as junk*. The message leaves the list at once and, in the web client, is in Junk (the junk mailbox on JMAP, Spam on Gmail). Undo returns it to the inbox in both places. *Report Not Junk* returns a message from Junk to the inbox in both places | FR-13, FR-15, FR-39, D-40, #313 | | |
| TRI-8 | *Delete Permanently…* (⇧⌘⌫), on a message you sent yourself for this purpose, once on the JMAP account and once on the Gmail account | On the JMAP account (and on Microsoft): a confirmation, and the message stays in the list until the flush rather than leaving at once, and is then gone from the web client with no undo. On Gmail: the action is unavailable rather than approximated | FR-13, FR-14, FR-15, NFR-7, #311 | | |
| TRI-9 | Once on the JMAP account and once on the Gmail account: select at least 100 messages and archive them together, note the time, and watch the provider's web client until the last of them leaves its inbox. Then undo | All of them move and all of them come back. Record how long the last one took to reach the server: within a minute or so of the next flush, not a minute per batch | FR-17 | | |
| TRI-10 | Archive a thread from a collapsed row, then undo | Every message in the thread moves and comes back | FR-38 | | |
| TRI-11 | Once on the JMAP account and once on the Gmail account: open an unread message and wait past the dwell (L-21) with Sift's window focused. Then open another unread message and switch to another app before the dwell ends | The first message turns read in Sift and, after the next flush, in the provider's web client. The second stays unread in both | FR-13, D-52 | #329 (the first may show unread in Sift again between the flush and the next poll) | |
| TRI-12 | Once on the JMAP account and once on the Gmail account: flag (star) a message in the provider's web client, let Sift sync it, select it and choose *Unflag* (⌥⇧⌘L). Then select a message that is not flagged and open the *Message* menu | The message reads unflagged in Sift at once and, after the next flush, in the web client. *Unflag* is not in the menu over the unflagged message | FR-13, D-98 | #331 (on JMAP, flag a message Sift does not hold yet, such as a new one to yourself, or Sift never sees the flag); #329 (it may read flagged in Sift again between the flush and the next poll) | |
| SYNC-4 | *Pause Syncing* from the menu bar icon, then *Resume Syncing* | Accounts read *Paused by the user* and stop polling, then resume | FR-22, D-49 | | |
| SYNC-5 | Turn networking off. Read cached mail, open an uncached message, and archive something | Cached mail reads normally. The uncached one says it is not cached, as opposed to not available. The archive applies locally and waits | FR-12, FR-14 | | |
| SYNC-6 | Turn networking back on | The waiting intent is sent and no account turns *Needs authentication*. Undo it | NFR-33, NFR-34 | | |
| SYNC-7 | With syncing paused and an intent waiting, `kill -9 $(pgrep -x Sift)` and relaunch | The intent is still queued, and after resuming it is applied once, not twice. Undo it | NFR-16, FR-18 | | |
| SYNC-8 | Leave Sift running with its window closed and send yourself a message | One notification is posted, and clicking it opens that message | FR-23 | | |
| SYNC-9 | In *Settings…*, turn on quiet mode, then send yourself a message. Turn it off, and turn off notifications for one account or folder, and send one there | They exist in *Settings…*. No banner is posted while quiet mode is on, or for the account or folder you turned off | FR-23 | | |

## Reading and rendering

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| READ-1 | Open an ordinary HTML newsletter | It renders legibly, with remote images blocked and a bar outside the message saying so | FR-8, N-1 | | |
| READ-2 | Open a message you built to be hostile. It should contain `<script>`, an `onload=` handler, `<img>`, `<link rel=stylesheet>`, a CSS `background:url()`, `@import`, a `<meta http-equiv=refresh>`, an `<iframe>`, and a `<form action>`, each pointing at your request-capture URL. Scroll and hover over all of it | Nothing runs, and the capture URL receives **no request at all**, including after the message has been open for a minute | N-1, NFR-20, NFR-21 | | |
| READ-3 | *Always Load From This Sender* in the bar above READ-1's newsletter, and the menu item *Always Load Images From Sender* (⇧⌘I) | On a Gmail or JMAP account, both controls appear on a newsletter your mail server recorded as signed by its sender, and on none whose sender it could not verify. Its images load, but only for that sender | FR-8, FR-28, FR-29 | #222 (on a Microsoft account no sender is verified, so neither control appears), #219 (the choice is forgotten on quit) | |
| READ-4 | Click a link in a message, and hover over one whose text differs from its target | It opens in the default browser, never inside Sift. The shown destination is unwrapped, and an internationalized domain appears decoded | FR-30 | | |
| READ-5 | Set the system to dark appearance, with *Adapt to Dark Mode* off | Sift's own interface turns dark. Messages are unchanged by default: each sits on its own page, and one that sets no background of its own is shown on a light page, never on the dark window | FR-31, #280 | | |
| READ-6 | *Adapt to Dark Mode* (⌃⌘D) on a light message, and open a message that declares its own dark styling | The first is transformed and stays legible. The second uses the sender's own dark styling | FR-31, FR-32, NFR-47 | | |
| READ-7 | *Show Plain Text* (⌥⌘P) on an HTML message, then on a plain-text one; *Show Raw Source* (⌥⌘U) on READ-2's hostile message and on an encrypted one | Plain text replaces the rendered body with the message's text and no markup. Raw source replaces it with the whole message, headers first and markup shown as text, never run or loaded. Each item returns to the rendered view, and opening another message shows it rendered | FR-9, D-126 | | |
| READ-8 | *Find in Message…* (⌘F) | Matches in the body are found and highlighted | D-50 | | |
| READ-9 | Select a message whose row shows a thread count, then *Expand Thread* (⌘→), arrow through the messages drawn beneath it, and *Collapse Thread* (⌘←). Select a message with no count | The thread's messages appear indented beneath its row, oldest first, and the reader shows whichever is selected. Collapsing folds them back and selects the row. Over a message with no count, neither menu item appears | FR-11, D-54 | | |
| READ-10 | Save an attachment. Then save one whose name contains `../`, and one with the same name twice | The saved path is shown. The name never becomes a path outside the chosen folder, and nothing is overwritten | FR-10, NFR-53 | | |
| READ-11 | `xattr -p com.apple.quarantine <saved attachment>` | A quarantine marking is present | NFR-49 | | |
| READ-12 | *Reply…* (⌘R), *Reply All…* (⇧⌘R), *Forward…* (⇧⌘F) | The default mail app opens with the subject filled in. With no mail app set up, Sift says it does not send mail | FR-41 | | |
| READ-13 | Open a message whose `<html>` or `<body>` sets `dir="rtl"` and `lang` | It reads right to left, in that language | NFR-50, NFR-28 | | |
| READ-14 | *Message Details…* (⌥⌘I) | The per-message debug view opens, showing the pipeline's stages | FR-33 | | |
| READ-15 | Open a calendar invitation sent to each account, then the update and the cancellation the organizer sends for it, and one for a whole day. Compare each with the same event in Calendar | Above the body: *Invitation*, *Updated invitation* or *Cancelled event*, the title, the time in this Mac's time zone, the location, and the organizer with their address. A whole day names the day and no time. No Accept, Decline or Maybe, and nothing is added to Calendar. *Show Raw Source* hides it and *Show Plain Text* keeps it. An ordinary message shows nothing of the kind. Going straight from an open invitation, it is also gone from: READ-16's encrypted message; a message never opened in Sift and received more than a week before the account was added (Sift may already have fetched a newer one, L-39), with the network off, which fails to load; and the invitation itself once `sudo memory_pressure -S -l warn` closes it with *This message was closed to free memory.*, where *Show Message* brings it back. On JMAP and Gmail, the `.ics` file is still an attachment that saves and opens in Calendar. On Microsoft, record what shows, for an invitation from inside the organization and one from outside it | FR-45, D-131, [scope](../docs/product/scope.md) | Microsoft is untested on a live account | |
| READ-16 | Open an S/MIME-encrypted message, and one that is opaque-signed | Each says Sift cannot read it and names its scheme, instead of a blank body | D-39 | #28 (no decryption or verification) | |
| READ-17 | In dark appearance with *Adapt to Dark Mode* off, open a message with no colours or styling at all, and one that sets dark text (such as `color:#333`) but no page background. Then turn *Adapt to Dark Mode* (⌃⌘D) on and open both again, and a third whose text sits on a mid-grey box (`background-color:#555555`) with no colour of its own | With it off, both show dark text on a white page, never dark text on the dark window. With it on, both turn to a dark page with light text that reads easily; the third either does the same with its text legible on the box, or stays on its light page as sent. No message shows text you have to strain to read | FR-31, NFR-47, #280 | | |
| READ-18 | On READ-1's newsletter, *Load Once* in the bar. Open another message, then come back to the newsletter. Then do READ-3 on it | After *Load Once*, the newsletter's pictures appear in place within a few seconds, and the bar's count drops to the images still held back as trackers (a 1×1 pixel or a hidden image), never to pictures you could see. Coming back, they are blocked again. After READ-3, they appear and are still there when you come back | FR-8, FR-29, N-1, #279 | | |
| READ-19 | In Privacy, turn on the random delay before images load. Open a message whose sender's images you allowed (READ-3), and wait. Open it again and leave it for another message before the images come | The bar outside the message says its images are held and load within 35 seconds, and the pictures appear together within that time. The sentence then goes, and the bar with it where nothing was blocked. The message is marked read only after the pictures appear, and the one you left early is not marked read. With the setting off there is no such sentence. What the sentence says is tested by `SiftShellTests` (#321); this row checks that it is drawn and goes | FR-29, D-134, D-52, #321 | | |
| READ-20 | In Network, set the image proxy to an address nothing answers at, such as `http://127.0.0.1:9`. Open a message whose sender's images you allowed (READ-3), and open the bar's disclosure. Then clear the proxy, reopen the message, and choose *Try Again* if it is offered | No picture loads. The bar counts them with anything Sift blocked, and each one's reason says the image proxy set in Network settings could not be reached. With nothing blocked the button is *Try Again* and *Always Load From This Sender* is absent. Once the proxy is cleared the pictures load. How the count and buttons are chosen is tested by `SiftShellTests` (#321) | FR-29, D-135, #321 | | |

## Search

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| SRCH-1 | *Search…* (⌥⌘F), and type a word slowly | Results update as you type | FR-19 | | |
| SRCH-2 | Each of `from:`, `to:`, `subject:`, `has:attachment`, `is:unread`, `is:read`, `in:`, `before:YYYY-MM-DD`, `after:YYYY-MM-DD`, and a `"quoted phrase"` | Each narrows the results to what it names | FR-20 | | |
| SRCH-3 | Search for a word that appears only in the body of a message you have opened | That message is found | FR-19 | | |
| SRCH-4 | Search for a word that is only in an old message Sift never downloaded | Results that came from the server are labelled that way, and the search says what it could not cover | FR-21 | #182 (a gesture made meanwhile waits) | |
| SRCH-5 | *Search This Account*, then select a folder in the sidebar and *Search This Folder* | Results narrow to that scope | FR-20 | | |
| SRCH-6 | Select all the results of a search, mark them read, then undo | All of them change and all of them come back | FR-17 | | |
| SRCH-7 | On a search's results on the JMAP account, select several of them, then open the *Message* menu and the *Command Palette…* (⌘K). Then select just one result | With several selected, *Delete Permanently…* is offered in neither. With one selected it is offered, as in a folder | FR-17, #311, #294 | | |
| SRCH-8 | Search for something more than 200 messages match, such as `before:` a date a year ago. Read the status item beside the search field, then scroll to the end of the results. Repeat with VoiceOver on (⌘F5), moving to the status item | The item reads *200+ messages*, and its detail says more match. Reaching the end of the list adds the next results below, with no message listed twice, and the count grows. VoiceOver reads the count as *the first 200 messages, and more match*. A search with fewer than 200 matches shows its exact count with no *+* | FR-19, D-79, #293 | | |
| SRCH-9 | Search for something more than 200 messages match, with VoiceOver on (⌘F5). Click in the results and press ⌘A (*Edit › Select All*). *Archive* (⌃⌘A), then press ⌘Z. Repeat with *Mark as Read*, *Move to Folder…* and *Add Tag…*, then search again and pick three results with ⌘-click, wait for the server's results to arrive, scroll to the end so the next page is added, and archive those | VoiceOver says *All N results selected*, with N the full number of matches rather than 200, and the reader shows nothing. Every drawn row is highlighted, and scrolling to the end keeps the new rows highlighted. The archive's undo bar counts all N messages, and the one undo brings all N back. *Delete Permanently…* is absent from the *Message* menu and the palette throughout. The three picked results stay highlighted as the server's results and the next page arrive, and they, and only they, are archived | FR-17, D-85, NFR-27, #294 | | |
| SRCH-10 | Search `from:` a frequent sender `is:unread`, then *Save Search as Smart Folder…* (⌥⌘S) and name it. Select All Inboxes, then the new row under *Smart Folders* in the sidebar. With the smart folder selected, add a word to the query, press Return, and save that as a second smart folder. Then *Search This Account* on another search and save that too. Quit Sift (⌘Q) and relaunch | A *Smart Folders* heading appears below All Inboxes with the saved name and a count beside it (*99+* past 99). Selecting it puts the query in the search field and shows the same results, order and source labels as typing it. Saving the refined search keeps the refined query and its results in the field and list; the first smart folder's query does not come back. The account-scoped one searches only that account. All three are still there, in the same order, after relaunch | FR-44, #295 | | |
| SRCH-11 | Control-click a smart folder: *Edit Smart Folder…* to rename it and change its query, *Move Down*, then *Remove…*. Repeat edit and remove from the *Edit* menu with the smart folder selected. Mark one of its messages read and watch its count; leave Sift idle with no window open for a few minutes and check Runtime's wakeups. With VoiceOver on (⌘F5), move onto a smart folder | Edits redraw the row and rerun its search; the move reorders it; removal asks first, says no messages change, and removes only the row. The count follows the mark within a second or so, with no extra wakeups at idle. VoiceOver reads the name, *smart folder*, and the count in words | FR-44, D-130, NFR-27, #295 | | |

## Settings

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| SET-1 | With two accounts added, *Settings…* (⌘,), then click each tab in the toolbar in turn | The window has a toolbar of five tabs: General, Accounts, Reading, Privacy and Network, and its title is the chosen tab's name. Switching tabs does not resize the window. Each tab is a form: labels end in a colon and line up at their right edge, with their controls beside them; checkboxes carry their own words. Nowhere in the window is there an identifier such as *FR-*, *NFR-*, *D-* or *L-*, or a dotted key such as *cache.budget-bytes* | D-101, #282 | | |
| SET-2 | Look at what each tab holds | General: disk space, days to keep, message summaries, quiet mode, new-mail notifications, and the two debug windows. Accounts: one group per account under its name, each with *Pause syncing*, the folders and notification rules, and *Remove "…"…*. Reading: dark mode and the mark-read delay, then each account's senders whose styling you kept. Privacy: the two blocking lists and the random delay before images load, then *Shared file store* with its button, then each account's senders whose images you loaded. Network: the current network, *On this network, use*, then the fetch ceiling and the data limit, and the image proxy with its login. Every account group says its settings go with the account when it is removed | D-101, FR-4, #282 | | |
| SET-3 | In Reading and Privacy, look at the per-sender rows for an account where you have loaded a sender's images (READ-1's bar) and kept a sender's styling | Each shows a count, such as *1 recorded*, or *Nothing recorded*. Neither can be edited from the window | D-101, FR-8, FR-31, #282 | | |
| SET-4 | Turn *Adapt messages to dark mode* on, change *Mark as read after* and press Return, then close the window, reopen it and check both. Type letters into a number field and press Return | Each change holds after reopening. The letters are refused: the field goes back to the value it held | D-101, FR-31, D-52, #282 | | |
| SET-5 | With VoiceOver on (⌘F5), move through every tab's toolbar item and every control in each tab, including the network choice and a *Remove* button | Each tab is read by its name. Every checkbox, field, record count, pop-up and button is read with the words of its row, and none is read as an unlabelled control | NFR-27, D-101, #282 | | |
| SET-6 | In Privacy, choose *Discard and Refill…* under *Shared file store*. Cancel, then choose it again and confirm. Then quit Sift and open it | The confirmation says what is deleted, that it is downloaded again, and what is kept, and Return cancels it. Once confirmed the button reads *Discarding…*, then the line under it says it is done. Every account, whether Sift may apply changes to it (the switch in *Runtime…*) and every setting are the same before and after quitting. Nothing calls it a rotation. *Sift ▸ Discard and Refill File Store…* and the command palette open the same confirmation | D-43, D-76, D-101, #154 | | |
| SET-7 | In Network, type an image proxy address without a port, then a valid one, then save a login for it. Remove the login, save it again, lock the login keychain, and clear the address, cancelling any prompt to unlock. Unlock it and choose *Remove Login*. In Keychain Access, look for the item before and after | The first address is refused, and the line below says which one is in use. The saved login is never shown back, and the fields empty once it is saved. If the Keychain refuses the removal the line says to try again and *Remove Login* still works with no address set, and the item is then gone | D-135, NFR-23, #321 | | |

## Keyboard and accessibility

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| KEY-1 | Without touching the pointer, reach every item in every menu | Each one is reachable, and each works where it applies | FR-24 | | |
| KEY-2 | *Command Palette…* (⌘K), then type part of an action's name | The action is listed under the same words as its menu item and runs from there | FR-24 | | |
| KEY-3 | ⌘1, ⌘2, ⌘3 and ⌥⌘0, then arrows in the list | Focus moves to the sidebar, the list, the reader and search, and the arrows move through messages | FR-24 | | |
| KEY-4 | Cut, Copy, Paste and Select All in the search field, and Copy from a message body. Also *About Sift*, *Hide Sift* (⌘H), *Hide Others*, *Minimize* (⌘M) and *Zoom* | Each does what it does in any Mac app | D-118, #61 | | |
| KEY-5 | Turn on VoiceOver (⌘F5) and move through the sidebar, the list, the reader header and the body | Every row is announced with its sender, subject, date and unread state. Headings and links in the body can be reached with VoiceOver's own navigation | NFR-27, NFR-50 | | |
| KEY-6 | Select an account in the sidebar, then *Next Folder* (⌃↓) and *Previous Folder* (⌃↑) | Each account lists the folders Sift watches beneath it, the selection steps through them, and the list shows only the selected folder's mail | FR-24, FR-43 | | |
| SIDE-1 | On the JMAP account, create a mailbox nested inside another in the web client and watch both (`watch`). On the Gmail account, look at the sidebar with the category tabs watched. Set the JMAP server's display language, or Gmail's, to another language and look again. Then stop watching the outer mailbox (`watch <account> <remote-id> off`), relaunch, and step through the JMAP account's folders with *Next Folder* (⌃↓) and *Previous Folder* (⌃↑). Where a step lands, given the rows drawn, is tested by `SiftShellTests` in `mise run macos` (#342); this row checks the rows drawn and that the keys reach it | Standard folders come first in the same order on both accounts (Inbox, then Archive, Sent, Trash, Spam or Junk, Drafts where the account has them), then the provider's other standard folders such as Gmail's category tabs, then your own folders alphabetically regardless of case. The nested mailbox sits beneath its parent with a disclosure triangle. The order and the icons are unchanged in the other language. Once unwatched, the outer mailbox is still drawn, dimmed, with the nested one beneath it; clicking it selects nothing, and stepping passes over it in both directions, landing on the nested mailbox and the rows either side | FR-5, #285 | | |
| SIDE-2 | Collapse an account and a nested folder with their disclosure triangles, quit Sift (⌘Q) and relaunch. Then type part of a folder's name into *Filter Folders and Tags* above the sidebar, and press Escape. What is remembered as collapsed and what the filter keeps are tested by `SiftShellTests` in `mise run macos` (#342); this row checks that the outline and the defaults honour them | Both are still collapsed after relaunch. While filtering, only matching folders and the rows they sit beneath are shown, opened, and the message list does not change. Escape clears the filter and restores what was collapsed | FR-24, #285 | | |
| SIDE-3 | Note a folder's unread count beside its name, open one of its unread messages and wait past the dwell (L-21), then select the next message. Then mark one unread (⇧⌘U). Repeat with VoiceOver on (⌘F5), moving onto the folder. That count refreshes coalesce to one a second is tested by `SiftShellTests` in `mise run macos` (#342); this row checks that the counts drawn follow the mail | The count drops by one when you move on, and rises by one when you mark one unread, without waiting for a sync. No count is drawn on a folder with nothing unread. VoiceOver reads the folder as its name and *N unread* | FR-5, NFR-27, #285 | | |
| SIDE-4 | Look at each account's row in the sidebar: one healthy, one while it syncs, one paused with *Pause Syncing*, and the JMAP account with its server out of reach (turn off the VPN that reaches it, or point a test account at a name that does not resolve) after two polls. Hover each row, then click each row's dot | Each account row has a dot at its trailing edge: green when healthy, blue while syncing, grey when paused or offline, orange for a warning, red for sign-in or storage. Hovering shows the status and its cause. Clicking opens a popover naming the account, the cause in plain words, when it last synced, and one button: *Sync Now* when healthy, *Resume Syncing* when paused, *Try Again* when the server is out of reach. Clicking elsewhere closes it | D-49, #283 | | |
| SIDE-5 | Open the popover on the unreachable account and turn the VPN back on, leaving it open. Then press *Try Again*. Open it on a Gmail account that needs signing in (AUTH-13) and press *Sign In Again…*; on an account with a degraded status press *Show Log*. Archive a message on an account Sift is only watching (writes not allowed), open its popover and press *Show Queued Changes…* | While open, the popover changes to the healthy wording within a poll of the server answering. *Try Again* starts a sync at once, and the status changes when it ends. *Sign In Again…* opens the same sign-in prompt as AUTH-13. *Show Log* reveals the Diagnostics folder in Finder with the log selected. The watched account reads *Needs attention — changes held while Sift is only watching*, its popover says the changes are kept in the queue and none was sent, and *Show Queued Changes…* opens the Runtime window (or, with it turned off, says where to turn it on). No status anywhere reads *Needs attention* without saying what needs it | D-49, FR-2, NFR-55, #283 | | |
| SIDE-6 | With VoiceOver on (⌘F5), move onto an account's dot, and open the row's context menu (VO-Shift-M, or Control-click) | VoiceOver reads *Status of* the account and its headline. The context menu has *Account Status…*, which opens the same popover; its button is the default (Return) | NFR-27, #283 | | |
| SIDE-7 | On the Gmail account, create user labels `Projects`, `Projects/Alpha` and `Clients/Acme` in the web client (no label named `Clients`), apply `Projects/Alpha` to one message, `Projects` to another and `Clients/Acme` to a third, archive the first, and sync. Look beneath the account's folders, then select `Alpha`, then `Projects`. Do the same on the JMAP account with a keyword whose name holds a `/` | A *Tags* heading sits beneath the Gmail account's folders (only labels a message carries, and the names they sit beneath, are drawn), with `Clients` and `Projects` in alphabetical order regardless of case. `Acme` sits beneath `Clients`, which is dimmed and cannot be selected; `Alpha` sits beneath `Projects`. Selecting `Alpha` lists the archived message; selecting `Projects` lists only the message carrying `Projects` itself. Removing `Alpha` from the message (*Remove Tag…*) takes it out of that list at once. The JMAP keyword is one row, its `/` part of the name, not nested | FR-37, D-12, #341 | | |
| SIDE-8 | Collapse the Gmail account's *Tags* heading and `Projects`, quit Sift (⌘Q) and relaunch. Then type part of `Acme` into *Filter Folders and Tags*, and press Escape. Then, with VoiceOver on (⌘F5), move onto `Alpha` and onto `Clients` | Both are still collapsed after relaunch. While filtering, `Acme` is shown with `Clients` and *Tags* opened above it, and the list does not change. Escape restores what was collapsed. VoiceOver reads `Alpha` as its name and *tag*, and `Clients` as its name and *tag group* | FR-24, NFR-27, #341 | | |

## Residency

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| RES-1 | Close the last window (⌘W) | Sift's icon stays in the menu bar and mail keeps arriving (SYNC-8) | FR-22, FR-25 | | |
| RES-2 | Open the menu bar icon's menu | It offers *Open Sift*, *Pause syncing* and *Quit Sift entirely* | FR-22 | | |
| RES-3 | *Quit Sift Entirely* (⌘Q), then `pgrep -x Sift` | No process is left | FR-25 | | |
| RES-4 | Turn on *Open at Login*, log out and back in | Sift starts with its menu bar icon and no window | FR-22, D-119, [process-model](../docs/architecture/process-model.md) | | |
| RES-5 | While Sift runs, `lsof -nP -a -p "$(pgrep -x Sift)" -iTCP -sTCP:LISTEN` and `lsof -nP -a -p "$(pgrep -x Sift)" -U` | No listening TCP socket, and no Unix-domain socket Sift created to listen on | NFR-24 | | |

## Resources

Record each figure with its unit. The *Budget* column names the hypothesis the figure is set against.
It is not a threshold this run passes or fails.

| ID | Observation | How | Budget | Known open | R1 |
|---|---|---|---|---|---|
| PERF-1 | Cold start to the list | Time from a click on the Dock icon to the list being shown, three times | NFR-1 | | |
| PERF-2 | Idle footprint, no window, after an hour | `footprint -p "$(pgrep -x Sift)"` (phys_footprint), and the live bytes by subsystem in *Runtime…* | NFR-8 | #98, #193 (every subsystem reads zero) | |
| PERF-3 | Idle footprint, window open, no message selected, after an hour | As PERF-2 | NFR-9 | #98, #193 | |
| PERF-4 | Idle CPU and wakeups over five minutes | `top -l 2 -s 300 -pid "$(pgrep -x Sift)" -stats pid,cpu,idlew`, second sample, divided by the number of accounts | NFR-10, NFR-11 | | |
| PERF-5 | Idle network over ten minutes | Activity Monitor → Network, Sift's *Sent Bytes* and *Rcvd Bytes* at the start and at the end | NFR-15 | | |
| PERF-6 | Memory after simulated pressure | With a message open, `sudo memory_pressure -S -l critical`, then PERF-3's reading, and whether a WebKit content process for Sift remains | NFR-13, NFR-46 | #98 | |
| PERF-7 | Growth over the run | PERF-2 repeated at the end of the run, and the difference | NFR-12 | | |
| PERF-8 | Search keystroke latency over the scale corpus, on the release candidate's revision | `mise run bench-search` from a checkout of that revision, on this Mac with Sift quit; from a checkout on an external drive, add `-- --dir "$(mktemp -d)"`. Record the *overall*, *cold launch* and *after L2* p95 and the machine line it prints | NFR-5 | | |
| PERF-9 | WebKit content processes after a standalone reader is closed by hand | With no Sift window open, count `pgrep -f com.apple.WebKit.WebContent`; open a message from its notification, which opens it in its own window, and count again; close that window and count a third time. Record the three counts, and whether Sift stays in the Dock after the close | NFR-46, FR-25 | #358 | |
| PERF-10 | WebKit content processes at L2, with the window kept | With a message open in the main window, count `pgrep -f com.apple.WebKit.WebContent`; `sudo memory_pressure -S -l warn`, and count again. Record both counts, whether the window stayed open with the envelope and *This message was closed to free memory.*, and whether *Show Message* shows the body again | NFR-13, NFR-46, D-67 | #359 | |
| PERF-11 | WebKit content processes in a minimized or hidden window | With a message open, count as PERF-10; minimize the window, wait a minute (L-18 is 30 seconds), and count again; restore it and record whether the message shows again. Repeat with the window open and Sift hidden (⌘H), then shown | NFR-46, D-90 | #359 | |
| PERF-12 | Footprint with one message shown | Open one message in the main window, wait a minute, and add `footprint` as PERF-2 for Sift and for each WebKit process it owns (Activity Monitor lists them under Sift) | NFR-56 | #99 | |

## Diagnostics

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| DIAG-1 | *Help → Show Diagnostics in Finder*, and the Diagnostics section of *Runtime…* | Finder opens Sift's `Diagnostics` folder. The panel reports that core dumps are off | D-35, Q-20 | | |
| DIAG-2 | `kill -SEGV "$(pgrep -x Sift)"`, then relaunch | Sift shows the crash report it wrote, with *Save a Copy…* and *Dismiss*. The report has the version and the build, a backtrace of the thread that crashed and of each other thread, the per-subsystem live bytes, and the binary images | D-35, D-114 | #193 (the live bytes read zero) | |
| DIAG-3 | Search the Diagnostics folder and the saved crash report for an account address, its domain, and a subject Sift has shown: `grep -rIil -e <address> -e <domain> -e '<subject>' <path>` | Nothing is found | NFR-55, NFR-22 | | |
| DIAG-5 | After a sync and an archive that was sent, open `diagnostic.log` in the Diagnostics folder | It has a `runtime launch core_dumps=disabled` line for each launch, and `sync` and `flush` lines with an `outcome=` class, naming accounts only by a 32-digit hexadecimal identifier | NFR-55, Q-20 | | |
| DIAG-6 | Quit Sift. Copy the folder holding `installation.registry` (`~/Library/Containers/net.justinchung.sift/Data/Library/Application Support/net.justinchung.sift`) somewhere safe, then overwrite the original's registry: `printf 'not a registry' > installation.registry`. Launch Sift, quit it, and open `diagnostic.log` in its Diagnostics folder. Then put the copy back and relaunch | The refused launch left a `runtime launch` line followed by `runtime container_refused reason=registry`, and nothing else on that line: no path, no file name, no key. After the copy is back, Sift opens with its accounts | NFR-55, #232 | | |
| DIAG-7 | Repeat DIAG-6 as far as the launch, with accounts added, and read the alert Sift shows before choosing *OK* | The alert says Sift could not open the file that records your accounts, and that accounts' mail is stored beside it. It offers no way to set the file aside. After the copy is back, Sift opens with its accounts | #231 | | |
| DIAG-8 | Quit Sift and copy its folder somewhere safe, as in DIAG-6. Move every other file out of the folder so that only `installation.registry` and the `Diagnostics` folder are left, then run `printf 'not a registry' > installation.registry`. Launch Sift and choose *Set Aside and Start*. Then quit, put the copy back, and relaunch | The alert says Sift could not open the file that records your accounts, that no account's mail is stored beside it, and that the file will be renamed and kept. After *Set Aside and Start*, Sift starts with no accounts and offers to add one. The folder holds `installation.registry.unreadable-` followed by digits, containing `not a registry`, beside a new `installation.registry`. Nothing was deleted. After the copy is back, Sift opens with its accounts | #231, D-73 | | |
| DIAG-4 | `ls ~/Library/Logs/DiagnosticReports/ \| grep -i sift` after DIAG-2 | Record whether macOS wrote its own report. It is expected to: no app can turn that reporter off, and D-35's guarantee does not cover it. The core dump is the collector Sift does turn off. Without a crash of the running app, `/Applications/Sift.app/Contents/MacOS/Sift --probe-crash-report /dev/stdout`, run after `ulimit -Sc unlimited`, ends by the signal it reports and prints `core dumps: disabled`. A run of that probe is recorded [below](#the-crash-probe-on-the-published-013) | D-35, Q-20 | | |

### The crash probe on the published 0.1.3

Run on 2026-12-25 against the app inside the published `Sift-0.1.3.dmg` (build 162), on the
reference rig (Mac15,7, M3 Pro) under macOS 26.6.1. The installed Sift was not used.

| Observed | Result |
|---|---|
| Core-dump limit before launch | Unlimited, soft and hard |
| Readback in the report | `core dumps: disabled`, from the arm64 slice and from the x86_64 slice under Rosetta |
| Core file | None in `/cores` |
| Sandbox in force | Yes: the same probe, given a path outside the container, wrote no report there |
| macOS's own report | Written for the crashes, with the crashed thread's register state |

## Uninstall

| ID | Check | Pass when | Traces to | Known open | R1 |
|---|---|---|---|---|---|
| UNI-1 | `brew uninstall --cask sift` | The app is gone. `~/Library/Containers/net.justinchung.sift` and the Keychain items remain | D-33, [README](README.md#what-the-cask-publishes) | | |
| UNI-2 | `brew install --cask local/sift/sift` again, and launch it | Every account is still there, and no one has to sign in again | D-33, D-45 | | |
| UNI-3 | *Remove Account…* on every account, as the release notes tell you to, then `brew uninstall --zap --cask sift` | Every path in the Cask's `zap` stanza is gone | #19, #141 | | |
| UNI-4 | After UNI-3, `security find-generic-password -s net.justinchung.sift` and a Keychain Access search for `net.justinchung.sift` | Neither finds anything. The Keychain Access search also covers the data-protection keychain, which the `security` command does not list and the zap cannot reach, which is why UNI-3 removes the accounts first | #19, #141, NFR-23, FR-4 | | |

## Findings

One line for each `fail`: the run, the check, and the issue it was filed as.

| Run | Check | Issue |
|---|---|---|
