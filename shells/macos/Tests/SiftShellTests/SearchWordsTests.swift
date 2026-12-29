import XCTest

/// #464: a search that has not been answered never says that nothing matched.
final class SearchWordsTests: XCTestCase {
    func testOnlyAnAnsweredSearchSaysNothingMatched() {
        for (searching, askingServer, claims) in [
            (true, false, false), (true, true, false), (false, true, false), (false, false, true),
        ] {
            let said = SearchWords.emptyList(
                query: "invoice", searching: searching, askingServer: askingServer)
            XCTAssertEqual(said.contains("match"), claims, said)
        }
        XCTAssertEqual(
            SearchWords.emptyList(query: "invoice", searching: true, askingServer: false),
            SearchWords.searching)
        XCTAssertFalse(SearchWords.searchingHeadline("invoice").contains("match"))
        XCTAssertTrue(SearchWords.searchingHeadline("invoice").contains("invoice"))
    }

    func testARefusedSelectAllSaysNothingIsSelected() {
        XCTAssertTrue(SearchWords.everyHitFailed.contains("nothing is selected"))
    }

    func testTheLayersMarkupIsDrawnAsQuotes() {
        XCTAssertEqual(SearchWords.unquote("`Work` is busy"), "\u{201C}Work\u{201D} is busy")
    }
}
