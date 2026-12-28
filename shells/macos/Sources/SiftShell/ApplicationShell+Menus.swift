import AppKit
import CSift
import ServiceManagement

extension ApplicationShell {
    // MARK: - The always-on surface

    func installStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = NSImage(systemSymbolName: "envelope", accessibilityDescription: "Sift")

        let menu = NSMenu()
        // The minimum FR-22 requires: open, quit, and pause sync.
        menu.addItem(withTitle: "Open Sift", action: #selector(openMainWindow), keyEquivalent: "")
        // `refreshStatusItem` hides whichever of the two would change nothing.
        menu.addItem(withTitle: "Pause syncing", action: #selector(pauseSync), keyEquivalent: "")
        menu.addItem(withTitle: "Resume syncing", action: #selector(resumeSync), keyEquivalent: "")
            .isHidden = true
        menu.addItem(.separator())
        // Background residency, through the platform's own per-user mechanism
        // (`docs/architecture/process-model.md`, Lifecycle). Here rather than in Settings
        // because it is a fact about the process, not about an account, and because this is
        // the surface that exists when no window does.
        menu.addItem(withTitle: "Open at Login", action: #selector(toggleLoginItem), keyEquivalent: "")
        menu.addItem(.separator())
        // Deliberately worded as the distinct thing it is. Neither action may be the silent
        // consequence of the other.
        menu.addItem(withTitle: "Quit Sift entirely", action: #selector(quit), keyEquivalent: "q")
        for item in menu.items { item.target = self }
        // Asked each time the menu opens, because the user can remove the item in System
        // Settings while Sift runs and nothing tells the process it happened.
        menu.delegate = self
        item.menu = menu
        statusItem = item
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard menu === statusItem?.menu,
              let item = menu.items.first(where: { $0.action == #selector(toggleLoginItem) })
        else { return }
        switch LoginItem.status {
        case .enabled:
            item.state = .on
            item.title = "Open at Login"
        case .requiresApproval:
            // Registered, and held until the user allows it. Saying "on" would be the menu
            // lying about the state it offers to change.
            item.state = .mixed
            item.title = "Open at Login (allow in System Settings…)"
        default:
            item.state = .off
            item.title = "Open at Login"
        }
    }

    /// Register or unregister the application itself as a login item.
    ///
    /// **Opt-in, never registered on the user's behalf.** Starting at login is a standing
    /// claim on the user's machine, and the platform notifies the user when an application
    /// adds one; doing it silently at first launch is the kind of residency a user did not
    /// choose and would read as the distrust FR-25 exists to prevent.
    @objc private func toggleLoginItem() {
        switch LoginItem.status {
        case .enabled:
            if case .failure(let error) = LoginItem.unregister() {
                // The same rule as registering: a tick that survives the click needs a reason.
                presentLoginItemFailure("Sift could not stop opening at login.", error)
            }
        case .requiresApproval:
            // Already registered; the one step left is the user's, in System Settings.
            SMAppService.openSystemSettingsLoginItems()
        default:
            switch LoginItem.register() {
            case .success(.requiresApproval):
                SMAppService.openSystemSettingsLoginItems()
            case .success:
                break
            case .failure(let error):
                // Said, not swallowed: a menu item that stays unticked after a click, with no
                // reason given, is indistinguishable from one that did nothing.
                presentLoginItemFailure("Sift could not be set to open at login.", error)
            }
        }
    }

    private func presentLoginItemFailure(_ message: String, _ error: Error) {
        let alert = NSAlert()
        alert.messageText = message
        alert.informativeText = error.localizedDescription
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }

    /// The application menu. Deliberately the same verbs as the tray, plus the window
    /// commands the platform expects to find here.
    ///
    /// "Quit Sift entirely" is worded identically in both places for the reason FR-25 gives:
    /// closing a window and quitting are distinct actions, and neither may be the silent
    /// consequence of the other. Two different words for one of them would undo that.
    func installApplicationMenu() {
        let applicationMenu = NSMenu()
        applicationMenu.addItem(withTitle: "Open Sift", action: #selector(openMainWindow), keyEquivalent: "")
        applicationMenu.addItem(withTitle: "Pause syncing", action: #selector(pauseSync), keyEquivalent: "")
        applicationMenu.addItem(withTitle: "Resume syncing", action: #selector(resumeSync), keyEquivalent: "")
        applicationMenu.addItem(.separator())
        applicationMenu.addItem(withTitle: "Quit Sift entirely", action: #selector(quit), keyEquivalent: "q")
        for item in applicationMenu.items { item.target = self }

        // Left untargeted on purpose: these travel the responder chain to whichever window is
        // key, which is the only correct answer when windows are plural.
        let windowMenu = NSMenu(title: "Window")
        windowMenu.addItem(withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        windowMenu.addItem(
            withTitle: "Minimize",
            action: #selector(NSWindow.performMiniaturize(_:)),
            keyEquivalent: "m"
        )

        let mainMenu = NSMenu()
        // The first submenu is the application menu, and the platform titles it itself.
        let applicationItem = NSMenuItem()
        applicationItem.submenu = applicationMenu
        mainMenu.addItem(applicationItem)

        let windowItem = NSMenuItem()
        windowItem.submenu = windowMenu
        mainMenu.addItem(windowItem)

        NSApp.mainMenu = mainMenu
        NSApp.windowsMenu = windowMenu
    }

    /// Replace the bootstrap menu with one built from the register.
    ///
    /// The reconciliation is checked rather than assumed. An action the layer offers that this
    /// shell binds to nothing is a capability the user cannot reach; one bound here that the
    /// layer does not have is an item that fails when pressed. Neither is tolerable, and
    /// neither announces itself, so the check runs at every launch and the disagreement is
    /// reported where a developer will see it rather than swallowed.
    func installRegisterMenu() {
        guard let app else { return }
        let bar = MenuBar(app: app) { [weak self] id in self?.invoke(id) }
        let (unbound, unknown) = bar.install()
        menuBar = bar
        palette = CommandPalette(app: app) { [weak self] id in self?.invoke(id) }

        #if DEBUG
        if !unbound.isEmpty || !unknown.isEmpty {
            let alert = NSAlert()
            alert.messageText = "The menu and the action register disagree."
            alert.informativeText = """
                Actions the layer offers with no menu item: \(unbound.joined(separator: ", "))
                Menu items the layer does not know: \(unknown.joined(separator: ", "))
                """
            alert.runModal()
        }
        #endif
    }

    /// Whether a preference-gated surface is on. D-101 has both off by default.
    func settingIsOn(_ key: String) -> Bool {
        guard let app else { return false }
        var rows = SiftRows_SiftSetting()
        guard sift_settings(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            return false
        }
        for index in 0..<rows.len where SiftText.string(ptr[index].key) == key {
            return SiftText.string(ptr[index].value) == "true"
        }
        return false
    }
}
