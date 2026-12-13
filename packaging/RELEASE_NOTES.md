# Release notes

Newest release first. Each release is a `##` section headed by its D-62 version, and the text under
that heading is what `gh release create` publishes (see [the README](README.md#release-notes-and-qa)).
Every section has the same five parts, in this order: **Where it runs**, **What changed**,
**Security**, **Known limitations** and **Before you install**. A part with nothing to say keeps its
heading and says "None."

The notes are written for someone installing Sift. They are not normative. [`docs/`](../docs/README.md)
is the specification, and an issue number is where a limitation is tracked.

---

## 0.1.3 — alpha

Reading, caching and responsiveness, from the maintainer's use of 0.1.2. Still an **alpha** for its
maintainer.

### Where it runs

Unchanged: macOS 13 or later, one universal app, signed, notarized and stapled. JMAP and Gmail
are offered. Microsoft is not, because this build has no Microsoft OAuth client.

### What changed

- **Opening a message no longer freezes the window or fails while a sync runs.** A body is
  read from the local cache first. When it isn't cached, the request waits for the running sync
  and is served between its steps, instead of being refused. A server that asks Sift to slow
  down is retried after the delay it gives (#258).
- **Bodies are cached, under a size budget.** A message you opened opens again without the
  server. When the cache is full, mail that is only in Archive or Trash goes first, then the
  least recently opened (#259).
- **Recent unread mail is downloaded ahead of reading** after each sync, up to 25 messages, and
  only on an unmetered network (#260).
- **A message is marked read only after its whole body rendered** and you stayed on it for two
  seconds with the window focused. A failed or partial load never marks it, and a message the
  list selected on its own is never marked (#261).
- **Nothing that waits on the network, the Keychain or the disk runs on the window's thread**:
  search, saving attachments, sending queued changes, signing in, removing an account, changing
  a password and opening at launch all report back when done (#262, #271).
- **Accounts reopened after a restart act on what their server supports.** Until now, a
  reopened account was treated as supporting everything. On Gmail, *Delete permanently* was
  offered but never carried out, and a search naming a folder failed. Existing accounts are
  repaired the first time they connect (#275).
- **Gmail says why Google refused it.** An account Google refuses is no longer shown as healthy.
  If the Gmail permission was left unticked at sign-in, it shows **Needs sign-in**. If the Gmail
  API is turned off for the app, it shows **Access refused**. [`CONNECTING.md`](../CONNECTING.md)
  covers both (#264).
- **Search status sits beside the search field**, with details and *Try Again* in a popover there,
  instead of a strip over the list (#263).
- **Accessibility:** the status badge, command palette and controls are labelled and can be
  used with VoiceOver. Status changes are announced, text follows the system size, and Tab
  moves through sidebar, list, reader and search (#263).
- **Images you allowed from a sender also load on cached and prefetched mail** (#269).

### Security

None.

### Known limitations

Everything listed for 0.1.2 still applies, and also:

- **An account reopened after upgrading shows fewer actions until it first connects** (#275).
- **None of this release was checked against a real mailbox or with VoiceOver before it
  shipped.** It passed the automated tests and builds only.

### Before you install

Quit Sift from its menu-bar icon, then replace the app. Accounts carry over. A Gmail account
showing **Access refused** needs the Gmail API enabled in its Google Cloud project; one showing
**Needs sign-in** needs removing and adding again, with the Gmail box ticked on Google's consent
screen.

---

## 0.1.2 — alpha

More fixes from the maintainer's first real use. Still an **alpha** for its maintainer.

### Where it runs

Unchanged: macOS 13 or later, one universal app, signed, notarized and stapled. JMAP and Gmail
are offered. Microsoft is not, because this build has no Microsoft OAuth client.

### What changed

- **Gmail accounts keep syncing after Sift restarts.** A sign-in stored its tokens under a
  different account identity than the account itself, so after a relaunch the account was skipped
  without a word (#252). **A Gmail account added with 0.1.0 or 0.1.1 shows Needs sign-in. Remove it
  and add it again.**
- **Adding a JMAP account checks the server first.** The window stays open until the server
  answers, and says why it failed: the name doesn't resolve (for example, a VPN is off), the
  connection failed, the certificate isn't trusted, it isn't a JMAP server, or the password was
  refused. On success it shows the mailbox address (#248).
- **Each account shows its status in the sidebar:** online and when it last synced, syncing,
  offline, paused, needs sign-in, or **server unreachable** with the reason. That last one is new.
  It appears after two failed attempts while the network is up, for example when a server is only
  reachable over a VPN that is off (#250).
- **Choosing an account or folder in the sidebar always shows it**, including one with no mail yet.
  Before, an empty mailbox left the previous one on screen, so the click looked broken (#249).
- **Search completes as you type.** Tab completes an operator (`from:`, `is:`, `in:` and the rest),
  and also a value such as a folder name. A mistyped operator is pointed out, with a suggestion.
  Results, their source and any server failure appear in a strip above the list, with *Try Again*
  and a clear button, instead of text floating over the inbox (#253).
- **Every sync that doesn't start is logged with its reason**, and the account's status changes
  to match (#252).

### Security

None.

### Known limitations

Everything listed for 0.1.1 still applies, and also:

- **"Syncing" rarely shows for automatic checks.** It appears mostly for syncs you start (#250).
- **A paused account logs a line about once a minute** (#252).

### Before you install

Quit Sift from its menu-bar icon, then replace the app. JMAP accounts carry over. Re-add Gmail as
described above.

---

## 0.1.1 — alpha

Fixes for what made 0.1.0 close to unusable on real mailboxes. Still an **alpha** for its maintainer.

### Where it runs

Unchanged from 0.1.0: macOS 13 or later, one universal app, signed, notarized and stapled. JMAP and
Gmail are offered. Microsoft is not, because this build has no Microsoft OAuth client.
[`CONNECTING.md`](../CONNECTING.md) says what each account needs.

### What changed

- **The window no longer freezes while an account syncs.** Opening a message, its source or its
  attachments used to wait on the main thread for any sync in progress, which took seconds on every
  poll and longer during a first download. Now Sift says "Syncing this account" and opens the message
  as soon as that account's sync finishes, and a sync on one account never holds up another (#233).
- **A message body can be scrolled.** Each refresh of the message list used to redraw the open message
  and jump it back to the top (#234).
- **The search field can be clicked.** It is in the toolbar now (#235).
- **Quitting no longer crashes** (#236).
- **A JMAP server that closes idle connections no longer fails every other poll.** Sift checks a kept
  connection before reusing it and opens a new one if the server has closed it (#237).
- **Gmail and Microsoft keep syncing past the first hour.** An expired access token is renewed once,
  and the sync is retried. If the provider refuses the renewal, the account shows **Needs
  authentication** (#240).
- **The diagnostic log says why a sync failed**, as a fixed reason class with no addresses, tokens or
  message content (#237).

### Security

None.

### Known limitations

Everything listed for 0.1.0 still applies, and also:

- **Between a token's expiry and the next poll, saving queued changes or downloading a message can
  fail once.** The next poll renews the token (#240).
- **If Sift cannot open its own registry, it says only that it could not start** and records nothing
  (#231, #232). This happens only if you ran a development build of Sift from before September 27.

### Before you install

Quit Sift from its menu-bar icon, then replace the app. Your accounts and mail carry over from 0.1.0.

---

## 0.1.0 — alpha

The first build of Sift offered for installation. It is an **alpha**: it exists so that its
maintainer can install and test it on real mailboxes before anyone else does. It does not complete
any phase of the [roadmap](../docs/product/roadmap.md#alpha--the-maintainers-own-mailboxes).

### Where it runs

- **macOS 13 (Ventura) or later**, as one universal app for Apple silicon and Intel Macs (D-46).
- **Two ways to install**, both the same signed build: a DMG you drag to Applications, or the
  Homebrew Cask in [`homebrew/sift.rb`](homebrew/sift.rb). The app is signed with Developer ID and
  notarized by Apple, and the notarization is stapled, so opening it for the first time does not
  need a network connection (D-45).
- **No Mac App Store build.** The owner deferred that channel on 2026-09-24. It has not been ruled
  out (D-33).
- **No Linux build** in this release.
- **Sift does not update itself.** Upgrades come through the channel you installed from. If the app
  is replaced while it is running, Sift asks you to restart (FR-26).

**Mail providers:**

- **JMAP**, for example a self-hosted Stalwart server. Choose *Connect a JMAP Server…* and type the
  server's address, your user name and a password. Use an app password if your server issues
  them. Sift connects over HTTPS only, and the server's certificate must be one macOS trusts. A
  server on your own network or VPN works. The password is sent only to that address and is kept
  only in your macOS Keychain (FR-1). If the server refuses it, the account shows **Needs
  authentication** and Sift asks for a new password in place; nothing more is sent until you give
  one (FR-2).
- **Gmail.** Sift's Google client is **unverified** and uses a **test-user list** for this release.
  Only Google accounts on that list can sign in, and Google shows its "Google hasn't verified this
  app" warning first. Choose *Advanced*, then continue to Sift. Google also ends a test user's
  sign-in after seven days, so a Gmail account shows **Needs authentication** once a week, and
  *Sign In Again…* fixes it. The decision on Google's restricted-scope assessment has been deferred
  to general availability (#16). Google describes the one Gmail permission Sift asks for as
  including sending. Sift has no code that sends mail.
- **Microsoft Outlook.com and Microsoft 365 are not offered by this build.** It was built without
  a Microsoft OAuth client, so the add-account window does not list Microsoft. A build from source
  with its own Entra registration offers it. A work or school directory will usually require an
  administrator to approve that registration first, and Sift cannot get around that.
- **A provider is offered only when the build has an OAuth client for it.** JMAP needs none.
  [`CONNECTING.md`](../CONNECTING.md) says what each kind of account needs and where to find it.
- **Generic IMAP accounts cannot be added** in this release (#41).

### What changed

This is the first release, so everything is new. Sift can:

- Add JMAP accounts by server address and password, and sign in to Gmail and Microsoft accounts
  through your browser. Passwords and tokens are stored only in your macOS Keychain, and an
  account survives a restart (FR-1, FR-2).
- Show a unified inbox across accounts, with a message list and a reader (FR-6, FR-7). The
  sidebar lists each account's watched folders beneath it, and selecting one shows only its mail.
  *Next Folder* and *Previous Folder* step between them (FR-24).
- Render HTML mail with scripts disabled in the engine and remote content blocked. A bar outside
  the message says what was blocked, and can load a message's images once when you ask (FR-8,
  FR-29, NFR-20).
- Adapt a light message to dark mode, following the system's *Increase contrast* setting (FR-31).
- Show a message as plain text with *Show Plain Text* (⌥⌘P), or as its whole source with
  *Show Raw Source* (⌥⌘U), in place of the rendered body. The source is downloaded only when you
  ask for it, and one larger than 8 MB is not shown (FR-9).
- Save attachments. A saved file is marked as downloaded, so macOS checks it before it opens
  (FR-10, NFR-49).
- Say that an encrypted or opaque-signed message (S/MIME or OpenPGP) cannot be read, naming its
  scheme, instead of showing a blank body (D-39).
- Archive, trash, move to a folder, flag, mark read or unread, tag, and report junk or not junk. It can also delete
  permanently where the provider allows it (Gmail does not). Every action except permanent delete
  can be undone (FR-13, FR-15).
- Keep a **new account read-only** until you allow Sift to change that mailbox. Until then, your
  actions show in Sift but are never sent to the server. The *Runtime…* window lists what is
  waiting (D-110).
- Search local mail as you type, with operators such as `from:`, `to:`, `subject:`,
  `has:attachment`, `is:unread`, `in:`, `before:` and `after:`. Then ask each account's server for
  what Sift has not downloaded, and label the results that came from it. *Search This Account*
  and *Search This Folder* narrow a search to what the window shows (FR-19, FR-20, FR-21).
- Warn you when you add a mailbox that is already in Sift (D-89).
- Always load images from a sender your mail server verified when it received the message, on
  Gmail, JMAP and Microsoft accounts. The choice belongs to that account and survives a restart
  (FR-8, FR-28).
- Keep running in the menu bar after you close its last window, and start at login if you turn on
  *Open at Login* in the menu bar menu. *Quit Sift Entirely* stops it (FR-22, FR-25, D-119).
- Post a notification when new mail arrives, with quiet mode and per-account and per-folder rules
  in *Settings…*, and one banner for a message that reaches two of your accounts (FR-23).
- Write a crash report when it crashes, and show it at the next launch to save or dismiss. Core
  dumps are turned off (D-35).
- Remove an account and erase what Sift stored for it (FR-4).
- Let you do every available action from the keyboard and the command palette (⌘K) (FR-24).

**New mail is found by polling.** Every account is checked for new mail every 60 seconds (L-30),
not pushed.

**Sift does not send mail.** It has no code that sends, and it never will. It never asks a JMAP
server for permission to send. *Reply…*, *Reply All…* and *Forward…* open the message in the Mac's
default mail app. If no mail app is set up, Sift says so (FR-41).

**Calendar invitations have no event view and no response.** Sift has no calendar, and it cannot
accept or decline an invitation, because a response is a message it would have to send. On JMAP
and Gmail, the invitation's `.ics` file is an attachment you can save and open in Calendar. On
Microsoft, an invitation may show only its message text, with no `.ics` to save; respond to it in
Outlook (#175).

### Security

- **Ten advisories are fixed in the libraries Sift is built on** (#171). This release uses these
  versions, each of which contains the fix:

  | Library | Advisories | Fixed in this release by |
  |---|---|---|
  | rustls | RUSTSEC-2026-0346, RUSTSEC-2026-0347, RUSTSEC-2026-0348, RUSTSEC-2026-0349 | rustls 0.23.47 |
  | rustls-webpki | RUSTSEC-2026-0382 | rustls-webpki 0.103.17 |
  | SQLite (libsqlite3-sys) | RUSTSEC-2026-0459 | libsqlite3-sys 0.39.1, through rusqlite 0.41 |
  | serde_json | RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 | serde_json 1.0.157 |
  | url | RUSTSEC-2026-0592 | url 2.5.9 |

  Every connection Sift makes uses rustls, and every mailbox Sift stores uses SQLite. Each
  advisory is described at `https://rustsec.org/advisories/<ID>`. The same change replaced four
  yanked crates: pin-project-lite 0.2.17, and serde, serde_core and serde_derive 1.0.229. An
  encrypted mailbox written by the previous SQLite version still opens.
- **RUSTSEC-2026-0285 (GHSA-2mjx-qc3c-rqvc) in rustls is fixed.** rustls accepted TLS 1.3
  handshake messages sent at the wrong encryption level. As a result, a peer could send in
  plaintext handshake messages that should have been encrypted. The handshake transcript is still
  authenticated, so an attacker could not change or complete a handshake this way. It was fixed
  in rustls 0.23.45 (#54), and this release uses 0.23.47.
- No earlier Sift release was published, so no installed copy carries any of these.

### Known limitations

These were open when this release was cut. They are listed by what you will notice, and each
issue number is where the fix is tracked.

**Reading**

- **Always loading a sender's images needs a verified sender, and cannot be taken back one sender
  at a time.** Both *Always Load Images From Sender* and the bar's *Always Load From This Sender*
  appear only for a sender your mail server verified when it received the message. Removing the
  account removes every such choice for it.
- **Signed and encrypted mail is not verified or decrypted.** S/MIME and OpenPGP are deferred,
  and no release plans them yet (#28).
- **Only Sift's own email-tracking list blocks content.** EasyList and EasyPrivacy are not bundled
  yet (#120).

**Search**

- **A message found only by the server search, and later deleted on the server, stays in Sift's
  local copy** (#130).

**Accounts and sync**

- **New mail arrives on the next poll, up to a minute later.** JMAP push is not built yet (#176).

**Staying in the background**

- **Under memory pressure, Sift does not always release the message view's memory** (#98).

**Installing**

- **The DMG window has no background art or arranged icons.** Drag *Sift* onto *Applications*
  (#132).

### Before you install

- **Accounts from development builds of Sift do not carry over, so add them again.** This build is
  sandboxed and signed under the team's Keychain access group (#55). A development build used a
  different signature and kept its data outside the sandbox, so this build cannot see those
  accounts, and their Keychain items are not readable here. If you ran a development build, you
  can delete its data at `~/Library/Application Support/net.justinchung.sift`.
- **Uninstalling keeps your data unless you ask.** `brew uninstall --cask sift` and
  `brew upgrade` remove only the app. `brew uninstall --zap --cask sift` also removes the
  mailboxes Sift stored, but not the accounts' passwords and sign-in credentials in the Keychain
  (#141). To remove those, use *Remove Account…* on every account before you uninstall.
