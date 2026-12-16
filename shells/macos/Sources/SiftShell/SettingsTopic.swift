import AppKit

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
        case "cache.budget-bytes", "cache.budget-days", "index.envelope-budget",
            "notify.quiet-mode", "notify.new-mail-in-inbox",
            "debug.message-view", "debug.runtime-panel":
            return .general
        case "sync.paused", "sync.watched-folders", "notify.per-folder-rules":
            return .accounts
        case "render.dark-transform", "read.mark-read-dwell-millis", "render.sender-dark-choices":
            return .reading
        case "blocking.standard-lists", "blocking.email-list", "render.sender-allowlist":
            return .privacy
        case "network.single-fetch-ceiling-bytes", "network.data-cap-bytes",
            "network.accounting-window-days":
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
        case "index.envelope-budget": return "Message summaries to keep"
        case "network.single-fetch-ceiling-bytes": return "Ask before downloading more than, in bytes"
        case "blocking.standard-lists": return "Use the standard blocking lists"
        case "blocking.email-list": return "Use the bundled mail blocking list"
        case "render.dark-transform": return "Adapt messages to dark mode"
        case "read.mark-read-dwell-millis": return "Mark as read after, in milliseconds (0 for never)"
        case "network.data-cap-bytes": return "Data limit, in bytes (0 for none)"
        case "network.accounting-window-days": return "Data limit period, in days"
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
}
