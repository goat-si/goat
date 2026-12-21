import Foundation
import JavaScriptCore
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

final class Wave10ERichRenderersTests: XCTestCase {
    // MARK: - 1. RichBlockDetector Tests

    func testDetectsAllRichFenceKindsAndSegmentsMarkdown() {
        let markdown = """
        Here is a summary of latency and architecture.

        ```chart-json title="Latency by Region"
        {"type":"bar","labels":["US","EU","AP"],"values":[42,58,71],"unit":"ms"}
        ```

        Next, an interactive widget:

        ```live-html mode=wide title="Build Matrix"
        <div class="card"><strong>Passing</strong></div>
        ```

        Plain HTML and SVG:

        ```html
        <p>Hello world</p>
        ```

        ```svg
        <svg viewBox="0 0 40 40"><circle cx="20" cy="20" r="16"/></svg>
        ```

        And a flowchart:

        ```mermaid
        flowchart LR
            A[Client] --> B[Host]
        ```

        Regular code stays markdown:

        ```swift
        let x = 1
        ```
        """

        let blocks = RichBlockDetector.detectBlocks(in: markdown)
        XCTAssertEqual(blocks.map(\.kind), [.chartJson, .liveHtml, .html, .svg, .mermaid])
        XCTAssertEqual(blocks[0].meta.title, "Latency by Region")
        XCTAssertEqual(blocks[0].meta.displayMode, .inline)
        XCTAssertEqual(blocks[1].meta.title, "Build Matrix")
        XCTAssertEqual(blocks[1].meta.displayMode, .wide)
        XCTAssertTrue(blocks.allSatisfy(\.isClosed))

        let segments = RichBlockDetector.extractSegments(from: markdown)
        let richSegments = segments.compactMap { segment -> RichDetectedBlock? in
            if case .richBlock(let block) = segment { return block }
            return nil
        }
        XCTAssertEqual(richSegments.count, 5)
        let markdownText = segments.compactMap { segment -> String? in
            if case .markdown(_, let text) = segment { return text }
            return nil
        }.joined(separator: "\n")
        XCTAssertTrue(markdownText.contains("let x = 1"), "Regular non-rich code fences must remain markdown")
    }

    func testDetectsUnclosedStreamingRichFenceGracefully() {
        let streaming = """
        Streaming chart:
        ```chart-json
        {"kind":"line","labels":["Jan","Feb"],"values":[10,20
        """

        let blocks = RichBlockDetector.detectBlocks(in: streaming)
        XCTAssertEqual(blocks.count, 1)
        XCTAssertEqual(blocks[0].kind, .chartJson)
        XCTAssertFalse(blocks[0].isClosed)
    }

    // MARK: - 2. chart-json Parser Tests (All Kinds + Malformed Fallback)

    func testParsesAllChartKindsAndSchemas() {
        let barJSON = """
        {
          "title": "Monthly Revenue",
          "subtitle": "FY2026",
          "kind": "bar",
          "unit": "$",
          "xKey": "month",
          "yKey": "revenue",
          "data": [
            {"month": "Jan", "revenue": 12400},
            {"month": "Feb", "revenue": 15800},
            {"month": "Mar", "revenue": 19200}
          ]
        }
        """
        guard case .success(let barSpec, let barRepaired) = GoatChartParser.parse(barJSON) else {
            return XCTFail("Expected bar chart spec to parse")
        }
        XCTAssertFalse(barRepaired)
        XCTAssertEqual(barSpec.kind, .bar)
        XCTAssertEqual(barSpec.title, "Monthly Revenue")
        XCTAssertEqual(barSpec.subtitle, "FY2026")
        XCTAssertEqual(barSpec.unit, "$")
        XCTAssertEqual(barSpec.labels, ["Jan", "Feb", "Mar"])
        XCTAssertEqual(barSpec.series.count, 1)
        XCTAssertEqual(barSpec.series[0].values, [12400, 15800, 19200])

        let hbarJSON = """
        {"type": "bar", "orientation": "horizontal", "labels": ["iOS", "macOS"], "values": [84, 92], "unit": "%"}
        """
        guard case .success(let hbarSpec, _) = GoatChartParser.parse(hbarJSON) else {
            return XCTFail("Expected horizontal bar spec to parse")
        }
        XCTAssertEqual(hbarSpec.kind, .horizontalBar)

        let lineJSON = """
        {
          "type": "line",
          "title": "Token Throughput",
          "labels": ["T1", "T2", "T3", "T4"],
          "series": [
            {"name": "Input", "values": [120, 180, 165, 210], "color": "#2563EB"},
            {"name": "Output", "values": [80, 110, 95, 140], "color": "javascript:alert(1)"}
          ]
        }
        """
        guard case .success(let lineSpec, _) = GoatChartParser.parse(lineJSON) else {
            return XCTFail("Expected line spec to parse")
        }
        XCTAssertEqual(lineSpec.kind, .line)
        XCTAssertEqual(lineSpec.series.count, 2)
        XCTAssertEqual(lineSpec.series[0].hexColor, "#2563EB")
        XCTAssertNil(lineSpec.series[1].hexColor, "Unsafe non-hex color must be rejected")
        XCTAssertTrue(lineSpec.showLegend)

        let areaJSON = """
        {"type": "area", "labels": ["Mon", "Tue", "Wed"], "series": [{"name": "Active", "points": [12, 19, 25]}]}
        """
        guard case .success(let areaSpec, _) = GoatChartParser.parse(areaJSON) else {
            return XCTFail("Expected area spec to parse")
        }
        XCTAssertEqual(areaSpec.kind, .area)
        XCTAssertEqual(areaSpec.series[0].values, [12, 19, 25])

        let stackedJSON = """
        {
          "kind": "stacked",
          "labels": ["Q1", "Q2"],
          "series": [
            {"name": "Web", "values": [40, 50]},
            {"name": "Mobile", "values": [30, 45]}
          ]
        }
        """
        guard case .success(let stackedSpec, _) = GoatChartParser.parse(stackedJSON) else {
            return XCTFail("Expected stacked spec to parse")
        }
        XCTAssertEqual(stackedSpec.kind, .stackedBar)

        let donutJSON = """
        {
          "type": "donut",
          "title": "Model Mix",
          "slices": [
            {"label": "Opus", "value": 48},
            {"label": "Terra", "value": 34},
            {"label": "Neon", "value": 18}
          ],
          "unit": "%"
        }
        """
        guard case .success(let donutSpec, _) = GoatChartParser.parse(donutJSON) else {
            return XCTFail("Expected donut spec to parse")
        }
        XCTAssertEqual(donutSpec.kind, .donut)
        XCTAssertEqual(donutSpec.labels, ["Opus", "Terra", "Neon"])
        XCTAssertEqual(donutSpec.series[0].values, [48, 34, 18])

        let pieJSON = """
        {"type": "pie", "labels": ["Pass", "Skip"], "values": [95, 5]}
        """
        guard case .success(let pieSpec, _) = GoatChartParser.parse(pieJSON) else {
            return XCTFail("Expected pie spec to parse")
        }
        XCTAssertEqual(pieSpec.kind, .pie)

        let kpiJSON = """
        {
          "kind": "kpi",
          "title": "Cluster Health",
          "items": [
            {"label": "Active Lanes", "value": 14, "delta": "+3", "trend": "up"},
            {"label": "P95 Latency", "value": 42, "unit": "ms", "delta": "-8%", "trend": "up"},
            {"label": "Error Rate", "value": 0.12, "unit": "%", "delta": "+0.02%", "trend": "down"}
          ]
        }
        """
        guard case .success(let kpiSpec, _) = GoatChartParser.parse(kpiJSON) else {
            return XCTFail("Expected KPI spec to parse")
        }
        XCTAssertEqual(kpiSpec.kind, .kpi)
        XCTAssertEqual(kpiSpec.kpiItems.count, 3)
        XCTAssertEqual(kpiSpec.kpiItems[0].label, "Active Lanes")
        XCTAssertEqual(kpiSpec.kpiItems[1].formattedValue, "42 ms")

        let tableJSON = """
        {
          "kind": "table",
          "title": "Top Endpoints",
          "data": [
            {"endpoint": "/v1/threads", "p95": 38, "rps": 412},
            {"endpoint": "/v1/turns", "p95": 64, "rps": 289}
          ]
        }
        """
        guard case .success(let tableSpec, _) = GoatChartParser.parse(tableJSON) else {
            return XCTFail("Expected table spec to parse")
        }
        XCTAssertEqual(tableSpec.kind, .table)
        XCTAssertEqual(tableSpec.tableRows.count, 2)
        XCTAssertEqual(tableSpec.tableColumns.count, 3)

        // C-Gate P1 regressions: numeric 0 and 1 preserved (not rejected as Bool), camelCase kinds, numeric `data` array
        let zeroOneJSON = """
        {"kind": "groupedBar", "labels": ["Zero", "One", "Two", "Flag"], "data": [0, 1, 2, true]}
        """
        guard case .success(let zeroOneSpec, _) = GoatChartParser.parse(zeroOneJSON) else {
            return XCTFail("Expected groupedBar with numeric 0/1 and numeric data array to parse")
        }
        XCTAssertEqual(zeroOneSpec.kind, .groupedBar)
        XCTAssertEqual(zeroOneSpec.series[0].values, [0.0, 1.0, 2.0, nil])

        let camelStackedJSON = """
        {"kind": "stackedBar", "labels": ["Q1"], "series": [{"name": "Gain", "values": [10]}, {"name": "Loss", "values": [-4]}]}
        """
        guard case .success(let camelStackedSpec, _) = GoatChartParser.parse(camelStackedJSON) else {
            return XCTFail("Expected camelCase stackedBar with negative values to parse")
        }
        XCTAssertEqual(camelStackedSpec.kind, .stackedBar)
        XCTAssertEqual(camelStackedSpec.series[1].values, [-4.0])
    }

    func testNiceTicksAndParserNeverCrashOnExtremeFiniteBounds() {
        // P0 regression: hi - lo overflows to Infinity; niceTicks must stay finite and never trap Int(NaN).
        let extremeTicks = GoatChartScaleMath.niceTicks(minValue: -1e308, maxValue: 1e308, targetCount: 4)
        XCTAssertFalse(extremeTicks.isEmpty)
        XCTAssertTrue(extremeTicks.allSatisfy(\.isFinite))

        let hugeJSON = #"{"kind":"bar","labels":["Min","Max"],"values":[-1e308,1e308]}"#
        if case .success = GoatChartParser.parse(hugeJSON) {
            XCTFail("Out-of-range chart values that overflow span must return fallback")
        }
    }

    func testChartParserHandlesMalformedJSONAndStreamingRepairSafely() {
        // Malformed final JSON returns safe fallback, never crashes.
        let malformedCases = [
            "",
            "not json at all",
            "{broken: true",
            "[]",
            #"{"type":"unknown","values":[1,2]}"#,
            #"{"type":"bar","values":[]}"#,
            #"{"type":"pie","labels":["A"],"values":[0,-5]}"#,
            String(repeating: " ", count: 70_000),
        ]
        for raw in malformedCases {
            let result = GoatChartParser.parse(raw, streaming: false)
            if case .success = result {
                XCTFail("Malformed input should produce fallback: \(raw.prefix(40))")
            }
        }

        // Streaming partial JSON repairs cleanly.
        let partial = #"{"type":"bar","title":"Streaming","labels":["A","B"],"values":[10,25"#
        guard case .success(let repairedSpec, let wasRepaired) = GoatChartParser.parse(partial, streaming: true) else {
            return XCTFail("Expected streaming partial chart-json to repair cleanly")
        }
        XCTAssertTrue(wasRepaired)
        XCTAssertEqual(repairedSpec.labels, ["A", "B"])
        XCTAssertEqual(repairedSpec.series[0].values, [10, 25])
    }

    func testChartValueFormattingUsesCompactAndUnitRules() {
        XCTAssertEqual(GoatChartValueFormatter.format(12400, unit: "$"), "$12.4K")
        XCTAssertEqual(GoatChartValueFormatter.format(-500, unit: "$"), "-$500")
        XCTAssertEqual(GoatChartValueFormatter.format(94.5, unit: "%"), "94.5%")
        XCTAssertEqual(GoatChartValueFormatter.format(42, unit: "ms"), "42 ms")
        XCTAssertEqual(GoatChartValueFormatter.format(1_500_000), "1.5M")
        XCTAssertEqual(GoatChartValueFormatter.format(.nan), "—")
    }

    // MARK: - 3. LiveHtmlDocumentBuilder Security, CSP, Theme & Navigation Tests

    func testLiveHtmlDocumentInjectsStrictCSPAndLightDarkThemeTokens() throws {
        let lightDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: "<div class=\"card\">Hello</div>",
            mode: .liveHtml,
            palette: .light,
            colorScheme: .light,
            bridgeSecret: "0123456789abcdef0123456789abcdef"
        )

        XCTAssertTrue(lightDoc.contains("Content-Security-Policy"))
        XCTAssertTrue(lightDoc.contains("default-src 'none'"))
        XCTAssertTrue(lightDoc.contains("style-src 'unsafe-inline'"))
        XCTAssertTrue(lightDoc.contains("script-src 'unsafe-inline'"))
        XCTAssertTrue(lightDoc.contains("img-src data: blob:"))
        XCTAssertTrue(lightDoc.contains("font-src data:"))
        XCTAssertTrue(lightDoc.contains("connect-src 'none'"))
        XCTAssertTrue(lightDoc.contains("frame-src 'none'"))

        // Exact RN htmlRenderTheme + mobile theme CSS variables synced to Light palette
        XCTAssertTrue(lightDoc.contains("--color-screen:#F1F2F4"))
        XCTAssertTrue(lightDoc.contains("--color-card:#FDFDFE"))
        XCTAssertTrue(lightDoc.contains("--color-foreground:#15171B"))
        XCTAssertTrue(lightDoc.contains("--color-foreground-muted:#363E49"))
        XCTAssertTrue(lightDoc.contains("--color-border:#DCDFE5"))
        XCTAssertTrue(lightDoc.contains("--color-focus:#115EA6"))
        XCTAssertTrue(lightDoc.contains("color-scheme:light"))

        let darkDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: "<div class=\"card\">Dark</div>",
            mode: .liveHtml,
            palette: .dark,
            colorScheme: .dark,
            bridgeSecret: "fedcba9876543210fedcba9876543210"
        )
        XCTAssertTrue(darkDoc.contains("--color-screen:#0B0B0D"))
        XCTAssertTrue(darkDoc.contains("--color-card:#24262C"))
        XCTAssertTrue(darkDoc.contains("--color-foreground:#F1F2F5"))
        XCTAssertTrue(darkDoc.contains("--color-foreground-muted:#BCC2CF"))
        XCTAssertTrue(darkDoc.contains("--color-border:#2D3038"))
        XCTAssertTrue(darkDoc.contains("--color-focus:#339CFF"))
        XCTAssertTrue(darkDoc.contains("color-scheme:dark"))

        // Page HTML must NOT leak the per-instance bridgeSecret into the `.page` world DOM;
        // the authenticated `goatHeight` bridge executes exclusively in `.defaultClient` isolated content world.
        let secret = "fedcba9876543210fedcba9876543210"
        XCTAssertFalse(darkDoc.contains(secret), "bridgeSecret must not be exposed in page-world HTML")
        let isolatedBridge = LiveHtmlDocumentBuilder.buildIsolatedBridgeScript(bridgeSecret: secret, enableMcpRelay: true)
        XCTAssertTrue(isolatedBridge.contains("goatHeight"))
        XCTAssertTrue(isolatedBridge.contains("goatMcpBridge"))

        // Static SVG policy enforces script-src 'none' and emits zero <script> tags
        let svgDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: #"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8"/></svg>"#,
            mode: .svg,
            palette: .dark,
            colorScheme: .dark,
            bridgeSecret: secret
        )
        XCTAssertTrue(svgDoc.contains("script-src 'none'"))
        XCTAssertFalse(svgDoc.lowercased().contains("<script"))

        // Theme update & fragment patch & bridge scripts MUST parse with zero JS syntax errors in JavaScriptCore
        let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(palette: .dark, colorScheme: .dark)
        XCTAssertTrue(themeScript.contains(#"\"Pretendard Variable\""#))
        XCTAssertTrue(themeScript.contains("ui/notifications/host-context-changed"))

        // Non-final streaming document strips author <script> tags so scripts never run before finalization
        let nonFinalDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: #"<input value="init"><script>window.runCount=(window.runCount||0)+1;</script>"#,
            mode: .liveHtml,
            palette: .dark,
            colorScheme: .dark,
            bridgeSecret: secret,
            isFinal: false
        )
        XCTAssertFalse(nonFinalDoc.contains("window.runCount"), "Non-final document must strip author scripts")

        let patchScriptNonFinal = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
            fragment: #"<input value="init"><script>window.runCount=(window.runCount||0)+1;</script>"#,
            mode: .liveHtml,
            isFinal: false
        )
        let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
            fragment: "<p>Updated</p></script><script>alert(1)</script>",
            mode: .liveHtml,
            isFinal: true
        )
        XCTAssertFalse(patchScript.contains("</script>"))
        XCTAssertTrue(patchScript.contains("goat-viz-root"))
        XCTAssertTrue(patchScript.contains("syncNode"), "Patch must reconcile DOM in place to preserve live input state")
        XCTAssertFalse(patchScript.contains("replaceChildren"), "Patch must not nuke existing DOM via replaceChildren")

        let jsContext = try XCTUnwrap(JSContext())
        for (label, script) in [
            ("themeUpdate", themeScript),
            ("fragmentPatchNonFinal", patchScriptNonFinal),
            ("fragmentPatch", patchScript),
            ("egressLockdown", LiveHtmlDocumentBuilder.pageWorldEgressLockdownScript),
            ("isolatedBridge", isolatedBridge),
        ] {
            jsContext.exception = nil
            // Compile without executing DOM side effects using `new Function(src)`.
            let escapedForFn = LiveHtmlSecurityPolicy.serializeJSONLiteral(script)
            _ = jsContext.evaluateScript("(function(){ return new Function(\(escapedForFn)); })()")
            XCTAssertNil(jsContext.exception, "JS syntax error in \(label): \(String(describing: jsContext.exception))")
        }
    }

    func testLiveHtmlSanitizesDangerousTagsSVGScriptsAndEscapesScriptBreakouts() {
        let hostileHtml = """
        <base href="https://evil.example/">
        <meta http-equiv="refresh" content="0;url=https://evil.example">
        <iframe src="https://evil.example/frame"></iframe>
        <object data="https://evil.example/obj"></object>
        <embed src="https://evil.example/emb">
        <p>Safe text</p>
        """
        let sanitizedHtml = LiveHtmlSecurityPolicy.sanitizeFragment(hostileHtml, mode: .liveHtml)
        XCTAssertFalse(sanitizedHtml.lowercased().contains("<base"))
        XCTAssertFalse(sanitizedHtml.lowercased().contains("http-equiv"))
        XCTAssertFalse(sanitizedHtml.lowercased().contains("<iframe"))
        XCTAssertFalse(sanitizedHtml.lowercased().contains("<object"))
        XCTAssertFalse(sanitizedHtml.lowercased().contains("<embed"))
        XCTAssertTrue(sanitizedHtml.contains("Safe text"))

        let hostileSVG = """
        <svg viewBox="0 0 100 100" onload="alert(1)"><script>fetch('https://evil.example')</script><a href="javascript:alert(2)"><rect width="100" height="100"/></a></svg>
        """
        let sanitizedSVG = LiveHtmlSecurityPolicy.sanitizeFragment(hostileSVG, mode: .svg)
        XCTAssertFalse(sanitizedSVG.lowercased().contains("<script"))
        XCTAssertFalse(sanitizedSVG.lowercased().contains("onload="))
        XCTAssertFalse(sanitizedSVG.lowercased().contains("javascript:"))
        XCTAssertTrue(sanitizedSVG.contains("<rect"))

        // Script breakout escaping
        let escaped = LiveHtmlSecurityPolicy.escapeForInlineScript("</script><script>alert(1)</script>\u{2028}\u{2029}")
        XCTAssertFalse(escaped.contains("</script>"))
        XCTAssertFalse(escaped.contains("<"))
        XCTAssertFalse(escaped.contains(">"))
        XCTAssertTrue(escaped.contains("\\u003c"))
        XCTAssertTrue(escaped.contains("\\u2028"))
        XCTAssertTrue(escaped.contains("\\u2029"))
    }

    func testLiveHtmlNavigationPolicyBlocksArbitraryAndAllowsSafeExternalLinks() {
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: URL(string: "about:blank"),
                isMainFrame: true,
                isUserLinkActivated: false,
                mode: .liveHtml
            ),
            .allow
        )

        // Non-user-activated external navigation is blocked inside sandbox
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: URL(string: "https://example.com/exfil?q=secret"),
                isMainFrame: true,
                isUserLinkActivated: false,
                mode: .liveHtml
            ),
            .block
        )

        // User-tapped https:// link delegates to external callback
        let safeURL = URL(string: "https://docs.trygoat.ai/guide")!
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: safeURL,
                isMainFrame: true,
                isUserLinkActivated: true,
                mode: .liveHtml
            ),
            .openExternal(safeURL)
        )

        // Dangerous schemes are always blocked even on user tap
        for blocked in [
            "http://insecure.example.com",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "https://user:pass@evil.example.com/",
            "ws://evil.example.com/socket",
        ] {
            XCTAssertEqual(
                LiveHtmlSecurityPolicy.navigationDecision(
                    for: URL(string: blocked),
                    isMainFrame: true,
                    isUserLinkActivated: true,
                    mode: .liveHtml
                ),
                .block,
                "Expected URL to be blocked: \(blocked)"
            )
        }

        // McpApp subframe allowlist honors declared https frame domains only
        let mcpSubframe = URL(string: "https://embed.linear.app/widget")!
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: mcpSubframe,
                isMainFrame: false,
                isUserLinkActivated: false,
                mode: .mcpApp,
                allowedFrameDomains: ["https://*.linear.app"]
            ),
            .allow
        )
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: URL(string: "https://evil.example.com/widget"),
                isMainFrame: false,
                isUserLinkActivated: false,
                mode: .mcpApp,
                allowedFrameDomains: ["https://*.linear.app"]
            ),
            .block
        )

        // Asset-backed html.render URI exact match (ignoring fragment) is allowed; cross-path blocked
        let assetURI = URL(string: "http://127.0.0.1:8787/assets/render-123.html")!
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: URL(string: "http://127.0.0.1:8787/assets/render-123.html#section"),
                isMainFrame: true,
                isUserLinkActivated: false,
                mode: .htmlRender,
                sourceURL: assetURI
            ),
            .allow
        )
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.navigationDecision(
                for: URL(string: "http://127.0.0.1:8787/assets/other.html"),
                isMainFrame: true,
                isUserLinkActivated: false,
                mode: .htmlRender,
                sourceURL: assetURI
            ),
            .block
        )

        // MCP App JSON-RPC message parser preserves distinct string vs numeric IDs and initialize IDs
        let initMsg = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "id": NSNumber(value: 1),
            "method": "ui/initialize",
            "params": ["protocolVersion": "2026-01-01"],
        ])
        XCTAssertEqual(initMsg, .initialized(id: .number(1), protocolVersion: "2026-01-01"))

        let strToolCall = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "id": "1",
            "method": "tools/call",
            "params": ["name": "list_issues", "arguments": ["state": "open"]],
        ])
        let numToolCall = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "id": NSNumber(value: 1),
            "method": "tools/call",
            "params": ["name": "list_issues", "arguments": ["state": "open"]],
        ])
        XCTAssertEqual(strToolCall, .toolCall(id: .string("1"), name: "list_issues", argumentsJSON: #"{"state":"open"}"#))
        XCTAssertEqual(numToolCall, .toolCall(id: .number(1), name: "list_issues", argumentsJSON: #"{"state":"open"}"#))
        XCTAssertNotEqual(strToolCall, numToolCall, "Numeric ID 1 and string ID \"1\" must remain distinct")
        XCTAssertEqual(
            LiveHtmlSecurityPolicy.parseMcpAppMessage([
                "jsonrpc": "2.0",
                "method": "ui/notifications/size-changed",
                "params": ["height": 340],
            ]),
            .sizeChanged(height: 340)
        )
    }

    func testHeightClampingAndPoolCoordinatorRespectLimitsAndLRU() async {
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(-10), 64)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(0), 64)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(.nan), 64)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(.infinity), 64)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(30), 64)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(280.4), 281)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(1400), 640)
        XCTAssertEqual(LiveHtmlSecurityPolicy.clampContentHeight(900, minHeight: 80, maxHeight: 1000), 900)

        // Pool coordinator integrates with GoatWebViewLRUPolicy (2 / 1 / 0)
        let pool = await MainActor.run { LiveHtmlWebViewPoolCoordinator() }
        await MainActor.run {
            XCTAssertTrue(pool.acquire(slotID: "slot-1"))
            XCTAssertTrue(pool.acquire(slotID: "slot-2"))
            XCTAssertTrue(pool.acquire(slotID: "slot-3"))
            XCTAssertFalse(pool.isActive(slotID: "slot-1"), "LRU cap 2 must evict slot-1")
            XCTAssertTrue(pool.isActive(slotID: "slot-2"))
            XCTAssertTrue(pool.isActive(slotID: "slot-3"))

            pool.recordHeight(312, for: "slot-2")
            XCTAssertEqual(pool.cachedHeight(for: "slot-2"), 312)

            pool.transition(to: .memoryWarning)
            XCTAssertFalse(pool.isActive(slotID: "slot-2"))
            XCTAssertTrue(pool.isActive(slotID: "slot-3"))

            pool.transition(to: .background)
            XCTAssertFalse(pool.isActive(slotID: "slot-3"))
        }
    }

    // MARK: - 4. Mermaid Diagram Parser, Theme & Fallback Tests

    func testMermaidParserDetectsAllSupportedDiagramTypesAndGracefullyFallsBack() {
        let flowchart = MermaidParser.parse("""
        %% comment line
        flowchart LR
            A[Mobile Client] -->|Pen TLS| B(GOAT Host)
            B --> C{Store}
        """)
        XCTAssertEqual(flowchart.diagramType, .flowchart)
        XCTAssertEqual(flowchart.nodes.count, 3)
        XCTAssertEqual(flowchart.edges.count, 2)
        XCTAssertEqual(flowchart.edges[0].label, "Pen TLS")

        let sequence = MermaidParser.parse("""
        sequenceDiagram
            iOS->>Host: sendTurn
            Host-->>iOS: deltaStream
        """)
        XCTAssertEqual(sequence.diagramType, .sequence)
        XCTAssertEqual(sequence.participants, ["iOS", "Host"])
        XCTAssertEqual(sequence.sequenceMessages.count, 2)

        let state = MermaidParser.parse("""
        stateDiagram-v2
            [*] --> Idle
            Idle --> Streaming : start
            Streaming --> [*]
        """)
        XCTAssertEqual(state.diagramType, .state)
        XCTAssertGreaterThanOrEqual(state.edges.count, 2)

        let classDiag = MermaidParser.parse("""
        classDiagram
            ChartCard <|-- BarChart
            ChartCard : +render()
        """)
        XCTAssertEqual(classDiag.diagramType, .classDiagram)
        XCTAssertGreaterThanOrEqual(classDiag.edges.count, 1)

        let erDiag = MermaidParser.parse("""
        erDiagram
            THREAD ||--o{ TURN : contains
        """)
        XCTAssertEqual(erDiag.diagramType, .erDiagram)
        XCTAssertEqual(erDiag.edges.count, 1)

        let xy = MermaidParser.parse("""
        xychart-beta
            title "Build Duration"
            x-axis [Mon, Tue, Wed]
            bar [14, 11, 9]
            line [12, 10, 8]
        """)
        XCTAssertEqual(xy.diagramType, .xyChart)
        XCTAssertEqual(xy.xyLabels, ["Mon", "Tue", "Wed"])
        XCTAssertEqual(xy.xySeries.count, 2)
        XCTAssertEqual(xy.xySeries[0].kind, .bar)
        XCTAssertEqual(xy.xySeries[0].values, [14, 11, 9])
        XCTAssertEqual(xy.xySeries[1].kind, .line)
        XCTAssertEqual(xy.xySeries[1].values, [12, 10, 8])

        // Chained arrows must preserve every hop (A -> B -> C) without collapsing
        let chained = MermaidParser.parse("""
        flowchart TD
            A[Start] --> B[Validate] -->|ok| C[Commit]
        """)
        XCTAssertEqual(chained.direction, .topDown)
        XCTAssertEqual(chained.nodes.count, 3)
        XCTAssertEqual(chained.edges.count, 2)
        XCTAssertEqual(chained.edges[0].fromID, "A")
        XCTAssertEqual(chained.edges[0].toID, "B")
        XCTAssertEqual(chained.edges[1].fromID, "B")
        XCTAssertEqual(chained.edges[1].toID, "C")
        XCTAssertEqual(chained.edges[1].label, "ok")

        // Quoted arrow inside label & semicolon-separated statements must parse accurately
        let quotedAndSemicolon = MermaidParser.parse("""
        flowchart LR
            A["foo --> bar"] --> B["baz"]; B --> C["done"]
        """)
        XCTAssertFalse(quotedAndSemicolon.isFallback)
        XCTAssertEqual(quotedAndSemicolon.nodes.count, 3)
        XCTAssertEqual(quotedAndSemicolon.nodes[0].label, "foo --> bar")
        XCTAssertEqual(quotedAndSemicolon.edges.count, 2)
        XCTAssertEqual(quotedAndSemicolon.edges[0].fromID, "A")
        XCTAssertEqual(quotedAndSemicolon.edges[0].toID, "B")
        XCTAssertEqual(quotedAndSemicolon.edges[1].fromID, "B")
        XCTAssertEqual(quotedAndSemicolon.edges[1].toID, "C")

        // Header-line semicolon statements (`flowchart LR; A --> B;` + newline `B --> C`) must keep A -> B
        let headerSemi = MermaidParser.parse("""
        flowchart LR; A --> B;
        B --> C
        """)
        XCTAssertFalse(headerSemi.isFallback)
        XCTAssertEqual(headerSemi.direction, .leftRight)
        XCTAssertEqual(headerSemi.nodes.map(\.id), ["A", "B", "C"])
        XCTAssertEqual(headerSemi.edges.count, 2)
        XCTAssertEqual(headerSemi.edges[0].fromID, "A")
        XCTAssertEqual(headerSemi.edges[0].toID, "B")
        XCTAssertEqual(headerSemi.edges[1].fromID, "B")
        XCTAssertEqual(headerSemi.edges[1].toID, "C")

        // Subgraph constructs parse cleanly into structured groups rather than falling back
        let subgraph = MermaidParser.parse("""
        flowchart LR
            subgraph Core
                A --> B
            end
        """)
        XCTAssertFalse(subgraph.isFallback)
        XCTAssertEqual(subgraph.subgraphs.count, 1)
        XCTAssertEqual(subgraph.subgraphs[0].id, "Core")
        XCTAssertEqual(subgraph.subgraphs[0].title, "Core")
        XCTAssertEqual(subgraph.subgraphs[0].memberNodeIDs, ["A", "B"])
        XCTAssertEqual(subgraph.nodes.map(\.id), ["A", "B"])

        // Unknown/malformed diagram never crashes and falls back cleanly
        let unknown = MermaidParser.parse("totally-not-mermaid ???")
        XCTAssertEqual(unknown.diagramType, .unknown)
        XCTAssertTrue(unknown.isFallback)

        // RN MermaidCodeBlock theme variable parity
        let lightVars = MermaidThemeVariables.variables(for: .light)
        let darkVars = MermaidThemeVariables.variables(for: .dark)
        XCTAssertEqual(lightVars["--pele-bg"], GoatColorPalette.light.card.hexString)
        XCTAssertEqual(lightVars["--pele-fg"], GoatColorPalette.light.foreground.hexString)
        XCTAssertEqual(lightVars["--pele-accent"], GoatColorPalette.light.focus.hexString)
        XCTAssertEqual(darkVars["--pele-bg"], GoatColorPalette.dark.card.hexString)
        XCTAssertEqual(darkVars["--pele-fg"], GoatColorPalette.dark.foreground.hexString)
    }

    // MARK: - 5. 2x Light & Dark ImageRenderer Proof (Opt-in or In-Memory Verification)

    @MainActor
    func testNativeChartCardImageRendererProduces2xLightAndDarkProofs() throws {
        let barSpec = try XCTUnwrap(parseSpec("""
        {
          "title": "Weekly Token Usage",
          "subtitle": "Thousands of tokens by day",
          "kind": "bar",
          "unit": "K",
          "labels": ["Mon", "Tue", "Wed", "Thu", "Fri"],
          "values": [42, 68, 54, 89, 73]
        }
        """))

        let lineSpec = try XCTUnwrap(parseSpec("""
        {
          "title": "Latency P50 vs P95",
          "subtitle": "Milliseconds over last 5 runs",
          "kind": "line",
          "unit": "ms",
          "labels": ["R1", "R2", "R3", "R4", "R5"],
          "series": [
            {"name": "P50", "values": [24, 21, 26, 19, 18]},
            {"name": "P95", "values": [62, 58, 71, 49, 44]}
          ]
        }
        """))

        let donutSpec = try XCTUnwrap(parseSpec("""
        {
          "title": "Model Distribution",
          "subtitle": "Share of completed tasks",
          "kind": "donut",
          "unit": "%",
          "slices": [
            {"label": "Opus 5.5", "value": 46},
            {"label": "Astra 6.3", "value": 31},
            {"label": "Neon 4", "value": 23}
          ]
        }
        """))

        let kpiSpec = try XCTUnwrap(parseSpec("""
        {
          "title": "Build Fleet Telemetry",
          "subtitle": "Live snapshot",
          "kind": "kpi",
          "items": [
            {"label": "Green Gates", "value": 99.4, "unit": "%", "delta": "+0.6%", "trend": "up"},
            {"label": "Median Build", "value": 18.2, "unit": "s", "delta": "-3.1s", "trend": "up"},
            {"label": "Active Lanes", "value": 6, "delta": "Steady", "trend": "neutral"}
          ]
        }
        """))

        let outputDirPath = ProcessInfo.processInfo.environment["GOAT_WAVE10E_PROOF_DIR"]

        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let gallery = VStack(alignment: .leading, spacing: 14) {
                NativeChartCardView(spec: barSpec)
                NativeChartCardView(spec: lineSpec)
                NativeChartCardView(spec: donutSpec)
                NativeChartCardView(spec: kpiSpec)
            }
            .padding(16)
            .frame(width: 390)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            let renderer = ImageRenderer(content: gallery)
            renderer.scale = 2.0

            let cgImage = try XCTUnwrap(renderer.cgImage, "ImageRenderer failed for \(themeName)")
            XCTAssertGreaterThanOrEqual(cgImage.width, 780, "Expected 2x retina width (390 * 2)")
            XCTAssertGreaterThan(cgImage.height, 800, "Expected full chart gallery height")

            if let outputDirPath, !outputDirPath.isEmpty {
                let dirURL = URL(fileURLWithPath: outputDirPath, isDirectory: true)
                try FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
                let fileURL = dirURL.appendingPathComponent("wave10e-charts-\(themeName)@2x.png")
                try writePNG(cgImage: cgImage, to: fileURL)
            }
        }
    }

    private func parseSpec(_ raw: String) -> GoatChartSpec? {
        if case .success(let spec, _) = GoatChartParser.parse(raw) {
            return spec
        }
        return nil
    }

    private func writePNG(cgImage: CGImage, to url: URL) throws {
        #if canImport(AppKit)
        let rep = NSBitmapImageRep(cgImage: cgImage)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: url)
        #elseif canImport(UIKit)
        let image = UIImage(cgImage: cgImage, scale: 2.0, orientation: .up)
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        #endif
    }
}
