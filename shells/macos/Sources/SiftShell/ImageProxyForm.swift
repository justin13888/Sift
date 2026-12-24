import AppKit
import CSift

/// The Network tab's image proxy: D-135's address, which is a setting, and beside it the login,
/// which is not.
///
/// **The login goes one way.** It is typed here, handed to the layer once and cleared; the layer
/// keeps it in the credential store and never hands it back, so this form cannot show whether
/// one is saved and says so instead of guessing. Nothing here opens a connection: the fetch and
/// the proxy are the core's (D-17).
final class ImageProxyForm: NSObject {
    static let key = "network.image-proxy"

    private let app: OpaquePointer
    private let address = NSTextField(string: "")
    private let user = NSTextField(string: "")
    private let password = NSSecureTextField(string: "")
    private let save = NSButton(title: "Save Login", target: nil, action: nil)
    private let remove = NSButton(title: "Remove Login", target: nil, action: nil)
    private let status = SettingsPane.note("")
    /// The address the layer holds, so a refused one can be told from a cleared one.
    private var held = ""
    /// The request being answered, and what to say when it was done.
    private var asked: (ticket: UInt64, done: String)?

    init(app: OpaquePointer) {
        self.app = app
        super.init()
        address.placeholderString = "socks5://host:port or http://host:port"
        address.target = self
        address.action = #selector(addressEdited)
        address.setAccessibilityLabel(SettingsTopic.words(ImageProxyForm.key))
        address.widthAnchor.constraint(equalToConstant: 260).isActive = true
        for (field, label) in [(user, "Proxy user name"), (password, "Proxy password")] {
            field.setAccessibilityLabel(label)
            field.widthAnchor.constraint(equalToConstant: 180).isActive = true
        }
        save.target = self
        save.action = #selector(saveLogin)
        remove.target = self
        remove.action = #selector(removeLogin)
        for button in [save, remove] { button.bezelStyle = .rounded }
    }

    /// Lay the form out in the tab, holding what the layer holds.
    func fill(_ pane: SettingsPane, value: String) {
        held = value
        address.stringValue = value
        let form = pane.section(
            "Image proxy",
            note: "Images you allow in messages are loaded through this proxy, and never without "
                + "it. The proxy sees which servers the images come from. Mail does not use it. "
                + "Leave it empty for no proxy.")
        form.addRow(label: SettingsTopic.words(ImageProxyForm.key), control: address)
        form.addRow(label: "User name", control: user)
        form.addRow(label: "Password", control: password)
        let buttons = NSStackView(views: [save, remove])
        buttons.orientation = .horizontal
        form.addRow(control: buttons)
        form.addRow(control: status)
        if status.stringValue.isEmpty { say(ImageProxyForm.loginNote) }
        enable()
    }

    private static let loginNote =
        "A login is optional, is kept in the Keychain for this address only, and is not shown here."

    private func enable() {
        save.isEnabled = asked == nil && !held.isEmpty
        remove.isEnabled = asked == nil && !held.isEmpty
    }

    private func say(_ words: String) {
        status.stringValue = words
    }

    @objc private func addressEdited() {
        let typed = address.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard typed != held else {
            address.stringValue = held
            return
        }
        let ok = SiftText.withBytes(ImageProxyForm.key) { keyPtr, keyLen in
            SiftText.withBytes(typed) { valuePtr, valueLen in
                sift_set_setting(UnsafeMutablePointer(app), keyPtr, keyLen, valuePtr, valueLen)
                    == Ok
            }
        }
        guard ok else {
            // Left as typed, to be put right. The one in force is unchanged, and is named so
            // that nobody takes the field for it.
            say(
                "That address was not saved. Write it as socks5://host:port or http://host:port, "
                    + "without a login. "
                    + (held.isEmpty ? "No proxy is set." : "Still in use: \(held)."))
            speak()
            return
        }
        held = typed
        address.stringValue = typed
        if typed.isEmpty {
            // No proxy, so a login has nothing to be for.
            request(user: "", password: "", done: "No proxy is set.")
        } else {
            say("Saved. " + ImageProxyForm.loginNote)
        }
        enable()
        speak()
    }

    @objc private func saveLogin() {
        // An address typed and not yet entered is entered first: the login is kept for the one
        // the layer holds.
        addressEdited()
        guard !held.isEmpty, address.stringValue == held else { return }
        guard !user.stringValue.isEmpty, !password.stringValue.isEmpty else {
            say("Enter a user name and a password.")
            speak()
            return
        }
        request(
            user: user.stringValue, password: password.stringValue,
            done: "The login is saved in the Keychain.")
    }

    @objc private func removeLogin() {
        request(user: "", password: "", done: "No login is saved.")
    }

    /// **Asked, not made** (#271): it reaches the keychain.
    private func request(user: String, password: String, done: String) {
        var ticket: UInt64 = 0
        let ok = SiftText.withBytes(user) { userPtr, userLen in
            SiftText.withBytes(password) { passwordPtr, passwordLen in
                sift_request_image_proxy_login(
                    UnsafeMutablePointer(app), userPtr, userLen, passwordPtr, passwordLen,
                    { _, ticket, status, _ in
                        // **Receive, record, return** — D-48.
                        ApplicationShell.shared.settingsWindow?.imageProxy.answered(
                            ticket: ticket, ok: status == Ok)
                    },
                    nil, &ticket) == Ok
            }
        }
        if ok {
            asked = (ticket, done)
        } else {
            failed()
        }
        enable()
    }

    private func answered(ticket: UInt64, ok: Bool) {
        guard let asked, asked.ticket == ticket else { return }
        self.asked = nil
        if ok {
            user.stringValue = ""
            password.stringValue = ""
            say(asked.done)
            speak()
        } else {
            failed()
        }
        enable()
    }

    private func failed() {
        say("The login could not be changed. Check that the Keychain is unlocked, and try again.")
        speak()
    }

    /// Say the line for VoiceOver: it changes away from the control that changed it.
    private func speak() {
        announce(status.stringValue, priority: .high, from: status)
    }
}
