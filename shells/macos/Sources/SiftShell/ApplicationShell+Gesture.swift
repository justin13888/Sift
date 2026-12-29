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
        // message to be changed being skipped is the same answer; every one being so already is
        // not, and says nothing.
        let running = made && gesture.running != 0
        if !made || GestureWords.failed(enqueued: gesture.enqueued, skipped: gesture.skipped) {
            NSSound.beep()
        }
        for window in windows { window.refreshChrome() }
        guard made else {
            // The one refusal that is not about the action: nothing is selected for it yet
            // (D-158). It is absent from the menus meanwhile, but a sheet or the palette opened
            // before Select All can still reach here. The selection is one for every window.
            let selecting = windows.contains(where: \.isSelectingEveryHit)
            if let why = SearchWords.refused(selecting: selecting, undoing: undoing) {
                for window in windows { window.showNotice(why) }
                announce(why, priority: .high)
            }
            return
        }
        if running {
            sayALongGestureBegan()
            return
        }
        sayWhatWasLeft(skipped: gesture.skipped, of: gesture.total, undoing: undoing)
    }

    /// Said once, as it begins. Each report after it is drawn and not spoken, because hundreds
    /// of them would talk over everything else.
    private func sayALongGestureBegan() {
        guard let app else { return }
        var progress = SiftGestureProgress()
        // It may have ended already, and then its end is what is said.
        guard sift_gesture_progress(UnsafeMutablePointer(app), &progress) == Ok else { return }
        announce(
            GestureWords.progress(
                SiftText.string(progress.intent), undoing: progress.undoing != 0, done: 0,
                of: progress.total))
    }

    /// D-156 — a gesture carried out in steps got further, or ended.
    func gestureProgressed(
        _ stage: GestureStage, undoing: Bool, enqueued: UInt32, skipped: UInt32, total: UInt32
    ) {
        switch stage {
        case .running:
            for window in windows { window.refreshGesture() }
        case .finished:
            for window in windows { window.refreshChrome() }
            if enqueued == 0 || !offersTimedUndo {
                // The undo bar speaks for itself where it appears. Nothing else would say this,
                // and where nothing was changed the undo on offer is an older gesture's.
                announce(GestureWords.ended(enqueued: enqueued, undoing: undoing))
            }
            sayWhatWasLeft(skipped: skipped, of: total, undoing: undoing)
        case .refused:
            NSSound.beep()
            for window in windows { window.refreshChrome() }
            sayWhatWasLeft(skipped: skipped, of: total, undoing: undoing)
        }
    }

    private var offersTimedUndo: Bool {
        guard let app else { return false }
        var record = SiftUndoable()
        return sift_undoable(UnsafeMutablePointer(app), &record) == Ok && record.timed != 0
    }

    /// Say that part of a selection was left as it was, where any was (#469): in every window,
    /// for whoever is looking, and once aloud.
    func sayWhatWasLeft(skipped: UInt32, of total: UInt32, undoing: Bool) {
        let sentence = GestureWords.partly(skipped: skipped, of: total, undoing: undoing)
        guard !sentence.isEmpty else { return }
        for window in windows { window.showNotice(sentence) }
        announce(sentence, priority: .high)
    }
}
