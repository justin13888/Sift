import CryptoKit
import Foundation

// The sidebar's decisions that do not need a window (#342): what is remembered as collapsed,
// what the filter keeps, where a step lands, when a count refresh runs, and how an account's
// tags nest (#341). They live here, apart from `SidebarViewController`, so the `SiftShellTests`
// bundle can compile this file alone and test them without AppKit, the core library, or a
// running application.
//
// Foundation and CryptoKit only, and nothing here reads or writes anything outside itself: the
// controller hands in the rows, the stored list and the clock, and acts on what comes back.

/// What a person collapsed in the sidebar, by row key, and the rule for when it changes (#285).
///
/// Remembered across launches through the `save` it is given. Only what a person does is
/// remembered: an expansion the sidebar makes itself while restoring a reload, or one it makes
/// to open every match while a filter is typed, is not a choice and must not overwrite one.
struct SidebarCollapse {
    private(set) var keys: Set<String>
    private let save: ([String]) -> Void

    /// `stored` is the list `save` last wrote, or `nil` on the first launch.
    init(stored: [String]?, save: @escaping ([String]) -> Void) {
        keys = Set(stored ?? [])
        self.save = save
    }

    /// Record that the row `key` was collapsed or opened, unless the sidebar did it itself
    /// (`restoring`) or a filter is showing (`filtering`). Saves the whole set, sorted so the
    /// stored list does not churn between two launches holding the same rows.
    mutating func record(_ key: String, collapsed: Bool, restoring: Bool, filtering: Bool) {
        guard !restoring, !filtering else { return }
        if collapsed { keys.insert(key) } else { keys.remove(key) }
        save(keys.sorted())
    }

    /// Whether the row `key` is drawn open. While filtering, every row kept is open, because a
    /// match inside a collapsed row is one nobody can see; what a person collapsed is left as it
    /// was for when the filter is cleared.
    func isOpen(_ key: String, filtering: Bool) -> Bool {
        filtering || !keys.contains(key)
    }

    /// A tag row's key (#341). A tag's name is mail-derived, which D-22 keeps in the account's
    /// encrypted store, and the remembered list is a plaintext preference that outlives an
    /// account's removal (FR-4): so the key is a digest of the name salted by the account
    /// (`account`, the account row's own key), never the name.
    static func tagKey(_ tag: String, account: String) -> String {
        let digest = SHA256.hash(data: Data("\(account)\u{0}\(tag)".utf8))
        return "\(account)/tag#" + digest.prefix(12).map { String(format: "%02x", $0) }.joined()
    }

    /// Whether `key` is a tag row's: the digest form, or the name an earlier build wrote.
    static func isTagKey(_ key: String) -> Bool {
        key.contains("/tag#") || key.contains("/tag/")
    }

    /// Forget every remembered tag row not in `live`, the tag keys of every row now listed: a
    /// removed account's, a deleted tag's, and any an earlier build wrote by name. Saves only
    /// where something was forgotten.
    ///
    /// `live` is `nil` where some account's tags have not been read yet (D-152). That is no
    /// listing of what there is, so nothing is forgotten by it.
    mutating func forgetTags(except live: Set<String>?) {
        guard let live else { return }
        let stale = keys.filter { Self.isTagKey($0) && !live.contains($0) }
        guard !stale.isEmpty else { return }
        keys.subtract(stale)
        save(keys.sorted())
    }
}

/// An account's tags as the sidebar nests them (#341).
enum SidebarTags {
    /// Hang each of `rows` beneath `root`, as the layer lists them: depth first, so a row's
    /// parent is the nearest row before it one level up. A row deeper than that (which the
    /// layer never lists) hangs beneath the deepest row there is rather than being dropped.
    static func nest<Row>(_ rows: [(depth: Int, row: Row)], under root: Row, adopt: (Row, Row) -> Void) {
        var path = [root]
        for (depth, row) in rows {
            path.removeLast(max(0, path.count - 1 - max(0, depth)))
            if let parent = path.last { adopt(parent, row) }
            path.append(row)
        }
    }

    /// Whether the tags drawn differ in shape from the tags listed: a tag added or taken away,
    /// moved, or become carried or no longer carried. Either side is the depth-first walk;
    /// `drawn` pairs each tag row's value with whether it is drawn only for the tree's shape.
    static func changed(
        listed: [(value: String, carried: Bool)], drawn: [(value: String, structural: Bool)]
    ) -> Bool {
        !listed.elementsEqual(drawn) { $0.value == $1.value && $0.carried != $1.structural }
    }

    /// `nodes` and everything beneath them, each before its children.
    static func walk<Row>(_ nodes: [Row], children: (Row) -> [Row]) -> [Row] {
        nodes.flatMap { [$0] + walk(children($0), children: children) }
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

/// What an account's rows are drawn from while the layer is still reading them (D-152).
struct SidebarListing<Row> {
    let rows: [Row]
    /// Whether these are what the layer listed, rather than what was drawn before.
    let read: Bool

    /// `listed` where the layer has read them, an empty listing included; otherwise what the
    /// account was `drawn` with, which for one never drawn is nothing.
    init(listed: [Row]?, drawn: [Row]?) {
        rows = listed ?? drawn ?? []
        read = listed != nil
    }
}

/// Another mailbox's rows, left on screen while the one just chosen is read (D-152, #249).
enum StaleRows {
    /// How long they may stand.
    static let stand: TimeInterval = 0.2

    /// Whether they go, that long after the list `asked` for was asked for: only where it is
    /// still the one `showing` and nothing of it has arrived. Any later list has a wait of its
    /// own, and one that has arrived, empty or not, is not another mailbox's.
    static func go<List: Equatable>(awaiting: Bool, asked: List, showing: List) -> Bool {
        awaiting && asked == showing
    }
}

/// The folder filter (#285) and the keyboard's steps through the rows (#196, FR-24).
enum SidebarModel {
    /// Whether a redraw that selects a row again tells the window it was chosen: not where it
    /// `stays` on the row the window was last told of, or a count that arrived would start the
    /// list again, or end the search on screen. The first redraw of a launch always tells it.
    static func tells(told: Bool, stays: Bool) -> Bool {
        !(told && stays)
    }

    /// Whether a row titled `title` matches the filter `query`: anywhere in the title, ignoring
    /// case, as the platform's own search fields match.
    static func matches(_ title: String, _ query: String) -> Bool {
        title.localizedCaseInsensitiveContains(query)
    }

    /// `node` with only the descendants `query` keeps, or `nil` where none match. A row whose
    /// own title matches keeps everything beneath it, so a matching folder still opens onto its
    /// children. A row that is not `matchable` (the unified inbox, which is a place rather than
    /// a name) is kept only for a match beneath it. `rebuilt` makes the copy the filter draws in
    /// place of a row whose children it narrowed — never the row itself, which stays whole for
    /// when the filter is cleared.
    static func pruned<Row>(
        _ node: Row, to query: String, title: (Row) -> String, matchable: (Row) -> Bool,
        children: (Row) -> [Row], rebuilt: (Row, [Row]) -> Row
    ) -> Row? {
        if matchable(node), matches(title(node), query) { return node }
        let kept = children(node).compactMap {
            pruned($0, to: query, title: title, matchable: matchable, children: children, rebuilt: rebuilt)
        }
        return kept.isEmpty ? nil : rebuilt(node, kept)
    }

    /// The account row a step by `delta` lands on — `navigate.next-account` and its reverse.
    ///
    /// `accounts` are the drawn rows that are accounts, the unified inbox first, in order;
    /// `selected` is the selected row, or negative for none, which counts as the unified inbox.
    /// From a folder row, "here" is the account it is drawn under. Wraps at both ends. `nil`
    /// where there is nowhere else to go.
    static func accountStep(accounts: [Int], selected: Int, delta: Int) -> Int? {
        guard accounts.count > 1 else { return nil }
        let current = selected < 0 ? 0 : selected
        let owner = accounts.last { $0 <= current } ?? 0
        let position = accounts.firstIndex(of: owner) ?? 0
        return accounts[wrapped(position + delta, count: accounts.count)]
    }

    /// The row a folder step by `delta` lands on — `navigate.next-folder` and its reverse.
    ///
    /// `stops` are the drawn rows that can be selected, in order: a folder drawn only for the
    /// tree's shape is not one, and neither is a row inside a collapsed one, since neither is
    /// drawn as somewhere to go. `selected` is the selected row, which may be none of them (none
    /// selected, or the filter hid it): a step forward then lands on the first stop after it,
    /// and a step back on the last stop before it. Wraps at both ends. `nil` where there is
    /// nowhere else to go.
    static func folderStep(stops: [Int], selected: Int, delta: Int) -> Int? {
        guard stops.count > 1 else { return nil }
        let position =
            stops.firstIndex(of: selected)
            ?? (delta > 0
                ? (stops.lastIndex { $0 < selected } ?? -1)
                : (stops.firstIndex { $0 > selected } ?? stops.count))
        return stops[wrapped(position + delta, count: stops.count)]
    }

    /// `index` folded into `0..<count`, for a step of any size in either direction.
    private static func wrapped(_ index: Int, count: Int) -> Int {
        ((index % count) + count) % count
    }
}

/// Runs work at most once per `delay`, however often it is asked for (#285, D-130).
///
/// The message list redelivers on every change it shows, and a count needs redrawing once a
/// second at most. A request while one is pending is dropped rather than queued: the pending
/// one reads the counts when it runs, so it already covers whatever the later request was for.
final class Coalescer {
    typealias Schedule = (TimeInterval, @escaping () -> Void) -> Void

    private let delay: TimeInterval
    private let schedule: Schedule
    private(set) var pending = false

    /// `schedule` runs a closure after a delay; the main queue's, unless a test supplies its own.
    init(delay: TimeInterval, schedule: @escaping Schedule = Coalescer.onMain) {
        self.delay = delay
        self.schedule = schedule
    }

    func request(_ work: @escaping () -> Void) {
        guard !pending else { return }
        pending = true
        schedule(delay) { [weak self] in
            self?.pending = false
            work()
        }
    }

    static func onMain(after delay: TimeInterval, _ work: @escaping () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }
}
