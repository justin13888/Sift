import XCTest

/// #453: an account with a failed change and changes held is said to have both.
final class AttentionWordsTests: XCTestCase {
    private let failed = "couldn\u{2019}t be applied"
    private let watching = "only watching"

    /// The badge and the status line name each reason that holds and no other.
    func testEachReasonIsNamedAndNoOther() {
        let wanted: [(AccountAttention, failed: Bool, held: Bool)] = [
            (.none, false, false), (.failedChange, true, false),
            (.heldWhileWatching, false, true), (.both, true, true),
        ]
        XCTAssertEqual(wanted.map(\.0), AccountAttention.allCases)
        for (why, hasFailed, isHeld) in wanted {
            for words in [
                AttentionWords.status(why), AttentionWords.detail(why, accounts: 1),
                AttentionWords.detail(why, accounts: 3),
            ] {
                XCTAssertEqual(words.contains(failed), hasFailed, words)
                XCTAssertEqual(words.contains(watching), isHeld, words)
            }
            let explained = AttentionWords.explanation(why)
            XCTAssertEqual(explained.contains("stopped trying to send"), hasFailed, explained)
            XCTAssertEqual(explained.contains(watching), isHeld, explained)
        }
    }

    /// Changes that are only waiting are not called a fault.
    func testOnlyHeldChangesAreSaidToBeWaiting() {
        XCTAssertEqual(AttentionWords.headline(.heldWhileWatching), "Changes are waiting")
        for why in [AccountAttention.failedChange, .both] {
            XCTAssertEqual(AttentionWords.headline(why), "Needs attention")
        }
    }

    func testTheBadgeCountsTheAccounts() {
        for why in AccountAttention.allCases {
            XCTAssertTrue(AttentionWords.detail(why, accounts: 3).contains("3 accounts"))
            XCTAssertTrue(AttentionWords.detail(why, accounts: 1).contains("one account"))
        }
    }

    func testARefusedPauseSaysWhichWayItWasGoing() {
        XCTAssertTrue(AttentionWords.notStored(pausing: true).message.contains("pause"))
        XCTAssertTrue(AttentionWords.notStored(pausing: false).message.contains("resume"))
    }
}
