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

    /// #476: every message was already as asked. That is no failure, and a long gesture that said
    /// it began still says it ended.
    func testAGestureThatHadNothingToChangeIsNotAFailure() {
        XCTAssertFalse(GestureWords.failed(enqueued: 0, skipped: 0))
        XCTAssertFalse(GestureWords.failed(enqueued: 1, skipped: 2))
        XCTAssertTrue(GestureWords.failed(enqueued: 0, skipped: 2))
        for undoing in [false, true] {
            XCTAssertEqual(
                GestureWords.ended(enqueued: 0, undoing: undoing), "No messages needed changing.")
        }
    }

    private func undoable(
        _ intent: String = "archive", messages: UInt32 = 300, timed: Bool = true,
        remaining: UInt64 = 9001, junk: JunkReporting = .none
    ) -> GestureWords.Undoable {
        GestureWords.Undoable(
            intent: intent, messages: messages, timed: timed, remainingMillis: remaining,
            junk: junk)
    }

    /// The bar's hand-over: progress while the gesture runs, whatever there is to undo, then the
    /// undo, said once as it appears and not on the ticks after.
    func testTheBarGoesFromProgressToTheUndo() {
        XCTAssertEqual(
            GestureWords.bar(
                progress: "Archiving 200 of 300", undoable: undoable(), undoOnShow: true),
            .progress("Archiving 200 of 300"))
        XCTAssertEqual(
            GestureWords.bar(progress: nil, undoable: undoable(), undoOnShow: false),
            .undo(
                "Archived 300 messages · 10s",
                announcement: "Archived 300 messages. Undo with Command-Z."))
        XCTAssertEqual(
            GestureWords.bar(
                progress: nil, undoable: undoable(remaining: 9000), undoOnShow: true),
            .undo("Archived 300 messages · 9s", announcement: ""))
    }

    func testTheBarIsHiddenWithNoUndoThatHasTimeLeft() {
        for none in [nil, undoable(timed: false), undoable(remaining: 0)] {
            XCTAssertEqual(
                GestureWords.bar(progress: nil, undoable: none, undoOnShow: true), .hidden)
        }
    }

    /// D-40: a report only where the accounts declared one.
    func testTheUndoSaysWhatWasDone() {
        for (intent, junk, words) in [
            ("delete-to-trash", JunkReporting.none, "Moved to Trash 1 message · 1s"),
            ("move-to", .none, "Moved 1 message · 1s"),
            ("report-junk", .nativeReport, "Reported as junk 1 message · 1s"),
            ("report-junk", .folderMoveOnly, "Moved to Junk 1 message · 1s"),
            ("report-not-junk", .nativeReport, "Reported not junk 1 message · 1s"),
            ("report-not-junk", .folderMoveOnly, "Moved to Inbox 1 message · 1s"),
        ] {
            XCTAssertEqual(
                GestureWords.bar(
                    progress: nil,
                    undoable: undoable(intent, messages: 1, remaining: 1, junk: junk),
                    undoOnShow: true),
                .undo(words, announcement: ""))
        }
    }

    func testALongGestureStillBeingCheckedHasChangedNothing() {
        XCTAssertEqual(
            GestureWords.progress("archive", undoing: false, done: 0, of: 300),
            "Archiving 300 messages…")
    }
}
