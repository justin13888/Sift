import XCTest

/// #464: a search that has not been answered never says that nothing matched.
final class SearchWordsTests: XCTestCase {
    func testOnlyAnAnsweredSearchSaysNothingMatched() {
        for server: ServerHalf in [.notAsked, .asking(2), .answered, .failed(1), .couldNotAsk] {
            XCTAssertEqual(
                SearchWords.emptyList(query: "invoice", searching: true, server: server),
                SearchWords.searching)
            var asking = false
            if case .asking = server { asking = true }
            let said = SearchWords.emptyList(query: "invoice", searching: false, server: server)
            XCTAssertEqual(said.contains("match"), !asking, said)
            XCTAssertEqual(said.contains("asking"), asking, said)
            // Where a server was not heard, only what is held here is known not to match (#485).
            let unheard = server == .failed(1) || server == .couldNotAsk
            XCTAssertEqual(said.contains("Sift holds"), unheard, said)
        }
        XCTAssertFalse(SearchWords.searchingHeadline("invoice").contains("match"))
        XCTAssertTrue(SearchWords.searchingHeadline("invoice").contains("invoice"))
    }

    /// A search that fails leaves the rows of the one before, whose server half it gave up.
    func testAServerHalfThatWasGivenUpIsNotStillBeingAsked() {
        let left = ServerHalf.asking(2).givenUp
        XCTAssertEqual(left, .couldNotAsk)
        let said = SearchWords.emptyList(query: "invoice", searching: false, server: left)
        XCTAssertFalse(said.contains("asking"), said)
        // Nor is it said that nothing matches anywhere: the server was not heard.
        XCTAssertTrue(said.contains("Sift holds"), said)
        for settled: ServerHalf in [.notAsked, .answered, .failed(1), .couldNotAsk] {
            XCTAssertEqual(settled.givenUp, settled)
        }
    }

    func testSelectingEveryResultIsShownInPlaceOfTheCountAndSaysWhyNothingCanBeDone() throws {
        let before = SearchWords.beside(compact: "All accounts", count: "200+", selecting: false)
        XCTAssertEqual(before.compact, "All accounts")
        XCTAssertEqual(before.count, "200+")
        XCTAssertNil(before.note)
        let during = SearchWords.beside(compact: "All accounts", count: "200+", selecting: true)
        XCTAssertEqual(during.compact, SearchWords.selectingEveryHit)
        XCTAssertNil(during.count)
        let note = try XCTUnwrap(during.note)
        XCTAssertTrue(note.contains("Nothing is selected until"), note)
        XCTAssertTrue(note.contains("unavailable"), note)
    }

    func testARefusalIsExplainedOnlyWhereSelectingIsWhy() throws {
        let why = try XCTUnwrap(SearchWords.refused(selecting: true, undoing: false))
        XCTAssertTrue(why.contains("still selecting"), why)
        XCTAssertNil(SearchWords.refused(selecting: true, undoing: true))
        XCTAssertNil(SearchWords.refused(selecting: false, undoing: false))
    }

    func testARefusedSelectAllSaysNothingIsSelected() {
        XCTAssertTrue(SearchWords.everyHitFailed.contains("nothing is selected"))
    }

    func testTheLayersMarkupIsDrawnAsQuotes() {
        XCTAssertEqual(SearchWords.unquote("`Work` is busy"), "\u{201C}Work\u{201D} is busy")
    }
}
