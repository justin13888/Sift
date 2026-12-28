import Foundation

// Foundation only (#453), so the `SiftShellTests` bundle compiles this file and the generated
// `AccountAttention` alone. Every surface takes its words from here.

/// D-49, D-56: what *attention* says, on the badge, the account's status line and its popover,
/// and what a pause that could not be stored says.
///
/// A change the server would not take and triage held on a watched mailbox ask different things
/// of the person, and both can hold at once, so *both* names both (NFR-48).
enum AttentionWords {
    /// The badge's label.
    static let title = "Something needs you"

    /// The badge's tooltip, popover, VoiceOver help and announcement. It may stand for several
    /// accounts, whose reasons can differ, so it says what is true among them.
    static func detail(_ why: AccountAttention, accounts: UInt32) -> String {
        let place = accounts > 1 ? "\(accounts) accounts" : "one account"
        let said: String
        switch why {
        case .failedChange:
            said = "A change you made couldn\u{2019}t be applied, on \(place)."
        case .heldWhileWatching:
            said = "Changes are being held, because Sift is only watching \(place)."
        case .both:
            said = "Across \(place), a change you made couldn\u{2019}t be applied, and changes "
                + "are being held where Sift is only watching."
        // The core named no reason, so none is claimed.
        case .none:
            said = "A queued change needs you, on \(place)."
        }
        return said + " The account list says which."
    }

    /// The account's status line. Never *needs attention* without what needs it (#283).
    static func status(_ why: AccountAttention) -> String {
        "Needs attention \u{2014} " + reason(why)
    }

    private static func reason(_ why: AccountAttention) -> String {
        switch why {
        case .failedChange: return "a change couldn\u{2019}t be applied"
        case .heldWhileWatching: return "changes held while Sift is only watching"
        case .both: return "a change couldn\u{2019}t be applied, and Sift is only watching"
        case .none: return "look over its queued changes"
        }
    }

    /// The account popover's headline.
    static func headline(_ why: AccountAttention) -> String {
        switch why {
        // Nothing failed: the changes wait until writes are allowed.
        case .heldWhileWatching: return "Changes are waiting"
        case .failedChange, .both, .none: return "Needs attention"
        }
    }

    /// The account popover's explanation. Every reason ends at the queue, which lists the
    /// changes and is where writes are allowed.
    static func explanation(_ why: AccountAttention) -> String {
        switch why {
        case .failedChange:
            return stopped + " The queue says which change."
        case .heldWhileWatching:
            return "Sift is only watching this mailbox, so the changes you make here are "
                + "kept in its queue and none is sent to the server. Look over what is "
                + "waiting, then allow Sift to change this mailbox to send them."
        case .both:
            return stopped + " Sift is also only watching this mailbox, so no change you make "
                + "here is sent to the server until you allow it. The queue says which change "
                + "stopped and what else is waiting."
        case .none:
            return "Something in this account\u{2019}s queue needs you."
        }
    }

    private static let stopped =
        "Sift has stopped trying to send a change you made, because it was never confirmed in "
        + "time or this account can\u{2019}t accept it. It is held, not lost."

    /// D-95's gesture, refused: the core stored it for no account.
    static func notStored(pausing: Bool) -> (message: String, detail: String) {
        (
            pausing ? "Sift could not pause syncing" : "Sift could not resume syncing",
            "The change could not be saved, so nothing was changed. Check that this Mac has free "
                + "space, then try again."
        )
    }
}
