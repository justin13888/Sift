import AppKit
import CSift
import Darwin
import MachO

/// D-35, D-114 and Q-20 — the crash report, and what a QA pass collects without a terminal.
///
/// **What a report holds, and what it never can.** D-35 allows backtraces, per-subsystem
/// counters and build metadata, and forbids heap memory. The report written here is a
/// backtrace of the thread that crashed and of every other thread, the signal and faulting
/// address, the version, build and source revision, the per-subsystem live bytes the tagging
/// allocator counts, and the UUID and load address of every image loaded — at launch or since —
/// which is what offline symbolication against the kept dSYM needs. It is assembled from the
/// stacks, from the allocator's counters, and from text prepared before the crash, and nothing
/// in the handler reads the heap. That is a property of *how it is written*, not a scrub
/// applied afterwards, which is the distinction D-35 is built on.
///
/// **Other threads' registers are not recorded.** Their program counter and the return
/// addresses on their stacks are, because those are code addresses; the rest of a register
/// file can hold anything the thread was working on, which is the heap D-35 keeps out.
///
/// **Where it goes.** One file in the container's `Diagnostics` directory, beside NFR-55's log.
/// D-114: only the most recent report is kept, a new crash replaces an unsent one, and Sift
/// makes no connection for it. At the next launch it is shown in full, and the user can save a
/// copy, reveal it in Finder, or dismiss it — which deletes it.
///
/// **Core dumps.** D-35 requires the operating system's own dumps be disabled for the process.
/// `RLIMIT_CORE` is lowered to zero, hard limit included, before anything else is set up, and
/// the outcome is read back rather than assumed: it is shown in the runtime panel and stamped
/// into every report, so the answer Q-20 asks for is recorded against whichever build is
/// running — the sandboxed Developer ID build included.
///
/// **What cannot be disabled.** The platform's own crash reporter runs outside the process and
/// no application can turn it off; Q-20's other half. Besides backtraces and the loaded
/// libraries it keeps each thread's register state and application-specific text copied out
/// of the process, so nothing establishes that it is free of heap-derived data; it shares
/// anything only under the user's own analytics settings. The runtime panel states it as a
/// limitation rather than implying D-35's guarantee covers it.
enum Diagnostics {
    /// `sift_observe::log::DIRECTORY`, `CRASH_REPORT` and `BUDGET_BYTES` (L-33). The Rust log
    /// and this shell name the same files; the spellings change together, and
    /// `sift-observe`'s `agrees_with_the_macos_shell` tests fail when these lines stop saying
    /// what the register enforces.
    static let directoryName = "Diagnostics"
    static let reportName = "crash-report.txt"
    static let logNames = ["diagnostic.log", "diagnostic.log.1"]
    static let logBudgetBytes: Int64 = 4 * 1024 * 1024
    /// L-34, in days, for the sentence the runtime panel shows.
    static let logRetentionDays = 7

    /// What happened when core dumps were disabled at launch.
    enum CoreDumps {
        case notAttempted
        case disabled
        /// `setrlimit` refused, or the limit read back was not zero.
        case stillEnabled(errno: Int32)
    }

    private(set) static var coreDumps = CoreDumps.notAttempted

    /// Whether the limit is zero, read back — what the layer records with the launch.
    static var coreDumpsDisabled: Bool {
        if case .disabled = coreDumps { return true }
        return false
    }

    /// The report the previous run left, read before this run could replace it.
    private(set) static var pendingReport: String?

    /// `Application Support/net.justinchung.sift/Diagnostics` — under the sandbox, inside the
    /// app's own container. The same root `ApplicationShell` hands the layer.
    static var directory: URL? {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?
            .appendingPathComponent("net.justinchung.sift", isDirectory: true)
            .appendingPathComponent(directoryName, isDirectory: true)
    }

    static var reportURL: URL? { directory?.appendingPathComponent(reportName) }

    /// Called once, from `main`, before the application shell exists.
    static func install() {
        coreDumps = disableCoreDumps()
        guard let directory else { return }
        try? FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true)
        if let url = reportURL, let text = try? String(contentsOf: url, encoding: .utf8) {
            pendingReport = text
        }
        guard let path = reportURL?.path else { return }
        prepareHandler(path: path, header: header())
    }

    static let probeFlag = "--probe-crash-report"

    /// Write a real report and end by the signal that wrote it.
    ///
    /// What it checks is what a unit test cannot: that the handler, in this binary, writes the
    /// counters from the core, every thread's frames, and an image loaded after the handler was
    /// installed. The report goes to the path given, or else to the process's own temporary
    /// directory — the only place a sandboxed build is sure to be allowed to write — and the
    /// path is printed first. Returns only where it could not crash, which is a failure.
    static func probe(arguments: [String]) -> Int32 {
        let path =
            arguments.first
            ?? (NSTemporaryDirectory() as NSString).appendingPathComponent("sift-crash-probe.txt")
        print(path)
        fflush(stdout)
        coreDumps = disableCoreDumps()
        prepareHandler(path: path, header: header())
        // Loaded after the handler, so its line comes from the callback rather than the
        // launch list. A framework an accessory application has no other reason to load.
        _ = dlopen("/System/Library/Frameworks/CoreWLAN.framework/CoreWLAN", RTLD_NOW)
        let parked = Thread {
            while true { sleep(60) }
        }
        parked.start()
        usleep(200_000)
        raise(SIGSEGV)
        return 1
    }

    // MARK: - Core dumps

    private static func disableCoreDumps() -> CoreDumps {
        var none = rlimit(rlim_cur: 0, rlim_max: 0)
        let failed = setrlimit(RLIMIT_CORE, &none) != 0 ? errno : 0
        var now = rlimit()
        guard getrlimit(RLIMIT_CORE, &now) == 0 else { return .stillEnabled(errno: errno) }
        return now.rlim_cur == 0 && now.rlim_max == 0 ? .disabled : .stillEnabled(errno: failed)
    }

    static var coreDumpSentence: String {
        switch coreDumps {
        case .disabled:
            return "Core dumps are off for this process."
        case .stillEnabled(let code):
            return "Core dumps could not be turned off (error \(code)). A crash may leave a full "
                + "memory dump if the system is set to write them."
        case .notAttempted:
            return "Core dumps were not turned off."
        }
    }

    /// Q-20's limitation, stated in the interface as that question requires.
    static let platformReporterSentence =
        "macOS's own crash reporter also records a crash, and no app can turn it off. It keeps "
        + "backtraces, the list of loaded libraries, register values and some text taken from "
        + "Sift at the moment of the crash, so Sift cannot promise it holds none of your data. "
        + "It shares them only as your Analytics & Improvements settings allow."

    // MARK: - The report

    /// Everything the report says that can be known before a crash, prepared now so the
    /// handler has only to copy it.
    private static func header() -> String {
        let info = Bundle.main.infoDictionary ?? [:]
        let version = info["CFBundleShortVersionString"] as? String ?? "unknown"
        let build = info["CFBundleVersion"] as? String ?? "unknown"
        var revision = info["SiftSourceRevision"] as? String ?? ""
        if revision.isEmpty || revision.hasPrefix("$(") { revision = "not recorded" }
        #if arch(arm64)
        let arch = "arm64"
        #else
        let arch = "x86_64"
        #endif
        let started = ISO8601DateFormatter().string(from: Date())
        let dumps: String
        switch coreDumps {
        case .disabled: dumps = "disabled"
        case .stillEnabled(let code): dumps = "could not be disabled (errno \(code))"
        case .notAttempted: dumps = "not attempted"
        }
        let lines = [
            "Sift crash report",
            "",
            "This file holds backtraces of Sift's threads, how many bytes each part of Sift held,",
            "and the identifiers needed to read them. It holds nothing from Sift's memory: no",
            "message, address, subject or password.",
            "Sift never sends it anywhere.",
            "",
            "version: \(version) (build \(build))",
            "revision: \(revision)",
            "architecture: \(arch)",
            "macOS: \(ProcessInfo.processInfo.operatingSystemVersionString)",
            "started: \(started)",
            "core dumps: \(dumps)",
            "",
        ]
        return lines.joined(separator: "\n") + "\n"
    }

    /// The account's real home, not `NSHomeDirectory()`: under the sandbox that is the
    /// container, and an app run from `~/Applications` would keep the account name. Read once,
    /// before the image callback first runs.
    fileprivate static let homes: [String] = {
        var homes = [NSHomeDirectory()]
        if let entry = getpwuid(getuid()), let dir = entry.pointee.pw_dir {
            homes.insert(String(cString: dir), at: 0)
        }
        return homes.filter { !$0.isEmpty }
    }()

    /// One image's line — its UUID and load address, which is what `atos` needs to symbolicate
    /// a frame against the dSYM a release keeps, and its path with the home directory shortened
    /// to `~`, so the report does not carry the account name.
    fileprivate static func imageLine(_ header: UnsafePointer<mach_header>) -> String {
        var path = "unknown"
        var info = Dl_info()
        if dladdr(header, &info) != 0, let name = info.dli_fname {
            path = String(cString: name)
        }
        if let home = homes.first(where: { path.hasPrefix($0 + "/") }) {
            path = "~" + path.dropFirst(home.count)
        }
        let uuid = imageUUID(header) ?? "no-uuid"
        let address = String(UInt(bitPattern: header), radix: 16)
        return "\(uuid) 0x\(address) \(path)\n"
    }

    private static func imageUUID(_ header: UnsafePointer<mach_header>) -> String? {
        guard header.pointee.magic == MH_MAGIC_64 else { return nil }
        var cursor = UnsafeRawPointer(header) + MemoryLayout<mach_header_64>.size
        for _ in 0..<header.pointee.ncmds {
            let command = cursor.load(as: load_command.self)
            if command.cmd == UInt32(LC_UUID) {
                let found = cursor.load(as: uuid_command.self)
                return UUID(uuid: found.uuid).uuidString
            }
            cursor += Int(command.cmdsize)
        }
        return nil
    }

    private static let fatalSignals: [Int32] = [SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT, SIGTRAP]

    /// Copy what the handler needs into memory it can read without allocating, and install it.
    ///
    /// A Rust panic that escapes D-47's catch boundaries aborts, so it arrives here as
    /// `SIGABRT`; so does a Swift runtime trap, as `SIGTRAP` or `SIGILL`.
    private static func prepareHandler(path: String, header: String) {
        crashPath = strdup(path)
        let bytes = Array(header.utf8)
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: bytes.count)
        buffer.initialize(from: bytes, count: bytes.count)
        crashHeader = buffer
        crashHeaderLength = bytes.count
        crashFrames = UnsafeMutablePointer<UnsafeMutableRawPointer?>.allocate(capacity: Int(maxFrames))
        crashDigits = UnsafeMutablePointer<UInt8>.allocate(capacity: 32)
        let counters = UnsafeMutablePointer<UInt8>.allocate(capacity: counterCapacity)
        counters.initialize(repeating: 0, count: counterCapacity)
        crashCounters = counters
        let images = UnsafeMutablePointer<UInt8>.allocate(capacity: imageCapacity)
        images.initialize(repeating: 0, count: imageCapacity)
        crashImages = images
        crashImagesLength = 0
        crashImagesTruncated = false
        // Every image as it loads — the ones loaded at launch, which dyld reports to a callback
        // the moment it is registered, and every one loaded since, which a frame in a plug-in
        // or a lazily loaded framework needs to be symbolicated. Formatted here, in ordinary
        // context, so the handler only copies bytes. Registered after the buffer exists, and
        // never unregistered: dyld has no way to, and the process ends with the handler.
        _ = Diagnostics.homes
        _dyld_register_func_for_add_image(imageAdded)

        // A stack overflow leaves no stack to run a handler on, so the main thread gets one of
        // its own. Other threads' overflows are caught by the guard page and still terminate;
        // they produce the platform's report and not this one.
        let altSize = 64 * 1024
        var stack = stack_t(
            ss_sp: UnsafeMutableRawPointer.allocate(byteCount: altSize, alignment: 16),
            ss_size: altSize, ss_flags: 0)
        sigaltstack(&stack, nil)

        var action = sigaction()
        action.__sigaction_u.__sa_sigaction = crashHandler
        action.sa_flags = SA_SIGINFO | SA_RESETHAND | SA_ONSTACK
        sigemptyset(&action.sa_mask)
        for signal in fatalSignals {
            sigaction(signal, &action, nil)
        }
    }

    // MARK: - Next launch

    /// D-114's notice: the report in full, a copy saved where the user chooses, the file shown in
    /// Finder, or dismissed and deleted. Shown once per launch, and again at the next launch
    /// until it is dismissed.
    static func presentPendingReport() {
        guard let report = pendingReport else { return }
        pendingReport = nil
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        while true {
            let alert = NSAlert()
            alert.messageText = "Sift quit unexpectedly the last time it ran"
            alert.informativeText =
                "It left the report below on this Mac. Sift never sends it anywhere: to report "
                + "the problem, save a copy or show it in Finder, and attach it to an issue "
                + "yourself. Dismissing it deletes it."
            alert.accessoryView = reportView(report)
            alert.addButton(withTitle: "Save a Copy…")
            alert.addButton(withTitle: "Show in Finder")
            alert.addButton(withTitle: "Dismiss")
            switch alert.runModal() {
            case .alertFirstButtonReturn:
                saveCopy(report)
            case .alertSecondButtonReturn:
                reveal()
                return
            default:
                if let url = reportURL { try? FileManager.default.removeItem(at: url) }
                return
            }
        }
    }

    private static func reportView(_ report: String) -> NSView {
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 560, height: 280))
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        scroll.borderType = .bezelBorder
        let text = NSTextView(frame: scroll.bounds)
        text.isEditable = false
        text.font = .monospacedSystemFont(ofSize: 10, weight: .regular)
        text.string = report
        text.isHorizontallyResizable = true
        text.textContainer?.widthTracksTextView = false
        text.textContainer?.containerSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        scroll.documentView = text
        return scroll
    }

    /// The platform's save panel, which is also what grants the sandboxed process the one file
    /// the user named.
    private static func saveCopy(_ report: String) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "Sift crash report.txt"
        panel.allowedContentTypes = [.plainText]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try report.write(to: url, atomically: true, encoding: .utf8)
        } catch {
            NSAlert(error: error).runModal()
        }
    }

    // MARK: - Collecting them

    /// Show the log and any report in Finder, so a QA pass can attach them without a terminal.
    static func reveal() {
        guard let directory else { return }
        try? FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true)
        let present = ([reportName] + logNames)
            .map { directory.appendingPathComponent($0) }
            .filter { FileManager.default.fileExists(atPath: $0.path) }
        if present.isEmpty {
            NSWorkspace.shared.open(directory)
        } else {
            NSWorkspace.shared.activateFileViewerSelecting(present)
        }
    }

    /// The log's live size on disk, against L-33's budget.
    static func logBytes() -> Int64 {
        guard let directory else { return 0 }
        return logNames.reduce(0) { total, name in
            let path = directory.appendingPathComponent(name).path
            let size = (try? FileManager.default.attributesOfItem(atPath: path)[.size]) as? Int64
            return total + (size ?? 0)
        }
    }

    static var reportExists: Bool {
        guard let url = reportURL else { return false }
        return FileManager.default.fileExists(atPath: url.path)
    }
}

// MARK: - The handler's state
//
// File-scope rather than static members, and all of it assigned in `prepareHandler` before the
// handler is installed, so the handler touches no lazily-initialised storage. Nothing the
// handler runs allocates, locks, or calls into Swift's runtime: it is `open`, `write`,
// `backtrace`, `backtrace_symbols_fd`, `close`, the core's `sift_crash_counters`, and the Mach
// calls that list, suspend and read other threads, over memory prepared at launch and the
// stack. The image callback is the exception that proves the rule: it runs in ordinary
// context, whenever an image loads, and is where the image lines are formatted.

private let maxFrames: Int32 = 128
/// Room for every subsystem's line; `sift_crash_counters` leaves out what does not fit whole.
private let counterCapacity = 4096
/// Room for the images' lines — a few hundred at launch, about 150 bytes each. Fixed, so the
/// list is bounded however many a long session loads; past it the report says so.
private let imageCapacity = 512 * 1024
private var crashPath: UnsafeMutablePointer<CChar>?
private var crashHeader: UnsafeMutablePointer<UInt8>?
private var crashHeaderLength = 0
private var crashFrames: UnsafeMutablePointer<UnsafeMutableRawPointer?>?
private var crashDigits: UnsafeMutablePointer<UInt8>?
private var crashCounters: UnsafeMutablePointer<UInt8>?
private var crashImages: UnsafeMutablePointer<UInt8>?
private var crashImagesLength = 0
private var crashImagesTruncated = false
private var crashing: sig_atomic_t = 0
private var crashingThread: pthread_t?

/// dyld's add-image callback: one line per image, appended whole or not at all.
///
/// dyld calls it under its own lock, one image at a time, so two never append at once. The
/// handler reads the length and then the bytes before it, which an image loading on another
/// thread mid-crash can only lengthen.
private let imageAdded: @convention(c) (UnsafePointer<mach_header>?, Int) -> Void = { header, _ in
    guard let header, let images = crashImages else { return }
    let line = Array(Diagnostics.imageLine(header).utf8)
    guard crashImagesLength + line.count <= imageCapacity else {
        crashImagesTruncated = true
        return
    }
    line.withUnsafeBufferPointer { bytes in
        guard let base = bytes.baseAddress else { return }
        (images + crashImagesLength).update(from: base, count: bytes.count)
    }
    crashImagesLength += line.count
}

private func writeStatic(_ fd: Int32, _ text: StaticString) {
    text.withUTF8Buffer { buffer in _ = write(fd, buffer.baseAddress, buffer.count) }
}

/// One word of this process's memory, read through the kernel rather than dereferenced, so an
/// address a corrupt frame chain points at fails the read instead of faulting the handler.
private func readWord(_ address: UInt) -> UInt? {
    var value: UInt = 0
    var size: vm_size_t = 0
    let result = withUnsafeMutablePointer(to: &value) { pointer in
        vm_read_overwrite(
            mach_task_self_, vm_address_t(address), vm_size_t(MemoryLayout<UInt>.size),
            vm_address_t(UInt(bitPattern: pointer)), &size)
    }
    return result == KERN_SUCCESS && size == MemoryLayout<UInt>.size ? value : nil
}

/// A code address as a frame. On arm64 the bits above the address space are cleared, because a
/// return address saved by system code can carry a pointer-authentication signature there.
private func frameAddress(_ value: UInt) -> UnsafeMutableRawPointer? {
    #if arch(arm64)
    return UnsafeMutableRawPointer(bitPattern: value & 0x0000_7FFF_FFFF_FFFF)
    #else
    return UnsafeMutableRawPointer(bitPattern: value)
    #endif
}

/// The three registers a walk needs — program counter, frame pointer, and the link register
/// where the architecture has one — and nothing else of the thread's state.
private func registers(_ thread: thread_act_t) -> (pc: UInt, fp: UInt, lr: UInt)? {
    #if arch(arm64)
    var state = arm_thread_state64_t()
    var count = mach_msg_type_number_t(
        MemoryLayout<arm_thread_state64_t>.size / MemoryLayout<natural_t>.size)
    let result = withUnsafeMutablePointer(to: &state) { pointer in
        pointer.withMemoryRebound(to: natural_t.self, capacity: Int(count)) {
            thread_get_state(thread, ARM_THREAD_STATE64, $0, &count)
        }
    }
    guard result == KERN_SUCCESS else { return nil }
    return (UInt(state.__pc), UInt(state.__fp), UInt(state.__lr))
    #else
    var state = x86_thread_state64_t()
    var count = mach_msg_type_number_t(
        MemoryLayout<x86_thread_state64_t>.size / MemoryLayout<natural_t>.size)
    let result = withUnsafeMutablePointer(to: &state) { pointer in
        pointer.withMemoryRebound(to: natural_t.self, capacity: Int(count)) {
            thread_get_state(thread, x86_THREAD_STATE64, $0, &count)
        }
    }
    guard result == KERN_SUCCESS else { return nil }
    return (UInt(state.__rip), UInt(state.__rbp), 0)
    #endif
}

/// A suspended thread's frames: its program counter, its link register where the innermost
/// function has not saved it yet, then the return address in each frame record the frame
/// pointer chain reaches. No other register is read into the report.
private func walk(_ thread: thread_act_t, into frames: UnsafeMutablePointer<UnsafeMutableRawPointer?>)
    -> Int32
{
    guard let (pc, start, lr) = registers(thread) else { return 0 }
    var fp = start
    var n: Int32 = 0
    frames[Int(n)] = frameAddress(pc)
    n += 1
    // The first saved return address, so the link register is written only where it says
    // something the chain does not — a thread stopped in a leaf, such as a system call stub.
    let firstReturn = fp == 0 ? nil : readWord(fp + UInt(MemoryLayout<UInt>.size))
    if lr != 0 && lr != firstReturn {
        frames[Int(n)] = frameAddress(lr)
        n += 1
    }
    while n < maxFrames && fp != 0 && fp % UInt(MemoryLayout<UInt>.size) == 0 {
        guard let next = readWord(fp), let returnAddress = readWord(fp + UInt(MemoryLayout<UInt>.size)),
            returnAddress != 0
        else { break }
        frames[Int(n)] = frameAddress(returnAddress)
        n += 1
        // A stack grows down, so each caller's record is above its callee's. Anything else is
        // the end of the chain or a corrupt one, and either ends the walk.
        guard next > fp else { break }
        fp = next
    }
    return n
}

/// Every thread but the crashing one: suspended while its stack is read, resumed before its
/// frames are symbolicated, because symbolication takes the loader's lock and a thread stopped
/// holding it would stop the report with it.
private func writeOtherThreads(_ fd: Int32) {
    guard let frames = crashFrames else { return }
    let task = mach_task_self_
    var list: thread_act_array_t?
    var count: mach_msg_type_number_t = 0
    guard task_threads(task, &list, &count) == KERN_SUCCESS, let threads = list else {
        writeStatic(fd, "(the threads could not be listed)\n")
        return
    }
    let me = pthread_mach_thread_np(pthread_self())
    for index in 0..<Int(count) {
        let thread = threads[index]
        if thread != me {
            writeStatic(fd, "\nthread ")
            writeNumber(fd, UInt(index), radix: 10)
            writeStatic(fd, ":\n")
            var n: Int32 = 0
            if thread_suspend(thread) == KERN_SUCCESS {
                n = walk(thread, into: frames)
                thread_resume(thread)
            }
            if n > 0 {
                backtrace_symbols_fd(frames, n, fd)
            } else {
                writeStatic(fd, "(its frames could not be read)\n")
            }
        }
        mach_port_deallocate(task, thread)
    }
    vm_deallocate(
        task, vm_address_t(UInt(bitPattern: threads)),
        vm_size_t(Int(count) * MemoryLayout<thread_act_t>.stride))
}

/// A number, in `radix`, without allocating.
private func writeNumber(_ fd: Int32, _ value: UInt, radix: UInt) {
    guard let digits = crashDigits else { return }
    var n = value
    var index = 32
    repeat {
        index -= 1
        let digit = UInt8(truncatingIfNeeded: n % radix)
        digits[index] = digit < 10 ? 0x30 + digit : 0x61 + digit - 10
        n /= radix
    } while n > 0 && index > 0
    _ = write(fd, digits + index, 32 - index)
}

private let crashHandler:
    @convention(c) (Int32, UnsafeMutablePointer<__siginfo>?, UnsafeMutableRawPointer?) -> Void = {
        signal, info, _ in
        // A second fatal signal while the first is being written. Returning would not keep the
        // first report: `SA_RESETHAND` has put this signal back to its default on entry, so the
        // returning thread re-faults straight into the default action and ends the process
        // mid-write, truncating the report. So another thread waits here, bounded, for the
        // crashing thread to finish and end the process itself; only if that never comes does
        // it fall through and end it. (A second thread faulting on the *same* signal never
        // reaches this handler — `SA_RESETHAND` already reset it — and ends the process
        // wherever the first report has got to.) The crashing thread faulting again inside its
        // own handler cannot wait on itself, so it ends at once and its report is as far as it
        // got. `pthread_self` reads the thread's own register and takes no lock. The claim is a plain store, not an atomic exchange — the shell targets
        // a macOS without Swift's atomics — so two threads faulting in the same instant can
        // both claim it, and then the file can hold the two reports interleaved.
        if crashing != 0 {
            if pthread_self() != crashingThread {
                var tick = timespec(tv_sec: 0, tv_nsec: 100_000_000)
                for _ in 0..<50 { nanosleep(&tick, nil) }
            }
        } else if let path = crashPath {
            crashing = 1
            crashingThread = pthread_self()
            let fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0o600)
            if fd >= 0 {
                if let header = crashHeader { _ = write(fd, header, crashHeaderLength) }
                writeStatic(fd, "signal: ")
                writeNumber(fd, UInt(signal), radix: 10)
                writeStatic(fd, "\nfault address: 0x")
                writeNumber(fd, UInt(bitPattern: info?.pointee.si_addr), radix: 16)
                writeStatic(
                    fd, "\n\nper-subsystem live bytes, as the tagging allocator counts them:\n")
                if let counters = crashCounters {
                    let written = sift_crash_counters(counters, counterCapacity)
                    _ = write(fd, counters, written)
                }
                writeStatic(fd, "\nbacktrace of the thread that crashed:\n")
                if let frames = crashFrames {
                    let count = backtrace(frames, maxFrames)
                    backtrace_symbols_fd(frames, count, fd)
                }
                writeStatic(fd, "\nthe other threads (no register but the program counter is recorded):\n")
                writeOtherThreads(fd)
                writeStatic(fd, "\nbinary images (uuid, load address, path):\n")
                if let images = crashImages { _ = write(fd, images, crashImagesLength) }
                if crashImagesTruncated {
                    writeStatic(fd, "(more images were loaded than the report has room to list)\n")
                }
                close(fd)
            }
        }
        // The default action again, unblocked, so the process ends the way it would have —
        // including the platform's own report, which Sift cannot suppress. Returning instead
        // is not enough: a trap instruction re-executed after the handler returns was observed
        // to spin rather than terminate. `_exit` is the floor if the signal somehow does not.
        Darwin.signal(signal, SIG_DFL)
        var only = sigset_t()
        sigemptyset(&only)
        sigaddset(&only, signal)
        pthread_sigmask(SIG_UNBLOCK, &only, nil)
        raise(signal)
        _exit(128 + signal)
    }
