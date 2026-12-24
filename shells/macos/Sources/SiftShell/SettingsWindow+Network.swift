import AppKit
import CSift

/// The Network tab: what the layer is planning against, FR-35's override beside it, then the
/// installation's network settings in the same form.
extension SettingsWindow {
    /// FR-35's choices, in menu order. The tag is what `sift_set_network_override` takes.
    private static let overrideChoices: [(title: String, tag: UInt32)] = [
        ("Automatic", UInt32(SIFT_OVERRIDE_NONE)),
        ("Unrestricted — fetch ahead freely", UInt32(SIFT_TIER_UNRESTRICTED)),
        ("Conservative — fetch bodies when opened", UInt32(SIFT_TIER_CONSERVATIVE)),
        ("Minimal — inbox headers only", UInt32(SIFT_TIER_MINIMAL)),
    ]

    func makeNetworkOverride() -> NSPopUpButton {
        let menu = NSPopUpButton(frame: .zero, pullsDown: false)
        for choice in SettingsWindow.overrideChoices {
            menu.addItem(withTitle: choice.title)
            menu.lastItem?.tag = Int(choice.tag)
        }
        menu.target = self
        menu.action = #selector(overrideChosen(_:))
        menu.setAccessibilityLabel("On this network, use")
        return menu
    }

    /// D-58's tier, as the layer is planning against it, and FR-35's override beside it:
    /// detection will be wrong sometimes, and the network it is wrong about is one the person
    /// returns to. The path is reported again first, so a gateway resolved since the last
    /// change gives this network an identity to remember the answer by.
    func fillNetwork(_ pane: SettingsPane, rows: [SiftSetting]) {
        ApplicationShell.shared.reportCurrentNetwork()
        networkLine.preferredMaxLayoutWidth = SettingsPane.wrapWidth
        let form = pane.section()
        form.addRow(label: "This network", control: networkLine)
        form.addRow(label: "On this network, use", control: networkOverride)
        form.addRow(control: networkNote)
        refreshNetwork()

        // The proxy's row has a login beside it, so it is drawn as a section of its own.
        let isProxy = { (row: SiftSetting) in SiftText.string(row.key) == ImageProxyForm.key }
        let plain = rows.filter { !isProxy($0) }
        if !plain.isEmpty {
            let limits = pane.section()
            for row in plain { add(row, account: nil, to: limits) }
        }
        if let proxy = rows.first(where: isProxy) {
            imageProxy.fill(pane, value: SiftText.string(proxy.value))
        }
    }

    /// Redraw the network section alone — the path monitor calls this on every change.
    func refreshNetwork() {
        var tier = UInt32.max
        guard sift_network_tier(UnsafeMutablePointer(app), &tier) == Ok else {
            networkLine.stringValue = "Unavailable."
            networkOverride.isEnabled = false
            networkNote.stringValue = ""
            return
        }
        networkLine.stringValue = NetworkReport.words(forTier: tier)

        var held = UInt32(SIFT_OVERRIDE_UNAVAILABLE)
        _ = sift_network_override(UnsafeMutablePointer(app), &held)
        if held == UInt32(SIFT_OVERRIDE_UNAVAILABLE) {
            // Nothing to remember an answer by: no path, or a gateway whose hardware address
            // the system does not hold. Low Data Mode is the platform's own correction.
            networkOverride.selectItem(withTag: Int(SIFT_OVERRIDE_NONE))
            networkOverride.isEnabled = false
            networkNote.stringValue =
                "This network can't be recognised again, so it can't be given its own setting. "
                + "Mark it Low Data Mode in System Settings to use the least data."
        } else {
            networkOverride.selectItem(withTag: Int(held))
            networkOverride.isEnabled = true
            networkNote.stringValue =
                "Remembered for this network, and used whenever you're back on it. "
                + "It never makes Sift connect while you're offline or paused."
        }
    }

    @objc private func overrideChosen(_ sender: NSPopUpButton) {
        guard let tag = sender.selectedItem?.tag else { return }
        if sift_set_network_override(UnsafeMutablePointer(app), UInt32(tag)) != Ok {
            NSSound.beep()
        }
        // Whatever the layer now holds — the choice, or the one it refused to replace.
        refreshNetwork()
    }
}
