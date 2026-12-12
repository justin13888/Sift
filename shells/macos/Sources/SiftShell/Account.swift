import Foundation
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
    let condition: SiftCondition
    /// Whether Sift may change this mailbox. An account is added watching and nothing else.
    let writesEnabled: Bool
    /// Intents recorded and held because writes are not authorized.
    let held: UInt32
    /// Every intent not yet settled with the provider, held or not — what removing the account
    /// would discard, and what FR-4's confirmation states first.
    let queued: UInt32

    init(_ raw: SiftAccount) {
        id = raw.id
        name = SiftText.string(raw.name)
        kind = SiftText.string(raw.kind)
        condition = raw.condition
        writesEnabled = raw.writes_enabled != 0
        held = raw.held
        queued = raw.queued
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

    static func == (a: Account, b: Account) -> Bool {
        a.name == b.name && a.writesEnabled == b.writesEnabled && a.held == b.held
            && a.condition == b.condition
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

    init(_ raw: SiftFolder) {
        id = raw.id
        name = SiftText.string(raw.name)
        role = SiftText.string(raw.role)
        watched = raw.watched != 0
    }

    /// Every folder of one account that the provider still enumerates, roles first.
    static func all(app: OpaquePointer?, account: SiftId) -> [Folder] {
        guard let app else { return [] }
        var rows = SiftRows_SiftFolder()
        guard sift_folders(UnsafeMutablePointer(app), account, &rows) == Ok, let ptr = rows.ptr
        else { return [] }
        return (0..<rows.len).map { Folder(ptr[$0]) }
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
