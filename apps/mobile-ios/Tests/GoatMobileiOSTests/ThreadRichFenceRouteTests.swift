import XCTest
@testable import GoatMobileiOSCore

/// TICKET-11: rich fences route as RN routes them (`AssistantMarkdownBlocks.tsx:189-241`, `EnrichedMarkdownText.tsx:62-80`).
final class ThreadRichFenceRouteTests: XCTestCase {
    func testChartLiveHtmlAndClosedMermaidRenderCardsWhileHtmlAndSvgStayCode() {
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "chart-json", isClosed: true), .chart)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "live-html", isClosed: true), .liveHtml)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "mermaid", isClosed: true), .mermaid)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "mermaid", isClosed: false), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "html", isClosed: true), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "svg", isClosed: true), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "swift", isClosed: true), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: nil, isClosed: true), .code)
    }

    func testTheInfoStringAfterTheLanguageDoesNotChangeTheRoute() {
        XCTAssertEqual(ThreadRichFenceRoute.route(language: #"live-html title="Build matrix""#, isClosed: true), .liveHtml)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "live-html wide compact", isClosed: true), .liveHtml)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "mermaid  ", isClosed: true), .mermaid)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "html title=x", isClosed: true), .code)
        XCTAssertEqual(ThreadRichFenceRoute.fenceTitle(#"live-html mode=wide title="Build matrix""#), "Build matrix")
        XCTAssertEqual(ThreadRichFenceRoute.fenceTitle("live-html title='Plan B'"), "Plan B")
        XCTAssertEqual(ThreadRichFenceRoute.fenceTitle("live-html title=Matrix wide"), "Matrix")
        XCTAssertNil(ThreadRichFenceRoute.fenceTitle(#"live-html title="  ""#))
        XCTAssertNil(ThreadRichFenceRoute.fenceTitle("live-html"))
        XCTAssertEqual(ThreadRichFenceRoute.fenceLanguage("swift   "), "swift")
    }

    func testOpenFenceDetection() {
        let tick = "\u{60}\u{60}\u{60}"
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("Intro\n\(tick)mermaid\ngraph TD\nA-->B"))
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("Intro\n\(tick)mermaid\ngraph TD\n\(tick)\nDone"))
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("~~~~sh\necho hi\n~~~"), "a shorter closing run does not close the fence")
    }

    @MainActor
    func testStreamingTailReportsAnOpenFenceUntilItCloses() {
        let store = ThreadStreamingTailStore()
        let tick = "\u{60}\u{60}\u{60}"
        store.reset(messageID: "m", initialText: "")
        store.appendChunk("Plan:\n\(tick)mermaid\ngraph TD\n")
        XCTAssertTrue(store.isInsideOpenFence)
        store.appendChunk("A-->B\n\(tick)\n")
        XCTAssertFalse(store.isInsideOpenFence)
    }
}

