import AppKit

/// D-38's reconciliation notice, inside the window: **a write the provider refused, said where a
/// sighted person is already looking.** A gesture that could not be made on all of a selection
/// (#469) is said here too.
///
/// The notification reaches someone with no window open, and VoiceOver hears the sentence from
/// the application shell; neither reaches a sighted person who denied notifications, which is a
/// decision about new mail and not about being told that a change did not take effect. So every
/// main window draws the notice too, whatever the notification permission is.
///
/// **Non-blocking, and nothing moves.** It sits over the split view above the undo toast, clear
/// of the badge at the top, takes no focus, and appears and leaves by `isHidden` alone — so the
/// notice under reduced motion is the notice. It stays long enough to read, and the timer that
/// takes it down exists only while it is shown: an always-on timer is the idle wakeup NFR-11
/// counts.
final class ReconciliationBar: NSView {
    /// How long the notice stays. Long enough to read a sentence naming an action, a count and
    /// an account twice over; a hypothesis like every other number here.
    static let shownFor: TimeInterval = 12

    private let label = NSTextField(wrappingLabelWithString: "")
    private let close = NSButton()
    private var timer: Timer?

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor
        layer?.borderColor = NSColor.systemOrange.cgColor
        layer?.borderWidth = 1

        let icon = NSImageView(
            image: NSImage(
                systemSymbolName: "exclamationmark.arrow.circlepath",
                accessibilityDescription: nil) ?? NSImage())
        icon.contentTintColor = .systemOrange
        label.font = .preferredFont(forTextStyle: .callout)
        label.maximumNumberOfLines = 3
        label.preferredMaxLayoutWidth = 520
        close.title = "Dismiss"
        close.bezelStyle = .rounded
        close.controlSize = .small
        close.target = self
        close.action = #selector(dismiss)
        close.refusesFirstResponder = true

        let stack = NSStackView(views: [icon, label, close])
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 10
        stack.edgeInsets = NSEdgeInsets(top: 8, left: 12, bottom: 8, right: 10)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        isHidden = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Show `sentence`, replacing whatever this bar was showing. Not announced from here: the
    /// application shell says the sentence once for every window, and a window per announcement
    /// would say it once per window.
    func show(_ sentence: String) {
        label.stringValue = sentence
        setAccessibilityLabel(label.stringValue)
        isHidden = false
        timer?.invalidate()
        let timer = Timer(timeInterval: Self.shownFor, repeats: false) { [weak self] _ in
            self?.dismiss()
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    @objc private func dismiss() {
        isHidden = true
        timer?.invalidate()
        timer = nil
    }

    deinit {
        timer?.invalidate()
    }
}
