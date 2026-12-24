import AppKit
import CSift

extension ApplicationShell {
    @objc func openMainWindow() {
        // "Open Sift" means *show me Sift*, and it is reachable from the tray, from the
        // application menu and from FR-23's notification. Windows are plural by design, but a
        // second identical window ordered in on top of the first is not plurality — it is one
        // more live observation per click, and on screen it looks like nothing happened.
        // Opening a genuinely new window is a distinct action and will need a distinct verb.
        if let existing = windows.last {
            existing.raise()
            DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
            return
        }

        guard let app else { return }
        let window = MainWindowController(app: app)
        window.onInvoke = { [weak self] id in self?.invoke(id) }
        window.onClose = { [weak self, weak window] in
            guard let window else { return }
            self?.forget(window)
        }
        windows.append(window)

        // Raise the policy *before* the window is ordered in. Putting Sift in the dock and the
        // application switcher is what makes it findable at all, and a window ordered in while
        // the process is still an accessory is a window the activation machinery treats as
        // belonging to something the user cannot switch to.
        syncActivationPolicy()
        window.show()

        // And activate on the next turn of the loop rather than in this one. A policy change is
        // not complete until the current turn ends, so activating inline is activating something
        // the system still considers an accessory — it is accepted and does nothing, which is
        // exactly how "it launched, and nothing came to the front" happens.
        DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
    }

    /// A window shell is finished with.
    ///
    /// Not bookkeeping: this array is what `syncActivationPolicy` reads, so a shell left in it
    /// after its window closed would hold Sift in the dock with nothing on screen — and it
    /// would hold the shell itself alive along with everything L1 and L3 expect a closing
    /// window to release.
    private func forget(_ shell: MainWindowController) {
        windows.removeAll { $0 === shell }
        syncActivationPolicy()
    }

    /// `main.swift` starts the process as an accessory and says it is one *"until one opens"*.
    /// This is where that stops being a comment.
    ///
    /// The dock reflects whether a window exists, and closing the last one returns Sift to the
    /// menu bar rather than quitting it — FR-25, which
    /// `docs/architecture/process-model.md` calls the single most likely source of user
    /// distrust in the whole design, and which is only credible if the user can *see* the
    /// difference between a closed window and a quit application.
    func syncActivationPolicy() {
        NSApp.setActivationPolicy(hasVisibleWindow ? .regular : .accessory)
    }

    /// Whether any window this shell owns is on screen.
    ///
    /// **Not just the main ones.** Reading `windows` alone was survivable while the only way
    /// to empty it was a user closing a window by hand — they were looking at the window they
    /// closed. L3 empties it without a gesture, and it can do so while Settings, the runtime
    /// panel, the message-debug window or the add-account flow is open: Sift would drop out of
    /// the dock and the switcher with one of its own windows still visible, which the comment
    /// on the policy change calls a window "the activation machinery treats as belonging to
    /// something the user cannot switch to". There would then be no way back to it.
    private var hasVisibleWindow: Bool {
        if !windows.isEmpty { return true }
        let auxiliary: [NSWindow?] = [
            addAccount?.window,
            settingsWindow?.window,
            runtimePanel?.window,
            debugWindow?.window,
        ]
        if auxiliary.contains(where: { $0?.isVisible == true }) { return true }
        return standaloneReaders.contains { $0.window?.isVisible == true }
    }

    /// The tray's one pause control, which is a toggle rather than a second verb.
    @objc func pauseSync() {
        invoke(everyAccountPaused() ? "app.resume-sync" : "app.pause-sync")
    }

    /// Whether every account is paused. **Vacuously false with no accounts**: there is nothing
    /// paused, and offering to resume nothing is worse than offering to pause nothing.
    private func everyAccountPaused() -> Bool {
        guard let app else { return false }
        let accounts = Account.all(app: app)
        return !accounts.isEmpty && accounts.allSatisfy { $0.condition == Annunciator.pausedByUser }
    }

    /// Pause or resume every account.
    ///
    /// **It was invoked across the boundary and did nothing.** `app.pause-sync` is in D-98's
    /// register with no intent behind it, so the tray item and the menu entry both reported
    /// success and changed nothing — and there was no account-scoped storage for the flag to
    /// live in either.
    func setPaused(_ paused: Bool) {
        guard let app else { return }
        let value = paused ? "true" : "false"
        let key = "sync.paused"
        for account in Account.all(app: app) {
            _ = SiftText.withBytes(account.name) { namePtr, nameLen in
                SiftText.withBytes(key) { keyPtr, keyLen in
                    SiftText.withBytes(value) { valuePtr, valueLen in
                        sift_set_account_setting(
                            UnsafeMutablePointer(app), namePtr, nameLen, keyPtr, keyLen,
                            valuePtr, valueLen)
                    }
                }
            }
        }
        // The badge is what says it took. D-49 draws the worst condition across every account,
        // and a pause the user asked for is one of the eight.
        for window in windows { window.refreshAccounts() }
        refreshTrayState()
    }

    /// The menu-bar item, saying what is true of the accounts behind it.
    ///
    /// **The always-on surface has to be able to say something.** FR-22 makes this the surface
    /// that is there when no window is, and D-49 requires the worst condition reach the user —
    /// so an envelope that looks identical whether five accounts are healthy or one needs
    /// signing in is a badge that has already failed.
    func refreshStatusItem() {
        guard let app, let button = statusItem?.button else { return }
        var out = SiftAnnunciator()
        guard sift_annunciator(UnsafeMutablePointer(app), &out) == Ok else { return }
        let state = Annunciator.State(
            condition: out.condition,
            accounts: out.accounts,
            asksSomething: out.asks_something_of_the_user != 0,
            reachesTheUserWithoutAWindow: out.reaches_the_user_without_a_window != 0)
        // `healthy` has no appearance, because it draws nothing — which here means the
        // envelope Sift has always had.
        // Set again below where a condition names its accounts; otherwise the image speaks.
        button.setAccessibilityLabel(nil)
        guard let look = Annunciator.appearance(state) else {
            button.image = NSImage(systemSymbolName: "envelope", accessibilityDescription: "Sift")
            button.contentTintColor = nil
            button.toolTip = "Sift"
            return
        }
        let words = Annunciator.words(state)
        button.image = NSImage(
            systemSymbolName: look.symbol, accessibilityDescription: words.title)
        // Colour is the second signal rather than the only one: the symbol changes too, so
        // the badge still says something to a person who cannot tell two tints apart.
        button.contentTintColor = look.colour
        button.toolTip = words.title
        // #250 — an unreachable or refusing server is one account's, so the menu-bar item
        // names which.
        if state.condition == Annunciator.serverUnreachable
            || state.condition == Annunciator.accessRefused
        {
            let names = Account.all(app: app)
                .filter { $0.condition == state.condition }
                .map(\.name)
            if !names.isEmpty {
                button.toolTip = "\(words.title): \(names.joined(separator: ", "))"
                button.setAccessibilityLabel(button.toolTip)
            }
        }
    }

    /// The tray offers the verb that is not currently true.
    ///
    /// A menu that always says "Pause syncing" beside a paused account is a menu that lies
    /// about the state it is offering to change.
    func refreshTrayState() {
        let paused = everyAccountPaused()
        let item = statusItem?.menu?.items.first { $0.action == #selector(pauseSync) }
        item?.title = paused ? "Resume syncing" : "Pause syncing"
        refreshStatusItem()
    }
    /// The menu items' selector. It only names the action; `invoke` owns what quitting does.
    @objc func quit() { invoke("app.quit") }

    /// **The account-less state is the add-account flow**, not an empty inbox with a hint in
    /// it. So first run is a screen, and this is where it opens.
    ///
    /// It is also where `Add Account…` arrives, which is the whole difference between a flow a
    /// user can reach once and one they can reach whenever they want another mailbox. D-97
    /// gives the two cases different frames and the same screen: a window of its own when
    /// there is nothing to attach to, a sheet on the window that asked otherwise.
    ///
    /// `replacing` is the account FR-2's re-authentication prompt was about, where the flow
    /// began there. D-89 makes the sign-in a new account either way; what it changes is that
    /// the person is told so first, and offered removal of the old one when it completes.
    func beginAddAccount(replacing: SiftId? = nil) {
        guard let app else { return }
        let old = replacing.flatMap { id in
            Account.all(app: app).first { $0.id.same(as: id) }
        }
        if let existing = addAccount {
            // A flow already open is raised, not restarted — but a "Sign In Again…" that
            // arrives while it is up still has to become the replace flow, or the person is
            // never told the sign-in adds a new account and is never offered removal of the
            // old one when it completes.
            if let old {
                addAccountReplacing = old.id
                existing.retarget(replacing: old.name)
            }
            existing.raise()
            return
        }
        addAccountReplacing = old?.id
        let window = AddAccountWindow(
            app: app,
            replacing: old?.name,
            onAdded: { [weak self] signedIn in
                // FR-23's permission, asked **here**: the account's first sync has just been
                // requested, so the prompt arrives attached to the mail it is about rather than
                // at a launch that has nothing to say yet. Asked once; an answer either way is
                // never asked again.
                NewMailNotifier.shared.requestAuthorizationIfUndecided()
                self?.openMainWindow()
                // The sidebar is where the account has to appear, and it is asked rather
                // than told: the list it draws is the layer's.
                self?.windows.forEach { $0.refreshAccounts() }
                self?.settingsWindow?.reload()
                // The replace half of re-authentication, **after** the sign-in rather than
                // before it: removing first would leave a person whose sign-in then failed
                // with neither account. Warned rather than refused, as D-89 requires — two
                // accounts on one mailbox is a configuration Sift cannot tell from a mistake.
                // Read from the shell rather than captured here: a later "Sign In Again…" may
                // have retargeted this flow while it was open.
                guard let added = signedIn else { return }
                if let replaced = self?.addAccountReplacing {
                    DispatchQueue.main.async { self?.offerReplacement(of: replaced) }
                } else {
                    // D-89 from `Add Account…`: the same question, asked only where the
                    // provider's own answer says the mailbox is one Sift already has.
                    DispatchQueue.main.async { self?.warnIfAlreadyConfigured(added) }
                }
            },
            onDismissed: { [weak self] in
                self?.addAccount = nil
                self?.addAccountReplacing = nil
                // First run with nothing added leaves no window, and an accessory with no
                // window is one the dock does not show. Put the policy back where the window
                // count says it should be rather than leaving Sift stranded as regular.
                self?.syncActivationPolicy()
            })
        addAccount = window
        // **A main window, or none.** D-97 puts this on the window that started it, and the
        // window that started it is a main window or the tray — `keyWindow` may be Settings or
        // the runtime panel, which are their own window kinds and are not what a new account
        // belongs to. Nil is the first-run frame, and it is also the honest answer when the
        // gesture came from the menu bar with every window closed.
        let host = windows.first(where: { $0.hostWindow === NSApp.keyWindow })?.hostWindow
            ?? windows.last?.hostWindow
        NSApp.setActivationPolicy(.regular)
        window.present(over: host)
        NSApp.activate(ignoringOtherApps: true)
    }

    /// **Asked, not remembered.** This was a counter starting at zero on every launch, so an
    /// account added in a previous run was invisible to the next one: the container had the
    /// mail and the queue, and the first-run screen was drawn over them anyway. The layer knows
    /// how many accounts the container holds, because it is what opened it.
    func hasAnyAccount() -> Bool {
        guard let app else { return false }
        return sift_account_count(UnsafeMutablePointer(app)) > 0
    }

    /// D-65's recorded corpus, as an account.
    ///
    /// **Off unless asked for.** This is how Sift is driven, and looked at, before a real
    /// mailbox is ever connected: a real adapter over recorded exchanges, with no network, no
    /// credential and nobody's mail in it. It is gated on the environment rather than on a
    /// build configuration so that the thing being looked at is the shipping binary.
    func addFixtureAccountIfAsked() {
        guard ProcessInfo.processInfo.environment["SIFT_FIXTURES"] != nil, let app else { return }
        let label = "fixtures"
        var id = SiftId.zero
        let bytes = Array(label.utf8)
        let added = bytes.withUnsafeBufferPointer { p in
            sift_add_replayed_account(UnsafeMutablePointer(app), p.baseAddress, p.count, &id)
        }
        guard added == Ok else { return }
        // Returns at once: the walk runs on the layer's worker (D-19, #49), and the rows it
        // brings in arrive through D-48's hop.
        _ = bytes.withUnsafeBufferPointer { p in
            sift_sync_account(UnsafeMutablePointer(app), p.baseAddress, p.count)
        }
    }

    /// The OAuth clients this bundle was built with, one `kind=client` per line, or the empty
    /// string where there are none.
    ///
    /// **Copied, not read.** The keys are the register's opaque kind strings and this shell
    /// never looks at one: it hands the pairs to the core, which decides which kinds exist, and
    /// asks the core back through `sift_providers` which ones it can offer. A build with none
    /// is a legitimate state: it runs against the recorded corpus and says so. The dictionary
    /// is written by the build from `shells/macos/oauth-client.<kind>.txt`.
    static var configuredClients: String {
        let clients =
            Bundle.main.object(forInfoDictionaryKey: "SiftOAuthClients") as? [String: String] ?? [:]
        return clients
            .filter { !$0.key.isEmpty && !$0.value.isEmpty }
            .sorted { $0.key < $1.key }
            .map { "\($0.key)=\($0.value)" }
            .joined(separator: "\n")
    }

    /// Every URI scheme this bundle's `CFBundleURLTypes` claims.
    ///
    /// **The fact the layer is given.** Read from the running bundle rather than from what the
    /// build intended, because the two disagreeing is exactly the failure this replaced — a
    /// bundle whose Info.plist key expanded to nothing is a bundle with the key *removed*, and
    /// nothing said so until a browser did.
    static func claimedURLSchemes() -> [String] {
        let types = Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes") as? [[String: Any]]
        return (types ?? [])
            .compactMap { $0["CFBundleURLSchemes"] as? [String] }
            .flatMap { $0 }
            .filter { !$0.isEmpty }
    }

    /// The container the application's files live under.
    ///
    /// Application Support rather than Caches, because the layout MUST NOT live anywhere the
    /// operating system may purge on its own. Under the sandbox this already resolves inside
    /// the app's own container; outside it, the bundle identifier keeps it to itself.
    static func containerRoot() -> String? {
        guard
            let base = FileManager.default.urls(
                for: .applicationSupportDirectory, in: .userDomainMask
            ).first
        else { return nil }
        let root = base.appendingPathComponent("net.justinchung.sift", isDirectory: true)
        do {
            try FileManager.default.createDirectory(
                at: root, withIntermediateDirectories: true
            )
        } catch {
            return nil
        }
        return root.path
    }

    /// The startup alert. Names what refused where the layer said (#231), and returns whether
    /// the person chose to set the registry aside, which is offered only where the layer said
    /// that loses nothing.
    @discardableResult
    func present(startupFailure status: SiftStatus, refused: SiftOpenRefused? = nil) -> Bool {
        // This alert is the only thing Sift puts on screen on this path, and an accessory
        // application has no dock icon and no switcher entry — so a modal it runs can sit
        // behind whatever is frontmost with no ordinary way to reach it. Becoming regular and
        // activating first is the difference between a reported failure and a silent one,
        // which is the whole complaint this shell has just finished answering.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        let alert = NSAlert()
        // D-56: the layer returns identified states and **this shell supplies every word**.
        // No user-visible string crosses the boundary, which is what makes NFR-51's locale
        // awareness and the second shell possible without the layer knowing a language.
        let reason = refused.flatMap { status == Panicked ? nil : Self.refusalText($0.reason) }
        alert.messageText = status == Panicked
            ? "Sift could not start, and the failure was not one it anticipated."
            : reason ?? "Sift could not start."
        let setAside = reason != nil && refused?.can_set_aside == 1
            && refused?.reason == SiftOpenRefusal(SiftOpenRefusal_REGISTRY)
        var informative = reason == nil
            ? "No mail has been changed or lost."
            : "Sift could not start. No mail has been changed or lost."
        if setAside {
            informative += " No account\u{2019}s mail is stored beside the file, so Sift can"
                + " set it aside and start with no accounts. The file is renamed and kept in"
                + " Sift\u{2019}s folder, not deleted."
            alert.addButton(withTitle: "Set Aside and Start")
            alert.addButton(withTitle: "Not Now")
        } else if refused?.reason == SiftOpenRefusal(SiftOpenRefusal_REGISTRY) {
            informative += " Accounts\u{2019} mail is stored beside it, so Sift leaves"
                + " everything where it is."
        }
        alert.informativeText = informative
        return alert.runModal() == .alertFirstButtonReturn && setAside
    }

    /// What refused the open, in the shell's words (D-56). `nil` for none the layer named.
    private static func refusalText(_ reason: SiftOpenRefusal) -> String? {
        switch reason {
        case SiftOpenRefusal(SiftOpenRefusal_ROOT):
            return "Sift could not make its folder."
        case SiftOpenRefusal(SiftOpenRefusal_CREDENTIAL_STORE):
            return "Sift could not read its key from your keychain."
        case SiftOpenRefusal(SiftOpenRefusal_REGISTRY):
            return "Sift could not open the file that records your accounts."
        case SiftOpenRefusal(SiftOpenRefusal_ACCOUNT_KEY):
            return "Sift could not read an account\u{2019}s key from your keychain."
        case SiftOpenRefusal(SiftOpenRefusal_ACCOUNT_STORE):
            return "Sift could not open an account\u{2019}s stored mail."
        case SiftOpenRefusal(SiftOpenRefusal_JOURNAL):
            return "Sift could not read an account\u{2019}s waiting changes."
        default:
            return nil
        }
    }
}

// MARK: - Every window that holds the layer (#366)

extension ApplicationShell {
    /// Every window controller holding its own copy of the layer's pointer, in the order a quit
    /// closes them. **A new kind of window that takes the pointer belongs here.** The add-account
    /// flow is first because it may be a sheet on a main window.
    var layerHolders: [LayerHolder] {
        let first: [LayerHolder?] = [addAccount]
        let last: [LayerHolder?] = [settingsWindow, runtimePanel, debugWindow, palette]
        return first.compactMap { $0 } + standaloneReaders + windows + last.compactMap { $0 }
    }
}

extension MainWindowController: LayerHolder {
    var heldWindow: NSWindow? { hostWindow }

    /// The list's observation is **discarded, not cancelled**: D-70 forbids a quit waiting on
    /// D-48's cancellation, and the observation ends with the layer. With no pointer the list's
    /// own `cancel`, from the close and from its `deinit`, does nothing.
    func letGoOfLayer() {
        quitting = true
        // Closing ends an edit in the search field, which must not start a search: that would
        // hand the list its pointer back.
        searchField.target = nil
        list.app = nil
        reader.letGoOfLayer()
    }
}

extension StandaloneReader: LayerHolder {
    var heldWindow: NSWindow? { window }
    func letGoOfLayer() { reader.letGoOfLayer() }
}

extension ReaderViewController {
    /// D-70's "tear down the body view", while the layer is still there to revoke its token:
    /// the body view's own `deinit` closes a document it still has open. Then nothing is shown,
    /// which forgets the pointer, the dwell and every answer still on its way.
    func letGoOfLayer() {
        closeBody(.offScreen)
        render(nil, app: nil)
        relay.app = nil
    }
}

extension AddAccountWindow: LayerHolder {
    var heldWindow: NSWindow? { window }
}

// These four call the layer only from their controls, and closing takes the controls away.

extension SettingsWindow: LayerHolder {
    var heldWindow: NSWindow? { window }
    func letGoOfLayer() {}
}

extension RuntimePanel: LayerHolder {
    var heldWindow: NSWindow? { window }
    func letGoOfLayer() {}
}

extension MessageDebugWindow: LayerHolder {
    var heldWindow: NSWindow? { window }
    func letGoOfLayer() {}
}

extension CommandPalette: LayerHolder {
    var heldWindow: NSWindow? { window }
    func letGoOfLayer() {}
}
