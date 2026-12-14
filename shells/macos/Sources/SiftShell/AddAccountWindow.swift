import AppKit
import AuthenticationServices
import CSift

/// The account-less state, which **is** the add-account flow rather than an empty inbox.
///
/// An empty inbox with a hint in it tells a new user the product is broken. So first run is a
/// screen, and this is it: what Sift is, what it will not do, what it is about to look up, and
/// then the handoff to the browser.
///
/// # The three things this screen has to say before anything else
///
/// **There is no send path.** Not a limitation disclosed later — it is the shape of the
/// product, and a user who discovers it after connecting their mail has been misled by
/// omission. It is the first sentence on the screen.
///
/// **What Sift is about to look up, before it looks anything up.** FR-3 requires the discovery
/// steps be disclosed in order, with the one that leaves the user's machine — the public
/// provider database — carrying its own control to decline it. A disclosure shown after the
/// lookup is a notification, not a disclosure.
///
/// **That the account starts read-only.** Sift will sync and show the mail and change nothing
/// in it until the user says otherwise, and saying that up front is what makes the first sync
/// against a real mailbox something a person can watch without anxiety.
final class AddAccountWindow: NSWindowController {
    private let app: OpaquePointer
    /// Told when an account was added, with its label where it was a **sign-in** rather than
    /// the recorded corpus — only a sign-in can be the same mailbox as an account it replaces,
    /// or as one already configured (D-89).
    private let onAdded: (_ signedIn: String?) -> Void
    /// The label of the account this sign-in is meant to replace, where it began from FR-2's
    /// re-authentication prompt. D-89 makes the new account a new one; this only names it
    /// and says what happens to the old one afterwards.
    private var replacing: String?
    /// Told when the flow ends, added or not, so the shell releases this controller — and so a
    /// callback arriving afterwards is not handed to a screen that is gone.
    private let onDismissed: () -> Void
    private let status = NSTextField(labelWithString: "")
    /// A sheet has no chrome, so it needs a way out that a window of its own gets from the
    /// platform. Hidden in the window frame, where the close button already says this.
    private let dismissButton = NSButton(title: "Not Now", target: nil, action: nil)
    /// Ends the flow exactly once. `close()` re-enters through the window delegate.
    private var finished = false
    /// What to call this mailbox.
    ///
    /// **A name the user chooses, because it is the handle.** Every account-taking call across
    /// the boundary names an account by this label, so a hardcoded one — this was `"Mail"` —
    /// makes a second account collide with the first and gives a person no way to tell two
    /// mailboxes apart in the sidebar they both appear in.
    private let nameField = NSTextField(string: "")

    /// One provider this build can add, as the core listed it.
    ///
    /// **The kind is opaque and the label is looked up, never reasoned about.** The core owns
    /// which providers exist and which have a client; this screen renders `displayKey` through
    /// a string table and hands `kind` back to begin the flow. No branch here depends on which
    /// provider a choice is.
    struct Choice {
        let kind: String
        let displayKey: String
        /// FR-1's other flow: a server address, a user name and a password typed here, rather
        /// than a browser sign-in. The core says which; this screen does not reason about it.
        let takesPassword: Bool
    }

    /// Every provider the core offers — the browser sign-ins with a client configured, and
    /// every kind added by password, which needs none.
    ///
    /// No browser sign-in is a legitimate state and is stated rather than hidden: a build with
    /// no client runs against the recorded corpus, which is how Sift is meant to be looked at
    /// before a real mailbox is connected.
    private let choices: [Choice]

    /// The kind the password form is open for, where it is.
    private var passwordChoice: Choice?
    /// FR-1's server form, shown when a kind added by password is chosen.
    private let passwordForm = NSStackView()
    private let serverField = NSTextField(string: "")
    private let userField = NSTextField(string: "")
    private let passwordField = NSSecureTextField(string: "")
    /// Adds the account, and — once the server has accepted it — closes the screen.
    private let addButton = NSButton(title: "Add Account", target: nil, action: nil)
    /// Shown while the server is being asked (#248).
    private let progress = NSProgressIndicator()
    /// The sign-in the layer is asking the server about, by the label it will be added under.
    /// While it is set the form is locked, and the flow must cancel it before it ends.
    private var signingIn: String?
    /// The label of the account the server accepted and the layer added. The flow has added
    /// an account however it ends from here — Done, or the window's close button.
    private var added: String?
    /// A browser sign-in the layer is completing on its worker (#271): the ticket its answer
    /// arrives under, and the label it adds. The screen is locked while it is set, and never
    /// waits for it — the token exchange and the mailbox lookup are the worker's.
    private var completing: (ticket: UInt64, name: String)?
    /// The provider buttons, locked with the name field while a sign-in completes.
    private var connectButtons: [NSButton] = []
    /// Shown while a browser sign-in completes (#271).
    private let completingProgress = NSProgressIndicator()

    /// Sift's prose for a provider's display key — D-56 and D-68 keep it out of the core.
    ///
    /// A key this table does not know is shown as itself rather than hidden: a provider a newer
    /// core offers is still one a person can choose.
    private static func label(for displayKey: String) -> String {
        switch displayKey {
        case "provider.gmail": return "Google"
        case "provider.graph": return "Microsoft"
        case "provider.jmap": return "JMAP"
        default: return displayKey
        }
    }

    static func offered(app: OpaquePointer) -> [Choice] {
        var rows = SiftRows_SiftProvider()
        guard sift_providers(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            return []
        }
        return (0..<rows.len).map { i in
            Choice(
                kind: SiftText.string(ptr[i].kind),
                displayKey: SiftText.string(ptr[i].display_key),
                takesPassword: ptr[i].takes_password != 0)
        }
    }

    /// Whether an account of this recorded kind signs in with a password — what FR-2's prompt
    /// asks for in place of a browser sign-in. Read from the core's list, never from the text.
    static func takesPassword(kind: String, app: OpaquePointer) -> Bool {
        offered(app: app).contains { $0.kind == kind && $0.takesPassword }
    }

    /// Held for the life of the flow, because the session is cancelled when it is released.
    private var session: ASWebAuthenticationSession?

    init(
        app: OpaquePointer,
        replacing: String? = nil,
        onAdded: @escaping (_ signedIn: String?) -> Void,
        onDismissed: @escaping () -> Void
    ) {
        self.app = app
        self.replacing = replacing
        self.onAdded = onAdded
        self.onDismissed = onDismissed
        self.choices = AddAccountWindow.offered(app: app)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 620, height: 720),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered, defer: false)
        window.title = "Add an Account"
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.contentView = build()
        window.center()
    }

    /// D-97: **a window of its own on first run, a sheet on the window that started it.**
    ///
    /// The same screen in the frame that fits where it was asked for, rather than two
    /// implementations of one flow. The account-less state has no window to attach to; adding
    /// a second account always does.
    func present(over host: NSWindow?) {
        guard let window else { return }
        if let host, host !== window {
            dismissButton.isHidden = false
            host.beginSheet(window) { _ in }
        } else {
            dismissButton.isHidden = true
            showWindow(nil)
            window.makeKeyAndOrderFront(nil)
        }
    }

    /// Bring a flow already in progress forward rather than starting a second one — two
    /// authorizations in flight is two PKCE verifiers and one of them cannot be returned to.
    func raise() {
        guard let window else { return }
        (window.sheetParent ?? window).makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    /// Point a flow already open at the account FR-2's prompt was about, when "Sign In Again…"
    /// arrives while this screen is up rather than before it.
    ///
    /// The flow is raised rather than restarted (see `raise`), so the replace wording has to
    /// reach the screen that is already there: otherwise the person is never told the sign-in
    /// adds a new account. The latest prompt wins — one screen completes one sign-in, and the
    /// account named is the one the person most recently chose to sign in to again.
    ///
    /// A sign-in already waiting on the browser keeps its status line, which is about that
    /// sign-in; the name field is only rewritten where it still holds nothing the person typed.
    func retarget(replacing label: String) {
        guard !finished else { return }
        let previous = replacing
        replacing = label
        let untouched = nameField.stringValue.isEmpty || nameField.stringValue == previous
        if untouched { nameField.stringValue = label }
        if session == nil, choices.contains(where: { !$0.takesPassword }) {
            status.stringValue = AddAccountWindow.replacementPrompt(label)
        }
    }

    /// D-89: signing in again is adding the mailbox again, and the person is told so before
    /// they go to the browser rather than finding a second account afterwards.
    private static func replacementPrompt(_ replacing: String) -> String {
        """
        Sift will open your browser to sign in. Signing in again adds this mailbox as a \
        new account; once it has, Sift offers to remove \u{201C}\(replacing)\u{201D}, the \
        one it can no longer reach.
        """
    }

    /// End the flow, in whichever frame it was presented in.
    private func finish(added: Bool, signedIn: String? = nil) {
        guard !finished else { return }
        finished = true
        // The session is cancelled when it is released, and a flow that has ended holds none.
        session = nil
        // A sign-in still being asked about is abandoned with the screen: after this returns
        // the layer neither answers it nor adds its account, so the context this screen handed
        // it is never used again.
        if signingIn != nil {
            signingIn = nil
            sift_cancel_sign_in(UnsafeMutablePointer(app))
        }
        if let window, let host = window.sheetParent {
            host.endSheet(window)
            window.orderOut(nil)
        } else {
            close()
        }
        if added { onAdded(signedIn) }
        onDismissed()
    }

    @objc private func dismissWithoutAdding() {
        if let added {
            finish(added: true, signedIn: added)
        } else {
            finish(added: false)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private func build() -> NSView {
        let heading = NSTextField(labelWithString: "Sift reads your mail. It does not send it.")
        heading.font = .preferredFont(forTextStyle: .title2)
        heading.lineBreakMode = .byWordWrapping
        heading.preferredMaxLayoutWidth = 560

        let body = NSTextField(
            wrappingLabelWithString: """
                There is no compose window, and Sift never connects to an outgoing mail server. \
                Reply and Forward hand the message to your usual mail app.

                Sift will read, search and file your mail, and it starts out only watching: it \
                syncs and shows everything, and changes nothing in your mailbox until you say \
                so. Archive, flag and delete are recorded here and held until then.
                """)
        body.font = .preferredFont(forTextStyle: .body)
        body.textColor = .secondaryLabelColor
        body.preferredMaxLayoutWidth = 560

        // FR-3, in order, and before anything runs. The step that leaves the machine is marked
        // as such and can be declined on its own — a disclosure the user cannot act on is a
        // notice rather than a disclosure.
        let disclosure = NSTextField(
            wrappingLabelWithString: """
                Before connecting, Sift looks for your provider in this order:

                    1.  a setting you type in yourself — nothing leaves your machine
                    2.  the well-known configuration path on your own mail domain
                    3.  your domain's published mail records
                    4.  a public database of provider settings — this one tells a third \
                party which domain you use

                You can skip the last step and enter the settings by hand.
                """)
        disclosure.font = .preferredFont(forTextStyle: .callout)
        disclosure.preferredMaxLayoutWidth = 560

        nameField.placeholderString = "Work, Personal, …"
        // The name the person already gave this mailbox. If it is still taken when the sign-in
        // completes — it is, until the old account is removed — `chosenName` numbers it.
        if let replacing { nameField.stringValue = replacing }
        nameField.widthAnchor.constraint(equalToConstant: 220).isActive = true
        let nameLabel = NSTextField(labelWithString: "Call this account")
        nameLabel.font = .preferredFont(forTextStyle: .body)
        let naming = NSStackView(views: [nameLabel, nameField])
        naming.orientation = .horizontal
        naming.spacing = 10

        status.font = .preferredFont(forTextStyle: .callout)
        status.textColor = .secondaryLabelColor
        status.lineBreakMode = .byWordWrapping
        status.preferredMaxLayoutWidth = 560

        // FR-1's provider choice: one button per provider the core offers, in its order. The
        // tag is the choice's index, so the action needs no knowledge of which one it is.
        let connects: [NSButton] = choices.enumerated().map { index, choice in
            let name = AddAccountWindow.label(for: choice.displayKey)
            let button = NSButton(
                title: choice.takesPassword
                    ? "Connect a \(name) Server…" : "Connect a \(name) Account…",
                target: self, action: #selector(connect(_:)))
            button.bezelStyle = .rounded
            button.tag = index
            return button
        }
        connectButtons = connects
        let hasBrowserSignIn = choices.contains { !$0.takesPassword }
        buildPasswordForm()
        // Return starts the first, as it did when there was one; a second is a click away.
        connects.first?.keyEquivalent = "\r"

        let fixtures = NSButton(
            title: "Look Around First", target: self, action: #selector(useFixtures))
        fixtures.bezelStyle = .rounded

        dismissButton.bezelStyle = .rounded
        dismissButton.target = self
        dismissButton.action = #selector(dismissWithoutAdding)
        dismissButton.isHidden = true

        if choices.isEmpty {
            status.stringValue = """
                This build cannot connect to a real account. "Look Around First" opens Sift \
                with a recorded mailbox — no network, no credentials, and nobody's mail in it.
                """
        } else if !hasBrowserSignIn {
            status.stringValue = """
                This build has no OAuth client configured, so it cannot sign in through a \
                browser. You can connect a server by its address and a password, or "Look \
                Around First" opens Sift with a recorded mailbox.
                """
        } else if let replacing {
            status.stringValue = AddAccountWindow.replacementPrompt(replacing)
        } else {
            status.stringValue =
                "Sift will open your browser to sign in. The reply comes back to Sift directly."
        }

        completingProgress.style = .spinning
        completingProgress.controlSize = .small
        completingProgress.isDisplayedWhenStopped = false
        completingProgress.setAccessibilityLabel("Finishing the sign-in")

        // The providers on a row of their own, so a third does not push the window wider.
        let providers = NSStackView(views: connects + [completingProgress])
        providers.orientation = .horizontal
        providers.spacing = 12

        let buttons = NSStackView(views: [dismissButton, fixtures])
        buttons.orientation = .horizontal
        buttons.spacing = 12

        let stack = NSStackView(
            views: [heading, body, disclosure, naming, status, providers, passwordForm, buttons])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 18
        stack.edgeInsets = NSEdgeInsets(top: 28, left: 30, bottom: 28, right: 30)
        stack.translatesAutoresizingMaskIntoConstraints = false

        let container = NSView()
        container.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: container.topAnchor),
            stack.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: container.bottomAnchor),
        ])
        return container
    }

    @objc private func connect(_ sender: NSButton) {
        guard choices.indices.contains(sender.tag) else { return }
        // A second click while a browser is open would begin a second flow, and the first
        // one's verifier would be discarded under it.
        guard session == nil else { return }
        // Nor while a server is being asked, or once it has said yes: the screen is about that
        // sign-in until it ends.
        guard signingIn == nil, added == nil, completing == nil else { return }
        let choice = choices[sender.tag]
        if choice.takesPassword {
            showPasswordForm(for: choice)
            return
        }

        // The scheme the callback will arrive on, derived by the layer from the client
        // configured for this kind. Not derived here: D-17 exists to stop the two shells
        // growing two answers to which scheme a provider accepts, and it is not the same
        // answer for every provider.
        var schemeOut = SiftStr()
        let asked = SiftText.withBytes(choice.kind) { ptr, len in
            sift_callback_scheme(UnsafeMutablePointer(app), ptr, len, &schemeOut) == Ok
        }
        guard asked else {
            status.stringValue = "Sift could not work out where this sign-in would come back to."
            return
        }
        let scheme = SiftText.string(schemeOut)

        var url = SiftStr()
        let began = SiftText.withBytes(choice.kind) { ptr, len in
            sift_begin_authorization(UnsafeMutablePointer(app), ptr, len, &url) == Ok
        }
        guard began, let address = URL(string: SiftText.string(url)) else {
            // D-36 and D-71: the layer refuses to begin where the bundle does not claim the
            // scheme this client requires, and it refuses *here*, before the user goes
            // anywhere. Coming back from a browser to nothing is the failure this ordering
            // exists to prevent, and it is the failure that happened when this shell asserted
            // the registration instead of reporting what its bundle actually claims.
            let claimed = ApplicationShell.claimedURLSchemes()
            status.stringValue = """
                Sift did not start the sign-in, because this build cannot receive the reply. \
                The client it was configured with returns through \u{201C}\(scheme)\u{201D}, and this \
                bundle registers \(claimed.isEmpty ? "no schemes at all" : claimed.joined(separator: ", ")). \
                Rebuild with `mise run macos`, which now refuses to produce a bundle that \
                disagrees with its own client.
                """
            return
        }

        status.stringValue = "Waiting for your browser…"

        // **The reply comes back to this process, not through the operating system.**
        // `ASWebAuthenticationSession` is the platform's own API for a redirect into a scheme
        // an application owns: the same system browser, sharing its cookies — so FR-2's reason
        // for refusing an embedded view holds, since Sift never sees the password — and the
        // callback URL is handed straight to this closure.
        //
        // What that removes is the hand-back: a browser following a server redirect into a
        // custom scheme, LaunchServices resolving it, and Sift being alive to receive it. Each
        // of those is a way for a completed consent to arrive nowhere, and the last one cannot
        // succeed at all, because the PKCE verifier lives in the process that began the flow.
        // D-36 is unchanged in what it declares — the redirect is still the registered scheme,
        // never a loopback, and NFR-24 still admits no socket. Only the return route is the
        // platform's rather than the operating system's.
        let session = ASWebAuthenticationSession(url: address, callbackURLScheme: scheme) {
            [weak self] callback, error in
            // **On the main loop, like every other callback this shell receives from outside
            // it.** Apple does not document the queue this handler runs on, and what it does is
            // main-thread-only either way: it sets an AppKit label, and it calls into the layer,
            // whose boundary is D-48's single-threaded one. The hop also takes the release of
            // the session out of the session's own completion, which would otherwise free the
            // block that is still running.
            DispatchQueue.main.async {
                guard let self else { return }
                self.session = nil
                guard let callback else {
                    // A user who closed the browser said no. It must not present as a failure.
                    if let error = error as? ASWebAuthenticationSessionError,
                        error.code == .canceledLogin
                    {
                        self.status.stringValue = "Sign-in was cancelled. You can try again."
                    } else {
                        self.status.stringValue = "That sign-in did not complete. You can try again."
                    }
                    return
                }
                self.callbackArrived(callback.absoluteString)
            }
        }
        session.presentationContextProvider = self
        // Not ephemeral, which is the default and is stated because it is a decision: the
        // session shares the browser's cookies, so a user already signed in to the provider is
        // not made to sign in again. It is unrelated to consent — the profile asks for that
        // every time with `prompt=consent`, which is what makes a refresh token arrive on a
        // re-add rather than only on the first one.
        session.prefersEphemeralWebBrowserSession = false
        self.session = session
        guard session.start() else {
            status.stringValue = "Sift could not open a browser for the sign-in."
            self.session = nil
            return
        }
    }

    // MARK: FR-1's server sign-in

    /// The server form: an address, a user name and a password, and the button that adds them.
    /// Hidden until a kind added by password is chosen.
    private func buildPasswordForm() {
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
                nowhere else. The password is kept in your keychain. A server on your own \
                network or VPN works too.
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

    private func showPasswordForm(for choice: Choice) {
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
                                        outcome: outcome, address: SiftText.string(address))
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
    private func signInAnswered(outcome: UInt32, address: String) {
        guard let name = signingIn, !finished else { return }
        signingIn = nil
        progress.stopAnimation(nil)
        let server = serverField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let user = userField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard outcome == UInt32(SIFT_SIGN_IN_ADDED) else {
            setFormLocked(false)
            status.stringValue = AddAccountWindow.signInFailure(
                outcome, host: AddAccountWindow.host(of: server),
                kind: passwordChoice.map { AddAccountWindow.label(for: $0.displayKey) } ?? "mail")
            // Read out rather than only redrawn: the answer arrives while the person may be
            // anywhere else on the screen.
            NSAccessibility.post(
                element: status, notification: .announcementRequested,
                userInfo: [.announcement: status.stringValue, .priority: NSAccessibilityPriorityLevel.high.rawValue])
            window?.makeFirstResponder(
                outcome == UInt32(SIFT_SIGN_IN_PASSWORD_REFUSED) ? passwordField : serverField)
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

    /// The host a person typed, for a sentence — the address without its scheme or slash.
    private static func host(of server: String) -> String {
        var host = server
        for prefix in ["https://", "http://"] where host.lowercased().hasPrefix(prefix) {
            host = String(host.dropFirst(prefix.count))
        }
        while host.hasSuffix("/") { host.removeLast() }
        return host.isEmpty ? "the server" : host
    }

    /// Sift's words for a sign-in the server did not accept — D-56 keeps them here, out of the
    /// core, which says only which of its closed set of outcomes it was.
    static func signInFailure(_ outcome: UInt32, host: String, kind: String) -> String {
        switch outcome {
        case UInt32(SIFT_SIGN_IN_NAME_UNRESOLVED):
            return """
                Sift could not find \(host). Check the address, or connect to the VPN or network \
                that reaches it.
                """
        case UInt32(SIFT_SIGN_IN_UNREACHABLE):
            return """
                Sift found \(host) but could not connect to it. The server may be down, or only \
                reachable from another network.
                """
        case UInt32(SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED):
            return """
                The certificate \(host) presented is not trusted by this Mac, so Sift did not \
                send your password. If the server uses its own certificate, trust it in \
                Keychain Access first.
                """
        case UInt32(SIFT_SIGN_IN_NOT_A_SERVER):
            return """
                \(host) answered, but not as a \(kind) server. Check the address \u{2014} it is \
                the server's own address, not a web page.
                """
        case UInt32(SIFT_SIGN_IN_PASSWORD_REFUSED):
            return "\(host) refused that user name and password. Check them and try again."
        case UInt32(SIFT_SIGN_IN_SERVER_TROUBLE):
            return "\(host) is having trouble of its own right now. Try again in a few minutes."
        case UInt32(SIFT_SIGN_IN_NOT_STORED):
            return """
                \(host) accepted the sign-in, but Sift could not save the account. Try again, \
                or choose another name for it.
                """
        default:
            return "Sift could not connect to \(host). Check the address and try again."
        }
    }

    /// The callback, from the authentication session or from the registered URI scheme.
    ///
    /// **Not a socket.** NFR-24 admits none for any purpose. The session above is the route a
    /// sign-in started here takes; this stays reachable from `application(_:open:)` because the
    /// bundle still registers the scheme under D-109 and a callback arriving that way should be
    /// answered rather than dropped.
    func callbackArrived(_ url: String) {
        // One completion at a time: a second callback while the first is being redeemed is for
        // the same flow, whose verifier the first already spent.
        guard completing == nil, added == nil, !finished else { return }
        let name = chosenName()
        // **Asked, not made** (#271). The code is redeemed at the provider's token endpoint and
        // the mailbox's address asked for on the layer's worker; the answer arrives through the
        // callback on a later turn of the loop. This screen is retained for the request and
        // released by the one answer the layer guarantees it.
        let context = Unmanaged.passRetained(self).toOpaque()
        var ticket: UInt64 = 0
        let status = SiftText.withBytes(url) { urlPtr, urlLen in
            SiftText.withBytes(name) { namePtr, nameLen in
                sift_request_authorization(
                    UnsafeMutablePointer(app), urlPtr, urlLen, namePtr, nameLen,
                    { context, ticket, status, account in
                        guard let context else { return }
                        let me = Unmanaged<AddAccountWindow>.fromOpaque(context)
                            .takeRetainedValue()
                        // **Receive, record, return** — D-48.
                        me.authorizationAnswered(ticket: ticket, status: status, account: account)
                    },
                    context, &ticket)
            }
        }
        guard status == Ok else {
            Unmanaged<AddAccountWindow>.fromOpaque(context).release()
            self.status.stringValue = "That sign-in did not complete. You can try again."
            return
        }
        completing = (ticket, name)
        setCompleting(true)
        self.status.stringValue = "Finishing the sign-in\u{2026}"
    }

    /// Lock the screen while a sign-in completes, and unlock it when it is answered.
    private func setCompleting(_ busy: Bool) {
        for button in connectButtons { button.isEnabled = !busy }
        nameField.isEnabled = !busy
        if busy {
            completingProgress.startAnimation(nil)
        } else {
            completingProgress.stopAnimation(nil)
        }
    }

    /// The answer to `callbackArrived`, on the main loop.
    private func authorizationAnswered(ticket: UInt64, status: SiftStatus, account: SiftId) {
        guard let pending = completing, pending.ticket == ticket else { return }
        completing = nil
        setCompleting(false)
        guard status == Ok else {
            // A callback whose state matches no flow in progress is answered as failed and
            // nothing else at the layer — any local process can invoke a registered scheme, so a
            // message here would tell an attacker their guess was received.
            guard !finished else { return }
            self.status.stringValue = "That sign-in did not complete. You can try again."
            NSAccessibility.post(
                element: self.status, notification: .announcementRequested,
                userInfo: [.announcement: self.status.stringValue,
                           .priority: NSAccessibilityPriorityLevel.high.rawValue])
            return
        }
        // **The first sync is asked for here**, so the account a person just signed in to
        // fills now rather than at the wheel's next aligned fire, up to a minute away.
        //
        // It returns at once: the walk runs on the layer's worker (D-19, #49), and what it
        // finds arrives through D-48's hop like every other delivery. Asked even where the
        // screen was closed meanwhile: the account was added either way.
        _ = SiftText.withBytes(pending.name) { ptr, len in
            sift_sync_account(UnsafeMutablePointer(app), ptr, len)
        }
        if finished {
            onAdded(pending.name)
            return
        }
        self.status.stringValue = "Signed in. Fetching your mail\u{2026}"
        finish(added: true, signedIn: pending.name)
    }

    /// The label to add the account under.
    ///
    /// Empty is a name too, and it is the one that would make the account unnameable — so it
    /// is defaulted rather than refused. A person who typed nothing gets something they can
    /// rename later, not a dialog telling them what they did wrong.
    ///
    /// **Never one already in use.** The layer refuses a second account under a label, and it
    /// refuses *after* the provider has issued a grant — so a second "Mail", or a re-sign-in
    /// under the name of the account it replaces, used to consume the consent and add nothing.
    /// A taken name is numbered instead: two mailboxes a person can tell apart in the sidebar.
    private func chosenName() -> String {
        let typed = nameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let wanted = typed.isEmpty ? "Mail" : typed
        let taken = Set(Account.all(app: app).map(\.name))
        guard taken.contains(wanted) else { return wanted }
        var n = 2
        while taken.contains("\(wanted) \(n)") { n += 1 }
        return "\(wanted) \(n)"
    }

    @objc private func useFixtures() {
        var id = SiftId.zero
        let label = nameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            .isEmpty ? "fixtures" : chosenName()
        let added = SiftText.withBytes(label) { ptr, len in
            sift_add_replayed_account(UnsafeMutablePointer(app), ptr, len, &id) == Ok
        }
        guard added else {
            status.stringValue = "The recorded mailbox could not be opened."
            return
        }
        _ = SiftText.withBytes(label) { ptr, len in
            sift_sync_account(UnsafeMutablePointer(app), ptr, len)
        }
        finish(added: true)
    }
}


// MARK: - Where the authentication session puts its window

extension AddAccountWindow: ASWebAuthenticationPresentationContextProviding {
    /// Sift launches as an accessory, and an accessory presenting a sheet on no window puts it
    /// somewhere the user cannot reach. This screen always has a window, and it is the right
    /// one: the sign-in belongs to the account being added.
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        window ?? NSApp.keyWindow ?? NSWindow()
    }
}

// MARK: - A window the user closed is a flow they left

extension AddAccountWindow: NSWindowDelegate {
    /// The close button, in the window frame. Without this the controller would be held after
    /// its screen had gone, and the next `Add Account` would raise a window nobody can see.
    func windowWillClose(_ notification: Notification) {
        if let added {
            finish(added: true, signedIn: added)
        } else {
            finish(added: false)
        }
    }
}
