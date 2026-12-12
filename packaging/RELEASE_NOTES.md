# Release notes

Newest release first. Each release is a `##` section headed by its D-62 version, and the text under
that heading is what `gh release create` publishes (see [the README](README.md#release-notes-and-qa)).
Every section has the same five parts, in this order: **Where it runs**, **What changed**,
**Security**, **Known limitations** and **Before you install**. A part with nothing to say keeps its
heading and says "None."

The notes are written for someone installing Sift. They are not normative. [`docs/`](../docs/README.md)
is the specification, and an issue number is where a limitation is tracked.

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
- **Microsoft Outlook.com and Microsoft 365.** Personal and work or school accounts both use the
  same sign-in. A work or school directory may require an administrator to approve Sift first,
  and Sift cannot get around that.
- **A provider is offered only when the build has an OAuth client for it.** `mise run release-rc`
  names any provider the build leaves out, and this list is corrected before the release is
  published. JMAP needs no OAuth client.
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
- Warn you when you add a Gmail mailbox that is already in Sift (D-89).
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

- **Always loading a sender's images needs a verified sender, and lasts until Sift quits.** Both
  *Always Load Images From Sender* and the bar's *Always Load From This Sender* appear only for a
  sender your mail server verified when it received the message. Sift reads that verification on
  Gmail and JMAP accounts; on Microsoft accounts it does not yet, so neither appears there (#222).
  Where it appears, the choice lasts until Sift quits (#219).
- **Signed and encrypted mail is not verified or decrypted.** S/MIME and OpenPGP are deferred,
  and no release plans them yet (#28).
- **Only Sift's own email-tracking list blocks content.** EasyList and EasyPrivacy are not bundled
  yet (#120).

**Search**

- **A message found only by the server search, and later deleted on the server, stays in Sift's
  local copy** (#130).
- **While a server search is running, a click or key press can wait for it** (#182).

**Accounts and sync**

- **New mail arrives on the next poll, up to a minute later.** JMAP push is not built yet (#176).
- **Adding a JMAP or Microsoft mailbox that is already in Sift does not warn you.** You get a second
  copy of the account. Gmail warns (#178).

**Staying in the background**

- **Under memory pressure, Sift does not always release the message view's memory** (#98).
- **The *Runtime…* window reports every subsystem's memory as zero** (#193).

**Diagnostics**

- **Memory by subsystem reads zero.** The per-subsystem byte counts in *Runtime…* and in a crash
  report are all 0, because the shipped app does not yet count them (#193).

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
