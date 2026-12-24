import AppKit
import CSift

/// FR-29's chrome: what the message asked for, what was withheld, and under which rule.
///
/// **Native, and never markup.** A count drawn inside the body is one a sender can write, and
/// a "load images" control drawn inside it is one a sender can counterfeit — which is the
/// reason the resource broker requires every affordance be native. This bar is that
/// requirement made concrete: nothing a sender sends can reach any pixel of it.
///
/// The disclosure exists because a count with nothing behind it tells a user that something
/// happened without telling them what. Each row names the element, the address as it really
/// reads, and the rule — and where no filter list is loaded, it says *that* rather than naming
/// a rule that did not run.
final class BlockedContentBar: NSView {
    private let summary = NSTextField(labelWithString: "")
    private let disclosure = NSButton()
    private let detail = NSStackView()
    private let loadOnce = NSButton()
    private let alwaysAllow = NSButton()
    /// D-134: that the images the message may load are being held, and for how long at most.
    /// Here, beside what was withheld, because a sentence about waiting that a sender could
    /// draw is one a sender would.
    private let held = NSTextField(labelWithString: "")
    /// The longest hold the bar is saying, in seconds; zero once nothing is held.
    private(set) var heldSeconds: UInt32 = 0
    /// What only says what was withheld, hidden where nothing was.
    private var withheldViews: [NSView] = []

    /// Load the withheld resources for this document only.
    var onLoadOnce: (() -> Void)?
    /// Key a durable allowance on the sender's origin.
    var onAlwaysAllow: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        build()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private func build() {
        wantsLayer = true
        layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor

        summary.font = .preferredFont(forTextStyle: .callout)
        summary.lineBreakMode = .byTruncatingTail

        disclosure.bezelStyle = .disclosure
        disclosure.setButtonType(.onOff)
        disclosure.title = ""
        disclosure.target = self
        disclosure.action = #selector(toggleDetail)
        disclosure.setAccessibilityLabel("Show what was not loaded")
        disclosure.toolTip = "Show each resource that was not loaded, and the rule that withheld it"

        loadOnce.title = "Load Once"
        loadOnce.bezelStyle = .rounded
        loadOnce.controlSize = .small
        loadOnce.target = self
        loadOnce.action = #selector(tapLoadOnce)
        loadOnce.toolTip = "Load the remote content for this message only"

        alwaysAllow.title = "Always Load From This Sender"
        alwaysAllow.bezelStyle = .rounded
        alwaysAllow.controlSize = .small
        alwaysAllow.target = self
        alwaysAllow.action = #selector(tapAlwaysAllow)
        alwaysAllow.toolTip = "Load remote content in every message from this sender"

        detail.orientation = .vertical
        detail.alignment = .leading
        detail.spacing = 3
        detail.isHidden = true

        let top = NSStackView(views: [disclosure, summary, NSView(), loadOnce, alwaysAllow])
        top.orientation = .horizontal
        top.alignment = .centerY
        top.spacing = 8

        held.font = .preferredFont(forTextStyle: .callout)
        held.textColor = .secondaryLabelColor
        held.lineBreakMode = .byTruncatingTail
        withheldViews = [top]

        let stack = NSStackView(views: [held, top, detail])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.edgeInsets = NSEdgeInsets(top: 8, left: 24, bottom: 8, right: 24)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
    }

    /// Draw the bar for one document, or hide it where nothing was withheld and nothing is held.
    ///
    /// `held` is the longest, in seconds, that the document's allowed images wait before they are
    /// asked for (D-134), and zero where they do not.
    ///
    /// `mayAlwaysAllow` is false where nothing authenticated the message. The durable-allowance
    /// button is then **removed rather than disabled**: an allowance keyed on nothing would
    /// apply to every sender, which is the opposite of what the button says it does.
    func show(
        app: OpaquePointer, token: String, blocked: UInt32, held seconds: UInt32,
        mayAlwaysAllow: Bool
    ) {
        heldSeconds = seconds
        held.isHidden = seconds == 0
        held.stringValue = BlockedContentBar.heldWords(seconds)
        // D-135: what was allowed and the image proxy did not deliver, which is known only once
        // the document has loaded. One count with what was refused, because to the reader both
        // are images that are not there; the reason beside each says which it was.
        let undelivered = BlockedContentBar.rows(app: app, token: token, from: sift_document_undelivered)
        let missing = Int(blocked) + undelivered.count
        withheldViews.forEach { $0.isHidden = missing == 0 }
        detail.isHidden = missing == 0 || disclosure.state != .on
        guard missing > 0 else {
            isHidden = seconds == 0
            setAccessibilityLabel(held.stringValue)
            return
        }
        isHidden = false
        summary.stringValue =
            missing == 1
            ? "1 remote resource not loaded"
            : "\(missing) remote resources not loaded"
        // With nothing refused there is nothing to allow, and asking again is what is left.
        alwaysAllow.isHidden = !mayAlwaysAllow || blocked == 0
        loadOnce.title = blocked == 0 ? "Try Again" : "Load Once"
        loadOnce.toolTip =
            blocked == 0
            ? "Ask for the images again" : "Load the remote content for this message only"

        detail.arrangedSubviews.forEach { $0.removeFromSuperview() }
        let withheld = BlockedContentBar.rows(app: app, token: token, from: sift_document_withheld)
        for row in withheld + undelivered {
            let label = NSTextField(labelWithString: row)
            label.font = .monospaced(.caption1)
            label.textColor = .secondaryLabelColor
            label.lineBreakMode = .byTruncatingMiddle
            detail.addArrangedSubview(label)
        }
        setAccessibilityLabel("\(summary.stringValue). Details available.")
    }

    /// The document finished loading, so every image it may load was let go and answered: stop
    /// saying they are held, and count the ones the image proxy did not deliver.
    func imagesAnswered(
        app: OpaquePointer, token: String, blocked: UInt32, mayAlwaysAllow: Bool
    ) {
        show(app: app, token: token, blocked: blocked, held: 0, mayAlwaysAllow: mayAlwaysAllow)
    }

    private static func heldWords(_ seconds: UInt32) -> String {
        "Images are held, and load within \(seconds) seconds, so that opening this message is "
            + "harder to time"
    }

    /// Read the disclosure's rows from the layer.
    ///
    /// The rows borrow from the open document and are valid until it is closed, so each one is
    /// copied into a Swift string here rather than held.
    private static func rows(
        app: OpaquePointer, token: String,
        from read: (
            UnsafeMutablePointer<SiftApp>?, UnsafePointer<UInt8>?, Int,
            UnsafeMutablePointer<SiftRows_SiftWithheld>?
        ) -> SiftStatus
    ) -> [String] {
        var rows = SiftRows_SiftWithheld()
        let ok = SiftText.withBytes(token) { ptr, len in
            read(UnsafeMutablePointer(app), ptr, len, &rows) == Ok
        }
        guard ok, let ptr = rows.ptr, rows.len > 0 else { return [] }
        return (0..<rows.len).map { index in
            let row = ptr[index]
            let element = SiftText.string(row.element)
            let attribute = SiftText.string(row.attribute)
            let displayed = SiftText.string(row.displayed)
            let rule = SiftText.string(row.rule)
            return "\(element)@\(attribute)  \(displayed) — \(rule)"
        }
    }

    @objc private func toggleDetail() {
        detail.isHidden = disclosure.state != .on
    }

    @objc private func tapLoadOnce() {
        onLoadOnce?()
    }

    @objc private func tapAlwaysAllow() {
        onAlwaysAllow?()
    }
}

/// Copying a borrowed UTF-8 pointer-and-length, in one place.
///
/// **Never NUL-terminated, and the length is authoritative** — nothing on this boundary scans
/// for a terminator, because a sender can put a NUL in a display name and a scan would truncate
/// there. `String(cString:)` is the exact mistake this exists to prevent.
enum SiftText {
    static func string(_ s: SiftStr) -> String {
        guard let ptr = s.ptr, s.len > 0 else { return "" }
        return String(decoding: UnsafeBufferPointer(start: ptr, count: s.len), as: UTF8.self)
    }

    /// Lend a Swift string to the layer as a pointer and a length, for the duration of `body`.
    ///
    /// The layer copies what it needs before returning, so the borrow never outlives the call
    /// — the same contract as the one above, in the other direction.
    static func withBytes<R>(_ s: String, _ body: (UnsafePointer<UInt8>?, Int) -> R) -> R {
        var s = s
        return s.withUTF8 { body($0.baseAddress, $0.count) }
    }
}
