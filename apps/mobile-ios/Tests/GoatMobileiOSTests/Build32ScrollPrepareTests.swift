import SwiftUI
import os
import XCTest
@testable import GoatMobileiOSCore

/// An answer with prose, lists, code and a table, in three lengths.
enum Build32Reply {
    static func text(_ turn: Int) -> String {
        var text = "", part = 0
        let length = turn.isMultiple(of: 7) ? 6_000 : turn.isMultiple(of: 3) ? 2_400 : 500
        while text.utf16.count < length {
            part += 1
            text += """
            ## \(part)번째 정리, turn \(turn)

            스크롤을 조금만 올려도 화면이 크게 움직이지 않아야 합니다. The quick brown fox jumps over the lazy dog. **굵은 글씨**와 `code`가 함께 나옵니다.

            - 첫 번째 항목
            - 두 번째 항목은 한 줄보다 길어서 다음 줄로 넘어가는 문장입니다. More words than fit into one line.

            ```swift
            let part = \(part * turn)
            ```


            """
        }
        if turn.isMultiple(of: 2) {
            let lines = (1...30).map { "    func step\($0)(_ value: Int) -> String { return \"part \(turn) \\(value + \($0))\" } // 단계 \($0)" }
            text += "\n\n```swift\nstruct Part\(turn) {\n" + lines.joined(separator: "\n") + "\n}\n```\n"
        }
        if turn.isMultiple(of: 5) {
            text += "\n\n| Name | Value | Note |\n|---|---|---|\n"
                + (1...8).map { "| part \(turn).\($0) | **\($0 * turn)** | 메모 `n\($0)` |" }.joined(separator: "\n") + "\n"
        }
        return text
    }
}

/// What is ready before a row comes on screen (Build 32, lane L8).
@MainActor
final class Build32ScrollPrepareTests: XCTestCase {
    private static var cpu: Double {
        var time = timespec()
        clock_gettime(CLOCK_THREAD_CPUTIME_ID, &time)
        return Double(time.tv_sec) * 1_000 + Double(time.tv_nsec) / 1_000_000
    }

    /// Where the time of one long reply goes when it is laid out for the first time. It prints, and only checks that it ran.
    func testWhatOneReplyCosts() throws {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        RustRichMarkdownBridge.trimMemory()
        func time(_ name: String, _ work: () -> Void) {
            let start = Self.cpu
            work()
            print("B32 cost \(name) \(String(format: "%.2f", Self.cpu - start)) ms")
        }
        for turn in [1, 14, 14, 21, 10] {
            let text = Build32Reply.text(turn) + "\n"
            var parsed: RustRichMarkdownParsedDocument?
            time("\(turn): parse \(text.utf16.count)") { parsed = RustRichMarkdownBridge.parseDocumentCached(text) }
            let document = try XCTUnwrap(parsed)
            var segments: [ThreadMarkdownRenderSegment] = []
            time("\(turn): group") {
                segments = ThreadMarkdownProseGroupBuilder.group(blocks: document.renderBlocks, inlineSpansByBlockID: document.inlineSpansByBlockID)
            }
            time("\(turn): prose strings \(segments.count)") {
                for case .proseGroup(_, let entries) in segments {
                    _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
                        entries: entries, rustDoc: document, palette: .light, isMutedProse: false, insideBorderedSurface: false
                    )
                }
            }
            time("\(turn): highlight") {
                for case .codeBlock(_, let language, let code) in document.blocks {
                    _ = ThreadCodeBlockView.highlightedText(code: code, language: language, palette: .light, isDark: false)
                }
            }
            #if canImport(UIKit)
            for name in ["first", "again"] {
                time("\(turn): mount \(name)") {
                    let host = UIHostingController(rootView: ThreadMarkdownRendererView(markdown: text).environment(\.goatPalette, .light))
                    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 6_000))
                    window.rootViewController = host
                    window.isHidden = false
                    window.layoutIfNeeded()
                    window.isHidden = true
                }
            }
            #endif
            XCTAssertFalse(segments.isEmpty)
        }
    }

    // MARK: Code blocks

    /// Before, each evaluation of a block colored its code again.
    func testCodeIsColoredOnce() {
        ThreadCodeHighlightCache.resetForTesting()
        let code = "let part = 1 // 하나"
        let first = ThreadCodeBlockView.highlightedText(code: code, language: "swift", palette: .light, isDark: false)
        for _ in 1...5 {
            XCTAssertEqual(ThreadCodeBlockView.highlightedText(code: code, language: "swift", palette: .light, isDark: false), first)
        }
        XCTAssertEqual(ThreadCodeHighlightCache.stats().misses, 1)
        let plain = SourceCodeSyntaxHighlighter.attributedDocument(code, language: .swift, palette: .light, isDark: false)
        XCTAssertEqual(first, plain)
        XCTAssertNotEqual(ThreadCodeBlockView.highlightedText(code: code, language: "swift", palette: .dark, isDark: true), first, "dark has its own")
        XCTAssertEqual(ThreadCodeBlockView.highlightedText(code: code, language: "swift", palette: .light, isDark: false, isFinal: false), AttributedString(code))
    }

    // MARK: Replies ahead

    private func reply(_ index: Int, _ text: String? = nil, role: ThreadMessageRole = .assistant, isStreaming: Bool = false) -> ThreadFeedRow {
        let item = ThreadMessageItem(
            id: "m\(index)", role: role, authorLabel: "", body: text ?? "\(Build32Reply.text(2)) \(index)", timestampLabel: "", isStreaming: isStreaming
        )
        return .message(ThreadFeedMessageRow(message: ThreadFeedMessage(item: item, runID: nil, createdAt: Date(timeIntervalSince1970: 0)), showsAssistantMeta: false))
    }

    private let style = ThreadFeedPreparer.Style(palette: .light, fontSize: 16, workspaceRoot: "/w", canOpenFeedFile: true, canOpenFeedMedia: false)

    private func preparer(_ style: ThreadFeedPreparer.Style? = nil) -> ThreadFeedPreparer {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        ThreadCodeHighlightCache.resetForTesting()
        RustRichMarkdownBridge.trimMemory()
        let preparer = ThreadFeedPreparer()
        preparer.use(style ?? self.style)
        return preparer
    }

    private func finish(_ preparer: ThreadFeedPreparer) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        // discipline-allow: test-fixed-sleep polls for the end of the work, with a deadline
        while preparer.isWorking, ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(5)) }
        XCTAssertFalse(preparer.isWorking)
    }

    /// Draws the texts of a reply as its row does, and returns how many of them had to be built.
    private func buildsNeeded(_ row: ThreadFeedRow, _ style: ThreadFeedPreparer.Style) -> (strings: Int, colors: Int) {
        guard case .message(let model) = row else { return (0, 0) }
        let strings = ThreadMarkdownProseGroupBuilder.cacheStats().misses, colors = ThreadCodeHighlightCache.stats().misses
        let document = RustRichMarkdownBridge.parseDocumentCached(model.message.item.body)
        for segment in ThreadMarkdownRendererSegments.segments(of: document.renderBlocks, in: document) {
            switch segment {
            case .proseGroup(_, let entries):
                _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
                    entries: entries, rustDoc: document, palette: style.palette, isMutedProse: false, insideBorderedSurface: false, fontSize: style.fontSize,
                    workspaceRoot: style.workspaceRoot, canOpenFeedFile: style.canOpenFeedFile, canOpenFeedMedia: style.canOpenFeedMedia
                )
            case .block(.codeBlock(_, let language, let code)):
                _ = ThreadCodeBlockView.highlightedText(code: code, language: language, palette: style.palette, isDark: ThreadRNFeedStyle.isDark(style.palette))
            default: break
            }
        }
        return (ThreadMarkdownProseGroupBuilder.cacheStats().misses - strings, ThreadCodeHighlightCache.stats().misses - colors)
    }

    func testAPreparedReplyBuildsNothingWhenItComes() async {
        let rows = (0..<12).map { reply($0) }
        let preparer = preparer()
        XCTAssertGreaterThan(buildsNeeded(reply(99), style).strings, 0, "a reply nobody prepared")
        preparer.prepare(rows, around: 5..<7, screen: 700, goesDown: false) { _ in 350 }
        await finish(preparer)
        for index in [1, 2, 3, 4, 7, 8, 9, 10] {
            let needed = buildsNeeded(rows[index], style)
            XCTAssertEqual(needed.strings, 0, "\(index)")
            XCTAssertEqual(needed.colors, 0, "\(index)")
        }
        XCTAssertGreaterThan(buildsNeeded(rows[0], style).strings, 0, "more than two screens away")
    }

    func testTheWayTheReaderGoesComesFirst() {
        let rows = (0..<12).map { reply($0) }
        let preparer = preparer()
        preparer.prepare(rows, around: 5..<7, screen: 700, goesDown: true) { _ in 350 }
        XCTAssertEqual(preparer.waiting.first, "m7")
        preparer.prepare(rows, around: 5..<7, screen: 700, goesDown: false) { _ in 350 }
        XCTAssertEqual(preparer.waiting.first, "m4", "the last call counts")
        preparer.cancel()
    }

    func testOnlySettledRepliesAreAndNotTooMany() {
        let preparer = preparer()
        preparer.prepare([reply(0, role: .user), reply(1, isStreaming: true), reply(2, ""), reply(3)], around: 0..<0, screen: 700, goesDown: true) { _ in 10 }
        XCTAssertEqual(preparer.waiting, ["m3"])
        preparer.prepare((0..<200).map { reply($0) }, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        XCTAssertLessThanOrEqual(preparer.waiting.count, ThreadFeedPreparer.mostRows)
        preparer.prepare((0..<20).map { reply($0, String(repeating: "word ", count: 6_000)) }, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        XCTAssertEqual(preparer.waiting.count, 1, "30,000 letters each")
        preparer.cancel()
    }

    func testLeavingTheThreadStopsTheWork() async {
        let preparer = preparer()
        preparer.prepare((0..<16).map { reply($0) }, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        XCTAssertTrue(preparer.isWorking)
        preparer.cancel()
        XCTAssertFalse(preparer.isWorking)
        XCTAssertEqual(preparer.waiting, [])
        let built = ThreadMarkdownProseGroupBuilder.cacheStats().misses
        for _ in 0..<200 { await Task.yield() }
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().misses, built)
    }

    func testAMemoryWarningStopsTheWorkAndTheNextRowsBeginAgain() async {
        let rows = (0..<4).map { reply($0) }, preparer = preparer()
        preparer.prepare(rows, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        NotificationCenter.default.post(name: .goatVolatileCachesShouldTrim, object: nil)
        XCTAssertFalse(preparer.isWorking)
        preparer.prepare(rows, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        await finish(preparer)
        XCTAssertEqual(buildsNeeded(rows[3], style).strings, 0)
    }

    func testAnotherTextSizeIsPreparedAgain() async {
        let rows = [reply(0)], preparer = preparer()
        preparer.prepare(rows, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        await finish(preparer)
        preparer.prepare(rows, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        XCTAssertFalse(preparer.isWorking, "it is ready")
        var large = style
        large.fontSize = 22
        preparer.use(large)
        preparer.prepare(rows, around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        await finish(preparer)
        XCTAssertEqual(buildsNeeded(rows[0], large).strings, 0)
    }

    /// Render math is part of the key of a parsed document, and a parser can still run when it changes.
    func testAChangedSettingEmptiesTheParsedDocuments() {
        let text = "A formula $x^2$ \(UUID().uuidString)"
        _ = RustRichMarkdownBridge.parseDocumentCached(text)
        XCTAssertNotNil(RustRichMarkdownBridge.cachedDocumentForTesting(text))
        let clears = ThreadRNFeedStyle.textCacheClears
        ThreadRNFeedStyle.trimTextCaches()
        XCTAssertNil(RustRichMarkdownBridge.cachedDocumentForTesting(text))
        XCTAssertEqual(ThreadRNFeedStyle.textCacheClears, clears + 1)
    }

    /// A setting that changes while a reply is parsed ahead waits for the parser, so nothing of the old choice stays.
    func testNothingParsedBeforeAChangeIsKeptAfterIt() async {
        let row = reply(Int.random(in: 1_000...9_000_000)), preparer = preparer()
        guard case .message(let model) = row else { return XCTFail("a reply") }
        let text = model.message.item.body
        let isParsing = OSAllocatedUnfairLock(initialState: false)
        // discipline-allow: test-fixed-sleep keeps the parser busy after it proved it runs
        ThreadFeedPreparer.whileParsingForTesting.withLock { $0 = { isParsing.withLock { $0 = true }; Thread.sleep(forTimeInterval: 0.2) } }
        defer { ThreadFeedPreparer.whileParsingForTesting.withLock { $0 = nil } }
        preparer.prepare([row], around: 0..<0, screen: 700, goesDown: true) { _ in 1 }
        while !isParsing.withLock({ $0 }) { await Task.yield() }
        // There and back again, the way a setting changes.
        let clears = ThreadRNFeedStyle.textCacheClears
        GoatReadingPreferences.shared.setSystemTextSize(.xxLarge)
        GoatReadingPreferences.shared.setSystemTextSize(.large)
        XCTAssertGreaterThan(ThreadRNFeedStyle.textCacheClears, clears)
        XCTAssertNil(RustRichMarkdownBridge.cachedDocumentForTesting(text))
        await finish(preparer)
        XCTAssertNil(RustRichMarkdownBridge.cachedDocumentForTesting(text), "stored after the change")
    }

    #if canImport(UIKit)
    func testTheDisplayLinkStopsInTheBackground() async throws {
        let ticker = ThreadFeedTicker()
        var ticks = 0
        ticker.onTick = { ticks += 1 }
        ticker.start()
        NotificationCenter.default.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        XCTAssertFalse(ticker.isRunning)
        ticker.start()
        // discipline-allow: test-fixed-sleep real display frames; no child process or deadline
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(ticks, 0)
        NotificationCenter.default.post(name: UIApplication.willEnterForegroundNotification, object: nil)
        XCTAssertTrue(ticker.isRunning)
        ticker.stop()
        NotificationCenter.default.post(name: UIApplication.willEnterForegroundNotification, object: nil)
        XCTAssertFalse(ticker.isRunning, "nobody wants it")
    }
    #endif
}
