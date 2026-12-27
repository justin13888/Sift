import AppKit
import CSift

extension AddAccountWindow {
    // MARK: FR-1's server sign-in

    /// The server form: an address, a user name and a password, and the button that adds them.
    /// Hidden until a kind added by password is chosen.
    func buildPasswordForm() {
        serverField.placeholderString = "https://mail.example.com"
        userField.placeholderString = "you@example.com"
        passwordField.placeholderString = "An app password, if your server issues them"
        for field in [serverField, userField, passwordField] as [NSTextField] {
            field.widthAnchor.constraint(equalToConstant: 320).isActive = true
        }
        let rows: [(String, NSTextField)] = [
            ("Server address", serverField), ("User name", userField), ("Password", passwordField),
        ]
        let grid = NSGridView(
            views: rows.map { label, field in
                let text = NSTextField(labelWithString: label)
                text.font = .preferredFont(forTextStyle: .body)
                return [text, field]
            })
        grid.rowSpacing = 8
        grid.columnSpacing = 10

        let note = NSTextField(
            wrappingLabelWithString: """
                Sift connects to this address over HTTPS only, and sends the password to it and \
                nowhere else. Once the server accepts it, the password is kept in your \
                keychain. A server on your own network or VPN works too.
                """)
        note.font = .preferredFont(forTextStyle: .callout)
        note.textColor = .secondaryLabelColor
        note.preferredMaxLayoutWidth = 560

        addButton.target = self
        addButton.action = #selector(addPasswordAccount)
        addButton.bezelStyle = .rounded
        progress.style = .spinning
        progress.controlSize = .small
        progress.isDisplayedWhenStopped = false
        progress.setAccessibilityLabel("Connecting to the server")
        let acting = NSStackView(views: [addButton, progress])
        acting.orientation = .horizontal
        acting.spacing = 8

        passwordForm.setViews([grid, note, acting], in: .leading)
        passwordForm.orientation = .vertical
        passwordForm.alignment = .leading
        passwordForm.spacing = 10
        passwordForm.isHidden = true
    }

    func showPasswordForm(for choice: Choice) {
        passwordChoice = choice
        passwordForm.isHidden = false
        status.stringValue =
            "Enter your \(AddAccountWindow.label(for: choice.displayKey)) server's address and your sign-in."
        window?.makeFirstResponder(serverField)
    }

    /// Add the account — **once the server has accepted it** (#248).
    ///
    /// The layer asks the server on its worker and answers on this loop (D-48), so nothing
    /// here waits on the network: the form is locked and a spinner says the server is being
    /// asked. A failure leaves the screen open with the form as it was and the reason in plain
    /// words; success says which mailbox was added and asks for its first sync. The password is
    /// stored only by an add the server accepted (D-88).
    @objc private func addPasswordAccount() {
        guard let choice = passwordChoice, !finished, signingIn == nil, added == nil else {
            return
        }
        let server = serverField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let user = userField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let password = passwordField.stringValue
        guard !server.isEmpty, !user.isEmpty, !password.isEmpty else {
            status.stringValue = "Enter the server's address, your user name and your password."
            return
        }
        let name = chosenName()
        let context = Unmanaged.passUnretained(self).toOpaque()
        let began = SiftText.withBytes(choice.kind) { kindPtr, kindLen in
            SiftText.withBytes(server) { serverPtr, serverLen in
                SiftText.withBytes(user) { userPtr, userLen in
                    SiftText.withBytes(password) { passwordPtr, passwordLen in
                        SiftText.withBytes(name) { namePtr, nameLen in
                            sift_add_password_account(
                                UnsafeMutablePointer(app), kindPtr, kindLen, serverPtr,
                                serverLen, userPtr, userLen, passwordPtr, passwordLen, namePtr,
                                nameLen,
                                { context, outcome, _, address in
                                    guard let context else { return }
                                    let me = Unmanaged<AddAccountWindow>
                                        .fromOpaque(context).takeUnretainedValue()
                                    // **Receive, record, return** — D-48. The address is
                                    // borrowed for this call only, so it is copied here.
                                    me.signInAnswered(
                                        outcome: SignInOutcome(crossing: outcome),
                                        address: SiftText.string(address))
                                },
                                context) == Ok
                        }
                    }
                }
            }
        }
        guard began else {
            status.stringValue = """
                Sift could not add this account. The server address must be an https address \
                — a host name, with a port at most, and no path — and the user name cannot \
                contain a colon.
                """
            return
        }
        signingIn = name
        setFormLocked(true)
        progress.startAnimation(nil)
        status.stringValue = "Connecting to \(AddAccountWindow.host(of: server))\u{2026}"
    }

    /// The server's answer, on the main loop.
    private func signInAnswered(outcome: SignInOutcome, address: String) {
        guard let name = signingIn, !finished else { return }
        signingIn = nil
        progress.stopAnimation(nil)
        let server = serverField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let user = userField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if let failure = AddAccountWindow.signInFailure(
            outcome, host: AddAccountWindow.host(of: server),
            kind: passwordChoice.map { AddAccountWindow.label(for: $0.displayKey) } ?? "mail")
        {
            setFormLocked(false)
            status.stringValue = failure
            // Read out rather than only redrawn: the answer arrives while the person may be
            // anywhere else on the screen.
            NSAccessibility.post(
                element: status, notification: .announcementRequested,
                userInfo: [.announcement: status.stringValue, .priority: NSAccessibilityPriorityLevel.high.rawValue])
            window?.makeFirstResponder(
                outcome == .passwordRefused ? passwordField : serverField)
            return
        }
        // Not held by this screen any longer than it has to be.
        passwordField.stringValue = ""
        added = name
        let mailbox = address.isEmpty ? user : address
        status.stringValue = """
            Connected. \u{201C}\(name)\u{201D} is \(mailbox) on \(AddAccountWindow.host(of: server)). \
            Fetching your mail\u{2026}
            """
        NSAccessibility.post(
            element: status, notification: .announcementRequested,
            userInfo: [.announcement: status.stringValue, .priority: NSAccessibilityPriorityLevel.high.rawValue])
        _ = SiftText.withBytes(name) { ptr, len in
            sift_sync_account(UnsafeMutablePointer(app), ptr, len)
        }
        // The form has done its work; what is left is to say so and let the person go.
        for field in [serverField, userField, passwordField] as [NSTextField] {
            field.isEnabled = false
        }
        addButton.title = "Done"
        addButton.action = #selector(dismissWithoutAdding)
        addButton.isEnabled = true
        addButton.keyEquivalent = "\r"
        window?.makeFirstResponder(addButton)
    }

    /// Lock the form while the server is asked, so what is on screen is what is being asked.
    private func setFormLocked(_ locked: Bool) {
        for field in [serverField, userField, passwordField, nameField] as [NSTextField] {
            field.isEnabled = !locked
        }
        addButton.isEnabled = !locked
    }
}
