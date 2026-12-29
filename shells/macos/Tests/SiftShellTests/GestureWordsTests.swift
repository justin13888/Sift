import XCTest

/// #469: a gesture that took effect on part of a selection says so.
final class GestureWordsTests: XCTestCase {
    func testAGestureThatDidAllOfItSaysNothing() {
        XCTAssertEqual(GestureWords.partly(skipped: 0, of: 5, undoing: false), "")
        XCTAssertEqual(GestureWords.partly(skipped: 0, of: 0, undoing: true), "")
    }

    func testWhatWasLeftIsCounted() {
        XCTAssertEqual(
            GestureWords.partly(skipped: 2, of: 5, undoing: false),
            "2 of 5 messages were not changed.")
        XCTAssertEqual(
            GestureWords.partly(skipped: 1, of: 1, undoing: false),
            "1 of 1 message was not changed.")
        XCTAssertEqual(
            GestureWords.partly(skipped: 1, of: 3, undoing: true),
            "The change to 1 of 3 messages was not undone.")
    }

    func testALongGestureSaysHowFarItHasGot() {
        XCTAssertEqual(
            GestureWords.progress("archive", undoing: false, done: 3200, of: 10000),
            "Archiving \(GestureWords.counted(3200)) of \(GestureWords.counted(10000))")
        XCTAssertEqual(
            GestureWords.progress("archive", undoing: true, done: 200, of: 300),
            "Undoing 200 of 300")
        // Neither a report nor a move, until it is known which it was.
        XCTAssertEqual(
            GestureWords.progress("report-junk", undoing: false, done: 200, of: 300),
            "Changing 200 of 300")
    }

    func testALongGestureThatEndsWithNoUndoOnScreenSaysSo() {
        XCTAssertEqual(GestureWords.ended(enqueued: 1, undoing: false), "Changed 1 message.")
        XCTAssertEqual(
            GestureWords.ended(enqueued: 300, undoing: true), "Undid the change to 300 messages.")
    }

    func testALongGestureStillBeingCheckedHasChangedNothing() {
        XCTAssertEqual(
            GestureWords.progress("archive", undoing: false, done: 0, of: 300),
            "Archiving 300 messages…")
    }
}
