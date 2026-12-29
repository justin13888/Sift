import AppKit
import CSift

/// FR-15's timed undo, as a transient in-window affordance.
///
/// **The record is the layer's, not this view's.** D-86 is explicit about why: a window shell
/// is destroyed when its window closes, in a product that runs with no window at all, so a
/// countdown owned by a view would die with the view — and a user who archives a message and
/// closes the window would silently lose the undo. This reads `sift_undoable` and draws it.
///
/// **The countdown is not a deadline on reversibility.** Every intent but permanent delete
/// stays reversible for as long as the message exists, through the ordinary interface. Only
/// the toast is transient, and only for intents that take the message out of view — where the
/// user has nothing left to click. A countdown on every message the reader marks read would
/// make the mechanism worthless by making it constant.
final class UndoBar: NSView {
    private let label = NSTextField(labelWithString: "")
    private let button = NSButton()
    private var timer: Timer?
    private var app: OpaquePointer?
    var onUndo: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor

        label.font = .preferredFont(forTextStyle: .callout)
        button.title = "Undo"
        button.bezelStyle = .rounded
        button.controlSize = .small
        button.target = self
        button.action = #selector(tap)
        button.keyEquivalent = "z"
        button.keyEquivalentModifierMask = [.command]
        button.toolTip = "Undo the last change (\u{2318}Z)"

        let stack = NSStackView(views: [label, button])
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 12
        stack.edgeInsets = NSEdgeInsets(top: 8, left: 14, bottom: 8, right: 10)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
        isHidden = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Refresh from the layer. Called after every gesture, and on the countdown's own tick.
    func refresh(app: OpaquePointer) {
        self.app = app
        // A gesture being carried out in steps (D-156), and nothing to undo until it ends.
        // Asked for as well as heard, so that a window opened part way draws it too.
        var progress = SiftGestureProgress()
        if sift_gesture_progress(UnsafeMutablePointer(app), &progress) == Ok {
            let words = GestureWords.progress(
                SiftText.string(progress.intent), undoing: progress.undoing != 0,
                done: progress.done, of: progress.total)
            show(GestureWords.bar(progress: words, undoable: nil, undoOnShow: undoOnShow))
            return
        }
        var record = SiftUndoable()
        var undoable: GestureWords.Undoable?
        if sift_undoable(UnsafeMutablePointer(app), &record) == Ok {
            undoable = GestureWords.Undoable(
                intent: SiftText.string(record.intent), messages: record.messages,
                timed: record.timed != 0, remainingMillis: record.remaining_millis,
                junk: JunkReporting(crossing: record.junk_reporting))
        }
        show(GestureWords.bar(progress: nil, undoable: undoable, undoOnShow: undoOnShow))
    }

    private var undoOnShow: Bool { !isHidden && !button.isHidden }

    /// Draw what `GestureWords.bar` chose.
    private func show(_ bar: GestureWords.Bar) {
        switch bar {
        case .hidden:
            hide()
        case .progress(let words):
            timer?.invalidate()
            timer = nil
            button.isHidden = true
            label.stringValue = words
            setAccessibilityLabel(words)
            isHidden = false
        case .undo(let words, let announcement):
            button.isHidden = false
            label.stringValue = words
            setAccessibilityLabel("\(words). Undo available.")
            isHidden = false
            // From the window in front only: every window draws the same record. An empty
            // announcement is not spoken.
            if window?.isMainWindow ?? true {
                announce(announcement, priority: .high, from: self)
            }
            startTicking()
        }
    }

    private func startTicking() {
        guard timer == nil else { return }
        // Half-second, so the visible number never lags the truth by a whole second. The timer
        // exists only while a countdown does — an always-on timer in a resident process is
        // exactly the wakeup NFR-11 counts.
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
            guard let self, let app = self.app else { return }
            self.refresh(app: app)
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func hide() {
        isHidden = true
        timer?.invalidate()
        timer = nil
    }

    @objc private func tap() {
        onUndo?()
    }

    deinit {
        timer?.invalidate()
    }
}
