import Foundation

// Foundation only (#344), so the `SiftShellTests` bundle compiles this file alone and tests the
// tab mapping, the grouping inside a tab and the words each control carries, with no window,
// no core library and no running application. `SettingsWindow` hands in the rows and the
// accounts and builds the controls from what comes back.

/// D-101's tabs, in the order the settings window shows them.
///
/// **Which tab a setting sits in is the specification's, not this file's.** D-101's tables carry
/// a *Tab* column, and the GTK shell reads the same column, so a setting is found in the same
/// place in both. The layer does not carry it: it is presentation, and like the words below it
/// is the shell's to supply from the key (D-56).
enum SettingsTopic: Int, CaseIterable {
    case general, accounts, reading, privacy, network

    var title: String {
        switch self {
        case .general: return "General"
        case .accounts: return "Accounts"
        case .reading: return "Reading"
        case .privacy: return "Privacy"
        case .network: return "Network"
        }
    }

    /// The toolbar icon. Decorative: the tab's title is beside it and is what VoiceOver reads.
    var symbol: String {
        switch self {
        case .general: return "gearshape"
        case .accounts: return "at"
        case .reading: return "envelope.open"
        case .privacy: return "hand.raised"
        case .network: return "network"
        }
    }

    /// D-101's *Tab* column.
    ///
    /// A key the column does not assign is a defect in the table, and until it is fixed the
    /// setting is shown under General — a setting nobody can find is worse than one in the
    /// wrong tab.
    static func of(_ key: String) -> SettingsTopic {
        switch key {
        case "cache.budget-bytes", "cache.budget-days", "index.envelope-budget-bytes",
            "notify.quiet-mode", "notify.new-mail-in-inbox",
            "debug.message-view", "debug.runtime-panel":
            return .general
        case "sync.paused", "sync.watched-folders", "notify.per-folder-rules":
            return .accounts
        case "render.dark-transform", "read.mark-read-dwell-millis", "render.sender-dark-choices":
            return .reading
        case "blocking.standard-lists", "blocking.email-list", "privacy.image-delay",
            "render.sender-allowlist":
            return .privacy
        case "network.single-fetch-ceiling-bytes", "network.data-cap-bytes",
            "network.accounting-window-days", "network.image-proxy":
            return .network
        default:
            return .general
        }
    }

    /// D-56: the layer returns identified keys and **this shell supplies every word**.
    ///
    /// Each says what the setting does, with its unit where it takes a number. No requirement
    /// identifier and no key is shown: those are the specification's, and the window is not.
    static func words(_ key: String) -> String {
        switch key {
        case "cache.budget-bytes": return "Disk space for downloaded mail, in bytes"
        case "cache.budget-days": return "Keep downloaded mail for, in days"
        case "index.envelope-budget-bytes": return "Disk space for message summaries and search, in bytes"
        case "network.single-fetch-ceiling-bytes": return "Ask before downloading more than, in bytes"
        case "blocking.standard-lists": return "Use the standard blocking lists"
        case "blocking.email-list": return "Use the bundled mail blocking list"
        case "privacy.image-delay":
            return "Wait a random time, up to 30 seconds, before loading a message\u{2019}s images"
        case "render.dark-transform": return "Adapt messages to dark mode"
        case "read.mark-read-dwell-millis": return "Mark as read after, in milliseconds (0 for never)"
        case "network.data-cap-bytes": return "Data limit, in bytes (0 for none)"
        case "network.accounting-window-days": return "Data limit period, in days"
        case "network.image-proxy": return "Load images through"
        case "notify.quiet-mode": return "Quiet mode — post no notifications"
        case "notify.new-mail-in-inbox": return "Notify about new mail in the inbox"
        case "debug.message-view": return "Show the message details window"
        case "debug.runtime-panel": return "Show the runtime window"
        case "sync.watched-folders": return "Folders to keep up to date"
        case "notify.per-folder-rules": return "Notification rules, by folder"
        case "sync.paused": return "Pause syncing"
        case "render.sender-allowlist": return "Senders whose images you chose to load"
        case "render.sender-dark-choices": return "Senders whose own styling you chose to keep"
        default: return key
        }
    }

    /// This tab's rows, split by D-101's scope: the installation's, and those each account
    /// holds. Rows assigned to another tab are in neither.
    func partition<Row>(
        _ rows: [Row], key: (Row) -> String, accountScoped: (Row) -> Bool
    ) -> (installation: [Row], perAccount: [Row]) {
        let mine = rows.filter { SettingsTopic.of(key($0)) == self }
        return (mine.filter { !accountScoped($0) }, mine.filter(accountScoped))
    }

    /// The groups a General, Reading or Privacy tab shows, in order: the installation's
    /// settings first, if it has any, then **one group per account** holding every
    /// account-scoped setting, in the accounts' order.
    ///
    /// One group per account rather than one for the idea of an account, because these go
    /// with the account when it is removed: a single "Each account" list would show one
    /// account's values under a heading claiming to speak for all of them. No accounts, or no
    /// account-scoped setting in this tab, means no account groups.
    ///
    /// Accounts and Network are drawn by their own code: Accounts always shows one group per
    /// account, with its removal; Network shows the installation's rows under the network it
    /// is on.
    func groups<Row, Owner>(
        _ rows: [Row], accounts: [Owner], key: (Row) -> String, accountScoped: (Row) -> Bool
    ) -> [SettingsGroup<Row, Owner>] {
        let (installation, perAccount) = partition(rows, key: key, accountScoped: accountScoped)
        var out: [SettingsGroup<Row, Owner>] = []
        if !installation.isEmpty { out.append(SettingsGroup(owner: nil, rows: installation)) }
        if !perAccount.isEmpty {
            out += accounts.map { SettingsGroup(owner: $0, rows: perAccount) }
        }
        return out
    }
}

/// One group of rows in a tab: the installation's when `owner` is `nil`, otherwise that
/// account's, headed by its name.
struct SettingsGroup<Row, Owner> {
    let owner: Owner?
    let rows: [Row]
}

/// The control one setting is shown as, and the words it carries for VoiceOver.
///
/// D-101: every control carries its label for a screen reader. A checkbox's title is its name;
/// a field or a record sits beside a label that is a separate view, so it is named too.
enum SettingsControl: Equatable {
    /// A per-sender list, which is security state: shown as a count, not edited here.
    case record(text: String, label: String)
    case toggle(title: String, on: Bool)
    case field(value: String, label: String)

    static func of(key: String, value: String, flag: Bool, securityState: Bool) -> SettingsControl {
        let words = SettingsTopic.words(key)
        if securityState {
            let count = value.isEmpty ? 0 : value.split(separator: ",").count
            let text = count == 0 ? "Nothing recorded" : "\(count) recorded"
            return .record(text: text, label: "\(words): \(text)")
        }
        if flag { return .toggle(title: words, on: value == "true") }
        return .field(value: value, label: words)
    }

    /// What VoiceOver reads for the control.
    var accessibilityLabel: String {
        switch self {
        case .record(_, let label), .field(_, let label): return label
        case .toggle(let title, _): return title
        }
    }
}
