import AppKit
import CSift

/// #283's check on what an account's dot and popover say: `Sift --probe-account-status`.
///
/// `AccountDiagnosis.of` is the whole of the feature's judgement — which standing each D-49
/// condition gets, which cause and which one remedy — and it promises to follow
/// `AccountStatus.of`'s precedence, so the popover never explains something other than what the
/// status line beside the dot says. Both are pure functions of an account's record, so this
/// walks every combination of condition, offline, syncing, write posture and queue the record
/// can carry, and holds both against an oracle written out separately below rather than derived
/// from either. No core, no container and no window: the probe builds the records itself.
///
/// `mise run account-status-probe` builds the bundle and runs it.
enum AccountStatusProbe {
    static let flag = "--probe-account-status"

    /// What one record must produce, by the precedence the failure model states: the condition
    /// the person did or must act on, then offline, then the server's reachability, then a
    /// running sync, then the rest.
    private struct Expected {
        let standing: AccountStanding
        let remedy: AccountRemedy
        /// The status line's tint, so the dot's colour and the words' emphasis agree.
        let tint: NSColor
        /// Words the status line must contain, so it names the same thing the popover explains.
        let says: String
        /// Words the popover's cause must contain, so each condition is explained as itself.
        let explains: String
    }

    private static func expected(
        _ condition: SiftCondition, offline: Bool, syncing: Bool, watching: Bool
    ) -> Expected {
        let grey = NSColor.secondaryLabelColor
        switch condition {
        case Annunciator.needsAuthentication:
            return Expected(standing: .error, remedy: .signInAgain, tint: .systemRed, says: "sign-in", explains: "sign-in")
        case Annunciator.storageUnavailable:
            return Expected(standing: .error, remedy: .tryAgain, tint: .systemRed, says: "save changes", explains: "read or write")
        case Annunciator.pausedByUser:
            return Expected(standing: .paused, remedy: .resume, tint: grey, says: "Paused", explains: "You paused")
        case Annunciator.pausedByDataCap:
            return Expected(standing: .warning, remedy: .openSettings, tint: .systemOrange, says: "data limit", explains: "data limit")
        default:
            break
        }
        if offline {
            return Expected(standing: .paused, remedy: .showLog, tint: grey, says: "Offline", explains: "no network connection")
        }
        switch condition {
        case Annunciator.serverUnreachable:
            return Expected(standing: .warning, remedy: .tryAgain, tint: .systemOrange, says: "unreachable", explains: "isn\u{2019}t answering")
        case Annunciator.accessRefused:
            return Expected(standing: .warning, remedy: .tryAgain, tint: .systemOrange, says: "refused", explains: "refused Sift")
        default:
            break
        }
        if syncing {
            return Expected(standing: .syncing, remedy: .showLog, tint: grey, says: "Syncing", explains: "talking to")
        }
        switch condition {
        case Annunciator.recovering:
            return Expected(standing: .syncing, remedy: .showLog, tint: grey, says: "Catching up", explains: "for the first time")
        case Annunciator.degraded:
            return Expected(standing: .warning, remedy: .showLog, tint: .systemOrange, says: "less than usual", explains: "stopped offering")
        case Annunciator.attention where watching:
            return Expected(standing: .warning, remedy: .showQueue, tint: .systemOrange, says: "only watching", explains: "only watching")
        case Annunciator.attention:
            return Expected(standing: .warning, remedy: .showQueue, tint: .systemOrange, says: "couldn\u{2019}t be applied", explains: "stopped trying to send")
        default:
            return Expected(standing: .healthy, remedy: .syncNow, tint: grey, says: "Online", explains: "as it should")
        }
    }

    private static let conditions: [SiftCondition] = [
        Annunciator.needsAuthentication, Annunciator.storageUnavailable, Annunciator.pausedByUser,
        Annunciator.pausedByDataCap, Annunciator.serverUnreachable, Annunciator.accessRefused,
        Annunciator.recovering, Annunciator.degraded, Annunciator.attention, Annunciator.healthy,
    ]

    private static func record(
        _ condition: SiftCondition, offline: Bool, syncing: Bool, writes: Bool, queued: UInt32,
        unreachable: UInt32 = 0
    ) -> Account {
        var raw = SiftAccount()
        raw.condition = condition
        raw.network_offline = offline ? 1 : 0
        raw.syncing = syncing ? 1 : 0
        raw.writes_enabled = writes ? 1 : 0
        raw.queued = queued
        raw.held = writes ? 0 : queued
        raw.unreachable = unreachable
        return Account(raw)
    }

    static func run() -> Int32 {
        var failures: [String] = []
        var checked = 0
        for condition in conditions {
            for offline in [false, true] {
                for syncing in [false, true] {
                    for writes in [true, false] {
                        for queued: UInt32 in [0, 3] {
                            let account = record(
                                condition, offline: offline, syncing: syncing, writes: writes,
                                queued: queued)
                            let want = expected(
                                condition, offline: offline, syncing: syncing,
                                watching: !writes && queued > 0)
                            let got = AccountDiagnosis.of(account)
                            let status = AccountStatus.of(account)
                            let label =
                                "condition \(condition) offline \(offline) syncing \(syncing) "
                                + "writes \(writes) queued \(queued)"
                            checked += 1
                            if got.standing != want.standing {
                                failures.append("\(label): standing \(got.standing), wanted \(want.standing)")
                            }
                            if got.remedy != want.remedy {
                                failures.append("\(label): remedy \(got.remedy), wanted \(want.remedy)")
                            }
                            if status.tint != want.tint {
                                failures.append("\(label): status tint \(status.tint), wanted \(want.tint)")
                            }
                            if !status.text.contains(want.says) {
                                failures.append("\(label): status \u{201C}\(status.text)\u{201D} lacks \u{201C}\(want.says)\u{201D}")
                            }
                            if !got.cause.contains(want.explains) {
                                failures.append("\(label): cause \u{201C}\(got.cause)\u{201D} lacks \u{201C}\(want.explains)\u{201D}")
                            }
                            if got.cause.isEmpty || got.headline.isEmpty || got.remedy.title.isEmpty {
                                failures.append("\(label): an empty headline, cause or remedy")
                            }
                            // Never *needs attention* without what needs it.
                            if status.text == "Needs attention" {
                                failures.append("\(label): attention said without its cause")
                            }
                        }
                    }
                }
            }
        }

        // The name-resolution reason already says where to look; the VPN prompt is not repeated.
        let unresolved = AccountDiagnosis.of(
            record(
                Annunciator.serverUnreachable, offline: false, syncing: false, writes: true,
                queued: 0, unreachable: UInt32(SIFT_UNREACHABLE_NAME_UNRESOLVED)))
        if unresolved.cause.components(separatedBy: "VPN").count != 2 {
            failures.append("unresolved name: the VPN is not named exactly once")
        }
        let timedOut = AccountDiagnosis.of(
            record(
                Annunciator.serverUnreachable, offline: false, syncing: false, writes: true,
                queued: 0, unreachable: UInt32(SIFT_UNREACHABLE_NO_ANSWER_IN_TIME)))
        if !timedOut.cause.contains("VPN") {
            failures.append("timed out: the VPN is not suggested")
        }
        // #405: a server whose certificate is not trusted did answer, and no VPN fixes it.
        let untrusted = record(
            Annunciator.serverUnreachable, offline: false, syncing: false, writes: true,
            queued: 0, unreachable: UInt32(SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED))
        let distrust = AccountDiagnosis.of(untrusted)
        if !AccountStatus.of(untrusted).text.contains("certificate")
            || !distrust.cause.contains("certificate")
        {
            failures.append("untrusted certificate: the certificate is not named")
        }
        if distrust.cause.contains("VPN") || distrust.cause.contains("isn\u{2019}t answering") {
            failures.append("untrusted certificate: explained as a server that is silent")
        }
        if distrust.standing != .warning || distrust.remedy != .tryAgain {
            failures.append("untrusted certificate: not a warning that can be tried again")
        }
        // The badge has one sentence for every cause, so it states none and points at the list.
        for accounts: UInt32 in [1, 2] {
            let badge = Annunciator.words(
                Annunciator.State(
                    condition: Annunciator.serverUnreachable, accounts: accounts,
                    asksSomething: true, reachesTheUserWithoutAWindow: true)
            ).detail
            if !badge.contains("account list says why") || badge.contains("VPN")
                || badge.contains("answer")
            {
                failures.append("badge for \(accounts): \u{201C}\(badge)\u{201D} claims a cause")
            }
        }
        checked += 5

        for failure in failures { print("probe: FAIL  \(failure)") }
        guard failures.isEmpty else { return 1 }
        print("probe: pass  \(checked) account records explain themselves as the status line does")
        return 0
    }
}
