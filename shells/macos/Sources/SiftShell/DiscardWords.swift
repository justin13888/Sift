import Foundation

/// The words of D-43's discard-and-refill (#154), apart from the views that draw them so they
/// can be tested with no core and no window.
///
/// **It is never called a rotation** (D-76): what a person agrees to is losing the store and
/// downloading it again, and "rotate" says neither.
enum DiscardWords {
    enum State: Equatable {
        case idle, working, done
    }

    static let menuTitle = "Discard and Refill File Store\u{2026}"
    static let heading = "Shared file store"
    static let question = "Discard the shared file store and refill it?"
    static let confirm = "Discard and Refill"

    /// Settings' button.
    static func button(_ state: State) -> String {
        state == .working ? "Discarding\u{2026}" : "Discard and Refill\u{2026}"
    }

    /// The line under it, and what VoiceOver is told when it is done.
    static func note(_ state: State) -> String {
        switch state {
        case .idle, .working:
            return "Your accounts share one store of downloaded files, locked with a secret in "
                + "your keychain. This discards the store and replaces the secret. Files are "
                + "downloaded again when a message needs them."
        case .done:
            return "The store was discarded and its secret replaced. Files are downloaded again "
                + "when a message needs them."
        }
    }

    /// The confirmation's text. **The last paragraph goes when Sift keeps files in the store**:
    /// until then there is nothing to delete, and saying otherwise would be untrue.
    static let consequences =
        "Every file in the store is deleted, and the secret that locks it is replaced. Files "
        + "are downloaded again when a message needs them, which uses your network.\n\n"
        + "Your accounts, their settings, changes that have not reached a mailbox yet, and "
        + "message text already on this Mac are kept. Nothing in any mailbox is changed.\n\n"
        + "This version of Sift does not put files in the store yet, so for now only the "
        + "secret changes."

    static let failed = "Sift could not finish discarding the file store."
    static let failedDetail =
        "Your accounts and settings are kept. Quit Sift and open it again to finish anything "
        + "that was started, and then try again."
}
