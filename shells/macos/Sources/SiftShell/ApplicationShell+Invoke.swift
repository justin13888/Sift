import AppKit
import CSift

extension ApplicationShell {
    /// Invoke an action by identifier — the one path every gesture takes.
    ///
    /// D-98 makes the action set an ABI surface; the palette is a filtered view of the same
    /// register, and `sift-harness` drives the application through this same entry point
    /// rather than a test-only door. That is what makes FR-24's testability claim real.
    ///
    /// Menus, keys and the palette all arrive here, because three ways to reach an action must
    /// not be three implementations of it. The few actions the shell owns outright — opening
    /// the palette, quitting — are handled before the boundary, and everything else crosses.
    func invoke(_ id: String) {
        switch id {
        case "app.command-palette":
            palette?.present(over: NSApp.keyWindow)
            return
        case "app.quit":
            // **The one way out, and it does not come back here.** Every quit gesture — ⌘Q,
            // the tray's and the application menu's "Quit Sift entirely", the palette, the
            // restart prompt — reaches this case, and it ends in the platform's own
            // termination. Nothing is torn down here: `applicationWillTerminate` is where the
            // timers, the pressure and path sources and the layer go, so a quit the system
            // starts (log-out, the Dock) takes the same teardown as one the user asked for.
            // The selector below used to call back into this method, which called it, until
            // the stack ran out (#236).
            NSApp.terminate(nil)
            return
        case "read.open-in-standalone-reader":
            guard let row = windows.first?.selectedRow else { return }
            openStandaloneReader(row)
            return
        case "app.open-message-debug-view":
            guard let app, let row = windows.first?.selectedRow else { return }
            // Gated here rather than in the menu, so a key equivalent cannot reach past the
            // preference. D-101 has it off by default.
            guard settingIsOn("debug.message-view") else {
                let alert = NSAlert()
                alert.messageText = "Message details are turned off."
                alert.informativeText =
                    "Turn them on in Settings. They are off by default because a debug surface "
                    + "that is on by default is one whose cost nobody measured."
                alert.runModal()
                return
            }
            let window = debugWindow ?? MessageDebugWindow(app: app)
            debugWindow = window
            window.present(row)
            return
        case "app.pause-sync", "app.resume-sync":
            // **D-95 puts the pause on the account, and this menu item is over all of them.**
            // The register has one application-scoped action rather than one per account, so
            // the shell is what fans it out; the layer holds the flag, one per account, and
            // D-49 turns it into a condition the annunciator draws.
            setPaused(id == "app.pause-sync")
            return
        case "undo.last-gesture":
            // **Its own entry point, not the register's.** `undo.last-gesture` is in D-98's
            // set and has no intent behind it, so invoking it across the boundary returned
            // success and reversed nothing — which is what the undo toast was wired to. The
            // reversal acts over D-85's undo group rather than over a message, so a bulk
            // operation reverses as the one gesture FR-17 promises.
            guard let app else { return }
            var reversal = SiftGesture()
            if sift_undo_last(UnsafeMutablePointer(app), &reversal) != Ok {
                // Nothing to reverse, or nothing about it was reversible. D-98's rule for an
                // action that is not available is silence, not an alert announcing a
                // capability the user does not have.
                NSSound.beep()
                return
            }
            for window in windows { window.refreshChrome() }
            return
        case "app.add-account":
            // **The one gesture that was bound to nothing.** It reached the register, crossed
            // the boundary, found an action with no intent behind it and came back `Ok` — so
            // nothing happened and nothing said so. Adding an account is the shell's own work:
            // there is no intent for it, and the layer has no window to open.
            beginAddAccount()
            return
        case "app.remove-account":
            // FR-4. The shell's own work for the same reason adding is: there is no intent
            // behind it, and the confirmation is prose only a shell may write (D-56). The
            // account the front window is showing is offered first; the unified inbox is not
            // an account, so from there the person chooses.
            let shown = (windows.first(where: \.isKey) ?? windows.first)?.shownAccount
            confirmRemoval(of: shown.flatMap { $0.same(as: .zero) ? nil : $0 })
            return
        case "app.discard-and-refill":
            // D-43 (#154). The shell's own work, as removing an account is: no intent, and a
            // confirmation in prose only a shell may write.
            confirmDiscardAndRefill()
            return
        case "app.open-settings":
            guard let app else { return }
            let window = settingsWindow ?? SettingsWindow(app: app)
            settingsWindow = window
            window.present()
            return
        case "app.open-runtime-panel":
            guard let app else { return }
            guard settingIsOn("debug.runtime-panel") else {
                let alert = NSAlert()
                alert.messageText = "The runtime window is turned off."
                alert.informativeText =
                    "Turn it on in Settings. It is off by default, and it is where you can see "
                    + "that an account Sift is only watching has sent nothing."
                alert.runModal()
                return
            }
            let panel = runtimePanel ?? RuntimePanel(app: app)
            runtimePanel = panel
            panel.present()
            return
        case "read.next-message":
            windows.first?.moveSelection(by: 1, unreadOnly: false)
            return
        case "read.previous-message":
            windows.first?.moveSelection(by: -1, unreadOnly: false)
            return
        case "read.next-unread":
            windows.first?.moveSelection(by: 1, unreadOnly: true)
            return
        case "read.previous-unread":
            windows.first?.moveSelection(by: -1, unreadOnly: true)
            return
        case "read.expand-thread":
            windows.first?.expandThread()
            return
        case "read.collapse-thread":
            windows.first?.collapseThread()
            return
        case "navigate.focus-sidebar":
            windows.first?.focus(.sidebar)
            return
        case "navigate.focus-list":
            windows.first?.focus(.list)
            return
        case "navigate.focus-reader":
            windows.first?.focus(.reader)
            return
        case "navigate.unified-inbox":
            windows.first?.showUnifiedInbox()
            return
        case "navigate.next-account":
            windows.first?.stepAccount(by: 1)
            return
        case "navigate.previous-account":
            windows.first?.stepAccount(by: -1)
            return
        case "navigate.next-folder":
            windows.first?.stepFolder(by: 1)
            return
        case "navigate.previous-folder":
            windows.first?.stepFolder(by: -1)
            return
        case "read.toggle-dark-transform":
            windows.first?.toggleDarkTransform()
            return
        case "read.find-in-message":
            // D-116: the engine's own find, from a native field in the reader. Nothing crosses
            // the boundary — finding text is about what is on screen, and the layer has no
            // screen. A standalone reader with the keyboard gets it; otherwise the main window.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.findInMessage()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.findInMessage()
            }
            return
        case "read.show-plain-text":
            // FR-9: the open document's text, drawn natively in the reader the keyboard is in.
            // Nothing is invoked across the boundary but the read of that text — showing a
            // view mutates nothing, so there is no intent behind it.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.showPlainText()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.showPlainText()
            }
            return
        case "read.show-raw-source":
            // FR-9 and D-126: the open message's whole source, fetched now because it was asked
            // for and drawn natively in the reader the keyboard is in. Showing a view mutates
            // nothing, so there is no intent behind it.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.showRawSource()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.showRawSource()
            }
            return
        case "read.allow-remote-content-for-sender":
            // FR-8's durable allowance, through the same `sift_allow_remote_content(durable: 1)`
            // the bar's button makes, in the reader the keyboard is in (#198). The register
            // offers it only where the open sender is attested. Not an intent: it changes what
            // Sift may fetch, not anything in a mailbox.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.allowRemoteContentForSender()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.allowRemoteContentForSender()
            }
            return
        case "search.narrow-to-account":
            windows.first?.narrowSearchToAccount()
            return
        case "search.narrow-to-folder":
            windows.first?.narrowSearchToFolder()
            return
        case "search.save":
            // FR-44. Kept by the installation, not a mailbox: no intent, a sheet for the name.
            saveSearch()
            return
        case "search.edit-saved":
            editSavedSearch()
            return
        case "search.remove-saved":
            removeSavedSearch()
            return
        case "message.move-to-folder":
            // The destination is the gesture's parameter, chosen from the folders the layer
            // lists for the message's own account (#196). A folder is one of a set, which is
            // what makes this a picker where a tag is a field.
            promptForFolder()
            return
        case "read.reply", "read.reply-all", "read.forward":
            // FR-41. **Sift constructs nothing and sends nothing** — there is no compose
            // window and no outgoing server anywhere in this binary, and these hand the
            // message to whatever the platform has registered for mail. A handoff that
            // silently did nothing would be the worst of both: the product's largest adoption
            // objection, answered with a shrug.
            handOff(id)
            return
        case "message.add-tag", "message.remove-tag":
            // **The parameter comes from the gesture, not the register.** Remove chooses from
            // the tags the selection carries, so a typo cannot settle as a removal of nothing;
            // Add offers the account's tags and still takes a new name (#312).
            promptForTag(id)
            return
        case "message.permanently-delete":
            // FR-14's single exception, and the only intent with no compensation. **Confirmed
            // before it is issued** rather than undone afterwards, because there is nothing to
            // undo once it has happened — so the layer refuses an unconfirmed one, and this
            // shell was passing `confirmed: 0` and beeping.
            confirmPermanentDelete()
            return
        case "search.begin", "navigate.focus-search":
            windows.first?.focusSearch()
            return
        case "search.clear":
            windows.first?.clearSearch()
            return
        case "app.close-window":
            NSApp.keyWindow?.performClose(nil)
            return
        case "app.new-window", "read.open-message":
            openMainWindow()
            return
        default:
            break
        }
        guard let app else { return }
        var gesture = SiftGesture()
        let status = SiftText.withBytes(id) { ptr, len in
            sift_invoke_action(
                UnsafeMutablePointer(app), ptr, len, nil, 0, 0, &gesture)
        }
        guard status == Ok else {
            // D-98 hides an unavailable action, so reaching one through a key equivalent that
            // the platform matched before the menu rebuilt is the case left over. Saying
            // nothing is the right answer: the action is absent, and an alert would announce
            // a capability the user does not have.
            NSSound.beep()
            return
        }
        // The list is an observation, so the optimistic effect arrives through D-48's hop
        // rather than being applied here. The chrome is not an observation, so it is asked
        // once, here, where something is known to have happened.
        for window in windows { window.refreshChrome() }
    }

    /// FR-41's handoff: the message, in the user's own mail application.
    ///
    /// A `mailto:` address and nothing more. Sift has no draft to hand over — it has never
    /// parsed one, it has no place to put one, and building one here would be the first line
    /// of the send path scope forbids outright.
    private func handOff(_ id: String) {
        guard let row = windows.first?.selectedRow else {
            NSSound.beep()
            return
        }
        var components = URLComponents()
        components.scheme = "mailto"
        // Reply goes to the sender; forward goes to nobody, because the user picks. Reply-all
        // needs every recipient, and the envelope this shell is given carries one address —
        // so it is the same address, and the difference is the subject rather than a promise
        // about recipients Sift cannot keep.
        components.path = id == "read.forward" ? "" : address(in: row.sender)
        let prefix = id == "read.forward" ? "Fwd: " : "Re: "
        let subject = row.subject.hasPrefix(prefix) ? row.subject : prefix + row.subject
        components.queryItems = [URLQueryItem(name: "subject", value: subject)]
        guard let url = components.url, NSWorkspace.shared.open(url) else {
            let alert = NSAlert()
            alert.messageText = "Sift could not hand this message to a mail app."
            alert.informativeText =
                "Sift does not send mail — Reply and Forward pass the message to whichever "
                + "app handles mail on this Mac, and this Mac has none set up."
            alert.runModal()
            return
        }
    }

    /// The address out of a `Name <address>` envelope, or the whole string when there is none.
    ///
    /// NFR-54 requires the address be shown beside the display name rather than instead of it,
    /// so the row carries both and this takes the half a mail handler can use.
    private func address(in sender: String) -> String {
        guard let open = sender.lastIndex(of: "<"), let close = sender.lastIndex(of: ">"),
            open < close
        else { return sender.trimmingCharacters(in: .whitespaces) }
        return String(sender[sender.index(after: open)..<close])
    }

    /// Ask for the tag `message.add-tag` and `message.remove-tag` carry (#312).
    ///
    /// **Remove is a picker over the selection's own tags.** A typed name the selection does not
    /// carry is a removal with nothing to do, which settles as success and changes nothing —
    /// so there is no field to type one into. A selection with no tags has nothing to remove,
    /// and says so with a beep rather than an empty sheet.
    ///
    /// **Add is a combo box**: the account's existing tags to choose from, and still a field,
    /// because creating a tag by naming it is part of FR-37. Where nobody has read that account's
    /// tags yet, they are asked for and this is asked again with them, once, as for a folder. If
    /// they still cannot be listed the sheet says so, and typing one works all the same.
    private func promptForTag(_ id: String, asking: Bool = true) {
        guard let app, let host = windows.first?.hostWindow else {
            NSSound.beep()
            return
        }
        let adding = id == "message.add-tag"
        let account = adding ? windows.first?.selectedRow?.account : nil
        let offered: [Tag]? = if let account { Tag.listed(app: app, account: account) } else { [] }
        if offered == nil, asking {
            SidebarRead.mailboxes.ask(app: app) { [weak self] in
                self?.promptForTag(id, asking: false)
            }
            return
        }
        let alert = NSAlert()
        alert.messageText = adding ? "Add a tag" : "Remove a tag"
        alert.informativeText =
            adding ? TagWords.adding(listed: offered != nil) : TagWords.removing
        let chosen: () -> String?
        let control: NSView
        if adding {
            let tags = offered ?? []
            let box = NSComboBox(frame: NSRect(x: 0, y: 0, width: 240, height: 26))
            box.placeholderString = "Tag"
            box.completes = true
            box.addItems(withObjectValues: tags.map(\.name))
            control = box
            // A listed name stands for its value; anything else is a new tag, as typed.
            chosen = {
                let typed = box.stringValue
                if let tag = tags.first(where: { $0.name == typed }) { return tag.value }
                return typed.trimmingCharacters(in: .whitespacesAndNewlines)
            }
        } else {
            let carried = Tag.inSelection(app: app)
            guard !carried.isEmpty else {
                NSSound.beep()
                return
            }
            let picker = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 240, height: 26))
            for tag in carried {
                picker.addItem(withTitle: tag.name)
                picker.lastItem?.representedObject = tag.value
            }
            control = picker
            chosen = { picker.selectedItem?.representedObject as? String }
        }
        alert.accessoryView = control
        alert.addButton(withTitle: adding ? "Add" : "Remove")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self, let tag = chosen() else { return }
            // An empty tag is not a tag. Refused here rather than sent, because the layer
            // would refuse it and the refusal would arrive as a beep with no cause.
            guard !tag.isEmpty else { return }
            var gesture = SiftGesture()
            let status = SiftText.withBytes(id) { idPtr, idLen in
                SiftText.withBytes(tag) { tagPtr, tagLen in
                    sift_invoke_action(
                        UnsafeMutablePointer(app), idPtr, idLen, tagPtr, tagLen, 0, &gesture)
                }
            }
            if status != Ok { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
        // The sheet is up; its control is where the person is going next.
        DispatchQueue.main.async { host.makeFirstResponder(control) }
    }

    /// Ask for the folder `message.move-to-folder` carries.
    ///
    /// **The message's own account's folders, and only those.** A folder's identity is local to
    /// one account, so a destination offered from another would name some other folder — the
    /// layer refuses one it does not hold, and this never offers one.
    ///
    /// Where nobody has read that account's folders yet, as in the first moments after a launch,
    /// they are asked for and this is asked again with them, once.
    private func promptForFolder(asking: Bool = true) {
        guard let app, let host = windows.first?.hostWindow,
            let row = windows.first?.selectedRow
        else {
            NSSound.beep()
            return
        }
        let listed = Folder.listed(app: app, account: row.account)
        if listed == nil, asking {
            SidebarRead.mailboxes.ask(app: app) { [weak self] in
                self?.promptForFolder(asking: false)
            }
            return
        }
        guard let folders = listed, !folders.isEmpty else {
            NSSound.beep()
            return
        }
        let alert = NSAlert()
        alert.messageText = "Move to a folder"
        alert.informativeText = "The selected message is moved to the folder you choose."
        let picker = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 260, height: 26))
        // The tree as the sidebar draws it (#285), each folder indented beneath its parent.
        // Added as items rather than by title, which would fold two folders of the same name
        // under different parents into one.
        for folder in folders {
            let item = NSMenuItem(title: folder.name, action: nil, keyEquivalent: "")
            item.image = NSImage(systemSymbolName: folder.symbol, accessibilityDescription: nil)
            item.indentationLevel = min(folder.depth, 15)
            item.representedObject = NSNumber(value: folder.id)
            picker.menu?.addItem(item)
        }
        alert.accessoryView = picker
        alert.addButton(withTitle: "Move")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self,
                let chosen = picker.selectedItem?.representedObject as? NSNumber
            else { return }
            let id = "message.move-to-folder"
            let parameter = String(chosen.int64Value)
            var gesture = SiftGesture()
            let status = SiftText.withBytes(id) { idPtr, idLen in
                SiftText.withBytes(parameter) { folderPtr, folderLen in
                    sift_invoke_action(
                        UnsafeMutablePointer(app), idPtr, idLen, folderPtr, folderLen, 0,
                        &gesture)
                }
            }
            // A destination the layer refused is skipped rather than an error, so nothing
            // enqueued is the failure to report.
            if status != Ok || gesture.enqueued == 0 { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
        DispatchQueue.main.async { host.makeFirstResponder(picker) }
    }

    /// FR-14's one confirmation, as a sheet on the window that asked.
    private func confirmPermanentDelete() {
        guard let app, let host = windows.first?.hostWindow else {
            NSSound.beep()
            return
        }
        let alert = NSAlert()
        alert.messageText = "Delete permanently?"
        alert.informativeText =
            "This cannot be undone, and it is the one change Sift does not apply before the "
            + "server has accepted it. Every other change can be reversed."
        alert.addButton(withTitle: "Delete Permanently")
        alert.addButton(withTitle: "Cancel")
        alert.alertStyle = .critical
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            var gesture = SiftGesture()
            let id = "message.permanently-delete"
            let status = SiftText.withBytes(id) { ptr, len in
                sift_invoke_action(UnsafeMutablePointer(app), ptr, len, nil, 0, 1, &gesture)
            }
            if status != Ok { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
    }

    /// D-97's standalone reader over one row. A window per message rather than one that
    /// retargets: a second message opening in the first would be the retarget this window
    /// kind exists instead of.
    private func openStandaloneReader(_ row: MessageRow) {
        guard let app else { return }
        let reader = StandaloneReader(app: app, row: row)
        // Forgotten when it closes, by hand or by L3 (#358): this array is what keeps a reader,
        // and so its body view, alive — and what `syncActivationPolicy` reads, so the last
        // window closing returns Sift to the menu bar as closing a main window does (FR-25).
        reader.onClose = { [weak self, weak reader] in
            guard let self, let reader else { return }
            self.standaloneReaders.removeAll { $0 === reader }
            self.syncActivationPolicy()
        }
        standaloneReaders.append(reader)
        // Raised before it is ordered in, for the reason `openMainWindow` gives: a window
        // ordered in while the process is an accessory belongs to something the user cannot
        // switch to. A reader opened from a notification may be the only window there is.
        NSApp.setActivationPolicy(.regular)
        reader.showWindow(nil)
        DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
    }

    /// FR-23's activation: **open that message**, which may mean opening a window on a process
    /// that has none.
    ///
    /// The row is read back by identity rather than carried in the notification, because a
    /// notification survives a relaunch and a row copied into it would be the row as it was
    /// when posted. A message the list no longer shows — archived since, or removed by the
    /// server — opens Sift instead: the person asked to see their mail, and a reader over
    /// something they put away would be the one surface that disagreed with the list.
    func openNotifiedMessage(account: SiftId, message: SiftId) {
        guard let app else {
            pendingActivation = (account, message)
            return
        }
        if let open = standaloneReaders.first(where: {
            $0.message.same(as: message) && $0.window?.isVisible == true
        }) {
            open.showWindow(nil)
            DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
            return
        }
        var raw = SiftMessageRow()
        guard sift_message_row(UnsafeMutablePointer(app), message, &raw) == Ok else {
            openMainWindow()
            return
        }
        // Copied inside the call's lifetime, as D-66 requires: the layer holds the text only
        // until the next lookup.
        openStandaloneReader(MessageRow(raw))
    }
}
