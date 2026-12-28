import AppKit
import CSift

/// Making a gesture across the boundary, and saying what came of it: one place for every key,
/// menu, sheet and the undo toast.
extension ApplicationShell {
    /// Invoke `id` over the selection, then redraw and say what came of it.
    ///
    /// D-98 hides an unavailable action, so reaching one through a key equivalent that the
    /// platform matched before the menu rebuilt is the case a refusal is left for. A beep is the
    /// right answer to it: the action is absent, and an alert would announce a capability the
    /// user does not have.
    func perform(_ id: String, parameter: String? = nil, confirmed: Bool = false) {
        guard let app else { return }
        var gesture = SiftGesture()
        let status = SiftText.withBytes(id) { idPtr, idLen in
            guard let parameter else {
                return sift_invoke_action(
                    UnsafeMutablePointer(app), idPtr, idLen, nil, 0, confirmed ? 1 : 0, &gesture)
            }
            return SiftText.withBytes(parameter) { ptr, len in
                sift_invoke_action(
                    UnsafeMutablePointer(app), idPtr, idLen, ptr, len, confirmed ? 1 : 0, &gesture)
            }
        }
        settle(gesture, made: status == Ok, undoing: false)
    }

    /// FR-15 — take the last gesture back.
    ///
    /// **Its own entry point, not the register's.** `undo.last-gesture` is in D-98's set and has
    /// no intent behind it, so invoking it across the boundary returned success and reversed
    /// nothing — which is what the undo toast was wired to. The reversal acts over D-85's undo
    /// group rather than over a message, so a bulk operation reverses as the one gesture FR-17
    /// promises.
    func undoLastGesture() {
        guard let app else { return }
        var reversal = SiftGesture()
        let made = sift_undo_last(UnsafeMutablePointer(app), &reversal) == Ok
        settle(reversal, made: made, undoing: true)
    }

    /// The list is an observation, so the optimistic effect arrives through D-48's hop rather
    /// than being applied here. The chrome is not an observation, so it is asked once, here,
    /// where something is known to have happened.
    private func settle(_ gesture: SiftGesture, made: Bool, undoing: Bool) {
        // Nothing to do it to, nothing to reverse, or nothing about it that could be. Every
        // message skipped is the same answer.
        if !made || (gesture.mutated != 0 && gesture.enqueued == 0) { NSSound.beep() }
        for window in windows { window.refreshChrome() }
        guard made else { return }
        sayWhatWasLeft(skipped: gesture.skipped, enqueued: gesture.enqueued, undoing: undoing)
    }

    /// Say that part of a selection was left as it was, where any was (#469): in every window,
    /// for whoever is looking, and once aloud.
    func sayWhatWasLeft(skipped: UInt32, enqueued: UInt32, undoing: Bool) {
        let sentence = GestureWords.partly(
            skipped: skipped, of: enqueued + skipped, undoing: undoing)
        guard !sentence.isEmpty else { return }
        for window in windows { window.showNotice(sentence) }
        announce(sentence, priority: .high)
    }
}
