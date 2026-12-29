// GENERATED FROM crates/abi/sift-abi. Do not edit.
//
// D-66: each closed set of values that crosses the boundary, as an enum whose every `switch` the
// compiler checks. `mise run bless-header` writes this file, and `xtask/src/header/sets.rs` lists
// the sets. A `switch` over one has a `case` for each value and no `default:`.

protocol BoundarySet: RawRepresentable, CaseIterable where RawValue == UInt32 {}

extension BoundarySet {
    /// The value the core handed over. Core and shell ship in one binary, so a value outside the
    /// set is a defect in one of them, and it stops here rather than being said as something else.
    init(crossing raw: UInt32) {
        guard let value = Self(rawValue: raw) else {
            preconditionFailure("\(Self.self) has no value \(raw)")
        }
        self = value
    }
}

/// A set whose values are bits, several of which may cross at once.
protocol BoundaryFlags: BoundarySet {}

extension BoundaryFlags {
    /// The values set in `bits`, in the header's order. Any other bit stops, as above.
    static func members(of bits: UInt32) -> [Self] {
        let known = allCases.reduce(0) { $0 | $1.rawValue }
        precondition(bits & ~known == 0, "\(Self.self) has no value for all of \(bits)")
        return allCases.filter { bits & $0.rawValue != 0 }
    }
}

/// `SiftCondition_*`.
enum AccountCondition: UInt32, BoundarySet {
    case needsAuthentication = 0
    case storageUnavailable = 1
    case pausedByUser = 2
    case pausedByDataCap = 3
    case serverUnreachable = 4
    case accessRefused = 5
    case recovering = 6
    case degraded = 7
    case attention = 8
    case healthy = 9
}

/// `SIFT_ACCOUNT_ATTENTION_*`.
enum AccountAttention: UInt32, BoundarySet {
    case none = 0
    case failedChange = 1
    case heldWhileWatching = 2
    case both = 3
}

/// `SIFT_UNREACHABLE_*`.
enum UnreachableCause: UInt32, BoundarySet {
    case none = 0
    case nameUnresolved = 1
    case noAddressAnswered = 2
    case noAnswer = 3
    case secureConnectionFailed = 4
    case closedWithoutAnswer = 5
    case noAnswerInTime = 6
    case certificateUntrusted = 7
}

/// `SIFT_REFUSED_*`.
enum RefusedCause: UInt32, BoundarySet {
    case none = 0
    case serviceDisabled = 1
    case other = 2
}

/// `SiftOpenRefusal_*`.
enum OpenRefusal: UInt32, BoundarySet {
    case none = 0
    case root = 1
    case credentialStore = 2
    case registry = 3
    case accountKey = 4
    case accountStore = 5
    case journal = 6
}

/// `SIFT_SIGN_IN_*`.
enum SignInOutcome: UInt32, BoundarySet {
    case added = 0
    case nameUnresolved = 1
    case unreachable = 2
    case certificateUntrusted = 3
    case notAServer = 4
    case passwordRefused = 5
    case serverTrouble = 6
    case notStored = 7
    case failed = 8
}

/// `SiftJunkReporting_*`.
enum JunkReporting: UInt32, BoundarySet {
    case nativeReport = 0
    case folderMoveOnly = 1
    case none = 2
}

/// `SiftGestureStage_*`.
enum GestureStage: UInt32, BoundarySet {
    case running = 0
    case finished = 1
    case refused = 2
}

/// `SIFT_SOURCE_*`.
enum RowSource: UInt32, BoundarySet {
    case local = 0
    case server = 1
}

/// `SIFT_QUERY_VALUES_*`.
enum QueryValues: UInt32, BoundarySet {
    case text = 0
    case oneOf = 1
    case date = 2
    case folder = 3
}

/// `SIFT_TOKEN_*`.
enum TokenReading: UInt32, BoundarySet {
    case text = 0
    case phrase = 1
    case `operator` = 2
    case needsValue = 3
    case unknownOperator = 4
    case unacceptedValue = 5
    case unclosedQuote = 6
}

/// `SIFT_REACH_*`.
enum Reachability: UInt32, BoundarySet {
    case online = 0
    case portal = 1
    case limited = 2
    case offline = 3
}

/// `SIFT_LINK_*`.
enum LinkKind: UInt32, BoundarySet {
    case wired = 0
    case wifi = 1
    case cellular = 2
    case tethered = 3
    case vpn = 4
    case unknown = 5
}

/// `SIFT_METERED_*`.
enum Metering: UInt32, BoundarySet {
    case yes = 0
    case no = 1
    case unknown = 2
}

/// `SIFT_TIER_*`.
enum PolicyTier: UInt32, BoundarySet {
    case unrestricted = 0
    case conservative = 1
    case minimal = 2
    case offlinePortal = 3
    case offlineNoPath = 4
    case paused = 5
}

/// `SIFT_OVERRIDE_*` and `SIFT_TIER_*`.
enum NetworkOverride: UInt32, BoundarySet {
    case none = 100
    case unavailable = 101
    case unrestricted = 0
    case conservative = 1
    case minimal = 2
    case offlinePortal = 3
    case offlineNoPath = 4
    case paused = 5
}

/// `SIFT_SETTING_*`.
enum SettingKind: UInt32, BoundarySet {
    case flag = 0
    case number = 1
    case text = 2
}

/// `SIFT_ATTENTION_*`.
enum ReaderAttention: UInt32, BoundarySet {
    case rendered = 0
    case left = 1
    case unfocused = 2
    case focused = 3
}

/// `SIFT_SEALED_*`.
enum SealedState: UInt32, BoundarySet {
    case none = 0
    case encrypted = 1
    case signed = 2
}

/// `SIFT_SCHEME_*`.
enum SealingScheme: UInt32, BoundarySet {
    case unknown = 0
    case smime = 1
    case openpgp = 2
}

/// `SIFT_INVITATION_*`.
enum InvitationKind: UInt32, BoundarySet {
    case request = 0
    case update = 1
    case cancellation = 2
}

/// `SIFT_MOMENT_*`.
enum MomentForm: UInt32, BoundarySet {
    case none = 0
    case instant = 1
    case day = 2
    case clock = 3
}

/// `SIFT_WARN_*`.
enum AttachmentWarning: UInt32, BoundaryFlags {
    case declared = 1
    case `extension` = 2
    case disagrees = 4
}

/// `SiftResourceAnswer_*`.
enum ResourceAnswer: UInt32, BoundarySet {
    case bytes = 0
    case blocked = 1
    case unavailable = 2
}
