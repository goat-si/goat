import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build20RichContentMediaDiffTests: XCTestCase {
    private func readSource(_ relativePath: String) throws -> String {
        let testFile = URL(fileURLWithPath: #filePath)
        let iosRoot = testFile
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let url = iosRoot.appendingPathComponent("Sources").appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - S2-P1-2: chart-json scatter kind, points, Rust FFI decode & scatter math

    func testS2P1_2_ScatterChartParsesAndDecodesWithoutCoercingToLine() throws {
        let scatterJSON = """
        {"type":"scatter","title":"Latency vs Load","xLabel":"RPS","yLabel":"p99 (ms)","data":[{"x":10,"y":42,"label":"Low"},{"x":50,"y":128,"label":"Peak"}]}
        """
        guard case .success(let spec, false) = GoatChartParser.parse(scatterJSON) else {
            return XCTFail("Expected scatter chart-json to parse successfully")
        }
        XCTAssertEqual(spec.kind, .scatter)
        XCTAssertEqual(spec.series.count, 1)
        XCTAssertEqual(spec.series[0].points.count, 2)
        XCTAssertEqual(spec.series[0].points[0].x, 10)
        XCTAssertEqual(spec.series[0].points[0].y, 42)
        XCTAssertEqual(spec.series[0].points[0].label, "Low")
        XCTAssertEqual(spec.series[0].points[1].x, 50)
        XCTAssertEqual(spec.series[0].points[1].y, 128)
        XCTAssertEqual(spec.series[0].points[1].label, "Peak")

        let multiSeriesJSON = """
        {"kind":"scatter","series":[{"name":"Alpha","points":[[1,2],[3,4]]},{"name":"Beta","points":[{"x":2,"y":6,"name":"B1"},{"x":1e200,"y":5}]}]}
        """
        guard case .success(let multiSpec, false) = GoatChartParser.parse(multiSeriesJSON) else {
            return XCTFail("Expected multi-series scatter chart to parse")
        }
        XCTAssertEqual(multiSpec.kind, .scatter)
        XCTAssertTrue(multiSpec.showLegend)
        XCTAssertEqual(multiSpec.series.count, 2)
        XCTAssertEqual(multiSpec.series[0].points.map(\.x), [1, 3])
        XCTAssertEqual(multiSpec.series[1].points.count, 1, "Out-of-range coordinate point must be skipped like Rust normalize.rs")
        XCTAssertEqual(multiSpec.series[1].points.first?.label, "B1")

        // Non-canonical kind alias must fall back to match Rust FFI contract
        if case .success = GoatChartParser.parse(#"{"kind":"scatter-plot","data":[{"x":1,"y":2}]}"#) {
            XCTFail("Rust FFI only accepts canonical kind 'scatter', not 'scatter-plot'")
        }

        let rustEnvelope = """
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "repaired": false,
            "spec": {
              "chartType": "scatter",
              "orientation": "vertical",
              "title": "Latency vs Load",
              "showValues": false,
              "showLegend": false,
              "labels": [],
              "series": [
                {
                  "name": "Points",
                  "values": [42, 128],
                  "points": [
                    {"x": 10, "y": 42, "label": "Low"},
                    {"x": 50, "y": 128, "label": "Peak"}
                  ],
                  "colorIndex": 0
                }
              ]
            }
          }
        }
        """
        guard case .success(let rustSpec, false) = RustRichContentBridge.decodeChartEnvelope(rustEnvelope, rawJSON: scatterJSON) else {
            return XCTFail("Expected Rust scatter envelope to decode")
        }
        XCTAssertEqual(rustSpec.kind, .scatter)
        XCTAssertEqual(rustSpec.series.first?.points.count, 2)
        XCTAssertEqual(rustSpec.series.first?.points.first?.x, 10)
        XCTAssertEqual(rustSpec.series.first?.points.last?.label, "Peak")

        // Empty scatter falls back safely
        let emptyScatter = #"{"type":"scatter","data":[]}"#
        if case .success = GoatChartParser.parse(emptyScatter) {
            XCTFail("Empty scatter chart must return fallback")
        }
    }

    func testS2P1_2_ScatterPlotMathProjectsCoordinatesAndFindsNearestDatum() {
        let series = [
            GoatChartSeries(
                id: "s0",
                name: "Cluster A",
                values: [10, 90],
                points: [
                    GoatChartPoint(id: "p0", x: 0, y: 10, label: "Origin"),
                    GoatChartPoint(id: "p1", x: 100, y: 90, label: "High"),
                ],
                colorIndex: 0
            )
        ]
        let data = GoatScatterPlotMath.flattenedData(from: series)
        XCTAssertEqual(data.count, 2)
        let bounds = GoatScatterPlotMath.bounds(for: data)
        XCTAssertLessThanOrEqual(bounds.xMin, 0)
        XCTAssertGreaterThanOrEqual(bounds.xMax, 100)
        XCTAssertLessThanOrEqual(bounds.yMin, 10)
        XCTAssertGreaterThanOrEqual(bounds.yMax, 90)

        let plotRect = CGRect(x: 46, y: 10, width: 200, height: 160)
        let p0Pos = GoatScatterPlotMath.screenPosition(for: data[0].point, bounds: bounds, plotRect: plotRect)
        let p1Pos = GoatScatterPlotMath.screenPosition(for: data[1].point, bounds: bounds, plotRect: plotRect)
        XCTAssertLessThan(p0Pos.x, p1Pos.x)
        XCTAssertGreaterThan(p0Pos.y, p1Pos.y, "Higher Y must project to smaller top-origin screen Y")

        XCTAssertEqual(
            GoatScatterPlotMath.nearestDatumIndex(to: CGPoint(x: p1Pos.x + 2, y: p1Pos.y - 2), data: data, bounds: bounds, plotRect: plotRect),
            1
        )
        XCTAssertNil(
            GoatScatterPlotMath.nearestDatumIndex(to: CGPoint(x: 500, y: 500), data: data, bounds: bounds, plotRect: plotRect, maxDistance: 20)
        )

        // Small-magnitude dataset (1e-5...5e-5) must span the plot rather than getting squished by 0.0001
        let tinySeries = [
            GoatChartSeries(
                id: "tiny",
                name: "Micro",
                values: [1e-5, 5e-5],
                points: [
                    GoatChartPoint(id: "t0", x: 1e-5, y: 1e-5),
                    GoatChartPoint(id: "t1", x: 5e-5, y: 5e-5),
                ],
                colorIndex: 0
            )
        ]
        let tinyData = GoatScatterPlotMath.flattenedData(from: tinySeries)
        let tinyBounds = GoatScatterPlotMath.bounds(for: tinyData)
        let tiny0 = GoatScatterPlotMath.screenPosition(for: tinyData[0].point, bounds: tinyBounds, plotRect: plotRect)
        let tiny1 = GoatScatterPlotMath.screenPosition(for: tinyData[1].point, bounds: tinyBounds, plotRect: plotRect)
        XCTAssertGreaterThan(tiny1.x - tiny0.x, 100, "Small-magnitude scatter points must fill the plot width")
        XCTAssertGreaterThan(tiny0.y - tiny1.y, 80, "Small-magnitude scatter points must fill the plot height")

        // Values-only scatter fallback produces full VoiceOver summary
        let valuesOnlyScatter = GoatChartSpec(
            kind: .scatter,
            title: "Fallback Scatter",
            series: [GoatChartSeries(id: "v0", name: "S", values: [2, 8], points: [])]
        )
        let summary = NativeChartCardView(spec: valuesOnlyScatter).voiceOverSummary(for: valuesOnlyScatter)
        XCTAssertTrue(summary.contains("2 points"), "voiceOverSummary must include values-fallback scatter points: \(summary)")
    }

    // MARK: - S2-P1-3: Chat code blocks highlighted & selectable

    func testS2P1_3_ThreadCodeBlockViewSupportsSyntaxHighlightingAndTextSelection() throws {
        let src = try readSource("Features/Threads/Detail/ThreadCodeBlockView.swift")
        XCTAssertTrue(src.contains("SourceCodeSyntaxHighlighter"), "ThreadCodeBlockView must syntax-highlight code blocks")
        XCTAssertTrue(src.contains(".textSelection(.enabled)"), "ThreadCodeBlockView code body must be selectable")
        XCTAssertFalse(src.contains("colorScheme == .dark"), "ThreadCodeBlockView must derive dark mode from palette to match mdCodeBg")

        let routeSrc = try readSource("Features/Threads/Detail/ThreadRichFenceRoute.swift")
        XCTAssertTrue(routeSrc.contains("isFinal: isClosed"), "ThreadFencedBlockView must pass isFinal: isClosed to ThreadCodeBlockView")

        // Known language + finalized code emits syntax-colored runs distinct from plain foreground
        let swiftSample = "let count = 42 // answer"
        let highlightedLight = ThreadCodeBlockView.highlightedText(
            code: swiftSample,
            language: "swift",
            palette: .light,
            isDark: false,
            isFinal: true
        )
        XCTAssertEqual(String(highlightedLight.characters), swiftSample)
        let distinctLightColors = Set(highlightedLight.runs.compactMap { $0.foregroundColor?.description })
        XCTAssertGreaterThanOrEqual(distinctLightColors.count, 3, "Swift code must carry multiple syntax token colors")

        let highlightedDark = ThreadCodeBlockView.highlightedText(
            code: swiftSample,
            language: "swift",
            palette: .dark,
            isDark: true,
            isFinal: true
        )
        XCTAssertNotEqual(distinctLightColors, Set(highlightedDark.runs.compactMap { $0.foregroundColor?.description }))

        // Alias mapping (`objectivec`, `csharp`, `chart-json`) resolves to highlighted languages
        XCTAssertEqual(ThreadCodeBlockView.resolvedSyntaxLanguage(for: "objectivec"), .cFamily)
        XCTAssertEqual(ThreadCodeBlockView.resolvedSyntaxLanguage(for: "csharp"), .cFamily)
        XCTAssertEqual(ThreadCodeBlockView.resolvedSyntaxLanguage(for: "chart-json"), .json)

        // Unfinalized streaming or oversized blocks stay plain (no per-token foregroundColor)
        let streaming = ThreadCodeBlockView.highlightedText(
            code: swiftSample,
            language: "swift",
            palette: .light,
            isDark: false,
            isFinal: false
        )
        XCTAssertTrue(streaming.runs.allSatisfy { $0.foregroundColor == nil })

        let huge = String(repeating: "let x = 1\n", count: 2_000)
        XCTAssertGreaterThan(huge.utf8.count, ThreadCodeBlockView.maxHighlightUTF8Bytes)
        let hugeRendered = ThreadCodeBlockView.highlightedText(
            code: huge,
            language: "swift",
            palette: .light,
            isDark: false,
            isFinal: true
        )
        XCTAssertTrue(hugeRendered.runs.allSatisfy { $0.foregroundColor == nil })
    }

    // MARK: - S2-P1-4: Media viewer pan-while-zoomed & LiveHtml fullscreen onSendPrompt

    func testS2P1_4_MediaViewerSupportsPanWhileZoomedAndLiveHtmlFullscreenForwardsSendPrompt() throws {
        let viewerSrc = try readSource("Features/Threads/Detail/ThreadMediaViewer.swift")
        XCTAssertTrue(viewerSrc.contains(".scrollDisabled(zoomed)"), "ThreadMediaViewer TabView must disable paging while zoomed")
        XCTAssertTrue(viewerSrc.contains("ThreadMediaZoomState"), "ThreadZoomableImage must use pan-while-zoomed state physics")

        // Behavioral verification of ThreadMediaZoomState pan-while-zoomed & bounds clamping
        let viewport = CGSize(width: 400, height: 800)
        var zoom = ThreadMediaZoomState()
        XCTAssertFalse(zoom.isZoomed)
        // Panning at 1x stays zero
        zoom.applyPan(translation: CGSize(width: 120, height: -90), baseOffset: .zero, viewportSize: viewport)
        XCTAssertEqual(zoom.panOffset, .zero)

        // Double-tap zooms to 2.5x; pan moves within clamped half-overflow bounds:
        // maxX = 400 * (2.5 - 1) * 0.5 = 300, maxY = 800 * (2.5 - 1) * 0.5 = 600
        zoom.toggleDoubleTap()
        XCTAssertTrue(zoom.isZoomed)
        XCTAssertEqual(zoom.scale, 2.5, accuracy: 0.001)
        zoom.applyPan(translation: CGSize(width: 120, height: -90), baseOffset: .zero, viewportSize: viewport)
        XCTAssertEqual(zoom.panOffset.width, 120, accuracy: 0.001)
        XCTAssertEqual(zoom.panOffset.height, -90, accuracy: 0.001)

        // Over-panning clamps cleanly to viewport overflow bounds
        zoom.applyPan(translation: CGSize(width: 999, height: -999), baseOffset: zoom.panOffset, viewportSize: viewport)
        XCTAssertEqual(zoom.panOffset.width, 300, accuracy: 0.001)
        XCTAssertEqual(zoom.panOffset.height, -600, accuracy: 0.001)

        // Zooming back to 1x resets pan offset cleanly
        zoom.applyMagnification(0.2, baseScale: zoom.scale, viewportSize: viewport)
        XCTAssertFalse(zoom.isZoomed)
        XCTAssertEqual(zoom.scale, 1.0, accuracy: 0.001)
        XCTAssertEqual(zoom.panOffset, .zero)

        // LiveHtml fullscreen forwards onSendPrompt & onMcpAppMessage
        var receivedPrompt: String?
        var receivedMcp: McpAppBridgeMessage?
        var receivedFix: String?
        let inlineView = LiveHtmlWebView(
            fragment: "<button>Run</button>",
            title: "Interactive Card",
            onMcpAppMessage: { receivedMcp = $0 },
            onSendPrompt: { receivedPrompt = $0 },
            onRequestFix: { receivedFix = $0 }
        )
        let expanded = inlineView.makeExpandedWebView()
        XCTAssertTrue(expanded.fullscreen)
        expanded.onSendPrompt?("Follow up from fullscreen")
        expanded.onMcpAppMessage?(.sendPrompt("Prompt from MCP"))
        expanded.onRequestFix?("Fix error")
        XCTAssertEqual(receivedPrompt, "Follow up from fullscreen")
        XCTAssertEqual(receivedMcp, .sendPrompt("Prompt from MCP"))
        XCTAssertEqual(receivedFix, "Fix error")

        // Token-scoped MCP channel stack: fullscreen attach/detach must restore inline delivery
        let channel = LiveHtmlMcpChannel()
        let inlineToken = UUID()
        let expandedToken = UUID()
        var inlineDelivered: [String] = []
        var expandedDelivered: [String] = []
        channel.attach(id: inlineToken) { inlineDelivered.append($0) }
        channel.sendJSONRPC(["id": 1, "result": "inline-before"])
        XCTAssertEqual(inlineDelivered.count, 1)

        channel.attach(id: expandedToken) { expandedDelivered.append($0) }
        channel.sendJSONRPC(["id": 2, "result": "expanded-active"])
        XCTAssertEqual(expandedDelivered.count, 1)
        XCTAssertEqual(inlineDelivered.count, 1)

        channel.detach(id: expandedToken)
        channel.sendJSONRPC(["id": 3, "result": "inline-resumed"])
        XCTAssertEqual(inlineDelivered.count, 2, "Detaching fullscreen WebView must restore inline MCP channel delivery")
    }

    // MARK: - S2-P2-2: Diff copy-hunk, copy-file-diff & per-hunk collapse

    func testS2P2_2_DiffContentSupportsCopyHunkCopyFileAndPerHunkCollapse() throws {
        let diffSrc = try readSource("Features/DevTools/Diff/ThreadReviewDiffContent.swift")
        XCTAssertTrue(diffSrc.contains("collapsedHunkIDs"), "Diff content must support per-hunk collapse state")
        XCTAssertTrue(diffSrc.contains("formatHunkDiff"), "Diff content must support copying individual hunks")
        XCTAssertTrue(diffSrc.contains("formatFileDiff"), "Diff content must support copying entire file diff")

        let hunk1 = ReviewRenderableHunkRow(id: "h1", header: "@@ -1,2 +1,2 @@", context: "func alpha()")
        let hunk2 = ReviewRenderableHunkRow(id: "h2", header: "@@ -10,1 +10,2 @@", context: nil)
        let line0 = ReviewRenderableLineRow(id: "l0", change: .delete, oldLineNumber: 1, newLineNumber: nil, content: "let old = 1")
        let line1 = ReviewRenderableLineRow(id: "l1", change: .add, oldLineNumber: nil, newLineNumber: 1, content: "let next = 2")
        let line2 = ReviewRenderableLineRow(id: "l2", change: .context, oldLineNumber: 10, newLineNumber: 10, content: "return next")
        let line3 = ReviewRenderableLineRow(id: "l3", change: .add, oldLineNumber: nil, newLineNumber: 11, content: "// done")

        let file = ReviewRenderableFile(
            id: "f1",
            path: "Sources/New.swift",
            previousPath: "Sources/Old.swift",
            additions: 2,
            deletions: 1,
            rows: [.hunk(hunk1), .line(line0), .line(line1), .hunk(hunk2), .line(line2), .line(line3)]
        )

        let groups = ThreadReviewDiffSectionHelper.hunkGroups(for: file)
        XCTAssertEqual(groups.count, 2)
        XCTAssertEqual(groups[0].id, "h1")
        XCTAssertEqual(groups[0].lines.map(\.lineIndex), [0, 1])
        XCTAssertEqual(groups[1].id, "h2")
        XCTAssertEqual(groups[1].lines.map(\.lineIndex), [2, 3], "Global line indices must remain intact across hunks")

        let hunkText = ThreadReviewDiffSectionHelper.formatHunkDiff(hunk1, lines: [line0, line1])
        XCTAssertEqual(
            hunkText,
            "@@ -1,2 +1,2 @@ func alpha()\n-let old = 1\n+let next = 2"
        )

        let fileText = ThreadReviewDiffSectionHelper.formatFileDiff(file)
        XCTAssertTrue(fileText.hasPrefix("--- a/Sources/Old.swift\n+++ b/Sources/New.swift\n"))
        XCTAssertTrue(fileText.contains("@@ -1,2 +1,2 @@ func alpha()\n-let old = 1\n+let next = 2"))
        XCTAssertTrue(fileText.contains("@@ -10,1 +10,2 @@\n return next\n+// done"))
    }

    // MARK: - S2-P2-5: Thread Detail Find-in-Thread onLoadOlder pagination wired

    func testS2P2_5_ThreadDetailFindBarWiresOlderHistoryAndLoadOlder() throws {
        let detailSrc = try readSource("Features/Threads/Detail/ThreadDetailView.swift")
        guard let findBarRange = detailSrc.range(of: "private var findBar: some View") else {
            return XCTFail("Expected findBar in ThreadDetailView.swift")
        }
        let findBarTail = String(detailSrc[findBarRange.lowerBound...].prefix(1400))
        XCTAssertTrue(findBarTail.contains("olderHistory:"), "ThreadDetailView findBar must pass olderHistory to ConversationFindBarView")
        XCTAssertTrue(findBarTail.contains("onLoadOlder:"), "ThreadDetailView findBar must wire onLoadOlder to viewModel.loadOlderHistory()")
        XCTAssertTrue(findBarTail.contains("loadOlderHistory"), "ThreadDetailView findBar onLoadOlder must invoke loadOlderHistory()")

        // End-to-end find pagination flow: initially absent -> load older prepends match -> auto-reveals once
        let vm = ConversationFindViewModel(
            entries: [ConversationFindEntry(id: "m-new", text: "recent message")],
            initialQuery: "needle"
        )
        XCTAssertTrue(vm.matches.isEmpty)
        XCTAssertNil(vm.consumeAutoRevealIfNeeded())

        vm.updateEntries([
            ConversationFindEntry(id: "m-old", text: "found needle in older history"),
            ConversationFindEntry(id: "m-new", text: "recent message"),
        ])
        XCTAssertEqual(vm.matches.count, 1)
        XCTAssertEqual(vm.consumeAutoRevealIfNeeded()?.entryId, "m-old")
        XCTAssertNil(vm.consumeAutoRevealIfNeeded(), "Auto-reveal must fire only once per settled query")
    }

    // MARK: - S2-P1-14: Media, Find, HistorySearch & CodeBlock KO localization parity

    func testS2P1_14_KoreanLocalizationParityForMediaFindAndCodeBlock() throws {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        let prev = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(prev) }
        GoatL10n.setActiveLocale(ko)

        // Source wiring checks
        let findBarSrc = try readSource("Features/Threads/Find/ConversationFindBarView.swift")
        let historySrc = try readSource("Features/Threads/Find/HistorySearchSheetView.swift")
        let codeBlockSrc = try readSource("Features/Threads/Detail/ThreadCodeBlockView.swift")
        let mediaScreenSrc = try readSource("Features/Media/Studio/MediaStudioScreen.swift")
        XCTAssertTrue(findBarSrc.contains("FindL10n"))
        XCTAssertTrue(historySrc.contains("FindL10n"))
        XCTAssertTrue(codeBlockSrc.contains("GoatL10n"))
        XCTAssertTrue(mediaScreenSrc.contains("MediaL10n"))

        // Find & HistorySearch EN/KO
        let vm = ConversationFindViewModel(entries: [ConversationFindEntry(id: "m1", text: "hello")], initialQuery: "absent")
        XCTAssertEqual(vm.statusMessage(hasOlderHistory: true, locale: ko), "불러온 메시지에 결과 없음")
        XCTAssertEqual(vm.statusMessage(hasOlderHistory: false, locale: ko), "결과 없음")
        XCTAssertEqual(vm.statusMessage(hasOlderHistory: true, locale: en), "No results in loaded messages")
        XCTAssertEqual(FindL10n.findInThread(locale: ko), "스레드에서 찾기")
        XCTAssertEqual(FindL10n.loadOlder(locale: ko), "이전 메시지 불러오기")
        XCTAssertEqual(FindL10n.searchHistory(locale: ko), "기록 검색")
        XCTAssertEqual(HistorySearchScope.thread.label(thisLabel: "This thread", locale: ko), "이 스레드")
        XCTAssertEqual(HistorySearchScope.subtree.label(thisLabel: "This thread", locale: ko), "하위 트리")
        XCTAssertEqual(HistorySearchScope.all.label(thisLabel: "This thread", locale: ko), "모든 채팅")
        XCTAssertEqual(HistorySearchHitSource.user.displayLabel(locale: ko), "나")
        XCTAssertEqual(HistorySearchHitSource.assistant.displayLabel(locale: ko), "어시스턴트")
        XCTAssertEqual(HistorySearchHitSource.title.displayLabel(locale: ko), "제목")

        // CodeBlock EN/KO
        XCTAssertEqual(ThreadCodeBlockView.wrapLinesLabel(isWrapped: false, locale: ko), "줄 바꿈")
        XCTAssertEqual(ThreadCodeBlockView.wrapLinesLabel(isWrapped: true, locale: ko), "줄 바꿈 끄기")
        XCTAssertEqual(ThreadCodeBlockView.copyCodeLabel(locale: ko), "코드 복사")
        XCTAssertEqual(ThreadCodeBlockView.copyActionLabel(locale: ko), "복사")
        XCTAssertEqual(ThreadCodeBlockView.copyAsMarkdownLabel(locale: ko), "마크다운으로 복사")
        XCTAssertEqual(ThreadCodeBlockView.copyAsMarkdownLabel(locale: en), "Copy as Markdown")

        // Media Studio, Lightbox & ThreadMediaViewer EN/KO
        XCTAssertEqual(MediaL10n.title(locale: ko), "미디어")
        XCTAssertEqual(MediaL10n.connectHostTitle(locale: ko), "호스트 연결")
        XCTAssertEqual(MediaL10n.filterLabel(.images, locale: ko), "이미지")
        XCTAssertEqual(MediaL10n.filterLabel(.videos, locale: ko), "동영상")
        XCTAssertEqual(MediaL10n.filterLabel(.saved, locale: ko), "저장됨")
        XCTAssertEqual(MediaL10n.modeLabel(.edit, locale: ko), "편집")
        XCTAssertEqual(MediaL10n.optionTitle(.resolution, locale: ko), "해상도")
        XCTAssertEqual(MediaL10n.ratioDescriptor("16:9", locale: ko), "와이드")
        XCTAssertEqual(MediaStudioBuildIssue.needsSource.capsuleHint(locale: ko), "이미지 선택")
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("HTTP 429 rate_limit", fallback: "생성 실패", locale: ko),
            "요청이 너무 많습니다. 잠시 후 다시 시도하세요."
        )
        XCTAssertEqual(ThreadMediaLoader.unavailableLabel(retrying: false, locale: ko), "이미지를 사용할 수 없어요 · 탭하여 다시 시도")
        XCTAssertEqual(ThreadMediaLoader.unavailableLabel(retrying: true, locale: ko), "이미지 다시 불러오는 중…")
    }
}
