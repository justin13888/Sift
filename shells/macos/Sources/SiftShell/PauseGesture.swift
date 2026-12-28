import AppKit

// AppKit and no core (#453), so the `SiftShellTests` bundle compiles this file. The callers hand
// it what the core answered.

/// D-95's two verbs over syncing: which the menu-bar item shows, and what is said where one could
/// not be stored.
enum PauseGesture: String, CaseIterable {
    case pause = "app.pause-sync"
    case resume = "app.resume-sync"

    /// The verbs to show for the core's pair of offers. Both are where only some accounts are
    /// paused: one that said "Pause syncing" beside a paused account would lie about the state it
    /// offers to change.
    static func shown(offersPause: Bool, offersResume: Bool) -> [PauseGesture] {
        allCases.filter { $0 == .pause ? offersPause : offersResume }
    }

    /// Show those verbs in `menu` and hide the others. An item is found by the selector it sends;
    /// every other item is left as it is.
    static func show(_ shown: [PauseGesture], in menu: NSMenu, sending selector: (Self) -> Selector) {
        for gesture in allCases {
            for item in menu.items where item.action == selector(gesture) {
                item.isHidden = !shown.contains(gesture)
            }
        }
    }

    /// What to raise once the core has answered: nothing where it was stored. A refusal is said,
    /// because a menu item that changed nothing looks like one that worked.
    func alert(stored: Bool) -> (message: String, detail: String)? {
        stored ? nil : AttentionWords.notStored(pausing: self == .pause)
    }
}
