import XCTest

/// #492 — what the reader keeps on screen while the message chosen next is on its way.
final class PaneHoldTests: XCTestCase {
    private var pane = PaneHold<Int>()

    override func setUp() {
        pane = PaneHold()
    }

    /// Choose `message`, as a different one from what is drawn.
    @discardableResult
    private func choose(_ message: Int) -> (step: PaneHold<Int>.Step, waits: Bool) {
        pane.ask(for: message, drawn: false)
    }

    func testAMessageOnScreenStaysThereUntilTheNextIsDrawn() {
        choose(1)
        _ = pane.drew(1)
        let next = choose(2)
        XCTAssertEqual(next.step, .hold)
        XCTAssertTrue(pane.isHolding)
        XCTAssertTrue(pane.drew(2), "the next message was not said to have loaded")
        XCTAssertFalse(pane.isHolding)
        XCTAssertFalse(pane.waited(), "a message already drawn was said to be loading")
    }

    func testAnEmptyPaneShowsTheEnvelopeAtOnceAndHoldsNothing() {
        let first = choose(1)
        XCTAssertEqual(first.step, .head(keepsWords: false))
        XCTAssertTrue(first.waits)
        XCTAssertFalse(pane.isHolding)
    }

    func testAMessageThatTakesLongIsSaidToBeLoadingOnce() {
        choose(1)
        _ = pane.drew(1)
        XCTAssertTrue(choose(2).waits)
        XCTAssertTrue(pane.waited())
        XCTAssertFalse(pane.isHolding, "the old message outlived the wait")
        XCTAssertFalse(pane.waited())
        XCTAssertTrue(pane.drew(2))
    }

    func testMovingOnDoesNotPutTheWaitOff() {
        choose(1)
        _ = pane.drew(1)
        XCTAssertTrue(choose(2).waits)
        XCTAssertFalse(choose(3).waits, "the wait began again")
        XCTAssertFalse(choose(4).waits)
        XCTAssertTrue(pane.isHolding)
        XCTAssertTrue(pane.waited())
    }

    func testMovingOnFromAPaneThatSaysLoadingShowsTheNextEnvelope() {
        choose(1)
        XCTAssertTrue(pane.waited())
        let next = choose(2)
        XCTAssertEqual(next.step, .head(keepsWords: true))
        XCTAssertFalse(next.waits)
        XCTAssertFalse(pane.waited(), "loading was said again")
        XCTAssertTrue(pane.drew(2))
    }

    func testRenderingTheSameMessageAgainHoldsAndSaysNothing() {
        choose(1)
        _ = pane.drew(1)
        let again = pane.ask(for: 1, drawn: true)
        XCTAssertEqual(again.step, .hold)
        XCTAssertFalse(again.waits)
        XCTAssertFalse(pane.isHolding, "a message was held for itself")
        XCTAssertFalse(pane.drew(1), "it was said to have loaded twice")
    }

    func testAskingAgainForTheMessageAwaitedChangesNothing() {
        choose(1)
        _ = pane.drew(1)
        choose(2)
        XCTAssertFalse(choose(2).waits)
        XCTAssertTrue(pane.isHolding)
        XCTAssertTrue(pane.drew(2))
    }

    func testGoingBackToTheHeldMessageDrawsItAgain() {
        // Its token died as the other was chosen, so what is on screen is only a picture of it.
        choose(1)
        _ = pane.drew(1)
        choose(2)
        choose(1)
        XCTAssertTrue(pane.isHolding)
        XCTAssertTrue(pane.drew(1))
        XCTAssertFalse(pane.isHolding)
    }

    func testWordsInAMessagesPlaceStayUntilItIsAskedForAgainAndThenAWhile() {
        choose(1)
        pane.stated(1)
        XCTAssertFalse(pane.waited())
        let again = choose(1)
        XCTAssertEqual(again.step, .hold)
        XCTAssertTrue(again.waits)
        XCTAssertFalse(pane.isHolding, "its own words were taken for another message's")
        XCTAssertTrue(pane.waited())
        XCTAssertTrue(pane.drew(1))
    }

    func testAMessageClosedAndShownAgainIsSaidToHaveLoaded() {
        choose(1)
        _ = pane.drew(1)
        pane.stated(1)
        choose(1)
        XCTAssertTrue(pane.drew(1))
    }

    func testAnEmptiedPaneHoldsNothingAndWaitsForNothing() {
        choose(1)
        _ = pane.drew(1)
        choose(2)
        pane.empty()
        XCTAssertFalse(pane.isHolding)
        XCTAssertFalse(pane.waited())
        XCTAssertEqual(choose(3).step, .head(keepsWords: false))
    }

    func testEveryRetryAfterAThrottleIsWaitedForAndSaidToBeLoading() {
        choose(1)
        XCTAssertTrue(pane.waited())
        for _ in 0..<2 {
            pane.stated(1)
            let retry = choose(1)
            XCTAssertEqual(retry.step, .hold, "the words went before L-61 had passed")
            XCTAssertTrue(retry.waits, "a retry was not waited for")
            XCTAssertTrue(pane.waited(), "a retry was not said to be loading")
            XCTAssertFalse(pane.waited(), "it was said twice")
        }
        XCTAssertTrue(pane.drew(1))
    }

    func testAMessagesOwnWordsAreNeverDrawnUnderAnothersEnvelope() {
        choose(1)
        pane.stated(1)
        choose(1)
        let next = choose(2)
        XCTAssertEqual(next.step, .head(keepsWords: false))
        XCTAssertFalse(next.waits, "the wait began again")
        XCTAssertTrue(pane.waited(), "the next message was never said to be loading")
        XCTAssertTrue(pane.drew(2))
    }
}
