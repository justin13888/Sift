import AppKit
import CSift
import CryptoKit
import Darwin
import Network
import ServiceManagement

/// The shell that is resident for the life of the process.
///
/// D-1 makes this native rather than a web UI, and the three arguments are in stated
/// priority: idle energy first — a native view hierarchy with nothing invalidated *does
/// nothing* — then scroll at scale, then memory, which D-1 itself calls the weakest of the
/// three and a hypothesis rather than a measurement.
///
/// It owns the tray item, the application menu, notification delivery and D-67's eight host
/// callbacks. It holds **no view hierarchy, no window, and nothing authoritative** — which is
/// what makes L3 safe: destroying every window shell loses nothing only the network could
/// restore.
///
/// L3 destroys every window shell and **not** this one. Removing the always-on surface would
/// leave the application unreachable, and a resident process the user can only kill is worse
/// than one that used more memory.
final class ApplicationShell: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var app: OpaquePointer?
    /// The layer while its container is being opened (#271): initialized, and not yet `app`,
    /// because until the open is answered it holds no accounts and nothing may change it.
    /// Kept so a quit during the open still shuts it down.
    private var opening: OpaquePointer?

    /// The container path's bytes. The layer copies during `sift_initialize`; this simply
    /// keeps them alive for the duration of that call.
    private var containerRoot: [UInt8] = []

    /// The same, for the two facts the layer is given about this bundle's OAuth configuration.
    private var oauthClients: [UInt8] = []
    private var registeredSchemes: [UInt8] = []
    /// The platform timers the layer has asked for, by ticket.
    ///
    /// Held because a `DispatchSourceTimer` that nothing retains is cancelled when it is
    /// deallocated, and a cancelled timer fires nothing — which would look exactly like a
    /// wheel that stopped. Each is removed as it fires, so this holds at most one.
    fileprivate var timers: [UInt64: DispatchSourceTimer] = [:]

    private var statusItem: NSStatusItem?
    private var windows: [MainWindowController] = []

    /// The one instance, so the C callbacks below have somewhere to arrive.
    ///
    /// D-67's callbacks are process-scoped and carry no observation, so they have no
    /// generation to be discarded by — which is precisely why the set is closed and
    /// unregistered only at shutdown.
    static let shared = ApplicationShell()

    /// A notification activation that arrived before the layer existed to answer it — FR-23 on
    /// a process launched *by* the notification. Opened as soon as there is a layer.
    private var pendingActivation: (account: SiftId, message: SiftId)?

    func applicationWillFinishLaunching(_ notification: Notification) {
        // FR-23: the notification centre's delegate, set before launch finishes, because a
        // notification that launched the process is delivered to the delegate present by then.
        NewMailNotifier.shared.install()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // FR-22's always-on surface. Not late polish: FR-25 distinguishes closing a window
        // from quitting *through this surface*, and FR-2 raises re-authentication through it
        // because Sift may be resident with nothing on screen. A resident window-less build
        // without it can be neither quit deliberately nor re-authenticated.
        installStatusItem()

        // D-93's signal, **subscribed to rather than polled**. Polling free memory is both a
        // wakeup counted against NFR-11 and a worse answer than the one the system already
        // has — it knows about pressure before free memory reflects it.
        installMemoryPressureSource()

        // A minimal bar first, so that a launch which fails before the layer exists is still
        // quittable from the keyboard — FR-24 does not allow an application that is frontmost
        // with no way out of it. The register-driven bar replaces this once there is a layer
        // to ask about availability.
        installApplicationMenu()

        var handle: UnsafeMutablePointer<SiftApp>?
        // The container is the shell's to name. The layer never computes one — under the
        // sandbox this resolves inside the app's own container, and a path derived from
        // $HOME would be wrong there and wrong again under Flatpak on the other shell.
        //
        // Application Support and not Caches: the layout MUST NOT live anywhere the
        // operating system may purge on its own, because a purge would remove blobs while
        // leaving the encrypted index referencing them.
        guard let root = Self.containerRoot() else {
            present(startupFailure: Failed)
            return
        }
        containerRoot = Array(root.utf8)
        // D-36, D-71 and D-109: **read out of the bundle, not asserted about it.** This used
        // to be `scheme_is_registered: 1` beside a comment saying the Info.plist registered
        // the scheme. A configuration shipped without it, the layer was told otherwise, and
        // the refusal that exists to happen before a browser opens could not happen at all.
        //
        // What a shell can honestly report is what its own bundle claims. Which scheme the
        // configured client requires, and whether it is among them, is the layer's to decide.
        oauthClients = Array(Self.configuredClients.utf8)
        registeredSchemes = Array(Self.claimedURLSchemes().joined(separator: "\n").utf8)
        let status = containerRoot.withUnsafeBufferPointer { bytes -> SiftStatus in
            oauthClients.withUnsafeBufferPointer { client in
                registeredSchemes.withUnsafeBufferPointer { schemes in
                    let init_ = SiftInit(
                        container_root: SiftStr(ptr: bytes.baseAddress, len: bytes.count),
                        // D-48's hop, and the shell's whole obligation for it: post it, do not
                        // run it. Running it inline would hand a callback back from inside the
                        // call that caused it, which is the reentrancy D-48 forbids.
                        schedule: { _, run, ticket in
                            DispatchQueue.main.async { run?(ticket) }
                        },
                        schedule_context: nil,
                        // D-25's platform timer, which is the one thing only a shell can do.
                        // The layer decides *when* from its own wheel; this asks the platform
                        // for a timer that is **allowed to fire late**, and that permission is
                        // the entire mechanism by which wakeups coalesce. An exact timer here
                        // would satisfy the signature and fail NFR-11.
                        arm_timer: { _, run, ticket, delayMillis, leewayMillis in
                            // **On the main queue, like `schedule` above it.** The layer may
                            // call either from a worker, and `timers` is a Swift dictionary —
                            // an insert racing the event handler's removal is heap corruption
                            // rather than a lost entry. The two closures share one contract
                            // and must share one confinement.
                            DispatchQueue.main.async {
                                let timer = DispatchSource.makeTimerSource(queue: .main)
                                timer.schedule(
                                    deadline: .now() + .milliseconds(Int(delayMillis)),
                                    leeway: .milliseconds(Int(leewayMillis))
                                )
                                timer.setEventHandler {
                                    // Released after it fires. A repeating source would be a
                                    // second schedule beside the wheel's, and the two would
                                    // disagree the moment an account was added.
                                    ApplicationShell.shared.timers.removeValue(forKey: ticket)
                                    run?(ticket)
                                }
                                ApplicationShell.shared.timers[ticket] = timer
                                timer.resume()
                            }
                        },
                        oauth_clients: SiftStr(ptr: client.baseAddress, len: client.count),
                        registered_schemes: SiftStr(ptr: schemes.baseAddress, len: schemes.count),
                        // D-35 and Q-20: measured in `main` before this object existed, and
                        // written by the layer into NFR-55's log with the launch.
                        core_dumps_disabled: Diagnostics.coreDumpsDisabled ? 1 : 0
                    )
                    return sift_initialize(hostCallbacks(), init_, &handle)
                }
            }
        }
        guard status == Ok, let handle else {
            // A caught panic is its own status, everywhere. Reporting it as an ordinary
            // failure would erase exactly the distinction D-47 insists on.
            present(startupFailure: status)
            return
        }

        // **The container opens on the layer's worker** (#271): every account's key is read
        // from the keychain and every account's files opened there, not here. The menu-bar item
        // is already up; it says Sift is starting until the open is answered, and the rest of
        // the launch happens then.
        opening = OpaquePointer(handle)
        showStarting()
        let launchedByNotification =
            notification.userInfo?[NSApplication.launchUserNotificationUserInfoKey] != nil
        var ticket: UInt64 = 0
        let asked = sift_request_open(
            handle,
            { _, _, status, _ in
                // **Receive, record, return** — D-48. The rest of the launch is next turn's.
                DispatchQueue.main.async {
                    ApplicationShell.shared.opened(status: status)
                }
            },
            nil, &ticket)
        guard asked == Ok else {
            present(startupFailure: asked)
            return
        }
        self.launchedByNotification = launchedByNotification
    }

    /// Whether the process was launched by a notification, read at launch and acted on once the
    /// container is open.
    private var launchedByNotification = false

    /// New passwords asked to be stored and not yet answered (#271), by ticket: the label of
    /// the account each is for.
    fileprivate var storingPassword: [UInt64: String] = [:]

    /// Removals asked for and not yet answered (#271), by ticket.
    fileprivate var removing: [UInt64: SiftId] = [:]

    /// The menu-bar item's starting state: the envelope, dimmed, and a tooltip that says so.
    /// "Open Sift" waits for the accounts rather than opening a window that has none.
    private func showStarting() {
        guard let button = statusItem?.button else { return }
        button.image = NSImage(
            systemSymbolName: "envelope", accessibilityDescription: "Sift is starting")
        button.appearsDisabled = true
        button.toolTip = "Sift is starting\u{2026}"
        for item in statusItem?.menu?.items ?? [] where item.action != #selector(quit) {
            item.isEnabled = false
        }
        statusItem?.menu?.autoenablesItems = false
    }

    /// The open's answer: the rest of the launch, or a refused one.
    private func opened(status: SiftStatus) {
        guard let handle = opening else { return }
        guard status == Ok else {
            // A refused launch, as it always was: an empty application over a container that
            // is there would look like the person's mail had gone.
            present(startupFailure: status)
            return
        }
        opening = nil
        app = handle
        statusItem?.button?.appearsDisabled = false
        statusItem?.menu?.autoenablesItems = true
        for item in statusItem?.menu?.items ?? [] { item.isEnabled = true }
        finishLaunching()
    }

    /// Everything a launch does once the accounts are there to read.
    private func finishLaunching() {
        installRegisterMenu()

        // D-14: the network reaches the layer from here, and only once there is a layer to
        // tell — the monitor's first answer arrives as soon as it starts.
        installPathMonitor()

        addFixtureAccountIfAsked()

        // An ordinary launch opens a window; what differs is what the window is *for*. The
        // account-less state *is* the add-account flow rather than an empty inbox, because an
        // empty inbox tells a new user the product is broken.
        //
        // **Except a launch the login item made**, with an account to be resident for: that
        // opens no window at all (below).
        //
        // **Except a launch a notification caused.** That person asked for one message, and
        // D-97's standalone reader exists so that the answer is that message rather than the
        // whole main window restoring its folders around it.
        if let pending = pendingActivation {
            pendingActivation = nil
            openNotifiedMessage(account: pending.account, message: pending.message)
        } else if launchedByNotification && hasAnyAccount() {
            // The activation itself follows on the delegate, and opens the reader.
        } else if LoginItem.launchedAtLogin() && hasAnyAccount() {
            // **Residency, which is what the login item is for.** Nobody asked for a window:
            // the platform started Sift because the user said to keep it running. It syncs,
            // applies the queue and notifies from here, holding no window's resources, and
            // the tray is how the user reaches it. With no account there is nothing to be
            // resident *for*, so that launch falls through to the add-account flow below.
        } else if hasAnyAccount() {
            openMainWindow()
        } else {
            beginAddAccount()
        }
        // The badge says what is true of the accounts the container already held. Asked once,
        // here, rather than waited for: the push exists for what changes afterwards, and a
        // shell that only had the push would draw nothing until something did.
        refreshAnnunciator()
        refreshTrayState()
    }

    /// D-36's callback, arriving through the registered URI scheme.
    ///
    /// **This is the whole of how an authorization returns.** NFR-24 admits no listening socket
    /// for any purpose, so there is no loopback redirect and nothing here binds a port — the
    /// platform's own launch machinery hands Sift the address.
    ///
    /// It is also one of only two local attack surfaces Sift has: any process running as the
    /// user can invoke a registered scheme. The layer discards a callback whose state matches
    /// no flow in progress **without comment**, and this method reports nothing either, because
    /// a message here would turn Sift into a way to find out whether a guess was received.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            addAccount?.callbackArrived(url.absoluteString)
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        // FR-25, and `docs/architecture/process-model.md` calls this the single most likely
        // source of user distrust in the whole design. Closing the last window sheds the
        // window shell; it does not quit. Sync continues, the queue continues, and the tray
        // is how the user gets back — or leaves deliberately.
        return false
    }

    func applicationWillTerminate(_ notification: Notification) {
        // D-70's teardown is bounded and flushes nothing. Nothing the user watched succeed
        // can be lost, because an intent is durably enqueued *before* it is applied
        // optimistically.
        // Cancelled before the layer goes: a source that outlives it would fire into freed
        // memory if the process lingered, and one that never fires holds its own allocation
        // for the life of the process. `sift_shutdown` abandons the tickets on its side.
        for timer in timers.values { timer.cancel() }
        timers.removeAll()
        // The same hazard, and it was left standing two lines below the comment describing it:
        // a pressure event already queued on the main loop would call into a freed layer.
        pressureSource?.cancel()
        pressureSource = nil
        pathMonitor?.cancel()
        pathMonitor = nil
        if let layer = app ?? opening { _ = sift_shutdown(UnsafeMutablePointer(layer)) }
        // Cleared, so anything that still holds this shell cannot reach a freed pointer.
        app = nil
        opening = nil
    }

    /// L3 — destroy every **window shell**, and leave the application shell.
    ///
    /// `NSApp.windows` is not this list, and the difference is the whole of the correctness
    /// here. It contains the add-account window, Settings, every standalone reader, any modal
    /// alert, and the window backing the status item — so closing all of it mid-sign-in
    /// cancels the flow through `windowWillClose`, and the user who then grants consent in
    /// the browser comes back to nothing. Removing the status item would be worse still: L3
    /// exists to leave the always-on surface standing, because a resident process the user
    /// can only kill is worse than one that used more memory.
    ///
    /// So this destroys what the shell owns and knows how to rebuild, which is the array
    /// `forget` and `syncActivationPolicy` already treat as authoritative.
    fileprivate func destroyWindowShells() {
        for shell in windows { shell.close() }
        // **Closed, then released.** `removeAll` on its own deallocates the controllers and
        // leaves their windows on screen: an ordered-in window is retained by the platform,
        // and a window controller's deallocation does not close one. The reader windows would
        // have stayed visible with their body views intact — holding the memory L3 exists to
        // release — while `Broker::shed` had just revoked their tokens, so every image in them
        // would fail with nothing able to say why. A standalone reader is the window kind
        // whose entire content is a body view, which makes it the one L3 most needs to go.
        for reader in standaloneReaders { reader.close() }
        standaloneReaders.removeAll()
    }

    /// The platform's own memory-pressure source.
    ///
    /// Held for the life of the process: a `DispatchSource` that nothing retains is cancelled
    /// when it is deallocated, and a cancelled source delivers nothing — which would look
    /// exactly like a system that never came under pressure.
    private var pressureSource: DispatchSourceMemoryPressure?

    private func installMemoryPressureSource() {
        let source = DispatchSource.makeMemoryPressureSource(
            eventMask: [.normal, .warning, .critical], queue: .main)
        source.setEventHandler { [weak self, weak source] in
            // `weak source` deliberately: capturing it strongly makes the source retain itself
            // through its own handler, so releasing the property would neither free nor cancel
            // it — and cancelling is what stops it firing into a layer that has been torn down.
            guard let self, let source, let app = self.app else { return }
            let data = source.data
            // Ordered worst-first: the mask can carry more than one bit, and the honest
            // reading of "warning and critical" is critical.
            let level: UInt32 = data.contains(.critical) ? 2 : (data.contains(.warning) ? 1 : 0)
            var tier: UInt32 = 0
            _ = sift_memory_pressure(UnsafeMutablePointer(app), level, &tier)
        }
        source.resume()
        pressureSource = source
    }

    /// D-14's macOS backend: the platform's path monitor, **subscribed to rather than polled**,
    /// for the reason the pressure source is.
    ///
    /// Held for the life of the process and cancelled before the layer goes, like the
    /// pressure source. It reports facts; the layer resolves the tier from them, so the six
    /// rows of D-58's table are decided in one place for both shells.
    private var pathMonitor: NWPathMonitor?

    private func installPathMonitor() {
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self, let app = self.app else { return }
            NetworkReport.report(path, to: app)
            // The settings window shows the tier, and it has just changed under it. Only that
            // section is redrawn: rebuilding the window would take a half-typed value with it.
            self.settingsWindow?.refreshNetwork()
            // Offline is drawn beside every account (#250), and the path is what decides it.
            for window in self.windows { window.refreshAccountStatus() }
        }
        monitor.start(queue: .main)
        pathMonitor = monitor
    }

    /// Report the current path again, so its identity is read afresh.
    ///
    /// The settings window calls this as it opens: FR-35's override is keyed on the gateway's
    /// link-layer address, and a path reported before the gateway was resolved carried no
    /// identity — re-reading it here is what lets the person override the network they are on
    /// without waiting for the path to change.
    func reportCurrentNetwork() {
        guard let app, let path = pathMonitor?.currentPath else { return }
        NetworkReport.report(path, to: app)
    }

    // MARK: - The always-on surface

    private func installStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = NSImage(systemSymbolName: "envelope", accessibilityDescription: "Sift")

        let menu = NSMenu()
        // The minimum FR-22 requires: open, quit, and pause sync.
        menu.addItem(withTitle: "Open Sift", action: #selector(openMainWindow), keyEquivalent: "")
        menu.addItem(withTitle: "Pause syncing", action: #selector(pauseSync), keyEquivalent: "")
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

    /// The application menu. Deliberately the same three verbs as the tray, plus the window
    /// commands the platform expects to find here.
    ///
    /// "Quit Sift entirely" is worded identically in both places for the reason FR-25 gives:
    /// closing a window and quitting are distinct actions, and neither may be the silent
    /// consequence of the other. Two different words for one of them would undo that.
    private func installApplicationMenu() {
        let applicationMenu = NSMenu()
        applicationMenu.addItem(withTitle: "Open Sift", action: #selector(openMainWindow), keyEquivalent: "")
        applicationMenu.addItem(withTitle: "Pause syncing", action: #selector(pauseSync), keyEquivalent: "")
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

    // MARK: - D-98's register

    private var menuBar: MenuBar?
    private var palette: CommandPalette?

    /// Replace the bootstrap menu with one built from the register.
    ///
    /// The reconciliation is checked rather than assumed. An action the layer offers that this
    /// shell binds to nothing is a capability the user cannot reach; one bound here that the
    /// layer does not have is an item that fails when pressed. Neither is tolerable, and
    /// neither announces itself, so the check runs at every launch and the disagreement is
    /// reported where a developer will see it rather than swallowed.
    private func installRegisterMenu() {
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
    private func settingIsOn(_ key: String) -> Bool {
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

    /// Invoke an action by identifier — the one path every gesture takes.
    ///
    /// D-98 makes the action set an ABI surface; the palette is a filtered view of the same
    /// register, and `sift-harness` drives the application through this same entry point
    /// rather than a test-only door. That is what makes FR-24's testability claim real.
    ///
    /// Menus, keys and the palette all arrive here, because three ways to reach an action must
    /// not be three implementations of it. The few actions the shell owns outright — opening
    /// the palette, quitting — are handled before the boundary, and everything else crosses.
    func invoke(_ id: String) {
        switch id {
        case "app.command-palette":
            palette?.present(over: NSApp.keyWindow)
            return
        case "app.quit":
            // **The one way out, and it does not come back here.** Every quit gesture — ⌘Q,
            // the tray's and the application menu's "Quit Sift entirely", the palette, the
            // restart prompt — reaches this case, and it ends in the platform's own
            // termination. Nothing is torn down here: `applicationWillTerminate` is where the
            // timers, the pressure and path sources and the layer go, so a quit the system
            // starts (log-out, the Dock) takes the same teardown as one the user asked for.
            // The selector below used to call back into this method, which called it, until
            // the stack ran out (#236).
            NSApp.terminate(nil)
            return
        case "read.open-in-standalone-reader":
            guard let row = windows.first?.selectedRow else { return }
            openStandaloneReader(row)
            return
        case "app.open-message-debug-view":
            guard let app, let row = windows.first?.selectedRow else { return }
            // Gated here rather than in the menu, so a key equivalent cannot reach past the
            // preference. D-101 has it off by default.
            guard settingIsOn("debug.message-view") else {
                let alert = NSAlert()
                alert.messageText = "Message details are turned off."
                alert.informativeText =
                    "Turn them on in Settings. They are off by default because a debug surface "
                    + "that is on by default is one whose cost nobody measured."
                alert.runModal()
                return
            }
            let window = debugWindow ?? MessageDebugWindow(app: app)
            debugWindow = window
            window.present(row)
            return
        case "app.pause-sync", "app.resume-sync":
            // **D-95 puts the pause on the account, and this menu item is over all of them.**
            // The register has one application-scoped action rather than one per account, so
            // the shell is what fans it out; the layer holds the flag, one per account, and
            // D-49 turns it into a condition the annunciator draws.
            setPaused(id == "app.pause-sync")
            return
        case "undo.last-gesture":
            // **Its own entry point, not the register's.** `undo.last-gesture` is in D-98's
            // set and has no intent behind it, so invoking it across the boundary returned
            // success and reversed nothing — which is what the undo toast was wired to. The
            // reversal acts over D-85's undo group rather than over a message, so a bulk
            // operation reverses as the one gesture FR-17 promises.
            guard let app else { return }
            var reversal = SiftGesture()
            if sift_undo_last(UnsafeMutablePointer(app), &reversal) != Ok {
                // Nothing to reverse, or nothing about it was reversible. D-98's rule for an
                // action that is not available is silence, not an alert announcing a
                // capability the user does not have.
                NSSound.beep()
                return
            }
            for window in windows { window.refreshChrome() }
            return
        case "app.add-account":
            // **The one gesture that was bound to nothing.** It reached the register, crossed
            // the boundary, found an action with no intent behind it and came back `Ok` — so
            // nothing happened and nothing said so. Adding an account is the shell's own work:
            // there is no intent for it, and the layer has no window to open.
            beginAddAccount()
            return
        case "app.remove-account":
            // FR-4. The shell's own work for the same reason adding is: there is no intent
            // behind it, and the confirmation is prose only a shell may write (D-56). The
            // account the front window is showing is offered first; the unified inbox is not
            // an account, so from there the person chooses.
            let shown = (windows.first(where: \.isKey) ?? windows.first)?.shownAccount
            confirmRemoval(of: shown.flatMap { $0.same(as: .zero) ? nil : $0 })
            return
        case "app.open-settings":
            guard let app else { return }
            let window = settingsWindow ?? SettingsWindow(app: app)
            settingsWindow = window
            window.present()
            return
        case "app.open-runtime-panel":
            guard let app else { return }
            guard settingIsOn("debug.runtime-panel") else {
                let alert = NSAlert()
                alert.messageText = "The runtime window is turned off."
                alert.informativeText =
                    "Turn it on in Settings. It is off by default, and it is where you can see "
                    + "that an account Sift is only watching has sent nothing."
                alert.runModal()
                return
            }
            let panel = runtimePanel ?? RuntimePanel(app: app)
            runtimePanel = panel
            panel.present()
            return
        case "read.next-message":
            windows.first?.moveSelection(by: 1, unreadOnly: false)
            return
        case "read.previous-message":
            windows.first?.moveSelection(by: -1, unreadOnly: false)
            return
        case "read.next-unread":
            windows.first?.moveSelection(by: 1, unreadOnly: true)
            return
        case "read.previous-unread":
            windows.first?.moveSelection(by: -1, unreadOnly: true)
            return
        case "read.expand-thread":
            windows.first?.expandThread()
            return
        case "read.collapse-thread":
            windows.first?.collapseThread()
            return
        case "navigate.focus-sidebar":
            windows.first?.focus(.sidebar)
            return
        case "navigate.focus-list":
            windows.first?.focus(.list)
            return
        case "navigate.focus-reader":
            windows.first?.focus(.reader)
            return
        case "navigate.unified-inbox":
            windows.first?.showUnifiedInbox()
            return
        case "navigate.next-account":
            windows.first?.stepAccount(by: 1)
            return
        case "navigate.previous-account":
            windows.first?.stepAccount(by: -1)
            return
        case "navigate.next-folder":
            windows.first?.stepFolder(by: 1)
            return
        case "navigate.previous-folder":
            windows.first?.stepFolder(by: -1)
            return
        case "read.toggle-dark-transform":
            windows.first?.toggleDarkTransform()
            return
        case "read.find-in-message":
            // D-116: the engine's own find, from a native field in the reader. Nothing crosses
            // the boundary — finding text is about what is on screen, and the layer has no
            // screen. A standalone reader with the keyboard gets it; otherwise the main window.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.findInMessage()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.findInMessage()
            }
            return
        case "read.show-plain-text":
            // FR-9: the open document's text, drawn natively in the reader the keyboard is in.
            // Nothing is invoked across the boundary but the read of that text — showing a
            // view mutates nothing, so there is no intent behind it.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.showPlainText()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.showPlainText()
            }
            return
        case "read.show-raw-source":
            // FR-9 and D-126: the open message's whole source, fetched now because it was asked
            // for and drawn natively in the reader the keyboard is in. Showing a view mutates
            // nothing, so there is no intent behind it.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.showRawSource()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.showRawSource()
            }
            return
        case "read.allow-remote-content-for-sender":
            // FR-8's durable allowance, through the same `sift_allow_remote_content(durable: 1)`
            // the bar's button makes, in the reader the keyboard is in (#198). The register
            // offers it only where the open sender is attested. Not an intent: it changes what
            // Sift may fetch, not anything in a mailbox.
            if let reader = standaloneReaders.first(where: { $0.window?.isKeyWindow == true }) {
                reader.allowRemoteContentForSender()
            } else {
                (windows.first(where: \.isKey) ?? windows.first)?.allowRemoteContentForSender()
            }
            return
        case "search.narrow-to-account":
            windows.first?.narrowSearchToAccount()
            return
        case "search.narrow-to-folder":
            windows.first?.narrowSearchToFolder()
            return
        case "message.move-to-folder":
            // The destination is the gesture's parameter, chosen from the folders the layer
            // lists for the message's own account (#196). A folder is one of a set, which is
            // what makes this a picker where a tag is a field.
            promptForFolder()
            return
        case "read.reply", "read.reply-all", "read.forward":
            // FR-41. **Sift constructs nothing and sends nothing** — there is no compose
            // window and no outgoing server anywhere in this binary, and these hand the
            // message to whatever the platform has registered for mail. A handoff that
            // silently did nothing would be the worst of both: the product's largest adoption
            // objection, answered with a shrug.
            handOff(id)
            return
        case "message.add-tag", "message.remove-tag":
            // **The parameter comes from the gesture, not the register.** These two carry a
            // tag, the boundary takes one, and this shell had nothing to put in it — so both
            // items were offered and both failed when pressed. A tag is a string a person
            // types, which is what makes this a sheet rather than a picker: unlike a folder,
            // there is no set to choose from across this boundary.
            promptForTag(id)
            return
        case "message.permanently-delete":
            // FR-14's single exception, and the only intent with no compensation. **Confirmed
            // before it is issued** rather than undone afterwards, because there is nothing to
            // undo once it has happened — so the layer refuses an unconfirmed one, and this
            // shell was passing `confirmed: 0` and beeping.
            confirmPermanentDelete()
            return
        case "search.begin", "navigate.focus-search":
            windows.first?.focusSearch()
            return
        case "search.clear":
            windows.first?.clearSearch()
            return
        case "app.close-window":
            NSApp.keyWindow?.performClose(nil)
            return
        case "app.new-window", "read.open-message":
            openMainWindow()
            return
        default:
            break
        }
        guard let app else { return }
        var gesture = SiftGesture()
        let status = SiftText.withBytes(id) { ptr, len in
            sift_invoke_action(
                UnsafeMutablePointer(app), ptr, len, nil, 0, 0, &gesture)
        }
        guard status == Ok else {
            // D-98 hides an unavailable action, so reaching one through a key equivalent that
            // the platform matched before the menu rebuilt is the case left over. Saying
            // nothing is the right answer: the action is absent, and an alert would announce
            // a capability the user does not have.
            NSSound.beep()
            return
        }
        // The list is an observation, so the optimistic effect arrives through D-48's hop
        // rather than being applied here. The chrome is not an observation, so it is asked
        // once, here, where something is known to have happened.
        for window in windows { window.refreshChrome() }
    }

    /// FR-41's handoff: the message, in the user's own mail application.
    ///
    /// A `mailto:` address and nothing more. Sift has no draft to hand over — it has never
    /// parsed one, it has no place to put one, and building one here would be the first line
    /// of the send path scope forbids outright.
    private func handOff(_ id: String) {
        guard let row = windows.first?.selectedRow else {
            NSSound.beep()
            return
        }
        var components = URLComponents()
        components.scheme = "mailto"
        // Reply goes to the sender; forward goes to nobody, because the user picks. Reply-all
        // needs every recipient, and the envelope this shell is given carries one address —
        // so it is the same address, and the difference is the subject rather than a promise
        // about recipients Sift cannot keep.
        components.path = id == "read.forward" ? "" : address(in: row.sender)
        let prefix = id == "read.forward" ? "Fwd: " : "Re: "
        let subject = row.subject.hasPrefix(prefix) ? row.subject : prefix + row.subject
        components.queryItems = [URLQueryItem(name: "subject", value: subject)]
        guard let url = components.url, NSWorkspace.shared.open(url) else {
            let alert = NSAlert()
            alert.messageText = "Sift could not hand this message to a mail app."
            alert.informativeText =
                "Sift does not send mail — Reply and Forward pass the message to whichever "
                + "app handles mail on this Mac, and this Mac has none set up."
            alert.runModal()
            return
        }
    }

    /// The address out of a `Name <address>` envelope, or the whole string when there is none.
    ///
    /// NFR-54 requires the address be shown beside the display name rather than instead of it,
    /// so the row carries both and this takes the half a mail handler can use.
    private func address(in sender: String) -> String {
        guard let open = sender.lastIndex(of: "<"), let close = sender.lastIndex(of: ">"),
            open < close
        else { return sender.trimmingCharacters(in: .whitespaces) }
        return String(sender[sender.index(after: open)..<close])
    }

    /// Ask for the tag `message.add-tag` and `message.remove-tag` carry.
    private func promptForTag(_ id: String) {
        guard let app, let host = windows.first?.hostWindow else {
            NSSound.beep()
            return
        }
        let adding = id == "message.add-tag"
        let alert = NSAlert()
        alert.messageText = adding ? "Add a tag" : "Remove a tag"
        alert.informativeText = adding
            ? "The tag is applied to every message in the selection."
            : "The tag is removed from every message in the selection that has it."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 240, height: 24))
        field.placeholderString = "Tag"
        alert.accessoryView = field
        alert.addButton(withTitle: adding ? "Add" : "Remove")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            let tag = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            // An empty tag is not a tag. Refused here rather than sent, because the layer
            // would refuse it and the refusal would arrive as a beep with no cause.
            guard !tag.isEmpty else { return }
            var gesture = SiftGesture()
            let status = SiftText.withBytes(id) { idPtr, idLen in
                SiftText.withBytes(tag) { tagPtr, tagLen in
                    sift_invoke_action(
                        UnsafeMutablePointer(app), idPtr, idLen, tagPtr, tagLen, 0, &gesture)
                }
            }
            if status != Ok { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
        // The sheet is up; the field is where the person is going next.
        DispatchQueue.main.async { host.makeFirstResponder(field) }
    }

    /// Ask for the folder `message.move-to-folder` carries.
    ///
    /// **The message's own account's folders, and only those.** A folder's identity is local to
    /// one account, so a destination offered from another would name some other folder — the
    /// layer refuses one it does not hold, and this never offers one.
    private func promptForFolder() {
        guard let app, let host = windows.first?.hostWindow,
            let row = windows.first?.selectedRow
        else {
            NSSound.beep()
            return
        }
        let folders = Folder.all(app: app, account: row.account)
        guard !folders.isEmpty else {
            NSSound.beep()
            return
        }
        let alert = NSAlert()
        alert.messageText = "Move to a folder"
        alert.informativeText = "The selected message is moved to the folder you choose."
        let picker = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 260, height: 26))
        for folder in folders {
            picker.addItem(withTitle: folder.name)
            picker.lastItem?.image = NSImage(
                systemSymbolName: folder.symbol, accessibilityDescription: nil)
            picker.lastItem?.representedObject = NSNumber(value: folder.id)
        }
        alert.accessoryView = picker
        alert.addButton(withTitle: "Move")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self,
                let chosen = picker.selectedItem?.representedObject as? NSNumber
            else { return }
            let id = "message.move-to-folder"
            let parameter = String(chosen.int64Value)
            var gesture = SiftGesture()
            let status = SiftText.withBytes(id) { idPtr, idLen in
                SiftText.withBytes(parameter) { folderPtr, folderLen in
                    sift_invoke_action(
                        UnsafeMutablePointer(app), idPtr, idLen, folderPtr, folderLen, 0,
                        &gesture)
                }
            }
            // A destination the layer refused is skipped rather than an error, so nothing
            // enqueued is the failure to report.
            if status != Ok || gesture.enqueued == 0 { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
        DispatchQueue.main.async { host.makeFirstResponder(picker) }
    }

    /// FR-14's one confirmation, as a sheet on the window that asked.
    private func confirmPermanentDelete() {
        guard let app, let host = windows.first?.hostWindow else {
            NSSound.beep()
            return
        }
        let alert = NSAlert()
        alert.messageText = "Delete permanently?"
        alert.informativeText =
            "This cannot be undone, and it is the one change Sift does not apply before the "
            + "server has accepted it. Every other change can be reversed."
        alert.addButton(withTitle: "Delete Permanently")
        alert.addButton(withTitle: "Cancel")
        alert.alertStyle = .critical
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            var gesture = SiftGesture()
            let id = "message.permanently-delete"
            let status = SiftText.withBytes(id) { ptr, len in
                sift_invoke_action(UnsafeMutablePointer(app), ptr, len, nil, 0, 1, &gesture)
            }
            if status != Ok { NSSound.beep() }
            for window in self.windows { window.refreshChrome() }
        }
    }

    /// D-97's standalone reader over one row. A window per message rather than one that
    /// retargets: a second message opening in the first would be the retarget this window
    /// kind exists instead of.
    private func openStandaloneReader(_ row: MessageRow) {
        guard let app else { return }
        let reader = StandaloneReader(app: app, row: row)
        standaloneReaders.append(reader)
        // Raised before it is ordered in, for the reason `openMainWindow` gives: a window
        // ordered in while the process is an accessory belongs to something the user cannot
        // switch to. A reader opened from a notification may be the only window there is.
        NSApp.setActivationPolicy(.regular)
        reader.showWindow(nil)
        DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
    }

    /// FR-23's activation: **open that message**, which may mean opening a window on a process
    /// that has none.
    ///
    /// The row is read back by identity rather than carried in the notification, because a
    /// notification survives a relaunch and a row copied into it would be the row as it was
    /// when posted. A message the list no longer shows — archived since, or removed by the
    /// server — opens Sift instead: the person asked to see their mail, and a reader over
    /// something they put away would be the one surface that disagreed with the list.
    func openNotifiedMessage(account: SiftId, message: SiftId) {
        guard let app else {
            pendingActivation = (account, message)
            return
        }
        if let open = standaloneReaders.first(where: {
            $0.message.same(as: message) && $0.window?.isVisible == true
        }) {
            open.showWindow(nil)
            DispatchQueue.main.async { NSApp.activate(ignoringOtherApps: true) }
            return
        }
        var raw = SiftMessageRow()
        guard sift_message_row(UnsafeMutablePointer(app), message, &raw) == Ok else {
            openMainWindow()
            return
        }
        // Copied inside the call's lifetime, as D-66 requires: the layer holds the text only
        // until the next lookup.
        openStandaloneReader(MessageRow(raw))
    }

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
    private func syncActivationPolicy() {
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
    @objc private func pauseSync() {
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
    private func setPaused(_ paused: Bool) {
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
    fileprivate func refreshStatusItem() {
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
    private func refreshTrayState() {
        let paused = everyAccountPaused()
        let item = statusItem?.menu?.items.first { $0.action == #selector(pauseSync) }
        item?.title = paused ? "Resume syncing" : "Pause syncing"
        refreshStatusItem()
    }
    /// The menu items' selector. It only names the action; `invoke` owns what quitting does.
    @objc private func quit() { invoke("app.quit") }

    /// Whether the re-authentication alert is on screen. Five accounts whose grants expired
    /// together are five announcements and must not be five stacked alerts.
    fileprivate var presentingReauthentication = false
    /// Accounts whose announcement arrived while the alert was up for another, in arrival
    /// order. Bounded by the number of accounts: an account is queued at most once.
    fileprivate var waitingReauthentication: [SiftId] = []
    private var addAccount: AddAccountWindow?
    /// The account the open add-account flow replaces, where FR-2's prompt began or retargeted
    /// it. Cleared when the flow ends.
    private var addAccountReplacing: SiftId?
    private var runtimePanel: RuntimePanel?
    private var settingsWindow: SettingsWindow?
    private var standaloneReaders: [StandaloneReader] = []
    private var debugWindow: MessageDebugWindow?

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
    private func beginAddAccount(replacing: SiftId? = nil) {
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
    private func hasAnyAccount() -> Bool {
        guard let app else { return false }
        return sift_account_count(UnsafeMutablePointer(app)) > 0
    }

    /// D-65's recorded corpus, as an account.
    ///
    /// **Off unless asked for.** This is how Sift is driven, and looked at, before a real
    /// mailbox is ever connected: a real adapter over recorded exchanges, with no network, no
    /// credential and nobody's mail in it. It is gated on the environment rather than on a
    /// build configuration so that the thing being looked at is the shipping binary.
    private func addFixtureAccountIfAsked() {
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
    private static func containerRoot() -> String? {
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

    private func present(startupFailure status: SiftStatus) {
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
        alert.messageText = status == Panicked
            ? "Sift could not start, and the failure was not one it anticipated."
            : "Sift could not start."
        alert.informativeText = "No mail has been changed or lost."
        alert.runModal()
    }
}

// MARK: - D-67's eight host callbacks
//
// Registered once, at initialization. Not scoped to any view, not cancellable, and they
// survive the destruction of every window — which is the whole reason they exist rather than
// being observations. Four of them *must* work with no window open, and a window-scoped
// mechanism could deliver none of the four.
//
// Delivery is under D-48's rules: on this shell's main loop, and **not reentrant**. The rule
// inside one of these is *receive, record, return; act on the next turn of the loop.*

private func hostCallbacks() -> SiftHostCallbacks {
    SiftHostCallbacks(
        context: nil,
        destroy_every_window: { _ in
            // L3. Destroys every window shell and leaves this one, because removing the tray
            // would leave the application unreachable.
            DispatchQueue.main.async { ApplicationShell.shared.destroyWindowShells() }
        },
        reauthentication_needed: { _, account in
            // FR-2 — the one account condition that must reach the user with **no window
            // open**, which is why it arrives here rather than through a view. The account is
            // named, because the alert offers to replace or remove that one and no other.
            DispatchQueue.main.async {
                ApplicationShell.shared.raiseReauthenticationPrompt(for: account)
            }
        },
        bundle_replaced: { _ in
            // FR-26. Sift implements no self-update; the platform channel replaced the bundle
            // underneath the running process, and continuing against replaced resources is
            // what this prevents.
            DispatchQueue.main.async { ApplicationShell.shared.raiseRestartPrompt() }
        },
        notification_activated: { _, account, message in
            // FR-23. Opens that message — which under FR-25 may mean opening a window on a
            // process that has none. The platform's own notification response reaches the same
            // function through `NewMailNotifier`, so the two routes cannot open different
            // things.
            DispatchQueue.main.async {
                ApplicationShell.shared.openNotifiedMessage(account: account, message: message)
            }
        },
        account_condition_changed: { _, _, _ in
            // D-49. One condition per account, from an enumerated precedence-ordered set, and
            // under D-66 this shell handles every one **exhaustively at build time** — there
            // is no runtime fallback for an unrecognised value and one must not be added.
            DispatchQueue.main.async { ApplicationShell.shared.refreshAnnunciator() }
        },
        authorization_callback: { _, _ in
            // D-36. Delivered by the platform's launch machinery through the registered URI
            // scheme — not a socket, because NFR-24 admits none for any purpose.
            //
            // Any local process can invoke a registered scheme, which is why D-88's state
            // parameter is doing real work: a callback matching no flow in progress is
            // discarded **without comment**, since reporting it would turn this into a way to
            // make Sift say things.
        },
        new_mail: { _, account, delivered, newest in
            // FR-23 — the seventh, and the one that exists for when nobody is looking. The row
            // is borrowed for this call only (D-66), so it is copied here and acted on a turn
            // later, which is the rule inside every one of these.
            let row = newest.len > 0 ? newest.ptr.map { MessageRow($0.pointee) } : nil
            DispatchQueue.main.async {
                NewMailNotifier.shared.announce(account: account, delivered: delivered, newest: row)
            }
        },
        account_returned: { _, account in
            // D-122 — the eighth. A job asked for this account — the runtime panel's flush — was
            // answered busy while another job had its provider (#233, #262). It is back, so
            // every reader that could not open one of its messages asks again.
            DispatchQueue.main.async { ApplicationShell.shared.accountReturned(account) }
        }
    )
}

extension ApplicationShell {
    /// FR-2 — **the one condition that must reach the user with no window open.**
    ///
    /// So it raises Sift to a regular application and activates before it says anything, the
    /// same way a startup failure does: an accessory has no dock icon and no switcher entry,
    /// and a modal it runs can sit behind whatever is frontmost with no ordinary way to reach
    /// it. A prompt the user cannot find is the failure this is answering, not a smaller
    /// version of it.
    ///
    /// One at a time. The layer announces a change per account, and five accounts whose grants
    /// expired together would otherwise be five stacked alerts — which is NFR-34's cascade
    /// wearing a different coat.
    ///
    /// **Queued rather than dropped.** The alert names one account, so a second account's
    /// announcement arriving while it is up waits its turn instead of being lost — and is
    /// skipped if, by then, it no longer needs anything.
    func raiseReauthenticationPrompt(for account: SiftId) {
        guard !presentingReauthentication else {
            if !waitingReauthentication.contains(where: { $0.same(as: account) }) {
                waitingReauthentication.append(account)
            }
            return
        }
        guard let app,
            let named = Account.all(app: app).first(where: { $0.id.same(as: account) }),
            named.condition == Annunciator.needsAuthentication
        else {
            raiseNextReauthenticationPrompt()
            return
        }
        presentingReauthentication = true
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        // FR-1's server accounts are repaired in place: the server refused the password, and a
        // new one is all it needs. There is no grant to replace, so no new account is added.
        if AddAccountWindow.takesPassword(kind: named.kind, app: app) {
            promptForPassword(named, app: app)
            presentingReauthentication = false
            syncActivationPolicy()
            raiseNextReauthenticationPrompt()
            return
        }

        let alert = NSAlert()
        // D-56: the layer returns identified states and this shell supplies every word.
        alert.messageText = "Sign in to \u{201C}\(named.name)\u{201D} again"
        alert.informativeText =
            "Sift can no longer reach this account. It keeps everything it has already "
            + "downloaded, and nothing has been changed or lost. Signing in again adds the "
            + "mailbox as a new account, and Sift then offers to remove this one."
        alert.addButton(withTitle: "Sign In Again…")
        alert.addButton(withTitle: "Later")
        alert.addButton(withTitle: "Remove Account…")
        let response = alert.runModal()
        presentingReauthentication = false
        switch response {
        case .alertFirstButtonReturn:
            // Adding the account again is the sign-in: D-89 makes re-adding a new account
            // rather than a repair, and the alternative — a flow that re-attaches a grant to an
            // existing identity — is a second authorization path with its own failure modes.
            // What this flow adds is the offer to remove the one it replaces.
            beginAddAccount(replacing: named.id)
        case .alertThirdButtonReturn:
            confirmRemoval(of: named.id)
        default:
            break
        }
        syncActivationPolicy()
        raiseNextReauthenticationPrompt()
    }

    /// FR-2 for an account that signs in with a password: ask for a new one, store it, and
    /// sync. Nothing is sent from here — the sync runs on the layer's worker, and a password the
    /// server refuses again brings this prompt back.
    private func promptForPassword(_ account: Account, app: OpaquePointer) {
        let alert = NSAlert()
        // D-56: the layer returns identified states and this shell supplies every word.
        alert.messageText = "Enter the password for \u{201C}\(account.name)\u{201D}"
        alert.informativeText =
            "The server refused the password Sift has for this account, so Sift has stopped "
            + "asking it until you enter a new one. Everything already downloaded is kept, and "
            + "nothing has been changed or lost."
        let field = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 280, height: 24))
        alert.accessoryView = field
        alert.window.initialFirstResponder = field
        alert.addButton(withTitle: "Save Password")
        alert.addButton(withTitle: "Later")
        alert.addButton(withTitle: "Remove Account…")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            let password = field.stringValue
            field.stringValue = ""
            guard !password.isEmpty else { return }
            // **Asked, not made** (#271): the keychain write is the layer's worker's, and the
            // answer — then the sync that tries the password — arrives on a later turn.
            var ticket: UInt64 = 0
            let asked = SiftText.withBytes(account.name) { namePtr, nameLen in
                SiftText.withBytes(password) { passwordPtr, passwordLen in
                    sift_request_set_password(
                        UnsafeMutablePointer(app), namePtr, nameLen, passwordPtr, passwordLen,
                        { _, ticket, status, _ in
                            // **Receive, record, return** — D-48.
                            ApplicationShell.shared.passwordStored(ticket: ticket, status: status)
                        },
                        nil, &ticket)
                        == Ok
                }
            }
            guard asked else {
                passwordNotStored()
                return
            }
            storingPassword[ticket] = account.name
        case .alertThirdButtonReturn:
            confirmRemoval(of: account.id)
        default:
            break
        }
    }

    /// The answer to a new password, on the main loop: sync with it, or say it was not stored.
    fileprivate func passwordStored(ticket: UInt64, status: SiftStatus) {
        guard let name = storingPassword.removeValue(forKey: ticket) else { return }
        guard status == Ok else {
            passwordNotStored()
            return
        }
        guard let app else { return }
        _ = SiftText.withBytes(name) { ptr, len in
            sift_sync_account(UnsafeMutablePointer(app), ptr, len)
        }
    }

    private func passwordNotStored() {
        let failed = NSAlert()
        failed.messageText = "Sift could not save the password"
        failed.informativeText =
            "It could not be stored in your keychain. Nothing else has changed."
        failed.runModal()
    }

    private func raiseNextReauthenticationPrompt() {
        guard !waitingReauthentication.isEmpty else { return }
        let next = waitingReauthentication.removeFirst()
        DispatchQueue.main.async { self.raiseReauthenticationPrompt(for: next) }
    }

    /// FR-4's confirmation, and the one place removal is asked — the menu bar, the sidebar,
    /// Settings and the re-authentication alert all arrive here, so the most destructive thing
    /// the interface offers is worded once.
    ///
    /// **It says what is lost in D-89's terms**, not that data will be erased — which is what
    /// the person wants — but that their decisions about this account will be, which is not.
    /// And where triage has not reached the provider yet, it says that first: D-32 notes a
    /// queued change is the one thing a resync cannot restore.
    ///
    /// `account` is the one to offer; `nil` asks the person to choose, which is what the menu
    /// item does from the unified inbox.
    func confirmRemoval(of account: SiftId?) {
        guard let app else { return }
        let accounts = Account.all(app: app)
        guard !accounts.isEmpty else {
            NSSound.beep()
            return
        }
        let offered = account.flatMap { id in accounts.firstIndex { $0.id.same(as: id) } }
        // Already being removed: the answer is on its way, and asking again would erase nothing.
        if let account, isRemoving(account) { return }
        if account != nil && offered == nil {
            // Removed already, by another of the four ways in. Nothing to ask.
            return
        }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)

        let alert = NSAlert()
        alert.alertStyle = .critical
        let chooser = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 260, height: 26))
        if let offered {
            alert.messageText = "Remove \u{201C}\(accounts[offered].name)\u{201D}?"
        } else {
            alert.messageText = "Remove an account?"
            chooser.addItems(withTitles: accounts.map(\.name))
            alert.accessoryView = chooser
        }
        let pending = { (a: Account) -> String in
            guard a.queued > 0 else { return "" }
            let changes = a.queued == 1 ? "1 change" : "\(a.queued) changes"
            return "\(changes) you made here — archiving, flagging, deleting and the like — "
                + "\(a.queued == 1 ? "has" : "have") not reached the mailbox yet and will be "
                + "discarded. They cannot be recovered.\n\n"
        }
        let words = { (a: Account?) -> String in
            (a.map(pending) ?? "")
                + "Sift erases everything it holds for this account on this Mac: the mail it "
                + "downloaded, its sign-in, and the choices you made for it — which folders are "
                + "kept up to date, the senders whose images you chose to load, and its "
                + "notification rules. Adding the mailbox again starts from nothing and does not "
                + "bring those back.\n\nNothing in the mailbox itself is changed."
        }
        alert.informativeText = words(offered.map { accounts[$0] })
        alert.addButton(withTitle: "Remove Account")
        alert.addButton(withTitle: "Cancel")
        // The destructive choice is not the default one. Return cancels.
        alert.buttons[0].keyEquivalent = ""
        alert.buttons[1].keyEquivalent = "\r"
        guard alert.runModal() == .alertFirstButtonReturn else {
            syncActivationPolicy()
            return
        }
        let chosen = offered.map { accounts[$0] } ?? accounts[max(0, chooser.indexOfSelectedItem)]
        // Chosen from a list, so the pending changes were not in the sentence it confirmed.
        // Asked again rather than discarded silently.
        if offered == nil && chosen.queued > 0 {
            confirmRemoval(of: chosen.id)
            return
        }
        removeAccount(chosen.id)
    }

    /// Whether this account's removal has been asked for and not yet answered — so its Remove
    /// buttons say so and are not offered twice.
    func isRemoving(_ id: SiftId) -> Bool {
        removing.values.contains { $0.same(as: id) }
    }

    /// Remove it, then redraw every surface that listed it.
    ///
    /// **Asked, not made** (#271): erasing reaches the keychain and the disk, so it runs on the
    /// layer's worker — beside a sync that has the account, if one does — and this returns at
    /// once. The account's Remove buttons say it is being removed until the answer.
    private func removeAccount(_ id: SiftId) {
        guard let app, !isRemoving(id) else { return }
        var ticket: UInt64 = 0
        let asked = sift_request_forget_account(
            UnsafeMutablePointer(app), id,
            { _, ticket, status, _ in
                // **Receive, record, return** — D-48.
                ApplicationShell.shared.removed(ticket: ticket, status: status)
            },
            nil, &ticket)
        guard asked == Ok else {
            removalFailed()
            return
        }
        removing[ticket] = id
        settingsWindow?.markRemoving(id)
        syncActivationPolicy()
    }

    private func removalFailed() {
        let alert = NSAlert()
        alert.messageText = "Sift could not remove this account."
        alert.informativeText =
            "Nothing was removed. If the account is still listed, try again; if it is not, "
            + "it has already gone."
        alert.runModal()
    }

    /// The answer to `removeAccount`, on the main loop.
    fileprivate func removed(ticket: UInt64, status: SiftStatus) {
        guard let id = removing.removeValue(forKey: ticket) else { return }
        guard status == Ok else {
            settingsWindow?.reload()
            removalFailed()
            return
        }
        waitingReauthentication.removeAll { $0.same(as: id) }
        for window in windows { window.refreshAccounts() }
        settingsWindow?.reload()
        refreshAnnunciator()
        refreshTrayState()
        // The account-less state is the add-account flow, not an empty inbox.
        if !hasAnyAccount() { beginAddAccount() } else { syncActivationPolicy() }
    }

    /// The second half of re-authentication: the new sign-in completed, so offer to remove the
    /// account it was meant to replace. Skipped if that account has gone in the meantime.
    private func offerReplacement(of old: SiftId) {
        guard let app,
            let account = Account.all(app: app).first(where: { $0.id.same(as: old) })
        else { return }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Remove the old \u{201C}\(account.name)\u{201D}?"
        alert.informativeText =
            "You are signed in again, as a new account. The old one can no longer be reached. "
            + "If both are the same mailbox, remove the old one; if they are different "
            + "mailboxes, keep both."
        alert.addButton(withTitle: "Remove Old Account…")
        alert.addButton(withTitle: "Keep Both")
        if alert.runModal() == .alertFirstButtonReturn {
            confirmRemoval(of: account.id)
        } else {
            syncActivationPolicy()
        }
    }

    /// D-89 — a sign-in from `Add Account…` reached a mailbox another account already reaches.
    ///
    /// **Warned, not refused**, and after the account is added rather than before: two
    /// accounts on one mailbox is a real configuration, and the address match the layer reports
    /// is corroboration rather than proof (D-44). Keeping both is the default; removing the
    /// other goes through FR-4's own confirmation, which says what is lost.
    private func warnIfAlreadyConfigured(_ added: String) {
        guard let app else { return }
        var out = SiftStr()
        let asked = SiftText.withBytes(added) { ptr, len in
            sift_same_mailbox(UnsafeMutablePointer(app), ptr, len, &out) == Ok
        }
        let otherName = asked ? SiftText.string(out) : ""
        guard !otherName.isEmpty,
            let other = Account.all(app: app).first(where: { $0.name == otherName })
        else { return }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "This mailbox appears to be already configured"
        alert.informativeText =
            "\u{201C}\(added)\u{201D} reaches the same mailbox as \u{201C}\(other.name)\u{201D}. "
            + "If you meant to add it twice, keep both; otherwise remove the other one."
        alert.addButton(withTitle: "Keep Both")
        alert.addButton(withTitle: "Remove \u{201C}\(other.name)\u{201D}…")
        if alert.runModal() == .alertSecondButtonReturn {
            confirmRemoval(of: other.id)
        } else {
            syncActivationPolicy()
        }
    }

    /// FR-26 — the bundle was replaced underneath the running process.
    ///
    /// Sift implements no self-update; a platform channel replaced it, and continuing against
    /// resources that no longer match the executable is what this prevents.
    ///
    /// **Nothing raises it yet**, and that is stated rather than implied: detecting the
    /// replacement needs something watching the bundle path, the core is not given one, and a
    /// handler with no trigger is a handler whose absence would otherwise look like a working
    /// feature.
    func raiseRestartPrompt() {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Sift was updated and needs to restart"
        alert.informativeText =
            "The application was replaced while it was running. Quitting now loses nothing: "
            + "every change you have made is recorded on disk and is applied when Sift starts "
            + "again."
        alert.addButton(withTitle: "Quit Sift")
        alert.addButton(withTitle: "Later")
        if alert.runModal() == .alertFirstButtonReturn { quit() }
        syncActivationPolicy()
    }

    /// D-49's badge, redrawn where it is drawn.
    ///
    /// Every window has one, and the menu-bar item is the surface that is still there when
    /// none of them is — which is the whole reason the condition arrives as a callback rather
    /// than as something a window polls.
    func refreshAnnunciator() {
        for window in windows {
            window.refreshChrome()
            // #250 — each account's own status, beside the one badge: the condition callback
            // also arrives when only the status changed, once a sync ends.
            window.refreshAccountStatus()
        }
        refreshStatusItem()
    }

    /// D-122 — `account` is back from the job a call was refused for. Every reader, in every
    /// window kind, asks again for a message of it that it could not open.
    func accountReturned(_ account: SiftId) {
        for window in windows { window.accountReturned(account) }
        for reader in standaloneReaders { reader.accountReturned(account) }
    }
}

// MARK: - Background residency

/// The login item: **the application itself**, registered through the platform's per-user
/// mechanism.
///
/// `SMAppService.mainApp` is the reason D-46's floor is macOS 13. The mechanism before it
/// registers a separate helper executable inside the bundle, which is a second process — D-2
/// false on the channel that needs the sandbox. This one registers the main application, is
/// legal under the sandbox (D-45 puts both channels there), is per user, and needs no
/// privilege: the three things `docs/architecture/process-model.md` requires of it.
enum LoginItem {
    static var status: SMAppService.Status { SMAppService.mainApp.status }

    /// Register, and report the status the platform settled on — which may be
    /// `.requiresApproval` rather than `.enabled`, where the user has to allow it.
    static func register() -> Result<SMAppService.Status, Error> {
        do {
            try SMAppService.mainApp.register()
            return .success(status)
        } catch {
            return .failure(error)
        }
    }

    /// Unregister, carrying the platform's reason on failure so the caller can say it.
    static func unregister() -> Result<Void, Error> {
        do {
            try SMAppService.mainApp.unregister()
            return .success(())
        } catch {
            return .failure(error)
        }
    }

    /// Whether this launch was the platform starting the login item, rather than the user.
    ///
    /// The open-application event carries it, and that event is the current one while the
    /// delegate's `applicationDidFinishLaunching` runs — so this is only meaningful there.
    static func launchedAtLogin() -> Bool {
        guard let event = NSAppleEventManager.shared().currentAppleEvent,
              event.eventClass == kCoreEventClass, event.eventID == kAEOpenApplication
        else { return false }
        return event.paramDescriptor(forKeyword: keyAEPropData)?.enumCodeValue
            == keyAELaunchedAsLogInItem
    }

    static func describe(_ status: SMAppService.Status) -> String {
        switch status {
        case .notRegistered: return "not-registered"
        case .enabled: return "enabled"
        case .requiresApproval: return "requires-approval"
        case .notFound: return "not-found"
        @unknown default: return "unknown(\(status.rawValue))"
        }
    }

    /// The P0 residency spike's registration half, observed on the bundle that ships
    /// (`mise run macos`): register the application as a login item, read back what the
    /// platform recorded, and restore the state found. It exits 0 when a sandboxed, hardened,
    /// team-signed build can register itself — `.enabled`, or `.requiresApproval` where the
    /// platform wants the user's consent first.
    ///
    /// What it cannot observe is the other half — a login actually starting the process — and
    /// it says so rather than implying it: that takes a login session, which no probe running
    /// inside one can end.
    static func probe() -> Int32 {
        let sandboxed = ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil
        let before = status
        print("login-item: sandboxed \(sandboxed)")
        print("login-item: before     \(describe(before))")
        var registered = before
        var madeHere = false
        if before != .enabled && before != .requiresApproval {
            switch register() {
            case .success(let after):
                registered = after
                madeHere = true
            case .failure(let error):
                print("login-item: register failed — \(error.localizedDescription)")
                return 1
            }
        }
        print("login-item: registered \(describe(registered))")
        if madeHere {
            var failure = ""
            if case .failure(let error) = unregister() {
                failure = " (unregister failed — \(error.localizedDescription))"
            }
            print("login-item: restored   \(describe(status))\(failure)")
        }
        print("login-item: not observed — a login starting the process; that needs a login session")
        let pass = sandboxed && (registered == .enabled || registered == .requiresApproval)
        print("login-item: \(pass ? "PASS" : "FAIL") (registration half)")
        return pass ? 0 : 1
    }
}


/// D-14's reading of one `NWPath` — facts only, for the layer to resolve a tier from.
enum NetworkReport {
    static func conditions(of path: NWPath) -> SiftNetworkConditions {
        let reachability: UInt32
        switch path.status {
        case .satisfied: reachability = UInt32(SIFT_REACH_ONLINE)
        // A path that exists once something brings it up — an on-demand VPN, say.
        case .requiresConnection: reachability = UInt32(SIFT_REACH_LIMITED)
        default: reachability = UInt32(SIFT_REACH_OFFLINE)
        }

        let link: UInt32
        if path.usesInterfaceType(.wiredEthernet) {
            link = UInt32(SIFT_LINK_WIRED)
        } else if path.usesInterfaceType(.wifi) {
            link = UInt32(SIFT_LINK_WIFI)
        } else if path.usesInterfaceType(.cellular) {
            link = UInt32(SIFT_LINK_CELLULAR)
        } else {
            link = UInt32(SIFT_LINK_UNKNOWN)
        }

        // **The platform's answer, never a guess of ours.** `isExpensive` is how the system
        // marks cellular and personal-hotspot paths, so it is metered where it says so. Where
        // it does not, *not metered* is believed only for a wired or wifi link — the
        // platform's resolution for a link it can classify — and every other link stays
        // unknown, which D-14 and NFR-30 turn into Conservative. A wifi network the platform
        // misjudges is corrected by marking it Low Data Mode, which arrives as constrained.
        let metered: UInt32
        if path.isExpensive {
            metered = UInt32(SIFT_METERED_YES)
        } else if link == UInt32(SIFT_LINK_WIRED) || link == UInt32(SIFT_LINK_WIFI) {
            metered = UInt32(SIFT_METERED_NO)
        } else {
            metered = UInt32(SIFT_METERED_UNKNOWN)
        }

        // The identity is attached by `report`, which owns the string it points to.
        return SiftNetworkConditions(
            reachability: reachability,
            link: link,
            metered: metered,
            constrained: path.isConstrained ? 1 : 0,
            network_identity: SiftStr(ptr: nil, len: 0))
    }

    /// Hand the layer one path: its facts, and its identity where one can be read.
    static func report(_ path: NWPath, to app: OpaquePointer) {
        var conditions = conditions(of: path)
        // Read only for a usable path: with none there is no gateway, and no override applies.
        var known = path.status == .satisfied ? identity(of: path) ?? "" : ""
        known.withUTF8 { bytes in
            conditions.network_identity = SiftStr(ptr: bytes.baseAddress, len: bytes.count)
            _ = sift_set_network_conditions(UnsafeMutablePointer(app), conditions)
        }
    }

    /// D-14's network identity on macOS, for FR-35's override: a digest of the default
    /// gateway's link-layer address, or nil where none can be read.
    ///
    /// **Permission-free by choice.** The identity macOS does offer — the wifi network's name —
    /// sits behind a location permission a mail client should not ask for. The gateway's
    /// hardware address is in the system's own neighbour table, readable without one, and it
    /// is what the user means by "this network": the same router at home is the same answer
    /// on wifi or wired, and two cafés that both hand out `192.168.1.1` are not, which an
    /// identity built from addresses alone would have confused. Digested so the stored value
    /// is opaque rather than a hardware address; the registry it is stored in is sealed
    /// either way. IPv4 gateways only — a path with none offers no override.
    static func identity(of path: NWPath) -> String? {
        for gateway in path.gateways {
            guard case let .hostPort(host, _) = gateway, case let .ipv4(address) = host,
                let hardware = linkLayerAddress(of: address)
            else { continue }
            let digest = SHA256.hash(data: Data("sift-network-identity-v1:".utf8) + hardware)
            return digest.map { String(format: "%02x", $0) }.joined()
        }
        return nil
    }

    /// The link-layer address the system's neighbour table holds for `gateway`, read through
    /// the routing sysctl. Nil where it has no complete entry.
    private static func linkLayerAddress(of gateway: IPv4Address) -> [UInt8]? {
        var mib: [Int32] = [CTL_NET, PF_ROUTE, 0, AF_INET, NET_RT_FLAGS, RTF_LLINFO]
        var length = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &length, nil, 0) == 0, length > 0 else {
            return nil
        }
        var table = [UInt8](repeating: 0, count: length)
        guard sysctl(&mib, UInt32(mib.count), &table, &length, nil, 0) == 0 else { return nil }
        let wanted = [UInt8](gateway.rawValue)
        return table.withUnsafeBytes { raw -> [UInt8]? in
            let header = MemoryLayout<rt_msghdr>.size
            var offset = 0
            while offset + header <= length {
                let message = raw.loadUnaligned(fromByteOffset: offset, as: rt_msghdr.self)
                let size = Int(message.rtm_msglen)
                guard size > 0, offset + size <= length else { return nil }
                let end = offset + size
                let inet = offset + header
                offset = end
                guard inet + MemoryLayout<sockaddr_in>.size <= end else { continue }
                let address = raw.loadUnaligned(fromByteOffset: inet, as: sockaddr_in.self)
                guard address.sin_family == sa_family_t(AF_INET) else { continue }
                var held = address.sin_addr
                guard withUnsafeBytes(of: &held, { [UInt8]($0) }) == wanted else { continue }
                // The link-layer address follows, padded to four bytes as the kernel lays it.
                let link = inet + max(Int(address.sin_len), MemoryLayout<UInt32>.size)
                guard link + 8 <= end else { return nil }
                let entry = raw.loadUnaligned(fromByteOffset: link, as: sockaddr_dl.self)
                guard entry.sdl_family == sa_family_t(AF_LINK), entry.sdl_alen == 6 else {
                    return nil
                }
                let start = link + 8 + Int(entry.sdl_nlen)
                guard start + 6 <= end else { return nil }
                let hardware = [UInt8](raw[start..<(start + 6)])
                return hardware.allSatisfy { $0 == 0 } ? nil : hardware
            }
            return nil
        }
    }

    /// D-58's tier, in the words a person reads.
    static func words(forTier tier: UInt32) -> String {
        switch tier {
        case UInt32(SIFT_TIER_UNRESTRICTED): return "Unrestricted — unmetered network"
        case UInt32(SIFT_TIER_CONSERVATIVE):
            return "Conservative — metered or unknown network; bodies are fetched when opened"
        case UInt32(SIFT_TIER_MINIMAL): return "Minimal — metered or Low Data Mode"
        case UInt32(SIFT_TIER_OFFLINE_PORTAL):
            return "Offline — the network is asking you to sign in to it"
        case UInt32(SIFT_TIER_OFFLINE_NO_PATH): return "Offline — no network connection"
        case UInt32(SIFT_TIER_PAUSED): return "Paused"
        default: return "Unknown"
        }
    }
}
