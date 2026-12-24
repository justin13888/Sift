import Foundation

/// The words and counts of the images a message may load and that are not there yet (D-134) or
/// did not come (D-135), and which of the proxy form's controls work — apart from the views that
/// draw them, so they can be tested with no core and no window.
enum ImageWords {
    /// What the bar draws for one document.
    struct Bar: Equatable {
        /// That images are held, or nil where they are not.
        let held: String?
        /// How many resources are missing, or nil where none is.
        let missing: String?
        /// The bar's first button, which asks again where there is nothing to allow.
        let load: String
        let loadHelp: String
        let offersAlwaysAllow: Bool

        var isHidden: Bool { held == nil && missing == nil }
    }

    /// `blocked` is what Sift refused and `undelivered` what the image proxy did not bring. One
    /// count, because to the reader both are images that are not there; the reason beside each
    /// says which it was.
    static func bar(
        blocked: Int, undelivered: Int, heldSeconds: UInt32, mayAlwaysAllow: Bool
    ) -> Bar {
        let missing = blocked + undelivered
        return Bar(
            held: heldSeconds == 0
                ? nil
                : "Images are held, and load within \(heldSeconds) seconds, so that opening this "
                    + "message is harder to time",
            missing: missing == 0
                ? nil
                : missing == 1
                    ? "1 remote resource not loaded" : "\(missing) remote resources not loaded",
            load: blocked == 0 ? "Try Again" : "Load Once",
            loadHelp: blocked == 0
                ? "Ask for the images again" : "Load the remote content for this message only",
            offersAlwaysAllow: mayAlwaysAllow && blocked > 0)
    }

    static let proxyLoginNote =
        "A login is optional, is kept in the Keychain for this address only, and is not shown here."
    static let proxyLoginFailed =
        "The login could not be changed. Check that the Keychain is unlocked, and try again."

    /// What is said of an address the core refused: the one in force is unchanged, and is named
    /// so that nobody takes the field for it.
    static func proxyRefused(inUse: String) -> String {
        "That address was not saved. Write it as socks5://host:port or http://host:port, without "
            + "a login. " + (inUse.isEmpty ? "No proxy is set." : "Still in use: \(inUse).")
    }

    /// Whether a login can be saved: it is saved for the address in use, so there must be one.
    static func canSaveLogin(inUse: String, asking: Bool) -> Bool { !asking && !inUse.isEmpty }

    /// Whether a login can be removed. **With no proxy set too**: the Keychain may have refused
    /// when the address was cleared, and this form is the only way to remove what stayed.
    static func canRemoveLogin(asking: Bool) -> Bool { !asking }
}
