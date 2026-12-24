import AppKit

/// The Privacy tab's one control that is not a setting: D-43's discard-and-refill (#154).
///
/// It holds no state and does nothing itself. The confirmation, the request and its answer are
/// the application shell's, shared with the menu and the palette, so the words are written once.
extension SettingsWindow {
    func makeDiscardButton() -> NSButton {
        let button = NSButton(
            title: DiscardWords.button(.idle), target: self,
            action: #selector(discardAndRefill(_:)))
        button.bezelStyle = .rounded
        return button
    }

    func fillDiscard(_ pane: SettingsPane) {
        let form = pane.section(DiscardWords.heading)
        form.addRow(control: discardButton)
        form.addRow(control: discardNote)
        showDiscard()
    }

    /// Draw where the shell says it has got to.
    func showDiscard() {
        let state = ApplicationShell.shared.discard
        discardButton.title = DiscardWords.button(state)
        discardButton.isEnabled = state != .working
        discardNote.stringValue = DiscardWords.note(state)
    }

    @objc private func discardAndRefill(_ sender: NSButton) {
        ApplicationShell.shared.confirmDiscardAndRefill()
    }
}
