import AppKit
import CSift

/// One account, copied out of the layer's borrowed record.
///
/// **The label is the handle.** Every account-taking entry point across the boundary names an
/// account by the label it was added under — sync, the queue, the write authorization — and
/// until the layer carried this list, nothing on this side knew what those labels were. The
/// runtime panel asked the user to type one, the sidebar showed a single hardcoded row, and an
/// account added through a sign-in could never be named again.
///
/// D-66 lends the strings for the duration of the call only, so this is the copy.
struct Account: Equatable {
    /// D-89's Sift-assigned identity. This is what a message-list observation anchors on;
    /// the zero identity is D-4's unified inbox rather than an account nobody has.
    let id: SiftId
    let name: String
    /// The reconnection route the container recorded. **Not something to branch on** — the
    /// provider model plans against declared capabilities, and this shell reads no meaning
    /// into it beyond telling the recorded corpus apart from a real mailbox.
    let kind: String
    let condition: AccountCondition
    /// Whether Sift may change this mailbox. An account is added watching and nothing else.
    let writesEnabled: Bool
    /// Intents recorded and held because writes are not authorized.
    let held: UInt32
    /// Every intent not yet settled with the provider, held or not — what removing the account
    /// would discard, and what FR-4's confirmation states first.
    let queued: UInt32
    /// Why the server is unreachable, where the condition says it is.
    let unreachable: UnreachableCause
    /// Why the server refused access, where the condition says it did.
    let refused: RefusedCause
    /// A sync or a flush has the account's server in conversation right now.
    let syncing: Bool
    /// The network path is down — the network's, so the same on every account (D-49).
    let networkOffline: Bool
    /// When the account last synced, or `nil` where it has not since launch.
    let lastSynced: Date?

    init(_ raw: SiftAccount) {
        id = raw.id
        name = SiftText.string(raw.name)
        kind = SiftText.string(raw.kind)
        condition = AccountCondition(crossing: raw.condition)
        writesEnabled = raw.writes_enabled != 0
        held = raw.held
        queued = raw.queued
        unreachable = UnreachableCause(crossing: raw.unreachable)
        refused = RefusedCause(crossing: raw.refused)
        syncing = raw.syncing != 0
        networkOffline = raw.network_offline != 0
        lastSynced = raw.last_synced > 0 ? Date(timeIntervalSince1970: TimeInterval(raw.last_synced)) : nil
    }

    /// Every account the container holds, in the order the layer returns them.
    static func all(app: OpaquePointer?) -> [Account] {
        guard let app else { return [] }
        var rows = SiftRows_SiftAccount()
        guard sift_accounts(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            return []
        }
        return (0..<rows.len).map { Account(ptr[$0]) }
    }

    /// D-110: Sift is only watching this mailbox and triage is waiting in its queue — the second
    /// of the two things D-49's *attention* stands for, and the layer's own test for it
    /// (`sift-app`'s `condition_of`). Nothing failed: the changes are held until writes are
    /// allowed, so it is said and remedied apart from a change the server would not take.
    var holdsTriageWhileWatching: Bool { !writesEnabled && queued > 0 }

    static func == (a: Account, b: Account) -> Bool {
        a.name == b.name && a.writesEnabled == b.writesEnabled && a.held == b.held
            && a.condition == b.condition && a.unreachable == b.unreachable
            && a.refused == b.refused
            && a.syncing == b.syncing && a.networkOffline == b.networkOffline
            && a.lastSynced == b.lastSynced
    }
}

/// What the sidebar says about one account at a glance (#250): a few words, a symbol and a
/// tint. **Never the tint alone** — the words carry it, the symbol repeats it, and VoiceOver
/// reads the words.
///
/// The condition comes first where it is something the person did or must do; offline, which is
/// the network's and every account's, comes before a server's own reachability; and a healthy
/// account says when it last synced.
struct AccountStatus: Equatable {
    let text: String
    let symbol: String
    let tint: NSColor

    static func of(_ account: Account, now: Date = Date()) -> AccountStatus {
        // What is said instead, under a condition it comes before.
        let offline: AccountStatus? =
            account.networkOffline
            ? AccountStatus(text: "Offline", symbol: "wifi.slash", tint: .secondaryLabelColor) : nil
        let syncing: AccountStatus? =
            account.syncing
            ? AccountStatus(
                text: "Syncing\u{2026}", symbol: "arrow.triangle.2.circlepath",
                tint: .secondaryLabelColor) : nil
        switch account.condition {
        case .needsAuthentication:
            return AccountStatus(
                text: "Needs sign-in", symbol: "person.crop.circle.badge.exclamationmark",
                tint: .systemRed)
        case .storageUnavailable:
            return AccountStatus(
                text: "Can\u{2019}t save changes", symbol: "externaldrive.badge.xmark",
                tint: .systemRed)
        case .pausedByUser:
            return AccountStatus(text: "Paused", symbol: "pause.circle", tint: .secondaryLabelColor)
        case .pausedByDataCap:
            return AccountStatus(
                text: "Paused \u{2014} data limit reached", symbol: "pause.circle",
                tint: .systemOrange)
        case .serverUnreachable:
            return offline ?? AccountStatus(
                text: "Server unreachable \u{2014} \(UnreachableWords.reason(account.unreachable))",
                symbol: "wifi.exclamationmark", tint: .systemOrange)
        case .accessRefused:
            return offline ?? AccountStatus(
                text: "The server refused access \u{2014} \(refusedReason(account.refused))",
                symbol: "lock.trianglebadge.exclamationmark", tint: .systemOrange)
        case .recovering:
            return offline ?? syncing ?? AccountStatus(
                text: "Catching up\u{2026}", symbol: "arrow.triangle.2.circlepath",
                tint: .secondaryLabelColor)
        case .degraded:
            return offline ?? syncing ?? AccountStatus(
                text: "Working, with less than usual", symbol: "exclamationmark.triangle",
                tint: .systemOrange)
        case .attention where account.holdsTriageWhileWatching:
            // #283: never *needs attention* without what needs it — and here nothing failed.
            return offline ?? syncing ?? AccountStatus(
                text: "Needs attention \u{2014} changes held while Sift is only watching",
                symbol: "exclamationmark.circle", tint: .systemOrange)
        case .attention:
            return offline ?? syncing ?? AccountStatus(
                text: "Needs attention \u{2014} a change couldn\u{2019}t be applied",
                symbol: "exclamationmark.circle", tint: .systemOrange)
        case .healthy:
            return offline ?? syncing ?? AccountStatus(
                text: syncedText(account.lastSynced, now: now), symbol: "checkmark.circle",
                tint: .secondaryLabelColor)
        }
    }

    /// D-56: the layer says why the server refused; the words are this shell's.
    static func refusedReason(_ reason: RefusedCause) -> String {
        switch reason {
        case .serviceDisabled:
            return "the provider\u{2019}s API is turned off for this app."
        case .none, .other:
            return "it won\u{2019}t let this app read the mailbox."
        }
    }

    /// *Synced N min ago*, by the minute — the layer restates the account once a minute at
    /// most, so finer would be a promise the sidebar does not keep.
    static func syncedText(_ last: Date?, now: Date) -> String {
        guard let last else { return "Online \u{2014} not synced yet" }
        let minutes = Int(now.timeIntervalSince(last) / 60)
        switch minutes {
        case ..<1: return "Online \u{2014} synced just now"
        case 1: return "Online \u{2014} synced 1 min ago"
        case 2..<60: return "Online \u{2014} synced \(minutes) min ago"
        default:
            let formatter = DateFormatter()
            formatter.dateStyle = .none
            formatter.timeStyle = .short
            return "Online \u{2014} synced at \(formatter.string(from: last))"
        }
    }
}

/// #283: the colour of an account's sidebar dot — five standings, never the only way it is said.
/// The status line beside it carries the words, and the dot's own accessibility label is them.
///
/// Which condition is which follows the status line's tint, so the dot and the words never
/// disagree: *error* is what stops the account until the person acts (needs authentication,
/// storage unavailable); *warning* is a fault or a stop the person is told to look at (paused
/// by the data cap, server unreachable, access refused, degraded, attention); *paused* is a
/// stop nothing is wrong with — the person's own pause, and offline, which is the network's and
/// every account's rather than this one's fault (D-49); *syncing* is progress (a sync running,
/// recovering); *healthy* is the rest.
enum AccountStanding: Equatable {
    case healthy, syncing, warning, error, paused

    var colour: NSColor {
        switch self {
        case .healthy: return .systemGreen
        case .syncing: return .systemBlue
        case .warning: return .systemOrange
        case .error: return .systemRed
        case .paused: return .systemGray
        }
    }
}

/// #283: the one thing the account's popover offers to do about where it stands.
///
/// Each is a path the shell already has, so none needs a new entry point: *Try Again* and *Sync
/// Now* ask for a sync (`sift_sync_account`), *Sign In Again* is FR-2's prompt, *Resume
/// Syncing* clears this account's pause, *Open Settings* is `app.open-settings`, *Show Queued
/// Changes* is `app.open-runtime-panel` — FR-34's surface, where the queue is listed and D-110
/// puts the control that lets Sift change the mailbox — and *Show Log* reveals NFR-55's
/// diagnostic log.
enum AccountRemedy: Equatable {
    case tryAgain, syncNow, signInAgain, resume, openSettings, showQueue, showLog

    var title: String {
        switch self {
        case .tryAgain: return "Try Again"
        case .syncNow: return "Sync Now"
        case .signInAgain: return "Sign In Again\u{2026}"
        case .resume: return "Resume Syncing"
        case .openSettings: return "Open Settings\u{2026}"
        case .showQueue: return "Show Queued Changes\u{2026}"
        case .showLog: return "Show Log"
        }
    }
}

/// #283: what the account's popover says — a headline, the cause in plain words, and one remedy.
///
/// **Every D-49 condition has its own cause and remedy**, and offline, which is the network's
/// rather than a condition, has one too. The precedence is `AccountStatus.of`'s, so the popover
/// never explains something other than what the status line beside the dot says.
struct AccountDiagnosis: Equatable {
    let standing: AccountStanding
    let headline: String
    let cause: String
    let remedy: AccountRemedy

    static func of(_ account: Account) -> AccountDiagnosis {
        // What is said instead, under a condition it comes before.
        let offline: AccountDiagnosis? =
            account.networkOffline
            ? AccountDiagnosis(
                standing: .paused, headline: "Offline",
                cause: "This Mac has no network connection, so no account can sync. Sift picks "
                    + "up again on its own when the connection returns.",
                remedy: .showLog) : nil
        let syncing: AccountDiagnosis? =
            account.syncing
            ? AccountDiagnosis(
                standing: .syncing, headline: "Syncing",
                cause: "Sift is talking to this account\u{2019}s server now.", remedy: .showLog) : nil
        switch account.condition {
        case .needsAuthentication:
            return AccountDiagnosis(
                standing: .error, headline: "Sift needs you to sign in again",
                cause: "The server no longer accepts Sift\u{2019}s sign-in for this account: it "
                    + "expired or was revoked, the password changed, a permission Sift needs to "
                    + "read mail was left unticked, or the saved sign-in is missing from your "
                    + "keychain. Everything already downloaded is kept.",
                remedy: .signInAgain)
        case .storageUnavailable:
            return AccountDiagnosis(
                standing: .error, headline: "Sift can\u{2019}t save changes",
                cause: "Sift can\u{2019}t read or write this account\u{2019}s data: the disk may "
                    + "be full, or your keychain is locked or refused Sift. It has stopped "
                    + "accepting changes rather than show you ones it can\u{2019}t save. Free some "
                    + "space or unlock your keychain, then try again.",
                remedy: .tryAgain)
        case .pausedByUser:
            return AccountDiagnosis(
                standing: .paused, headline: "Syncing is paused",
                cause: "You paused syncing. Nothing is fetched or sent until you resume it, and "
                    + "it won\u{2019}t resume on its own.",
                remedy: .resume)
        case .pausedByDataCap:
            return AccountDiagnosis(
                standing: .warning, headline: "Paused \u{2014} data limit reached",
                cause: "Sift has used the data limit you set for this period. Syncing resumes "
                    + "on its own when the period rolls over, or when you raise the limit in "
                    + "Settings.",
                remedy: .openSettings)
        case .serverUnreachable:
            let cause = account.unreachable
            return offline ?? AccountDiagnosis(
                standing: .warning, headline: UnreachableWords.headline(cause),
                cause: UnreachableWords.explanation(cause), remedy: .tryAgain)
        case .accessRefused:
            return offline ?? AccountDiagnosis(
                standing: .warning, headline: "The server refused access",
                cause: "The server answered, but refused Sift: "
                    + AccountStatus.refusedReason(account.refused)
                    + " Nothing in Sift can change that. Turn the API on for the application "
                    + "Sift signs in as, or ask whoever manages the account, then try again.",
                remedy: .tryAgain)
        case .recovering:
            return offline ?? syncing ?? AccountDiagnosis(
                standing: .syncing, headline: "Catching up",
                cause: "Sift is downloading this account\u{2019}s mail for the first time, or "
                    + "rebuilding what it knows after the server reset its record of changes. "
                    + "Nothing is needed from you.",
                remedy: .showLog)
        case .degraded:
            return offline ?? syncing ?? AccountDiagnosis(
                standing: .warning, headline: "Working, with less than usual",
                cause: "The server stopped offering something Sift relies on or can\u{2019}t "
                    + "resynchronise efficiently, or this build of Sift can\u{2019}t reach the "
                    + "account at all. Some mail may arrive late. The log says which.",
                remedy: .showLog)
        case .attention where account.holdsTriageWhileWatching:
            return offline ?? syncing ?? AccountDiagnosis(
                standing: .warning, headline: "Changes are waiting",
                cause: "Sift is only watching this mailbox, so the changes you make here are "
                    + "kept in its queue and none is sent to the server. Look over what is "
                    + "waiting, then allow Sift to change this mailbox to send them.",
                remedy: .showQueue)
        case .attention:
            return offline ?? syncing ?? AccountDiagnosis(
                standing: .warning, headline: "Needs attention",
                cause: "Sift has stopped trying to send a change you made, because it was never "
                    + "confirmed in time or this account can\u{2019}t accept it. It is held, not "
                    + "lost. The queue says which change.",
                remedy: .showQueue)
        case .healthy:
            return offline ?? syncing ?? AccountDiagnosis(
                standing: .healthy, headline: "Working normally",
                cause: "This account is syncing as it should.", remedy: .syncNow)
        }
    }

    /// When the account last synced, for the popover: by the minute, like the status line.
    static func lastSyncedText(_ last: Date?, now: Date = Date()) -> String {
        guard let last else { return "Not synced since Sift started" }
        let minutes = Int(now.timeIntervalSince(last) / 60)
        switch minutes {
        case ..<1: return "Last synced just now"
        case 1: return "Last synced 1 min ago"
        case 2..<60: return "Last synced \(minutes) min ago"
        default:
            let formatter = DateFormatter()
            formatter.dateStyle = .short
            formatter.timeStyle = .short
            formatter.doesRelativeDateFormatting = true
            return "Last synced \(formatter.string(from: last))"
        }
    }
}

/// One tag a tag sheet offers, copied out of the layer's borrowed record (#312).
///
/// Two strings, because they do different jobs: `name` is drawn, and is isolated under NFR-54
/// like every name a sender or another client chose; `value` is what the gesture is handed,
/// and is never drawn.
struct Tag: Equatable {
    let name: String
    let value: String

    init(_ raw: SiftTag) {
        name = SiftText.string(raw.name)
        value = SiftText.string(raw.value)
    }

    /// Every tag a message in the selection carries, through the overlay — what *Remove Tag…*
    /// offers.
    static func inSelection(app: OpaquePointer?) -> [Tag] {
        guard let app else { return [] }
        var rows = SiftRows_SiftTag()
        guard sift_selection_tags(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr
        else { return [] }
        return (0..<rows.len).map { Tag(ptr[$0]) }
    }

    /// Every tag one account's messages carry — what *Add Tag…* offers before a new name.
    static func all(app: OpaquePointer?, account: SiftId) -> [Tag] {
        guard let app else { return [] }
        var rows = SiftRows_SiftTag()
        guard sift_account_tags(UnsafeMutablePointer(app), account, &rows) == Ok,
            let ptr = rows.ptr
        else { return [] }
        return (0..<rows.len).map { Tag(ptr[$0]) }
    }
}

/// One row of an account's tag tree, copied out of the layer's borrowed record (#341).
///
/// The layer nests the tags by the separator the account declares, so this side splits no
/// name: `name` is the row's own part, drawn, and `value` is the whole tag, never drawn, which
/// is what the tag's list observes.
struct TagNode: Equatable {
    let name: String
    let value: String
    /// How deep it sits: zero at the top. Its parent is the nearest row before it one level up.
    let depth: Int
    /// Whether a message carries it. A row that is not carried is drawn for the tree's shape.
    let carried: Bool

    init(_ raw: SiftTagNode) {
        name = SiftText.string(raw.name)
        value = SiftText.string(raw.value)
        depth = Int(raw.depth)
        carried = raw.carried != 0
    }

    /// One account's tags as a tree walked depth first, siblings by name, as last read — or
    /// `nil` where they have not been read yet, which is never the same as having none (D-152).
    static func listed(app: OpaquePointer?, account: SiftId) -> [TagNode]? {
        guard let app else { return nil }
        var rows = SiftRows_SiftTagNode()
        guard sift_account_tag_tree(UnsafeMutablePointer(app), account, &rows) == Ok
        else { return nil }
        guard let ptr = rows.ptr else { return [] }
        return (0..<rows.len).map { TagNode(ptr[$0]) }
    }
}

/// One folder of one account, copied out of the layer's borrowed record (#196).
///
/// The identity is D-83's local one, so it means something only beside the account it was
/// listed for: it is what *Move to Folder…* hands the layer as its parameter, and what a list
/// observation and a search take as their folder scope.
struct Folder: Equatable {
    let id: Int64
    let name: String
    /// FR-5's role (`Inbox`, `Archive`, `Sent`, `Trash`, `Spam`, `Drafts`), or empty. The icon
    /// is chosen by this and never by the name, which is the provider's and may be any language.
    let role: String
    /// Whether Sift holds this folder's mail. Only these are drawn in the sidebar; any folder
    /// may be a destination.
    let watched: Bool
    /// The folder it is nested beneath, always listed before it, or zero at the top (#285).
    let parent: Int64
    /// How deep it sits in the tree: zero at the top.
    let depth: Int
    /// Whether the provider declares it one of its own standard folders.
    let system: Bool
    /// How many of the messages Sift holds in it are unread.
    let unread: Int

    init(_ raw: SiftFolder) {
        id = raw.id
        name = SiftText.string(raw.name)
        role = SiftText.string(raw.role)
        watched = raw.watched != 0
        parent = raw.parent
        depth = Int(raw.depth)
        system = raw.system != 0
        unread = Int(raw.unread)
    }

    /// Every folder of one account that the provider still enumerates, as a tree walked depth
    /// first: standard folders first at each level, then the user's by name. As last read — or
    /// `nil` where they have not been read yet, which is never the same as having none (D-152).
    static func listed(app: OpaquePointer?, account: SiftId) -> [Folder]? {
        guard let app else { return nil }
        var rows = SiftRows_SiftFolder()
        guard sift_folders(UnsafeMutablePointer(app), account, &rows) == Ok else { return nil }
        guard let ptr = rows.ptr else { return [] }
        return (0..<rows.len).map { Folder(ptr[$0]) }
    }

    /// Whether two listings draw the same tree, whatever is unread in it.
    static func sameTree(_ one: [Folder], _ other: [Folder]) -> Bool {
        one.elementsEqual(other) {
            $0.id == $1.id && $0.name == $1.name && $0.role == $1.role
                && $0.watched == $1.watched && $0.parent == $1.parent
        }
    }

    /// The sidebar's symbol for a folder, by its role.
    var symbol: String {
        switch role {
        case "Inbox": return "tray"
        case "Archive": return "archivebox"
        case "Sent": return "paperplane"
        case "Trash": return "trash"
        case "Spam": return "xmark.bin"
        case "Drafts": return "doc"
        default: return "folder"
        }
    }
}

/// What the sidebar lists and counts, read again when a shell asks (D-152): the calls that list
/// it answer with what was last read, and this is how that is brought up to date.
enum SidebarRead {
    /// Every account's folders with their unread counts, and its tags.
    case mailboxes
    /// How many messages each smart folder matches. Asked for on its own, because one can pass
    /// over a whole mailbox and the folders must not wait for it.
    case savedSearches

    /// Read it again, and run `answered` on the main loop once it has been.
    ///
    /// Run whether or not everything could be read: what could not keeps the value it had.
    func ask(app: OpaquePointer?, answered: @escaping () -> Void) {
        guard let app else { return }
        let context = Unmanaged.passRetained(Answer(answered)).toOpaque()
        let answer: SiftAnswerCallback = { context, _, _, _ in
            guard let context else { return }
            // **Receive, record, return** — D-48. What it brings is drawn next turn.
            let answer = Unmanaged<Answer>.fromOpaque(context).takeRetainedValue()
            DispatchQueue.main.async { answer.run() }
        }
        var ticket: UInt64 = 0
        let asked =
            switch self {
            case .mailboxes:
                sift_request_counts(UnsafeMutablePointer(app), answer, context, &ticket)
            case .savedSearches:
                sift_request_saved_search_counts(
                    UnsafeMutablePointer(app), answer, context, &ticket)
            }
        // Refused only where the layer is shutting down, and then never answered.
        if asked != Ok { Unmanaged<Answer>.fromOpaque(context).release() }
    }

    private final class Answer {
        let run: () -> Void
        init(_ run: @escaping () -> Void) { self.run = run }
    }
}
