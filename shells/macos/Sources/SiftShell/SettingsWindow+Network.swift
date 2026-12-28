import AppKit
import CSift

/// The Network tab: what the layer is planning against, FR-35's override beside it, then the
/// installation's network settings in the same form.
extension SettingsWindow {
    /// FR-35's choices, in menu order. The tag is what `sift_set_network_override` takes.
    private static let overrideChoices: [(title: String, tag: NetworkOverride)] = [
        ("Automatic", .none),
        ("Unrestricted — fetch ahead freely", .unrestricted),
        ("Conservative — fetch bodies when opened", .conservative),
        ("Minimal — inbox headers only", .minimal),
    ]

    func makeNetworkOverride() -> NSPopUpButton {
        let menu = NSPopUpButton(frame: .zero, pullsDown: false)
        for choice in SettingsWindow.overrideChoices {
            menu.addItem(withTitle: choice.title)
            menu.lastItem?.tag = Int(choice.tag.rawValue)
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
        networkLine.stringValue = NetworkReport.words(forTier: PolicyTier(crossing: tier))

        var held = NetworkOverride.unavailable.rawValue
        _ = sift_network_override(UnsafeMutablePointer(app), &held)
        switch NetworkOverride(crossing: held) {
        case .unavailable:
            // Nothing to remember an answer by: no path, or a gateway whose hardware address
            // the system does not hold. Low Data Mode is the platform's own correction.
            networkOverride.selectItem(withTag: Int(NetworkOverride.none.rawValue))
            networkOverride.isEnabled = false
            networkNote.stringValue =
                "This network can't be recognised again, so it can't be given its own setting. "
                + "Mark it Low Data Mode in System Settings to use the least data."
        case .none, .unrestricted, .conservative, .minimal,
            // Tiers detection reaches and nobody chooses: the core keeps none of them here.
            .offlinePortal, .offlineNoPath, .paused:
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
