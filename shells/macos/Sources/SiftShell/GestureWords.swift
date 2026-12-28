import Foundation

/// What is said about a gesture over a selection, apart from the views that draw it so it can be
/// tested with no core and no window.
enum GestureWords {
    /// That part of a selection was left as it was (#469); empty where none of it was.
    ///
    /// The shell is told how many and not why — a full disk, a journal that refused, an account
    /// without the chosen folder — so this holds for each of them.
    static func partly(skipped: UInt32, of total: UInt32, undoing: Bool) -> String {
        guard skipped > 0 else { return "" }
        let what = "\(counted(skipped)) of \(counted(total)) \(total == 1 ? "message" : "messages")"
        let verb = skipped == 1 ? "was" : "were"
        return undoing
            ? "The change to \(what) \(verb) not undone."
            : "\(what) \(verb) not changed."
    }

    static func counted(_ count: UInt32) -> String {
        NumberFormatter.localizedString(from: NSNumber(value: count), number: .decimal)
    }
}
