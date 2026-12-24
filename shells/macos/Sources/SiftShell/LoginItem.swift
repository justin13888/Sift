import Foundation
import ServiceManagement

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
