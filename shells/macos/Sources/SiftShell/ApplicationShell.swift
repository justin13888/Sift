import AppKit
import CSift
import Network

/// The shell that is resident for the life of the process.
///
/// D-1 makes this native rather than a web UI, and the three arguments are in stated
/// priority: idle energy first — a native view hierarchy with nothing invalidated *does
/// nothing* — then scroll at scale, then memory, which D-1 itself calls the weakest of the
/// three and a hypothesis rather than a measurement.
///
/// It owns the tray item, the application menu, notification delivery and D-67's ten host
/// callbacks. It holds **no view hierarchy, no window, and nothing authoritative** — which is
/// what makes L3 safe: destroying every window shell loses nothing only the network could
/// restore.
///
/// L3 destroys every window shell and **not** this one. Removing the always-on surface would
/// leave the application unreachable, and a resident process the user can only kill is worse
/// than one that used more memory.
final class ApplicationShell: NSObject, NSApplicationDelegate, NSMenuDelegate {
    var app: OpaquePointer?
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

    var statusItem: NSStatusItem?
    var windows: [MainWindowController] = []

    /// The one instance, so the C callbacks below have somewhere to arrive.
    ///
    /// D-67's callbacks are process-scoped and carry no observation, so they have no
    /// generation to be discarded by — which is precisely why the set is closed and
    /// unregistered only at shutdown.
    static let shared = ApplicationShell()

    /// A notification activation that arrived before the layer existed to answer it — FR-23 on
    /// a process launched *by* the notification. Opened as soon as there is a layer.
    var pendingActivation: (account: SiftId, message: SiftId)?

    func applicationWillFinishLaunching(_ notification: Notification) {
        // FR-23: the notification centre's delegate, set before launch finishes, because a
        // notification that launched the process is delivered to the delegate present by then.
        NewMailNotifier.shared.install()
        // **No automatic window tabbing (#360)**, off before the first window and the first
        // menu, which is when AppKit reads it; the reason is in `WindowHolders`.
        WindowHolders.applyToApplication()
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
        installMeasurementSignalsIfAsked()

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
    var storingPassword: [UInt64: String] = [:]

    /// Removals asked for and not yet answered (#271), by ticket.
    var removing: [UInt64: SiftId] = [:]

    /// Where the discard-and-refill has got to (#154), and the ticket of the one asked for and
    /// not yet answered. Settings draws the first.
    var discard: DiscardWords.State = .idle
    var discardTicket: UInt64?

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
            // is there would look like the person's mail had gone. What refused is named, and
            // a registry with nothing beside it to lose can be set aside from the alert (#231).
            var refused = SiftOpenRefused(
                reason: SiftOpenRefusal(SiftOpenRefusal_NONE), can_set_aside: 0)
            if sift_open_refusal(UnsafeMutablePointer(handle), &refused) != Ok {
                refused = SiftOpenRefused(
                    reason: SiftOpenRefusal(SiftOpenRefusal_NONE), can_set_aside: 0)
            }
            if present(startupFailure: status, refused: refused) {
                setAsideRegistry(handle)
            }
            return
        }
        opening = nil
        app = handle
        statusItem?.button?.appearsDisabled = false
        statusItem?.menu?.autoenablesItems = true
        for item in statusItem?.menu?.items ?? [] { item.isEnabled = true }
        finishLaunching()
    }

    /// #231: rename the registry the open refused and open again, on the layer's worker. The
    /// answer is the open's, so it arrives where the first one did.
    private func setAsideRegistry(_ handle: OpaquePointer) {
        var ticket: UInt64 = 0
        let asked = sift_request_set_aside_registry(
            UnsafeMutablePointer(handle),
            { _, _, status, _ in
                // **Receive, record, return** — D-48.
                DispatchQueue.main.async {
                    ApplicationShell.shared.opened(status: status)
                }
            },
            nil, &ticket)
        if asked != Ok {
            present(startupFailure: asked)
        }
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
        // Cleared first, so nothing that closing a window calls on this shell reaches the layer
        // or opens another window over it.
        let layer = app ?? opening
        app = nil
        opening = nil
        // **The windows go before the layer (#366).** Each holds its own copy of the pointer,
        // and AppKit closes whatever is still open after this method returns — which ran
        // `windowWillClose`, and the calls it makes, against freed memory.
        WindowTeardown.run(layerHolders) {
            if let layer { _ = sift_shutdown(UnsafeMutablePointer(layer)) }
        }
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
    func destroyWindowShells() {
        for shell in windows { shell.close() }
        // **Closed, then released.** `removeAll` on its own deallocates the controllers and
        // leaves their windows on screen: an ordered-in window is retained by the platform,
        // and a window controller's deallocation does not close one. The reader windows would
        // have stayed visible with their body views intact — holding the memory L3 exists to
        // release — while `Broker::shed` had just revoked their tokens, so every image in them
        // would fail with nothing able to say why. A standalone reader is the window kind
        // whose entire content is a body view, which makes it the one L3 most needs to go.
        // Emptied as well as closed: AppKit keeps a closed window object past its close, and
        // that window's content is this reader's body view (#98, as `windowWillClose` on the
        // main window). Closing runs the reader's own `windowWillClose`, which forgets it
        // (#358); the loop walks a copy, and the detach here is synchronous rather than on the
        // next turn because L3 wants the memory now.
        for reader in standaloneReaders {
            reader.close()
            reader.window?.contentViewController = nil
        }
        standaloneReaders.removeAll()
    }

    /// L2 — destroy every **body view**, and keep every window (#359).
    ///
    /// Each reader closes its document, drops its body view now rather than after L-18, and
    /// keeps the envelope with a stated reason in place of the body. The next message shown
    /// makes a body view again; the one on screen comes back when the person asks for it.
    func destroyBodyViews() {
        for shell in windows { shell.closeBodyForMemory() }
        for reader in standaloneReaders { reader.closeBodyForMemory() }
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

    /// Q-12's measurement protocol, driven from outside the process.
    ///
    /// **Off unless asked for, like `SIFT_FIXTURES`, and for the same reason**: the code
    /// measured has to be what ships, not a build configuration of it. With `SIFT_MEASURE`
    /// set, two signals move the application between the lifecycle states NFR-8, NFR-9 and
    /// the reading peak are stated over, two count what closing a window leaves (#360), and one
    /// ends it:
    ///
    /// - `SIGUSR2` clears the main window's selection where it has one, and selects the first
    ///   message where it has none. A window opens with its newest message selected, which is
    ///   the reading state — one warm body view under D-54 — and L-18 after the selection goes
    ///   the body view follows it, which is NFR-9's.
    /// - `SIGUSR1` is a critical pressure signal, delivered through the same entry point the
    ///   platform source calls — L3: every window destroyed, every cache at its floor, the
    ///   allocator collected. What remains is toolkit residue plus the resident floor.
    /// - `SIGWINCH` closes the main window as its close button and L3 do, or opens one where
    ///   there is none as the menu-bar item does.
    /// - `SIGINFO` writes how many windows are open, and how many closed ones AppKit still
    ///   lists, to standard error. Counts only, so nothing of a mailbox is in it.
    /// - `SIGTERM` quits through AppKit rather than by the default disposition, so the scratch
    ///   session is removed with its layer instead of being left on disk by every run.
    ///
    /// **Signals, not a socket and not UI scripting.** NFR-24 admits no listening endpoint of
    /// any kind, and a signal is not one: only a process running as this user can send it, and
    /// that process could already end this one. UI scripting would make the protocol depend on
    /// an accessibility grant a hosted runner may not have, and a simulated system pressure
    /// level needs root and moves every other process on the machine with it.
    private var measurementSignals: [DispatchSourceSignal] = []

    private func installMeasurementSignalsIfAsked() {
        guard ProcessInfo.processInfo.environment["SIFT_MEASURE"] != nil else { return }
        let actions: [(Int32, () -> Void)] = [
            (SIGUSR1, { [weak self] in
                guard let app = self?.app else { return }
                var tier: UInt32 = 0
                _ = sift_memory_pressure(UnsafeMutablePointer(app), 2, &tier)
            }),
            (SIGUSR2, { [weak self] in
                guard let window = self?.windows.first else { return }
                if window.selectedRow != nil {
                    window.clearSelection()
                } else {
                    window.moveSelection(by: 1, unreadOnly: false)
                }
            }),
            (SIGWINCH, { [weak self] in
                guard let self else { return }
                if let window = self.windows.last {
                    window.close()
                } else {
                    self.openMainWindow()
                }
            }),
            (SIGINFO, {
                let line = WindowHolders.report(of: NSApp.windows)
                FileHandle.standardError.write(Data((line + "\n").utf8))
            }),
            (SIGTERM, { NSApp.terminate(nil) }),
        ]
        for (number, action) in actions {
            // By default SIGUSR1, SIGUSR2 and SIGTERM terminate, and a dispatch source observes
            // a signal without replacing its disposition — so each is ignored first.
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
            source.setEventHandler(handler: action)
            source.resume()
            measurementSignals.append(source)
        }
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

    // MARK: - D-98's register

    var menuBar: MenuBar?
    var palette: CommandPalette?

    /// Whether the re-authentication alert is on screen. Five accounts whose grants expired
    /// together are five announcements and must not be five stacked alerts.
    var presentingReauthentication = false
    /// Accounts whose announcement arrived while the alert was up for another, in arrival
    /// order. Bounded by the number of accounts: an account is queued at most once.
    var waitingReauthentication: [SiftId] = []
    var addAccount: AddAccountWindow?
    /// The account the open add-account flow replaces, where FR-2's prompt began or retargeted
    /// it. Cleared when the flow ends.
    var addAccountReplacing: SiftId?
    var runtimePanel: RuntimePanel?
    var settingsWindow: SettingsWindow?
    var standaloneReaders: [StandaloneReader] = []
    var debugWindow: MessageDebugWindow?
}
