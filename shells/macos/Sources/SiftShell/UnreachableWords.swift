import Foundation

// Foundation only (#405), so the `SiftShellTests` bundle compiles this file and the generated
// `UnreachableCause` alone. Every surface takes its words from here.

/// D-49, D-56: what *server unreachable* says, on the badge, the menu-bar item, the account's
/// status line and its popover.
///
/// The badge and the menu-bar item stand for every account in the condition and carry no cause,
/// so their words must be true of all of them. The status line and the popover name the cause.
enum UnreachableWords {
    /// The badge's label, and what the menu-bar item says before the accounts' names.
    static func title(accounts: UInt32) -> String {
        accounts > 1 ? "\(accounts) servers can't be reached" : "Server can't be reached"
    }

    /// The badge's tooltip, popover, VoiceOver help and announcement.
    static func detail(accounts: UInt32) -> String {
        "The network is up, but Sift can't reach "
            + (accounts > 1 ? "these accounts' servers" : "this account's server")
            + ". The account list says why."
    }

    /// The end of the account's status line.
    static func reason(_ cause: UnreachableCause) -> String {
        switch cause {
        case .nameUnresolved:
            return "its name doesn\u{2019}t resolve. Check the address, or connect to the VPN or network that reaches it."
        case .noAddressAnswered:
            return "nothing answered at its address."
        case .noAnswer:
            return "the connection dropped or timed out."
        case .secureConnectionFailed:
            return "a secure connection to it couldn\u{2019}t be set up."
        case .closedWithoutAnswer:
            return "it closed the connection without answering."
        case .noAnswerInTime:
            return "it didn\u{2019}t answer in time."
        case .certificateUntrusted:
            return "this Mac doesn\u{2019}t trust its certificate."
        // The core named no cause, so none is claimed.
        case .none:
            return "it didn\u{2019}t answer."
        }
    }

    /// The account popover's headline.
    static func headline(_ cause: UnreachableCause) -> String {
        switch cause {
        case .certificateUntrusted:
            return "The server\u{2019}s certificate isn\u{2019}t trusted"
        case .none, .nameUnresolved, .noAddressAnswered, .noAnswer, .secureConnectionFailed,
            .closedWithoutAnswer, .noAnswerInTime:
            return "No answer from the server"
        }
    }

    /// D-96: macOS tells an app nothing about a network that wants a sign-in, and one can look
    /// like either of the two causes this follows. A possibility, never a diagnosis; Sift opens
    /// no page itself.
    static let networkSignIn =
        "This network may need you to sign in first; open a web page to check."

    /// The account popover's explanation.
    static func explanation(_ cause: UnreachableCause) -> String {
        switch cause {
        case .certificateUntrusted:
            // Something did answer, so neither the silence nor the VPN is the story. Which check
            // the certificate failed is not known, so the possibilities are offered as such.
            return "This Mac doesn\u{2019}t trust the certificate presented for this "
                + "account\u{2019}s server, so Sift won\u{2019}t connect to it. The certificate "
                + "may have expired, be for another name, or be one the server issued itself, "
                + "or something on this network may be inspecting secure connections. "
                + networkSignIn + " Otherwise, check "
                + "the server\u{2019}s certificate or try another network, then try again."
        case .nameUnresolved:
            // The reason already names the VPN.
            return notAnswering(cause)
        case .secureConnectionFailed:
            return notAnswering(cause) + onAVPN + " " + networkSignIn
        case .none, .noAddressAnswered, .noAnswer, .closedWithoutAnswer, .noAnswerInTime:
            return notAnswering(cause) + onAVPN
        }
    }

    private static let onAVPN = " If it\u{2019}s only reachable on a VPN, is the VPN on?"

    private static func notAnswering(_ cause: UnreachableCause) -> String {
        "The network is up, but this account\u{2019}s server isn\u{2019}t answering: "
            + reason(cause)
    }
}
