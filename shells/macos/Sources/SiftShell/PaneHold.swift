import Foundation

// Foundation only (#361), so the `SiftShellTests` bundle compiles this file alone and tests what
// the reader keeps on screen while the message chosen next is on its way, with no window, no
// core library, no clock and no running application.
//
// **Gap, stated rather than closed.** The tests prove the steps decided here. That
// `ReaderViewController` takes them — keeps the old message drawn on `.hold`, revokes its token
// first, and gives every control over to nobody meanwhile — is covered by reading it: that file
// imports AppKit and `CSift`, which the test bundle links neither of.

/// What the reader's pane shows between a message being chosen and its body arriving (#492).
///
/// A body on this machine arrives a few hundredths of a second after it is asked for, and
/// emptying the pane for that long is a flash. So the message on screen stays there until the
/// chosen one can be drawn whole — its envelope, its bars and its body together — or until
/// L-61 says it is taking long enough to say so.
///
/// **The held message is a picture.** The chosen one is what the list has selected, and
/// nothing on screen acts for either until the two agree again.
struct PaneHold<Message: Equatable> {
    private enum Pane {
        case empty
        /// The chosen message, or the words that stand in for it.
        case drawn(Message)
        /// Another message, or its words, until this one can be drawn.
        case held(until: Message)
        /// This message's envelope over no body, and whether it has been said to be loading.
        case headed(Message, said: Bool)
    }

    /// What the pane does as a message is asked for.
    enum Step: Equatable {
        /// Leave what is on screen there.
        case hold
        /// Draw this message's envelope over an empty body: nothing is on screen to keep.
        case head
    }

    private var pane = Pane.empty
    /// Whether the chosen message has been said to have loaded. Each is said once, however
    /// often it is rendered again.
    private var saidLoaded = false

    /// Whether what is on screen is another message than the one chosen.
    var isHolding: Bool {
        if case .held = pane { return true }
        return false
    }

    /// `message` is being asked for. `drawn` is whether its own document is what is on screen,
    /// so that this is a render of it again and nothing is stale.
    ///
    /// The second answer is whether to begin L-61's wait. It is counted from when the pane
    /// stopped showing what was chosen, so moving on through messages never puts it off.
    mutating func ask(for message: Message, drawn: Bool) -> (step: Step, waits: Bool) {
        switch pane {
        case .empty:
            saidLoaded = false
            pane = .headed(message, said: false)
            return (.head, true)
        case .drawn(let shown):
            if shown == message {
                // Words stand in for it — it failed, or was closed — or its document is there.
                // Either stays until the answer, and only the words can go stale.
                guard !drawn else { return (.hold, false) }
                pane = .headed(message, said: false)
                return (.hold, true)
            }
            saidLoaded = false
            pane = .held(until: message)
            return (.hold, true)
        case .held:
            saidLoaded = false
            pane = .held(until: message)
            return (.hold, false)
        case .headed(let shown, let said):
            guard shown != message else { return (.hold, false) }
            saidLoaded = false
            pane = .headed(message, said: said)
            return (.head, false)
        }
    }

    /// L-61 has passed. Whether to draw the chosen message's envelope and say that it is
    /// loading — not where it has been drawn meanwhile, and not twice.
    mutating func waited() -> Bool {
        switch pane {
        case .empty, .drawn, .headed(_, said: true):
            return false
        case .held(let message), .headed(let message, said: false):
            pane = .headed(message, said: true)
            return true
        }
    }

    /// The chosen message's document is being drawn. Whether to say that it has loaded.
    mutating func drew(_ message: Message) -> Bool {
        pane = .drawn(message)
        defer { saidLoaded = true }
        return !saidLoaded
    }

    /// Words are being drawn in the chosen message's place: it failed, its provider asked for a
    /// wait, or it was closed. A document of it afterwards is news again.
    mutating func stated(_ message: Message) {
        pane = .drawn(message)
        saidLoaded = false
    }

    /// Nothing is chosen.
    mutating func empty() {
        pane = .empty
        saidLoaded = false
    }
}
