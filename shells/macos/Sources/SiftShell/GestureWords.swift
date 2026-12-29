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

    /// Whether a gesture that was made did none of what it was to do. One that enqueued nothing
    /// and skipped nothing did not fail: every message was already so (#476), or it changes no
    /// mail.
    static func failed(enqueued: UInt32, skipped: UInt32) -> Bool {
        enqueued == 0 && skipped > 0
    }

    /// That a long gesture is done, where no undo appears to say so. It said that it began, so
    /// one that found every message already so says that it ended too.
    static func ended(enqueued: UInt32, undoing: Bool) -> String {
        guard enqueued > 0 else { return "No messages needed changing." }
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

    /// What the undo bar shows (#469): nothing, how far a long gesture has got, or the undo.
    enum Bar: Equatable {
        case hidden
        /// Nothing to press: a gesture is not stopped part way, and is undone once it has ended
        /// (D-86).
        case progress(String)
        /// `announcement` is empty where the undo was already on show.
        case undo(String, announcement: String)
    }

    /// The gesture an undo would reverse, as the layer answered.
    struct Undoable {
        var intent: String
        var messages: UInt32
        var timed: Bool
        var remainingMillis: UInt64
        var junk: JunkReporting
    }

    /// What the bar shows for the layer's two answers: `progress` is the words for a gesture still
    /// being carried out (D-156), which has nothing to undo until it ends.
    static func bar(progress: String?, undoable: Undoable?, undoOnShow: Bool) -> Bar {
        if let progress { return .progress(progress) }
        // No countdown for an intent that leaves the message in front of the user. It is still
        // reversible — through the menu, which is where the affordance belongs for something
        // with no deadline on it.
        guard let undoable, undoable.timed, undoable.remainingMillis > 0 else { return .hidden }
        let seconds = (undoable.remainingMillis + 999) / 1000
        let subject = undoable.messages == 1 ? "1 message" : "\(undoable.messages) messages"
        let what = "\(done(undoable.intent, junk: undoable.junk)) \(subject)"
        // Said once, when it appears — not on each tick of the countdown. The message has just
        // left the list, and this is the only thing on screen that says where it went.
        return .undo(
            "\(what) · \(seconds)s",
            announcement: undoOnShow ? "" : "\(what). Undo with Command-Z.")
    }

    /// The layer names the intent; the shell supplies the sentence.
    ///
    /// A junk report is worded by what its accounts declared when it ran (D-40, #313): a native
    /// report was a report, and a folder move only was the move it is.
    private static func done(_ intent: String, junk: JunkReporting) -> String {
        let report: Bool
        switch junk {
        case .nativeReport: report = true
        // With neither, the layer offers no junk action, so there is nothing of it to undo.
        case .folderMoveOnly, .none: report = false
        }
        switch intent {
        case "archive": return "Archived"
        case "delete-to-trash": return "Moved to Trash"
        case "move-to": return "Moved"
        case "report-junk": return report ? "Reported as junk" : "Moved to Junk"
        case "report-not-junk": return report ? "Reported not junk" : "Moved to Inbox"
        default: return "Changed"
        }
    }
}
