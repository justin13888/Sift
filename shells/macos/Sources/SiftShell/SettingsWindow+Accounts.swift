import AppKit
import CSift

/// The Accounts tab: one group per account, holding what goes with it when it is removed, and
/// FR-4's removal beside the settings it erases.
extension SettingsWindow {
    func fillAccounts(_ pane: SettingsPane, rows: [SiftSetting], accounts: [Account]) {
        guard !accounts.isEmpty else {
            pane.message("No accounts have been added. Use Sift \u{2192} Add Account\u{2026} to add one.")
            return
        }
        for account in accounts {
            let form = pane.section(
                account.name, note: "These go with this account when you remove it.")
            for row in rows { add(row, account: account.name, to: form) }
            // The confirmation is the application shell's, shared with every other way in, so
            // the wording of what is lost is written once.
            let remove = NSButton(
                title: "Remove \u{201C}\(account.name)\u{201D}\u{2026}", target: self,
                action: #selector(removeAccount(_:)))
            remove.bezelStyle = .rounded
            removals[ObjectIdentifier(remove)] = account.id
            removeButtons.append(remove)
            if ApplicationShell.shared.isRemoving(account.id) { showRemoving(remove) }
            form.addRow(control: remove)
        }
    }

    @objc private func removeAccount(_ sender: NSButton) {
        guard let id = removals[ObjectIdentifier(sender)] else { return }
        ApplicationShell.shared.confirmRemoval(of: id)
    }

    /// An account's removal was asked for: its button says so, and is not offered again while
    /// the layer erases it. The redraw when it is answered takes the button away.
    func markRemoving(_ id: SiftId) {
        for button in removeButtons {
            if let account = removals[ObjectIdentifier(button)], account.same(as: id) {
                showRemoving(button)
            }
        }
    }

    private func showRemoving(_ button: NSButton) {
        button.isEnabled = false
        button.title = "Removing\u{2026}"
    }
}
