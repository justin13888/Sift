import Foundation

/// What the unsubscribe button and its confirmation say (FR-42, D-138), apart from the views that
/// draw them, so they can be tested with no core and no window.
///
/// Where an address goes and what is wrong with it are the layer's answers. Only the words are here.
struct UnsubscribeWords {
    /// The host the address names, as the layer worked it out.
    let host: String
    let displayed: String
    /// The click wrapper the address was recovered from, where there was one.
    let wrapper: String?
    let needsAMailHandler: Bool
    /// The address is `http`.
    let unencrypted: Bool
    /// FR-28 attests nobody as the message's sender.
    let unattested: Bool

    var button: String {
        needsAMailHandler ? "Unsubscribe… (opens your mail app)" : "Unsubscribe…"
    }

    var question: String {
        needsAMailHandler
            ? "Unsubscribe by writing to \(host)?" : "Unsubscribe at \(host)?"
    }

    var confirm: String {
        needsAMailHandler ? "Unsubscribe in Mail App" : "Unsubscribe in Browser"
    }

    /// The warnings come before the address, which can be long enough to push them out of sight.
    var detail: String {
        var said: [String] = []
        if unattested {
            said.append(
                "Sift could not verify who sent this message. "
                    + (needsAMailHandler ? "Writing to this address" : "Opening this link")
                    + " can confirm to them that your address is in use.")
        }
        if unencrypted {
            said.append("This link is not encrypted, so others on the network can see it.")
        }
        said.append(displayed)
        if let wrapper {
            said.append("This link was wrapped by a tracker:\n\(wrapper)")
        }
        if needsAMailHandler {
            said.append("This needs a mail app. Sift does not send mail.")
        }
        return said.joined(separator: "\n\n")
    }
}
