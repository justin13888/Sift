import Foundation

// The sidebar's decisions that do not need a window (#342): what is remembered as collapsed,
// what the filter keeps, where a step lands, and when a count refresh runs. They live here,
// apart from `SidebarViewController`, so the `SiftShellTests` bundle can compile this file
// alone and test them without AppKit, the core library, or a running application.
//
// Foundation only, and nothing here reads or writes anything outside itself: the controller
// hands in the rows, the stored list and the clock, and acts on what comes back.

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
}

/// The folder filter (#285) and the keyboard's steps through the rows (#196, FR-24).
enum SidebarModel {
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
