import AppKit
import CSift

/// FR-20's operators, completed as they are typed, and the query's reading said as it is typed.
///
/// **The grammar is the layer's.** The operator names, which of them take a closed set of
/// values and what those values are, and how each token of the query will be read all come
/// across the boundary (`sift_query_operators`, `sift_check_query`) from the parser the search
/// itself runs. This side supplies the words a person reads about them (D-56) and the folder
/// names the window already lists, and nothing else — so a completion this offers is one the
/// search reads as an operator, and a token it calls misread is one the search will misread.
///
/// # Keys
///
/// While suggestions are showing: ↓ and ↑ move through them; Tab completes the highlighted one,
/// or the first; Return completes a highlighted one and otherwise runs the search as it always
/// has; Escape dismisses them. With none showing, every key does what the field does — except
/// Escape, which the window may take to clear a search (FR-24).
///
/// # VoiceOver
///
/// The caret stays in the field, so the list is not where focus is. Its appearance and every
/// move through it are announced, and each row is a static text VoiceOver can also reach.
final class SearchAssistant: NSObject, NSSearchFieldDelegate {
    /// One line of the suggestion list.
    struct Suggestion: Equatable {
        /// What replaces the token being typed, or nil for a line that only explains — the
        /// date format, or what a free-text operator wants.
        let insert: String?
        let label: String
        let detail: String
    }

    /// One operator, as the grammar listed it.
    private struct Operator {
        let name: String
        let values: UInt32
        let choices: [String]
        let canonical: Bool
    }

    private let field: NSSearchField
    private let app: OpaquePointer
    private lazy var operators: [Operator] = loadOperators()

    /// Folder names and roles for `in:` — what the window lists. Asked when editing begins
    /// rather than per keystroke, because listing folders takes the session.
    var folderNames: () -> [String] = { [] }
    private var folders: [String] = []

    /// The query's reading, as sentences — empty when every token is read as typed.
    var onNotes: (([String]) -> Void)?
    /// Escape with no suggestions showing. Returns whether it was handled.
    var onEscape: (() -> Bool)?

    private let popup = SuggestionPopup()
    /// The token the suggestions replace, in UTF-16 units of the field's text.
    private var replacing = NSRange(location: 0, length: 0)

    init(field: NSSearchField, app: OpaquePointer) {
        self.field = field
        self.app = app
        super.init()
        popup.onAccept = { [weak self] suggestion in self?.accept(suggestion) }
        field.setAccessibilityHelp(
            "Type an operator such as from:, is: or in:. Suggestions appear as you type; "
                + "Tab completes one, Escape dismisses them.")
    }

    // MARK: - The field's delegate

    func controlTextDidBeginEditing(_ obj: Notification) {
        folders = folderNames()
    }

    func controlTextDidChange(_ obj: Notification) {
        refresh()
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        popup.dismiss()
        // The notes stay: they are about what the field holds, which has not changed.
        onNotes?(notes(for: field.stringValue, caret: nil))
    }

    func control(
        _ control: NSControl, textView: NSTextView, doCommandBy selector: Selector
    ) -> Bool {
        switch selector {
        case #selector(NSResponder.moveDown(_:)):
            guard popup.isShowing else { return false }
            popup.move(by: 1)
            return true
        case #selector(NSResponder.moveUp(_:)):
            guard popup.isShowing else { return false }
            popup.move(by: -1)
            return true
        case #selector(NSResponder.insertTab(_:)):
            // Tab completes; with nothing to complete it moves focus as it always has.
            guard popup.isShowing, let pick = popup.highlighted ?? popup.firstAcceptable else {
                return false
            }
            accept(pick)
            return true
        case #selector(NSResponder.insertNewline(_:)):
            // Return completes only what was deliberately highlighted: otherwise it is the
            // search, and a list that swallowed it would make searching take two keys.
            if popup.isShowing, let pick = popup.highlighted {
                accept(pick)
                return true
            }
            popup.dismiss()
            return false
        case #selector(NSResponder.cancelOperation(_:)):
            if popup.isShowing {
                popup.dismiss()
                return true
            }
            return onEscape?() ?? false
        default:
            return false
        }
    }

    /// The notes for what the field holds now, with nothing exempted for the caret — what the
    /// window shows beside a search that has just been run.
    func currentNotes() -> [String] {
        notes(for: field.stringValue, caret: nil)
    }

    func dismiss() { popup.dismiss() }

    // MARK: - Reading the field

    private func refresh() {
        let text = field.stringValue
        guard let editor = field.currentEditor() else {
            popup.dismiss()
            return
        }
        let caret16 = editor.selectedRange.location
        let caret8 = utf8Offset(text, utf16: caret16)
        let tokens = check(text)
        onNotes?(notes(for: text, caret: caret8, tokens: tokens))

        // The token the caret is at the end of, or inside. A caret in whitespace starts a new
        // token, and an empty one is not worth a list: every keystroke after a space would
        // open one.
        guard editor.selectedRange.length == 0,
            let token = tokens.first(where: { $0.start <= caret8 && caret8 <= $0.start + $0.len })
        else {
            popup.dismiss()
            return
        }
        let bytes = Array(text.utf8)
        let typed = String(decoding: bytes[token.start..<caret8], as: UTF8.self)
        let whole = String(decoding: bytes[token.start..<(token.start + token.len)], as: UTF8.self)
        let suggestions = suggest(typed: typed, whole: whole, reading: token.reading)
        guard !suggestions.isEmpty else {
            popup.dismiss()
            return
        }
        let start16 = utf16Offset(text, utf8: token.start)
        let end16 = utf16Offset(text, utf8: token.start + token.len)
        replacing = NSRange(location: start16, length: end16 - start16)
        popup.show(suggestions, under: field)
    }

    private struct Token {
        let start: Int
        let len: Int
        let reading: UInt32
        let suggestion: String
    }

    private func check(_ text: String) -> [Token] {
        var rows = SiftRows_SiftQueryToken()
        let ok = SiftText.withBytes(text) { ptr, len in
            sift_check_query(UnsafeMutablePointer(app), ptr, len, &rows) == Ok
        }
        guard ok, let ptr = rows.ptr else { return [] }
        return (0..<rows.len).map {
            Token(
                start: ptr[$0].start, len: ptr[$0].len, reading: ptr[$0].reading,
                suggestion: SiftText.string(ptr[$0].suggestion))
        }
    }

    private func loadOperators() -> [Operator] {
        var rows = SiftRows_SiftQueryOperator()
        guard sift_query_operators(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr
        else { return [] }
        return (0..<rows.len).map {
            let choices = SiftText.string(ptr[$0].choices)
            return Operator(
                name: SiftText.string(ptr[$0].name), values: ptr[$0].values,
                choices: choices.isEmpty ? [] : choices.components(separatedBy: "\n"),
                canonical: ptr[$0].canonical != 0)
        }
    }

    private func named(_ name: String) -> Operator? {
        operators.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }
    }

    // MARK: - What to offer

    private func suggest(typed: String, whole: String, reading: UInt32) -> [Suggestion] {
        guard let colon = typed.firstIndex(of: ":") else {
            // An operator being typed. A quote or a dash starts something else.
            let prefix = typed.lowercased()
            guard !prefix.isEmpty, !prefix.hasPrefix("\""), !prefix.hasPrefix("-") else {
                return []
            }
            return operators.filter { $0.canonical && $0.name.hasPrefix(prefix) }.map {
                Suggestion(insert: "\($0.name):", label: "\($0.name):", detail: describe($0))
            }
        }
        let name = String(typed[..<colon])
        guard let op = named(name) else { return [] }
        var value = String(typed[typed.index(after: colon)...])
        if value.hasPrefix("\"") { value.removeFirst() }
        let lower = value.lowercased()
        let done = reading == UInt32(SIFT_TOKEN_OPERATOR) && typed == whole

        switch op.values {
        case UInt32(SIFT_QUERY_VALUES_ONE_OF):
            return op.choices
                .filter { $0.hasPrefix(lower) && $0 != lower }
                .map {
                    Suggestion(
                        insert: "\(op.name):\($0) ", label: "\(op.name):\($0)",
                        detail: describe(value: $0, of: op))
                }
        case UInt32(SIFT_QUERY_VALUES_FOLDER):
            let matching = folders.filter {
                $0.lowercased().hasPrefix(lower) && $0.lowercased() != lower
            }
            return matching.prefix(12).map {
                let quoted = $0.contains(" ") ? "\"\($0)\"" : $0
                return Suggestion(
                    insert: "\(op.name):\(quoted) ", label: "\(op.name):\(quoted)",
                    detail: "folder")
            }
        case UInt32(SIFT_QUERY_VALUES_DATE):
            if done { return [] }
            return [
                Suggestion(
                    insert: nil, label: "\(op.name):YYYY-MM-DD",
                    detail: "a date, such as \(Self.today())")
            ]
        default:
            guard value.isEmpty else { return [] }
            return [Suggestion(insert: nil, label: "\(op.name):", detail: describe(op))]
        }
    }

    /// What an operator asks for, in this shell's words (D-56).
    private func describe(_ op: Operator) -> String {
        switch op.name {
        case "from", "sender": return "sender's name or address"
        case "to", "recipient": return "recipient's name or address"
        case "subject": return "a word in the subject"
        case "has": return "has:attachment"
        case "is": return op.choices.joined(separator: " or ")
        case "in", "folder": return "a folder, by name"
        case "before": return "received before a date"
        case "after": return "received after a date"
        default:
            switch op.values {
            case UInt32(SIFT_QUERY_VALUES_ONE_OF): return op.choices.joined(separator: " or ")
            case UInt32(SIFT_QUERY_VALUES_DATE): return "a date, YYYY-MM-DD"
            case UInt32(SIFT_QUERY_VALUES_FOLDER): return "a folder"
            default: return "text"
            }
        }
    }

    private func describe(value: String, of op: Operator) -> String {
        switch (op.name, value) {
        case ("is", "unread"): return "messages not yet read"
        case ("is", "read"): return "messages already read"
        case ("has", "attachment"): return "messages with attachments"
        default: return ""
        }
    }

    private static func today() -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f.string(from: Date())
    }

    // MARK: - Completing

    private func accept(_ suggestion: Suggestion) {
        guard let insert = suggestion.insert,
            let editor = field.currentEditor() as? NSTextView
        else { return }
        let length = (editor.string as NSString).length
        guard NSMaxRange(replacing) <= length else { return }
        // Through the text view, so it is one undoable edit and the field hears the change —
        // which re-reads the token and offers `in:`'s folders the moment `in:` is completed.
        editor.insertText(insert, replacementRange: replacing)
        NSAccessibility.post(
            element: field, notification: .announcementRequested,
            userInfo: [
                .announcement: "Completed \(suggestion.label)",
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ])
    }

    // MARK: - Saying how it was read

    private func notes(for text: String, caret: Int?) -> [String] {
        notes(for: text, caret: caret, tokens: check(text))
    }

    /// One sentence per token the search will not read as it looks.
    ///
    /// A token still being typed — the caret at its end — is spared the two notes that are
    /// only ever true mid-word: an operator with no value yet, and a quote not yet closed.
    /// Saying those while someone is typing them is noise.
    private func notes(for text: String, caret: Int?, tokens: [Token]) -> [String] {
        let bytes = Array(text.utf8)
        return tokens.compactMap { token in
            let whole = String(
                decoding: bytes[token.start..<(token.start + token.len)], as: UTF8.self)
            let atCaret = caret.map { token.start <= $0 && $0 <= token.start + token.len } ?? false
            let name = whole.split(separator: ":", maxSplits: 1).first.map(String.init) ?? whole
            switch token.reading {
            case UInt32(SIFT_TOKEN_UNKNOWN_OPERATOR):
                var s = "\u{201C}\(name):\u{201D} is not a search operator, so "
                    + "\u{201C}\(whole)\u{201D} is searched as plain text."
                if !token.suggestion.isEmpty { s += " Did you mean \(token.suggestion):?" }
                return s
            case UInt32(SIFT_TOKEN_UNACCEPTED_VALUE):
                guard let op = named(name) else { return nil }
                let takes =
                    op.values == UInt32(SIFT_QUERY_VALUES_DATE)
                    ? "a date written YYYY-MM-DD" : op.choices.joined(separator: " or ")
                var s = "\(op.name): takes \(takes), so \u{201C}\(whole)\u{201D} is searched as "
                    + "plain text."
                if !token.suggestion.isEmpty {
                    s += " Did you mean \(op.name):\(token.suggestion)?"
                }
                return s
            case UInt32(SIFT_TOKEN_NEEDS_VALUE):
                if atCaret { return nil }
                return "\u{201C}\(whole)\u{201D} has nothing after the colon, so it is searched "
                    + "as the word \u{201C}\(name)\u{201D}."
            case UInt32(SIFT_TOKEN_UNCLOSED_QUOTE):
                if atCaret { return nil }
                return "A quote in \u{201C}\(whole)\u{201D} is not closed, so its words are "
                    + "searched separately rather than as a phrase."
            default:
                return nil
            }
        }
    }

    // MARK: - Offsets

    private func utf8Offset(_ text: String, utf16 offset: Int) -> Int {
        let index = String.Index(utf16Offset: min(offset, text.utf16.count), in: text)
        return text.utf8.distance(from: text.utf8.startIndex, to: index)
    }

    private func utf16Offset(_ text: String, utf8 offset: Int) -> Int {
        let index = text.utf8.index(text.utf8.startIndex, offsetBy: min(offset, text.utf8.count))
        return text.utf16.distance(from: text.utf16.startIndex, to: index)
    }
}

/// The suggestion list: a small panel under the field, which never takes the keyboard.
///
/// A child window rather than a menu, because a menu takes the keyboard while it is open and
/// the person is still typing. The field keeps first responder; the keys that move through the
/// list reach it through the field's delegate.
private final class SuggestionPopup: NSObject, NSTableViewDataSource, NSTableViewDelegate {
    var onAccept: ((SearchAssistant.Suggestion) -> Void)?
    private var items: [SearchAssistant.Suggestion] = []
    private var panel: NSPanel?
    private let table = NSTableView()
    private weak var parent: NSWindow?
    private var observers: [NSObjectProtocol] = []

    var isShowing: Bool { panel?.isVisible ?? false }

    var highlighted: SearchAssistant.Suggestion? {
        let row = table.selectedRow
        return row >= 0 && row < items.count ? items[row] : nil
    }

    var firstAcceptable: SearchAssistant.Suggestion? {
        items.first { $0.insert != nil }
    }

    /// From the body style, so larger text grows the row rather than clipping it.
    private static var rowHeight: CGFloat {
        max(24, NSFont.preferredFont(forTextStyle: .body).boundingRectForFont.height + 8)
    }

    private func makePanel() -> NSPanel {
        let panel = NSPanel(
            contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered, defer: true)
        panel.isFloatingPanel = true
        panel.hasShadow = true
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.becomesKeyOnlyIfNeeded = true

        let background = NSVisualEffectView()
        background.material = .menu
        background.state = .active
        background.wantsLayer = true
        background.layer?.cornerRadius = 8
        background.layer?.masksToBounds = true

        let column = NSTableColumn(identifier: .init("suggestion"))
        column.resizingMask = .autoresizingMask
        table.addTableColumn(column)
        table.headerView = nil
        table.rowHeight = Self.rowHeight
        table.style = .plain
        table.backgroundColor = .clear
        table.intercellSpacing = NSSize(width: 0, height: 0)
        table.dataSource = self
        table.delegate = self
        table.target = self
        table.action = #selector(click)
        table.refusesFirstResponder = true
        table.setAccessibilityLabel("Search suggestions")

        let scroll = NSScrollView()
        scroll.documentView = table
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.contentInsets = NSEdgeInsets(top: 4, left: 0, bottom: 4, right: 0)
        scroll.automaticallyAdjustsContentInsets = false

        background.addSubview(scroll)
        scroll.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: background.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: background.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: background.trailingAnchor),
        ])
        panel.contentView = background
        return panel
    }

    func show(_ suggestions: [SearchAssistant.Suggestion], under field: NSView) {
        guard let window = field.window else { return }
        let wasShowing = isShowing
        let changed = suggestions != items
        let kept = highlighted
        items = suggestions
        let panel = self.panel ?? makePanel()
        self.panel = panel
        if changed { table.reloadData() }
        // A highlight survives a keystroke only if what it pointed at is still offered.
        if let kept, let row = items.firstIndex(of: kept) {
            table.selectRowIndexes([row], byExtendingSelection: false)
        } else {
            table.deselectAll(nil)
        }

        let fieldRect = window.convertToScreen(field.convert(field.bounds, to: nil))
        let height = CGFloat(min(items.count, 10)) * Self.rowHeight + 8
        let width = max(fieldRect.width, 320)
        panel.setFrame(
            NSRect(x: fieldRect.minX, y: fieldRect.minY - height - 4, width: width, height: height),
            display: true)
        if !wasShowing {
            window.addChildWindow(panel, ordered: .above)
            parent = window
            // Anything that moves the field or takes the window's focus takes the list away.
            let center = NotificationCenter.default
            for name in [
                NSWindow.didResignKeyNotification, NSWindow.didMoveNotification,
                NSWindow.didResizeNotification,
            ] {
                observers.append(
                    center.addObserver(forName: name, object: window, queue: .main) {
                        [weak self] _ in self?.dismiss()
                    })
            }
        }
        if !wasShowing || changed {
            let count = items.filter { $0.insert != nil }.count
            let spoken =
                count == 0
                ? items.map { "\($0.label), \($0.detail)" }.joined(separator: ". ")
                : "\(count) suggestion\(count == 1 ? "" : "s"). Tab completes."
            announce(spoken)
        }
    }

    func dismiss() {
        guard let panel else { return }
        observers.forEach { NotificationCenter.default.removeObserver($0) }
        observers = []
        parent?.removeChildWindow(panel)
        panel.orderOut(nil)
        table.deselectAll(nil)
    }

    func move(by step: Int) {
        let acceptable = items.indices.filter { items[$0].insert != nil }
        guard !acceptable.isEmpty else { return }
        let current = table.selectedRow
        let next: Int?
        if step > 0 {
            next = acceptable.first { $0 > current } ?? acceptable.last
        } else {
            // Up from the first clears the highlight, so Return is the search again.
            next = acceptable.last { $0 < current }
        }
        if let next {
            table.selectRowIndexes([next], byExtendingSelection: false)
            table.scrollRowToVisible(next)
            let item = items[next]
            let position = (acceptable.firstIndex(of: next) ?? 0) + 1
            announce(
                "\(item.label)\(item.detail.isEmpty ? "" : ", \(item.detail)"), "
                    + "\(position) of \(acceptable.count)")
        } else {
            table.deselectAll(nil)
            announce("No suggestion selected")
        }
    }

    private func announce(_ text: String) {
        NSAccessibility.post(
            element: NSApp.mainWindow as Any, notification: .announcementRequested,
            userInfo: [
                .announcement: text,
                .priority: NSAccessibilityPriorityLevel.high.rawValue,
            ])
    }

    @objc private func click() {
        let row = table.clickedRow
        guard row >= 0, row < items.count, items[row].insert != nil else { return }
        onAccept?(items[row])
    }

    func numberOfRows(in tableView: NSTableView) -> Int { items.count }

    func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool {
        items[row].insert != nil
    }

    func tableView(
        _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
    ) -> NSView? {
        let item = items[row]
        let label = NSTextField(labelWithString: "")
        let text = NSMutableAttributedString(
            string: item.label,
            attributes: [
                .font: NSFont.monospacedSystemFont(
                    ofSize: NSFont.preferredFont(forTextStyle: .body).pointSize,
                    weight: item.insert == nil ? .regular : .medium),
                .foregroundColor: item.insert == nil
                    ? NSColor.secondaryLabelColor : NSColor.labelColor,
            ])
        if !item.detail.isEmpty {
            text.append(
                NSAttributedString(
                    string: "   \(item.detail)",
                    attributes: [
                        .font: NSFont.preferredFont(forTextStyle: .subheadline),
                        .foregroundColor: NSColor.secondaryLabelColor,
                    ]))
        }
        label.attributedStringValue = text
        label.lineBreakMode = .byTruncatingTail
        label.setAccessibilityLabel(
            item.detail.isEmpty ? item.label : "\(item.label), \(item.detail)")
        let cell = NSTableCellView()
        cell.addSubview(label)
        cell.textField = label
        label.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 10),
            label.trailingAnchor.constraint(lessThanOrEqualTo: cell.trailingAnchor, constant: -10),
            label.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])
        return cell
    }
}
