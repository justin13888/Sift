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
}
