import XCTest

/// FR-34, #374: the panel *attention* sends a person to never calls a stopped change sent.
final class QueueWordsTests: XCTestCase {
    func testAStoppedChangeIsNotCalledSent() {
        for state in ["Expired", "Quarantined"] {
            XCTAssertEqual(
                QueueWords.summary(["Pending", state]),
                "2 change(s) recorded, 1 of them stopped and no longer being sent.")
        }
    }

    func testOnlyWhatLeftIsCalledSent() {
        XCTAssertEqual(
            QueueWords.summary(["Pending", "Issued", "Reconciling"]),
            "3 change(s) recorded, 2 of them already sent.")
        XCTAssertEqual(
            QueueWords.summary(["Issued", "Expired", "Quarantined", "Pending"]),
            "4 change(s) recorded, 1 of them already sent and 2 stopped and no longer being sent.")
    }

    /// #406: the panel is told an intent it cannot read is unrecognised, and says so.
    func testAnUnreadableChangeIsNotNamedAsAnother() {
        XCTAssertEqual(QueueWords.change("unrecognised"), "unrecognised change")
        XCTAssertEqual(QueueWords.change("archive"), "archive")
        let said = QueueWords.remedy(
            intent: "unrecognised", state: "Quarantined", canRetry: false)
        XCTAssertTrue(said.contains("does not recognise"), said)
    }

    func testOnlyAChangeThatCanBeTriedAgainOffersIt() {
        for state in ["Expired", "Quarantined"] {
            XCTAssertTrue(
                QueueWords.remedy(intent: "archive", state: state, canRetry: true)
                    .contains("Try it again"))
            XCTAssertTrue(
                QueueWords.remedy(intent: "archive", state: state, canRetry: false)
                    .contains("cannot be tried again"))
        }
        for state in ["Pending", "Issued", "Reconciling"] {
            XCTAssertEqual(QueueWords.remedy(intent: "archive", state: state, canRetry: false), "")
        }
    }

    func testAQueueThatHasSentNothingSaysSo() {
        XCTAssertEqual(
            QueueWords.summary(["Pending", "Pending"]),
            "2 change(s) recorded, none sent. Every one is still Pending.")
        XCTAssertEqual(QueueWords.summary([]), QueueWords.empty)
    }
}
