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

    /// How far a gesture over a long selection has got (D-156). While it is still being checked
    /// nothing has been changed, so only how many it is over is said.
    static func progress(_ intent: String, undoing: Bool, done: UInt32, of total: UInt32)
        -> String
    {
        let doing = undoing ? "Undoing" : doing(intent)
        let whole = total == 1 ? "1 message" : "\(counted(total)) messages"
        guard done > 0 else { return "\(doing) \(whole)…" }
        return "\(doing) \(counted(done)) of \(counted(total))"
    }

    /// That a long gesture is done, where no undo appears to say so.
    static func ended(enqueued: UInt32, undoing: Bool) -> String {
        let what = enqueued == 1 ? "1 message" : "\(counted(enqueued)) messages"
        return undoing ? "Undid the change to \(what)." : "Changed \(what)."
    }

    /// The intent as something under way. Junk is worded as neither a report nor a move: which
    /// it is depends on accounts the gesture has not finished reading (D-40).
    private static func doing(_ intent: String) -> String {
        switch intent {
        case "archive": return "Archiving"
        case "delete-to-trash": return "Moving to Trash:"
        case "permanently-delete": return "Deleting"
        case "move-to": return "Moving"
        case "mark-read": return "Marking as read:"
        case "mark-unread": return "Marking as unread:"
        case "flag": return "Flagging"
        case "unflag": return "Unflagging"
        default: return "Changing"
        }
    }

    static func counted(_ count: UInt32) -> String {
        NumberFormatter.localizedString(from: NSNumber(value: count), number: .decimal)
    }
}
