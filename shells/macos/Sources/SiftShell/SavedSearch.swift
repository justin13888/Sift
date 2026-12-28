import AppKit
import CSift

/// FR-44's saved search, as the sidebar draws it: a smart folder with its count.
///
/// Selecting one puts its query in the window's search field and runs it with its scope, which
/// is the search a person would have got by typing it (D-130). The count is the layer's, read
/// on the refresh that already redraws the folders' unread counts — never on a timer of its own.
struct SavedSearch {
    let id: Int64
    let name: String
    /// The query as the person wrote it.
    let query: String
    /// The account it is narrowed to, or zero for every account.
    let account: SiftId
    /// The folder of that account it is narrowed to, or zero for all of them.
    let folder: Int64
    /// How many messages it matches locally, at most L-43.
    let matches: Int
    /// Whether more match than `matches` says.
    let more: Bool
    /// Whether it has a count: it has none until it is first counted, or where it cannot be —
    /// its account or folder may be gone.
    let counted: Bool

    init(_ raw: SiftSavedSearch) {
        id = raw.id
        name = SiftText.string(raw.name)
        query = SiftText.string(raw.query)
        account = raw.account
        folder = raw.folder
        matches = Int(raw.matches)
        more = raw.more != 0
        counted = raw.uncounted == 0
    }

    /// Every saved search, in the person's order, each with its count as last read (D-152).
    static func all(app: OpaquePointer?) -> [SavedSearch] {
        guard let app else { return [] }
        var rows = SiftRows_SiftSavedSearch()
        guard sift_saved_searches(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr
        else { return [] }
        return (0..<rows.len).map { SavedSearch(ptr[$0]) }
    }

    /// What the row draws at its trailing edge: nothing for none or for no count, `99+` past
    /// L-43 so a floor is never read as the whole.
    var countText: String {
        guard counted, matches > 0 || more else { return "" }
        return more ? "\(matches.formatted())+" : matches.formatted()
    }

    /// The count as VoiceOver says it — words, never the `+`.
    var spokenCount: String {
        guard counted else { return "not counted" }
        if more { return "more than \(matches.formatted()) messages" }
        return matches == 1 ? "1 message" : "\(matches.formatted()) messages"
    }

    /// Keep a search under `name`, last in the order. Its identity, or `nil` where the layer
    /// refused it.
    static func save(
        app: OpaquePointer?, name: String, query: String, account: SiftId, folder: Int64
    ) -> Int64? {
        guard let app else { return nil }
        var id: Int64 = 0
        let status = SiftText.withBytes(name) { namePtr, nameLen in
            SiftText.withBytes(query) { queryPtr, queryLen in
                sift_save_search(
                    UnsafeMutablePointer(app), namePtr, nameLen, queryPtr, queryLen, account,
                    folder, &id)
            }
        }
        return status == Ok ? id : nil
    }

    /// Rename this search or change its query, keeping its scope and its place.
    func edit(app: OpaquePointer?, name: String, query: String) -> Bool {
        guard let app else { return false }
        let status = SiftText.withBytes(name) { namePtr, nameLen in
            SiftText.withBytes(query) { queryPtr, queryLen in
                sift_edit_saved_search(
                    UnsafeMutablePointer(app), id, namePtr, nameLen, queryPtr, queryLen, account,
                    folder)
            }
        }
        return status == Ok
    }

    /// Forget this search. Nothing in any mailbox changes.
    func remove(app: OpaquePointer?) -> Bool {
        guard let app else { return false }
        return sift_remove_saved_search(UnsafeMutablePointer(app), id) == Ok
    }

    /// Move this search to place `to` among the smart folders.
    func move(app: OpaquePointer?, to place: Int) -> Bool {
        guard let app, place >= 0 else { return false }
        return sift_move_saved_search(UnsafeMutablePointer(app), id, UInt32(place)) == Ok
    }
}
