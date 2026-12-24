import XCTest

/// #154: the discard-and-refill is worded as what it does, and says what it keeps.
final class DiscardWordsTests: XCTestCase {
    private let states: [DiscardWords.State] = [.idle, .working, .done]

    /// D-76: it MUST be stated as a discard and a refill, never presented as a rotation.
    func testNothingCallsItARotation() {
        let all =
            [
                DiscardWords.menuTitle, DiscardWords.heading, DiscardWords.question,
                DiscardWords.confirm, DiscardWords.consequences, DiscardWords.failed,
                DiscardWords.failedDetail,
            ] + states.map(DiscardWords.button) + states.map(DiscardWords.note)
        for words in all {
            XCTAssertNil(words.range(of: "rotat", options: .caseInsensitive), words)
        }
        for words in [DiscardWords.menuTitle, DiscardWords.question, DiscardWords.confirm] {
            XCTAssertNotNil(words.range(of: "discard", options: .caseInsensitive), words)
            XCTAssertNotNil(words.range(of: "refill", options: .caseInsensitive), words)
        }
    }

    /// The person is told what is lost, what is fetched again, and what stays.
    func testTheConfirmationSaysWhatGoesAndWhatStays() {
        for said in ["deleted", "downloaded again", "accounts", "settings", "are kept"] {
            XCTAssertTrue(DiscardWords.consequences.contains(said), said)
        }
    }

    /// Until #373 there are no files in the store, and nothing may claim any were discarded.
    func testEverythingThatSaysFilesGoSaysThereAreNoneYet() {
        for words in states.map(DiscardWords.note) + [DiscardWords.consequences] {
            XCTAssertTrue(words.contains("does not put files in the store yet"), words)
        }
        XCTAssertFalse(DiscardWords.note(.done).contains("was discarded"))
    }

    func testOnlyTheRunningStateSaysItIsRunning() {
        XCTAssertEqual(DiscardWords.button(.working), "Discarding\u{2026}")
        XCTAssertEqual(DiscardWords.button(.done), DiscardWords.button(.idle))
        XCTAssertNotEqual(DiscardWords.note(.done), DiscardWords.note(.idle))
    }
}
