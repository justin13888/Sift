import AppKit
import CSift

/// FR-10's attachment list, and NFR-53's save.
///
/// **Nothing here has been downloaded.** The list is built from the structure the body's open
/// already fetched (#258); a forty-megabyte part costs nothing until somebody presses Save,
/// which is a claim about requests rather than about intentions.
///
/// The save is two gestures because the requirement is two gestures: the exact final path is
/// resolved and **shown** before anything is written. A chooser that let the user type a name
/// would put a sender-supplied name back into the path by the back door — so the user chooses
/// the *directory* and Sift derives the name, then shows exactly what it derived.
final class AttachmentBar: NSView {
    private let stack = NSStackView()
    private var app: OpaquePointer?
    private var message = SiftId.zero

    override init(frame: NSRect) {
        super.init(frame: frame)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.edgeInsets = NSEdgeInsets(top: 10, left: 24, bottom: 10, right: 24)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// The listing requested and not yet answered, by ticket (#258). An answer to any other
    /// ticket is for a message this bar has moved on from.
    private var ticket: UInt64?

    /// List `message`'s attachments.
    ///
    /// **Asked, not waited for** (#258). Under a body the reader just drew, the layer answers
    /// from the structure that open already fetched, on the next turn of the loop; otherwise it
    /// queues the request like the body's. The bar stays hidden until the answer says there is
    /// something to list.
    func show(app: OpaquePointer, message: SiftId) {
        self.app = app
        self.message = message
        clear()
        // Retained for the request, and released by the one answer the layer guarantees it.
        let context = Unmanaged.passRetained(self).toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_attachments(
            UnsafeMutablePointer(app), message,
            { context, ticket, status, _, rows in
                guard let context else { return }
                let me = Unmanaged<AttachmentBar>.fromOpaque(context).takeRetainedValue()
                // **Receive, record, return** — D-48. The rows are the callback's alone, so
                // they are drawn from here and not kept.
                me.listed(ticket: ticket, rows: status == Ok ? rows : SiftRows_SiftAttachment())
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<AttachmentBar>.fromOpaque(context).release()
            return
        }
        self.ticket = ticket
    }

    /// Hide the bar and stop waiting for any listing.
    func clear() {
        ticket = nil
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        isHidden = true
    }

    /// The answer to `show`, on the main loop.
    private func listed(ticket: UInt64, rows: SiftRows_SiftAttachment) {
        guard ticket == self.ticket else { return }
        self.ticket = nil
        guard let ptr = rows.ptr, rows.len > 0 else {
            isHidden = true
            return
        }
        isHidden = false

        let heading = NSTextField(
            labelWithString: rows.len == 1 ? "1 attachment" : "\(rows.len) attachments")
        heading.font = .preferredFont(forTextStyle: .caption1)
        heading.textColor = .secondaryLabelColor
        stack.addArrangedSubview(heading)

        for index in 0..<rows.len {
            stack.addArrangedSubview(row(ptr[index]))
        }
    }

    private func row(_ attachment: SiftAttachment) -> NSView {
        let part = SiftText.string(attachment.part)
        let displayName = SiftText.string(attachment.display_name)
        let fileName = SiftText.string(attachment.file_name)

        let name = NSTextField(labelWithString: displayName.isEmpty ? fileName : displayName)
        name.font = .preferredFont(forTextStyle: .body)
        name.lineBreakMode = .byTruncatingMiddle

        let size = NSTextField(labelWithString: AttachmentBar.bytes(attachment.declared_size))
        size.font = .preferredFont(forTextStyle: .caption1)
        size.textColor = .secondaryLabelColor

        let save = NSButton(title: "Save…", target: self, action: #selector(tapSave(_:)))
        save.bezelStyle = .rounded
        save.controlSize = .small
        save.identifier = NSUserInterfaceItemIdentifier(part)

        let row = NSStackView(views: [name, size, NSView(), save])
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 10

        guard attachment.warning != 0 else { return row }

        // FR-10's warning, stated in the list rather than only at the moment of opening — a
        // user deciding whether to save should be told before they decide, not after.
        let warning = NSTextField(labelWithString: AttachmentBar.why(attachment.warning))
        warning.font = .preferredFont(forTextStyle: .caption1)
        warning.textColor = .systemOrange
        warning.lineBreakMode = .byWordWrapping
        warning.setAccessibilityLabel("Warning. \(AttachmentBar.why(attachment.warning))")

        let column = NSStackView(views: [row, warning])
        column.orientation = .vertical
        column.alignment = .leading
        column.spacing = 2
        return column
    }

    /// The three sources, said separately. "This is a program" and "this says it is a document
    /// and is named like a program" are different sentences, and the second is the one worth
    /// reading — a sender who labels an executable as a document has told you something.
    private static func why(_ bits: UInt32) -> String {
        let found = AttachmentWarning.members(of: bits)
        // The disagreement first: it is the one worth reading.
        let reasons: [String] = found.reversed().compactMap { warning in
            switch warning {
            case .disagrees: return "its declared type and its name disagree"
            case .extension: return "its name ends in an extension the system will execute"
            case .declared: return found.count == 1 ? "it is a program" : nil
            }
        }
        return "Careful — " + reasons.joined(separator: ", and ") + "."
    }

    private static func bytes(_ n: UInt64) -> String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        return formatter.string(fromByteCount: Int64(bitPattern: n))
    }

    @objc private func tapSave(_ sender: NSButton) {
        guard let app, let window = self.window,
            let part = sender.identifier?.rawValue
        else { return }

        // A directory rather than a file. NFR-53 derives the name, and a panel that let the
        // user type one would hand the naming back to whoever chose the sender's.
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.prompt = "Choose"
        panel.message = "Where should Sift save this attachment?"
        panel.beginSheetModal(for: window) { [weak self] response in
            guard response == .OK, let directory = panel.url else { return }
            self?.confirm(app: app, part: part, directory: directory, window: window)
        }
    }

    /// Resolve the path, show it, and write only on confirmation.
    private func confirm(app: OpaquePointer, part: String, directory: URL, window: NSWindow) {
        var plan = SiftSavePlan()
        let planned = SiftText.withBytes(part) { partPtr, partLen in
            SiftText.withBytes(directory.path) { pathPtr, pathLen in
                sift_plan_attachment_save(
                    UnsafeMutablePointer(app), message,
                    partPtr, partLen, pathPtr, pathLen, &plan) == Ok
            }
        }
        guard planned else {
            AttachmentBar.report("Sift could not work out where to put this file.", on: window)
            return
        }

        // Copied out now: the plan's path is borrowed from the layer, and the write below may
        // replace what it points at before NFR-49's marking needs it.
        let finalPath = SiftText.string(plan.final_path)
        let alert = NSAlert()
        alert.messageText = "Save this attachment?"
        var text = "Sift will write:\n\n\(finalPath)"
        if plan.renamed != 0 {
            // The requirement's own words: a sender-supplied filename never becomes a path.
            // Saying so is what makes the difference visible rather than surprising.
            text += "\n\nThe name comes from the sender, so Sift has derived a safe one."
        }
        alert.informativeText = text
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        let handle = plan.plan
        alert.beginSheetModal(for: window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.write(app: app, plan: handle, finalPath: finalPath, window: window)
        }
    }

    /// One save the layer is fetching and writing, waiting for its answer (#262).
    private final class Saving {
        let finalPath: String
        weak var window: NSWindow?
        init(finalPath: String, window: NSWindow) {
            self.finalPath = finalPath
            self.window = window
        }
    }

    /// Ask the layer to fetch the part and write it to the path that was shown.
    ///
    /// **Asked, not made** (#262). The fetch is a provider round trip and the write is a disk
    /// write of up to the part's whole size, so neither happens on this loop: the call returns
    /// at once, and the answer arrives on a later turn through the callback. A save is never
    /// superseded — two saves are two files — so each keeps its own context, retained for the
    /// request and released by the one answer the layer guarantees it.
    private func write(app: OpaquePointer, plan: UInt64, finalPath: String, window: NSWindow) {
        let context = Unmanaged.passRetained(Saving(finalPath: finalPath, window: window))
            .toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_attachment_save(
            UnsafeMutablePointer(app), plan,
            { context, _, status, _, outcome in
                guard let context else { return }
                let saving = Unmanaged<Saving>.fromOpaque(context).takeRetainedValue()
                // **Receive, record, return** — D-48. The outcome is the callback's alone, so
                // its numbers are copied out here.
                let warning = status == Ok ? outcome?.pointee.warning : nil
                AttachmentBar.saved(saving, status: status, warning: warning)
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<Saving>.fromOpaque(context).release()
            AttachmentBar.report(
                "Sift could not write the file. Nothing was overwritten.", on: window)
            return
        }
    }

    /// The answer to `write`, on the main loop.
    private static func saved(_ saving: Saving, status: SiftStatus, warning: UInt32?) {
        guard let window = saving.window else { return }
        guard status == Ok, let warning else {
            // The plan was consumed by the request, so saving again asks for a new one — and
            // shows the path it resolves before anything is written, as the first did.
            AttachmentBar.report(
                status == Throttled
                    ? "The mail server asked Sift to wait, so nothing was written. Save again in a moment."
                    : "Sift could not write the file. Nothing was overwritten.",
                on: window)
            return
        }
        // NFR-49: checked and applied on every save, and an absence is said rather than
        // left for the user to assume they are protected. When the marking fails, FR-10's
        // warning is the only protection left, so the two are said together, never one
        // in place of the other.
        let marked = Provenance.mark(URL(fileURLWithPath: saving.finalPath))
        var parts: [String] = []
        if !marked {
            parts.append(
                "Saved, but macOS did not accept the downloaded-from-the-internet marking, "
                    + "so it will not check this file when you open it.")
        }
        if warning != 0 {
            if marked { parts.append("Saved.") }
            parts.append("\(AttachmentBar.why(warning)) Sift will not open it for you.")
        }
        if !parts.isEmpty {
            AttachmentBar.report(parts.joined(separator: " "), on: window)
        }
    }

    private static func report(_ message: String, on window: NSWindow) {
        let alert = NSAlert()
        alert.messageText = message
        alert.addButton(withTitle: "OK")
        alert.beginSheetModal(for: window, completionHandler: nil)
    }
}
