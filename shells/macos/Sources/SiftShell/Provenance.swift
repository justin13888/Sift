import AppKit

/// NFR-49: a file Sift writes from a message carries the platform's untrusted-source marking,
/// so Gatekeeper evaluates it on first open exactly as it would the same bytes downloaded by a
/// browser.
///
/// **Applied explicitly rather than left to the sandbox.** A sandboxed process's own writes may
/// already be marked by the platform, but that is the sandbox's behaviour rather than Sift's
/// requirement, and `platform-baseline` records that the mechanism differs between build shapes.
/// So the marking is checked after every write and applied where it is absent, and a file that
/// still lacks it afterwards is *said* to lack it: a silent absence is a user believing they
/// have a protection they do not.
enum Provenance {
    /// Whether the file at `url` carries a quarantine marking now.
    static func isMarked(_ url: URL) -> Bool {
        var fresh = url
        fresh.removeAllCachedResourceValues()
        let values = try? fresh.resourceValues(forKeys: [.quarantinePropertiesKey])
        return values?.quarantineProperties != nil
    }

    /// Mark `url` as content that arrived from an untrusted source, unless it already is.
    ///
    /// A marking the platform applied first is left exactly as it is: rewriting it would gain
    /// nothing, and the sandbox may refuse a process that tries to change one. Returns whether
    /// the file carries a marking afterwards, read back rather than assumed.
    @discardableResult
    static func mark(_ url: URL) -> Bool {
        if isMarked(url) { return true }
        var target = url
        var values = URLResourceValues()
        values.quarantineProperties = [
            kLSQuarantineTypeKey as String: kLSQuarantineTypeOtherDownload as String,
            kLSQuarantineAgentNameKey as String: "Sift",
        ]
        try? target.setResourceValues(values)
        return isMarked(url)
    }

    /// The probe `mise run keychain-access-probe` runs on the exported Developer ID bundle:
    /// write a file the way the core writes an attachment, report whether the platform marked
    /// it on its own, then mark it and report again.
    ///
    /// What it cannot observe: the save panel itself. The file is written inside the
    /// container's temporary directory, which the sandbox treats as the process's own, while a
    /// save lands in a directory the user chose — the same process, the same sandbox, a
    /// different grant. READ-11 in the QA checklist covers the panel.
    static func probe() -> Int32 {
        let sandboxed = ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil
        print("quarantine: sandboxed   \(sandboxed)")
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("sift-provenance-probe-\(UUID().uuidString).txt")
        guard FileManager.default.createFile(atPath: url.path, contents: Data("probe".utf8))
        else {
            print("quarantine: FAIL (could not write \(url.path))")
            return 1
        }
        defer { try? FileManager.default.removeItem(at: url) }
        let before = isMarked(url)
        print("quarantine: by platform \(before ? "marked" : "unmarked")")
        let after = mark(url)
        print("quarantine: after mark  \(after ? "marked" : "unmarked")")
        let pass = sandboxed && after
        print("quarantine: \(pass ? "PASS" : "FAIL")")
        return pass ? 0 : 1
    }
}
