import AppKit
import CSift

// MARK: - D-67's eleven host callbacks
//
// Registered once, at initialization. Not scoped to any view, not cancellable, and they
// survive the destruction of every window — which is the whole reason they exist rather than
// being observations. Four of them *must* work with no window open, and a window-scoped
// mechanism could deliver none of the four.
//
// Delivery is under D-48's rules: on this shell's main loop, and **not reentrant**. The rule
// inside one of these is *receive, record, return; act on the next turn of the loop.*

func hostCallbacks() -> SiftHostCallbacks {
    SiftHostCallbacks(
        context: nil,
        destroy_every_window: { _ in
            // L3. Destroys every window shell and leaves this one, because removing the tray
            // would leave the application unreachable.
            DispatchQueue.main.async { ApplicationShell.shared.destroyWindowShells() }
        },
        reauthentication_needed: { _, account in
            // FR-2 — the one account condition that must reach the user with **no window
            // open**, which is why it arrives here rather than through a view. The account is
            // named, because the alert offers to replace or remove that one and no other.
            DispatchQueue.main.async {
                ApplicationShell.shared.raiseReauthenticationPrompt(for: account)
            }
        },
        bundle_replaced: { _ in
            // FR-26. Sift implements no self-update; the platform channel replaced the bundle
            // underneath the running process, and continuing against replaced resources is
            // what this prevents.
            DispatchQueue.main.async { ApplicationShell.shared.raiseRestartPrompt() }
        },
        notification_activated: { _, account, message in
            // FR-23. Opens that message — which under FR-25 may mean opening a window on a
            // process that has none. The platform's own notification response reaches the same
            // function through `NewMailNotifier`, so the two routes cannot open different
            // things.
            DispatchQueue.main.async {
                ApplicationShell.shared.openNotifiedMessage(account: account, message: message)
            }
        },
        account_condition_changed: { _, _, _ in
            // D-49. One condition per account, from an enumerated precedence-ordered set, and
            // under D-66 this shell handles every one **exhaustively at build time** — there
            // is no runtime fallback for an unrecognised value and one must not be added.
            DispatchQueue.main.async { ApplicationShell.shared.refreshAnnunciator() }
        },
        authorization_callback: { _, _ in
            // D-36. Delivered by the platform's launch machinery through the registered URI
            // scheme — not a socket, because NFR-24 admits none for any purpose.
            //
            // Any local process can invoke a registered scheme, which is why D-88's state
            // parameter is doing real work: a callback matching no flow in progress is
            // discarded **without comment**, since reporting it would turn this into a way to
            // make Sift say things.
        },
        new_mail: { _, account, delivered, newest in
            // FR-23 — the seventh, and the one that exists for when nobody is looking. The row
            // is borrowed for this call only (D-66), so it is copied here and acted on a turn
            // later, which is the rule inside every one of these.
            let row = newest.len > 0 ? newest.ptr.map { MessageRow($0.pointee) } : nil
            DispatchQueue.main.async {
                NewMailNotifier.shared.announce(account: account, delivered: delivered, newest: row)
            }
        },
        account_returned: { _, account in
            // D-122 — the eighth. A job asked for this account — the runtime panel's flush — was
            // answered busy while another job had its provider (#233, #262). It is back, so
            // every reader that could not open one of its messages asks again.
            DispatchQueue.main.async { ApplicationShell.shared.accountReturned(account) }
        },
        reconciliation_notice: { _, account, intent, count in
            // D-38 — the ninth. The provider refused a write Sift made, and settling it put the
            // rows back. The intent's identifier is borrowed for this call only (D-66), so it is
            // copied here; the words are this shell's.
            let what = SiftText.string(intent)
            DispatchQueue.main.async {
                ApplicationShell.shared.raiseReconciliationNotice(
                    account: account, intent: what, count: count)
            }
        },
        destroy_every_body_view: { _ in
            // L2 — the tenth (#359). Every window stays; every body view goes, and the WebKit
            // content process with the last of them, which is what L2 exists to reclaim.
            DispatchQueue.main.async { ApplicationShell.shared.destroyBodyViews() }
        },
        gesture_progressed: { _, progress in
            // D-156 — the eleventh (#469). A gesture over a long selection got further, or ended.
            // How far is read back by the bar that draws it; how it ended is only said here.
            let stage = GestureStage(crossing: progress.stage)
            let (undoing, enqueued, skipped, total) = (
                progress.undoing != 0, progress.enqueued, progress.skipped, progress.total
            )
            DispatchQueue.main.async {
                ApplicationShell.shared.gestureProgressed(
                    stage, undoing: undoing, enqueued: enqueued, skipped: skipped, total: total)
            }
        }
    )
}
