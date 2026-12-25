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

    func testAQueueThatHasSentNothingSaysSo() {
        XCTAssertEqual(
            QueueWords.summary(["Pending", "Pending"]),
            "2 change(s) recorded, none sent. Every one is still Pending.")
        XCTAssertEqual(QueueWords.summary([]), QueueWords.empty)
    }
}
