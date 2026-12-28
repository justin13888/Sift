import AppKit
import CSift

/// D-97's settings window, over D-101's enumerated settings.
///
/// **The list comes from the layer, not from this file.** The surface is written twice — once
/// here and once in GTK — and a settings model each shell composes for itself ends up shaped
/// differently in each, which is a capability existing for one shell and not the other by
/// another route. So this renders what `sift_settings` returns, in the order it returns it,
/// placing each in the tab D-101's *Tab* column gives it (`SettingsTopic`).
///
/// # Topic tabs, with scope kept inside each
///
/// The window is the platform's settings window: a toolbar of tabs, titled by the one chosen.
/// Inside a tab the installation's settings come first and each account's follow under its
/// name, because an account setting disappears when the account is removed and an
/// installation setting does not. The cache budget (General) and the per-sender allowlist
/// (Privacy, under each account) look related and have opposite lifetimes, and no tab puts
/// them side by side.
///
/// # Two rows are not preferences
///
/// The per-sender allowlists are records of decisions the user made in context. They are shown
/// as records and are not editable here: bulk-editing a security-relevant list in a screen away
/// from any message is the thing this surface deliberately does not offer.
final class SettingsWindow: NSWindowController {
    let app: OpaquePointer
    private let tabs = NSTabViewController()
    private(set) var panes: [SettingsTopic: SettingsPane] = [:]
    /// What each control edits. An account row needs two facts to write — which account and
    /// which key — and an identifier is one string; encoding both into it would make the
    /// separator part of the format.
    private var edits: [ObjectIdentifier: (account: String?, key: String)] = [:]

    /// Which account each removal button names. By identity, which is what removal takes.
    var removals: [ObjectIdentifier: SiftId] = [:]

    /// The Remove buttons, so one can say its account is being removed (#271).
    var removeButtons: [NSButton] = []

    /// The one line that follows the network rather than the settings table.
    let networkLine = NSTextField(wrappingLabelWithString: "")

    lazy var networkOverride: NSPopUpButton = makeNetworkOverride()

    let networkNote = SettingsPane.note("")

    /// The Network tab's image proxy, and the login beside it (D-135).
    lazy var imageProxy = ImageProxyForm(app: app)

    /// The Privacy tab's discard-and-refill (#154): its button, and the line under it.
    lazy var discardButton: NSButton = makeDiscardButton()

    let discardNote = SettingsPane.note("")

    init(app: OpaquePointer) {
        self.app = app
        tabs.tabStyle = .toolbar
        for topic in SettingsTopic.allCases {
            let pane = SettingsPane(topic: topic)
            panes[topic] = pane
            let item = NSTabViewItem(viewController: pane)
            item.label = topic.title
            item.image = NSImage(systemSymbolName: topic.symbol, accessibilityDescription: nil)
            tabs.addTabViewItem(item)
        }
        let window = NSWindow(contentViewController: tabs)
        window.styleMask = [.titled, .closable]
        window.toolbarStyle = .preference
        window.isReleasedWhenClosed = false
        window.setContentSize(SettingsPane.size)
        super.init(window: window)
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func present() {
        reload()
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    /// Redraw from the layer. **Called by the shell after an account is removed**, because a
    /// group for an account that no longer exists would offer to write settings to nothing.
    func reload() {
        panes.values.forEach { $0.clear() }
        edits.removeAll()
        removals.removeAll()
        removeButtons.removeAll()

        var rows = SiftRows_SiftSetting()
        guard sift_settings(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            panes.values.forEach { $0.message("Settings are unavailable.") }
            return
        }
        let all = (0..<rows.len).map { ptr[$0] }
        let accounts = Account.all(app: app)

        let key = { (row: SiftSetting) in SiftText.string(row.key) }
        let scoped = { (row: SiftSetting) in row.account_scoped != 0 }

        for topic in SettingsTopic.allCases {
            guard let pane = panes[topic] else { continue }
            let split = topic.partition(all, key: key, accountScoped: scoped)
            switch topic {
            case .network: fillNetwork(pane, rows: split.installation)
            case .accounts: fillAccounts(pane, rows: split.perAccount, accounts: accounts)
            default:
                // The grouping is `SettingsTopic.groups`'s, and tested there (#344).
                for group in topic.groups(all, accounts: accounts, key: key, accountScoped: scoped) {
                    let form = group.owner.map {
                        pane.section($0.name, note: "These go with this account when you remove it.")
                    } ?? pane.section()
                    for row in group.rows { add(row, account: group.owner?.name, to: form) }
                    // The installation's, so it stays above every account's group.
                    if topic == .privacy, group.owner == nil { fillDiscard(pane) }
                }
            }
        }
    }

    /// Add one setting's row to a form: a checkbox for a flag, a labelled field for a value,
    /// and a count for a list that is security state.
    ///
    /// **Every control carries its words for VoiceOver.** Which control and which words are
    /// `SettingsControl`'s, and tested there (#344); this builds the view it describes.
    func add(_ row: SiftSetting, account: String?, to form: NSGridView) {
        let key = SiftText.string(row.key)
        let words = SettingsTopic.words(key)
        // `sift_settings` reports the installation table. An account row's value is that
        // account's, so it is read per account rather than repeated from one of them.
        let value = account.map { held(key, of: $0) } ?? SiftText.string(row.value)
        let flag: Bool
        switch SettingKind(crossing: row.kind) {
        case .flag: flag = true
        case .number, .text: flag = false
        }
        let control = SettingsControl.of(
            key: key, value: value, flag: flag,
            securityState: row.security_state != 0)

        switch control {
        case .record(let text, let label):
            // Shown as a record, and revoked where the decision was made. Not edited here.
            let record = NSTextField(labelWithString: text)
            record.textColor = .secondaryLabelColor
            record.setAccessibilityLabel(label)
            form.addRow(label: words, control: record)
        case .toggle(let title, let on):
            let toggle = NSButton(
                checkboxWithTitle: title, target: self, action: #selector(toggled(_:)))
            toggle.state = on ? .on : .off
            edits[ObjectIdentifier(toggle)] = (account, key)
            form.addRow(control: toggle)
        case .field(let value, let label):
            let field = NSTextField(string: value)
            field.target = self
            field.action = #selector(edited(_:))
            field.widthAnchor.constraint(equalToConstant: 180).isActive = true
            field.setAccessibilityLabel(label)
            edits[ObjectIdentifier(field)] = (account, key)
            form.addRow(label: words, control: field)
        }
    }

    @objc private func toggled(_ sender: NSButton) {
        guard let edit = edits[ObjectIdentifier(sender)] else { return }
        write(edit, sender.state == .on ? "true" : "false")
    }

    @objc private func edited(_ sender: NSTextField) {
        guard let edit = edits[ObjectIdentifier(sender)] else { return }
        write(edit, sender.stringValue)
    }

    /// What one account holds for a key, or the shipped default.
    private func held(_ key: String, of account: String) -> String {
        var out = SiftStr()
        let ok = SiftText.withBytes(account) { namePtr, nameLen in
            SiftText.withBytes(key) { keyPtr, keyLen in
                sift_account_setting(
                    UnsafeMutablePointer(app), namePtr, nameLen, keyPtr, keyLen, &out) == Ok
            }
        }
        return ok ? SiftText.string(out) : ""
    }

    /// **Two entry points, because the scope split is the storage split.** An account setting
    /// goes with the account when it is removed and an installation setting does not, so which
    /// one a key belongs to is a fact the row carries rather than one the layer infers.
    private func write(_ edit: (account: String?, key: String), _ value: String) {
        let ok = SiftText.withBytes(edit.key) { keyPtr, keyLen in
            SiftText.withBytes(value) { valuePtr, valueLen in
                guard let account = edit.account else {
                    return sift_set_setting(
                        UnsafeMutablePointer(app), keyPtr, keyLen, valuePtr, valueLen) == Ok
                }
                return SiftText.withBytes(account) { namePtr, nameLen in
                    sift_set_account_setting(
                        UnsafeMutablePointer(app), namePtr, nameLen, keyPtr, keyLen,
                        valuePtr, valueLen) == Ok
                }
            }
        }
        // A refusal is redrawn rather than reported: the layer refuses a value the setting
        // cannot hold, and putting the old one back says so more clearly than an alert.
        if !ok { reload() }
    }
}
