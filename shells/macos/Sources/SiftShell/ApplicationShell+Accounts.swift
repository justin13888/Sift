import AppKit
import CSift

extension ApplicationShell {
    /// FR-2 — **the one condition that must reach the user with no window open.**
    ///
    /// So it raises Sift to a regular application and activates before it says anything, the
    /// same way a startup failure does: an accessory has no dock icon and no switcher entry,
    /// and a modal it runs can sit behind whatever is frontmost with no ordinary way to reach
    /// it. A prompt the user cannot find is the failure this is answering, not a smaller
    /// version of it.
    ///
    /// One at a time. The layer announces a change per account, and five accounts whose grants
    /// expired together would otherwise be five stacked alerts — which is NFR-34's cascade
    /// wearing a different coat.
    ///
    /// **Queued rather than dropped.** The alert names one account, so a second account's
    /// announcement arriving while it is up waits its turn instead of being lost — and is
    /// skipped if, by then, it no longer needs anything.
    func raiseReauthenticationPrompt(for account: SiftId) {
        guard !presentingReauthentication else {
            if !waitingReauthentication.contains(where: { $0.same(as: account) }) {
                waitingReauthentication.append(account)
            }
            return
        }
        guard let app,
            let named = Account.all(app: app).first(where: { $0.id.same(as: account) }),
            named.condition == Annunciator.needsAuthentication
        else {
            raiseNextReauthenticationPrompt()
            return
        }
        presentingReauthentication = true
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        // FR-1's server accounts are repaired in place: the server refused the password, and a
        // new one is all it needs. There is no grant to replace, so no new account is added.
        if AddAccountWindow.takesPassword(kind: named.kind, app: app) {
            promptForPassword(named, app: app)
            presentingReauthentication = false
            syncActivationPolicy()
            raiseNextReauthenticationPrompt()
            return
        }

        let alert = NSAlert()
        // D-56: the layer returns identified states and this shell supplies every word.
        alert.messageText = "Sign in to \u{201C}\(named.name)\u{201D} again"
        alert.informativeText =
            "Sift can no longer reach this account. It keeps everything it has already "
            + "downloaded, and nothing has been changed or lost. Signing in again adds the "
            + "mailbox as a new account, and Sift then offers to remove this one."
        alert.addButton(withTitle: "Sign In Again…")
        alert.addButton(withTitle: "Later")
        alert.addButton(withTitle: "Remove Account…")
        let response = alert.runModal()
        presentingReauthentication = false
        switch response {
        case .alertFirstButtonReturn:
            // Adding the account again is the sign-in: D-89 makes re-adding a new account
            // rather than a repair, and the alternative — a flow that re-attaches a grant to an
            // existing identity — is a second authorization path with its own failure modes.
            // What this flow adds is the offer to remove the one it replaces.
            beginAddAccount(replacing: named.id)
        case .alertThirdButtonReturn:
            confirmRemoval(of: named.id)
        default:
            break
        }
        syncActivationPolicy()
        raiseNextReauthenticationPrompt()
    }

    /// FR-2 for an account that signs in with a password: ask for a new one, store it, and
    /// sync. Nothing is sent from here — the sync runs on the layer's worker, and a password the
    /// server refuses again brings this prompt back.
    private func promptForPassword(_ account: Account, app: OpaquePointer) {
        let alert = NSAlert()
        // D-56: the layer returns identified states and this shell supplies every word.
        alert.messageText = "Enter the password for \u{201C}\(account.name)\u{201D}"
        alert.informativeText =
            "The server refused the password Sift has for this account, so Sift has stopped "
            + "asking it until you enter a new one. Everything already downloaded is kept, and "
            + "nothing has been changed or lost."
        let field = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 280, height: 24))
        alert.accessoryView = field
        alert.window.initialFirstResponder = field
        alert.addButton(withTitle: "Save Password")
        alert.addButton(withTitle: "Later")
        alert.addButton(withTitle: "Remove Account…")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            let password = field.stringValue
            field.stringValue = ""
            guard !password.isEmpty else { return }
            // **Asked, not made** (#271): the keychain write is the layer's worker's, and the
            // answer — then the sync that tries the password — arrives on a later turn.
            var ticket: UInt64 = 0
            let asked = SiftText.withBytes(account.name) { namePtr, nameLen in
                SiftText.withBytes(password) { passwordPtr, passwordLen in
                    sift_request_set_password(
                        UnsafeMutablePointer(app), namePtr, nameLen, passwordPtr, passwordLen,
                        { _, ticket, status, _ in
                            // **Receive, record, return** — D-48.
                            ApplicationShell.shared.passwordStored(ticket: ticket, status: status)
                        },
                        nil, &ticket)
                        == Ok
                }
            }
            guard asked else {
                passwordNotStored()
                return
            }
            storingPassword[ticket] = account.name
        case .alertThirdButtonReturn:
            confirmRemoval(of: account.id)
        default:
            break
        }
    }

    /// The answer to a new password, on the main loop: sync with it, or say it was not stored.
    fileprivate func passwordStored(ticket: UInt64, status: SiftStatus) {
        guard let name = storingPassword.removeValue(forKey: ticket) else { return }
        guard status == Ok else {
            passwordNotStored()
            return
        }
        guard let app else { return }
        _ = SiftText.withBytes(name) { ptr, len in
            sift_sync_account(UnsafeMutablePointer(app), ptr, len)
        }
    }

    private func passwordNotStored() {
        let failed = NSAlert()
        failed.messageText = "Sift could not save the password"
        failed.informativeText =
            "It could not be stored in your keychain. Nothing else has changed."
        failed.runModal()
    }

    private func raiseNextReauthenticationPrompt() {
        guard !waitingReauthentication.isEmpty else { return }
        let next = waitingReauthentication.removeFirst()
        DispatchQueue.main.async { self.raiseReauthenticationPrompt(for: next) }
    }

    /// FR-4's confirmation, and the one place removal is asked — the menu bar, the sidebar,
    /// Settings and the re-authentication alert all arrive here, so the most destructive thing
    /// the interface offers is worded once.
    ///
    /// **It says what is lost in D-89's terms**, not that data will be erased — which is what
    /// the person wants — but that their decisions about this account will be, which is not.
    /// And where triage has not reached the provider yet, it says that first: D-32 notes a
    /// queued change is the one thing a resync cannot restore.
    ///
    /// `account` is the one to offer; `nil` asks the person to choose, which is what the menu
    /// item does from the unified inbox.
    func confirmRemoval(of account: SiftId?) {
        guard let app else { return }
        let accounts = Account.all(app: app)
        guard !accounts.isEmpty else {
            NSSound.beep()
            return
        }
        let offered = account.flatMap { id in accounts.firstIndex { $0.id.same(as: id) } }
        // Already being removed: the answer is on its way, and asking again would erase nothing.
        if let account, isRemoving(account) { return }
        if account != nil && offered == nil {
            // Removed already, by another of the four ways in. Nothing to ask.
            return
        }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        let alert = NSAlert()
        alert.alertStyle = .critical
        let chooser = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 260, height: 26))
        if let offered {
            alert.messageText = "Remove \u{201C}\(accounts[offered].name)\u{201D}?"
        } else {
            alert.messageText = "Remove an account?"
            chooser.addItems(withTitles: accounts.map(\.name))
            alert.accessoryView = chooser
        }
        let pending = { (a: Account) -> String in
            guard a.queued > 0 else { return "" }
            let changes = a.queued == 1 ? "1 change" : "\(a.queued) changes"
            return "\(changes) you made here — archiving, flagging, deleting and the like — "
                + "\(a.queued == 1 ? "has" : "have") not reached the mailbox yet and will be "
                + "discarded. They cannot be recovered.\n\n"
        }
        let words = { (a: Account?) -> String in
            (a.map(pending) ?? "")
                + "Sift erases everything it holds for this account on this Mac: the mail it "
                + "downloaded, its sign-in, and the choices you made for it — which folders are "
                + "kept up to date, the senders whose images you chose to load, and its "
                + "notification rules. Adding the mailbox again starts from nothing and does not "
                + "bring those back.\n\nNothing in the mailbox itself is changed."
        }
        alert.informativeText = words(offered.map { accounts[$0] })
        alert.addButton(withTitle: "Remove Account")
        alert.addButton(withTitle: "Cancel")
        // The destructive choice is not the default one. Return cancels.
        alert.buttons[0].keyEquivalent = ""
        alert.buttons[1].keyEquivalent = "\r"
        guard alert.runModal() == .alertFirstButtonReturn else {
            syncActivationPolicy()
            return
        }
        let chosen = offered.map { accounts[$0] } ?? accounts[max(0, chooser.indexOfSelectedItem)]
        // Chosen from a list, so the pending changes were not in the sentence it confirmed.
        // Asked again rather than discarded silently.
        if offered == nil && chosen.queued > 0 {
            confirmRemoval(of: chosen.id)
            return
        }
        removeAccount(chosen.id)
    }

    /// Whether this account's removal has been asked for and not yet answered — so its Remove
    /// buttons say so and are not offered twice.
    func isRemoving(_ id: SiftId) -> Bool {
        removing.values.contains { $0.same(as: id) }
    }

    /// Remove it, then redraw every surface that listed it.
    ///
    /// **Asked, not made** (#271): erasing reaches the keychain and the disk, so it runs on the
    /// layer's worker — beside a sync that has the account, if one does — and this returns at
    /// once. The account's Remove buttons say it is being removed until the answer.
    private func removeAccount(_ id: SiftId) {
        guard let app, !isRemoving(id) else { return }
        var ticket: UInt64 = 0
        let asked = sift_request_forget_account(
            UnsafeMutablePointer(app), id,
            { _, ticket, status, _ in
                // **Receive, record, return** — D-48.
                ApplicationShell.shared.removed(ticket: ticket, status: status)
            },
            nil, &ticket)
        guard asked == Ok else {
            removalFailed()
            return
        }
        removing[ticket] = id
        settingsWindow?.markRemoving(id)
        syncActivationPolicy()
    }

    /// The keychain or the registry refused part-way (#430), so what is already erased is not
    /// known here, and the account is listed again either way.
    private func removalFailed() {
        let alert = NSAlert()
        alert.messageText = "Sift did not finish removing this account."
        alert.informativeText =
            "Part of what Sift holds for it, such as its sign-in, may already be erased. The "
            + "account is still listed, so you can remove it again. Otherwise Sift may finish "
            + "removing it the next time it opens."
        alert.runModal()
    }

    /// The answer to `removeAccount`, on the main loop.
    fileprivate func removed(ticket: UInt64, status: SiftStatus) {
        guard let id = removing.removeValue(forKey: ticket) else { return }
        guard status == Ok else {
            // Listed again: a sidebar redrawn while it was being erased has lost its rows.
            for window in windows { window.refreshAccounts() }
            settingsWindow?.reload()
            refreshAnnunciator()
            refreshTrayState()
            removalFailed()
            return
        }
        waitingReauthentication.removeAll { $0.same(as: id) }
        for window in windows { window.refreshAccounts() }
        settingsWindow?.reload()
        refreshAnnunciator()
        refreshTrayState()
        // The account-less state is the add-account flow, not an empty inbox.
        if !hasAnyAccount() { beginAddAccount() } else { syncActivationPolicy() }
    }

    /// D-43's discard-and-refill, confirmed (#154) — the menu, the palette and Settings all
    /// arrive here. The words are `DiscardWords`'s, and they never call it a rotation (D-76).
    func confirmDiscardAndRefill() {
        guard let app, discardTicket == nil else { return }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = DiscardWords.question
        alert.informativeText = DiscardWords.consequences
        alert.addButton(withTitle: DiscardWords.confirm)
        alert.addButton(withTitle: "Cancel")
        // As for removal: Return cancels.
        alert.buttons[0].keyEquivalent = ""
        alert.buttons[1].keyEquivalent = "\r"
        let confirmed = alert.runModal() == .alertFirstButtonReturn
        syncActivationPolicy()
        // Asked again, because the alert ran the loop and another way in may have got here.
        guard confirmed, discardTicket == nil else { return }

        // **Asked, not made** (#271): it reaches the keychain and the disk.
        var ticket: UInt64 = 0
        let asked = sift_request_discard_and_refill(
            UnsafeMutablePointer(app),
            { _, ticket, status, _ in
                // **Receive, record, return** — D-48.
                ApplicationShell.shared.discarded(ticket: ticket, status: status)
            },
            nil, &ticket)
        guard asked == Ok else {
            discardFailed()
            return
        }
        discardTicket = ticket
        discard = .working
        settingsWindow?.showDiscard()
    }

    /// The answer to `confirmDiscardAndRefill`, on the main loop.
    fileprivate func discarded(ticket: UInt64, status: SiftStatus) {
        guard discardTicket == ticket else { return }
        discardTicket = nil
        discard = status == Ok ? .done : .idle
        settingsWindow?.showDiscard()
        if status == Ok {
            announce(DiscardWords.note(.done), priority: .high)
        } else {
            discardFailed()
        }
    }

    private func discardFailed() {
        let alert = NSAlert()
        alert.messageText = DiscardWords.failed
        alert.informativeText = DiscardWords.failedDetail
        alert.runModal()
    }

    /// The second half of re-authentication: the new sign-in completed, so offer to remove the
    /// account it was meant to replace. Skipped if that account has gone in the meantime.
    func offerReplacement(of old: SiftId) {
        guard let app,
            let account = Account.all(app: app).first(where: { $0.id.same(as: old) })
        else { return }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Remove the old \u{201C}\(account.name)\u{201D}?"
        alert.informativeText =
            "You are signed in again, as a new account. The old one can no longer be reached. "
            + "If both are the same mailbox, remove the old one; if they are different "
            + "mailboxes, keep both."
        alert.addButton(withTitle: "Remove Old Account…")
        alert.addButton(withTitle: "Keep Both")
        if alert.runModal() == .alertFirstButtonReturn {
            confirmRemoval(of: account.id)
        } else {
            syncActivationPolicy()
        }
    }

    /// D-89 — a sign-in from `Add Account…` reached a mailbox another account already reaches.
    ///
    /// **Warned, not refused**, and after the account is added rather than before: two
    /// accounts on one mailbox is a real configuration, and the address match the layer reports
    /// is corroboration rather than proof (D-44). Keeping both is the default; removing the
    /// other goes through FR-4's own confirmation, which says what is lost.
    func warnIfAlreadyConfigured(_ added: String) {
        guard let app else { return }
        var out = SiftStr()
        let asked = SiftText.withBytes(added) { ptr, len in
            sift_same_mailbox(UnsafeMutablePointer(app), ptr, len, &out) == Ok
        }
        let otherName = asked ? SiftText.string(out) : ""
        guard !otherName.isEmpty,
            let other = Account.all(app: app).first(where: { $0.name == otherName })
        else { return }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "This mailbox appears to be already configured"
        alert.informativeText =
            "\u{201C}\(added)\u{201D} reaches the same mailbox as \u{201C}\(other.name)\u{201D}. "
            + "If you meant to add it twice, keep both; otherwise remove the other one."
        alert.addButton(withTitle: "Keep Both")
        alert.addButton(withTitle: "Remove \u{201C}\(other.name)\u{201D}…")
        if alert.runModal() == .alertSecondButtonReturn {
            confirmRemoval(of: other.id)
        } else {
            syncActivationPolicy()
        }
    }

    /// FR-26 — the bundle was replaced underneath the running process.
    ///
    /// Sift implements no self-update; a platform channel replaced it, and continuing against
    /// resources that no longer match the executable is what this prevents.
    ///
    /// **Nothing raises it yet**, and that is stated rather than implied: detecting the
    /// replacement needs something watching the bundle path, the core is not given one, and a
    /// handler with no trigger is a handler whose absence would otherwise look like a working
    /// feature.
    func raiseRestartPrompt() {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Sift was updated and needs to restart"
        alert.informativeText =
            "The application was replaced while it was running. Quitting now loses nothing: "
            + "every change you have made is recorded on disk and is applied when Sift starts "
            + "again."
        alert.addButton(withTitle: "Quit Sift")
        alert.addButton(withTitle: "Later")
        if alert.runModal() == .alertFirstButtonReturn { quit() }
        syncActivationPolicy()
    }

    /// D-49's badge, redrawn where it is drawn.
    ///
    /// Every window has one, and the menu-bar item is the surface that is still there when
    /// none of them is — which is the whole reason the condition arrives as a callback rather
    /// than as something a window polls.
    func refreshAnnunciator() {
        for window in windows {
            window.refreshChrome()
            // #250 — each account's own status, beside the one badge: the condition callback
            // also arrives when only the status changed, once a sync ends.
            window.refreshAccountStatus()
        }
        refreshStatusItem()
    }

    /// D-122 — `account` is back from the job a call was refused for. Every reader, in every
    /// window kind, asks again for a message of it that it could not open.
    func accountReturned(_ account: SiftId) {
        for window in windows { window.accountReturned(account) }
        for reader in standaloneReaders { reader.accountReturned(account) }
    }

    /// D-38 — the provider refused `count` of `account`'s `intent`, and the rows are back where
    /// the server has them. Said in every main window, whatever the notification permission;
    /// as a notification, which reaches the person with no window open; and aloud to
    /// VoiceOver, once. **Nothing here moves**, so the notice is the same under reduced
    /// motion: what does not take effect is never said only by an animation.
    func raiseReconciliationNotice(account: SiftId, intent: String, count: UInt32) {
        guard count > 0 else { return }
        let named = app.flatMap { app in
            Account.all(app: app).first(where: { $0.id.same(as: account) })?.name
        }
        let notice = ReconciliationNotice(account: named, intent: intent, count: count)
        for window in windows { window.showReconciliationNotice(notice) }
        NewMailNotifier.shared.announceRefusal(notice, account: account)
        announce(notice.sentence, priority: .high)
    }
}
