import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused verification for Wave-Arch-iOS-MIG06:
/// Wires all 6 `wire_rich_ffi.rs` pure UniFFI functions (`rich_extract_segments_json`,
/// `rich_route_fence_json`, `rich_validate_genui_card_json`, `rich_build_live_html_document_json`,
/// `rich_navigation_decision_json`, `rich_parse_chart_json`) into `Features/RichContent/**`.
final class WaveArchIOSMig06Tests: XCTestCase {
    // MARK: - 1. rich_extract_segments_json envelope decoding & non-5-kind preservation

    func testDecodeSegmentsEnvelopeMapsFiveRichKindsAndPreservesOtherFencesAsMarkdown() {
        let source = """
        Intro prose.

        ```chart-json mode=wide title="Latency"
        {"type":"bar","labels":["A"],"values":[1]}
        ```

        ```genui title="Card"
        {"version":1,"cardId":"c1","root":{"type":"text","id":"t1","text":"hi"}}
        ```

        Tail prose.
        """
        let envelopeJSON = #"""
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "endsInsideOpenFence": false,
            "segments": [
              { "type": "markdown", "id": "md-0", "text": "Intro prose.\n" },
              {
                "type": "richBlock",
                "id": "rich-1-chart-json",
                "kind": "chart-json",
                "languageTag": "chart-json",
                "meta": { "displayMode": "wide", "compact": false, "title": "Latency" },
                "rawContent": "{\"type\":\"bar\",\"labels\":[\"A\"],\"values\":[1]}",
                "isClosed": true,
                "startLine": 2,
                "endLine": 4,
                "sourceByteOffset": 14
              },
              {
                "type": "richBlock",
                "id": "rich-2-gen-ui",
                "kind": "gen-ui",
                "languageTag": "genui",
                "meta": { "displayMode": "inline", "compact": false, "title": "Card" },
                "rawContent": "{\"version\":1,\"cardId\":\"c1\",\"root\":{\"type\":\"text\",\"id\":\"t1\",\"text\":\"hi\"}}",
                "isClosed": true,
                "startLine": 6,
                "endLine": 8,
                "sourceByteOffset": 100
              },
              { "type": "markdown", "id": "md-3", "text": "\nTail prose." }
            ]
          }
        }
        """#

        guard let decoded = RustRichContentBridge.decodeSegmentsEnvelope(envelopeJSON, sourceMarkdown: source) else {
            return XCTFail("Expected valid rich_extract_segments_json envelope to decode")
        }
        XCTAssertFalse(decoded.endsInsideOpenFence)
        let richBlocks = decoded.segments.compactMap { seg -> RichDetectedBlock? in
            if case .richBlock(let block) = seg { return block }
            return nil
        }
        XCTAssertEqual(richBlocks.count, 1)
        XCTAssertEqual(richBlocks[0].kind, .chartJson)
        XCTAssertEqual(richBlocks[0].meta.displayMode, .wide)
        XCTAssertEqual(richBlocks[0].meta.title, "Latency")
        XCTAssertEqual(richBlocks[0].lineRange, 2...4)

        let combinedMarkdown = decoded.segments.compactMap { seg -> String? in
            if case .markdown(_, let text) = seg { return text }
            return nil
        }.joined(separator: "\n")
        XCTAssertTrue(combinedMarkdown.contains("```genui title=\"Card\""), "Non-5-kind Rust rich block must stay preserved in markdown")
        XCTAssertTrue(combinedMarkdown.contains("Tail prose."))
    }

    func testDecodeGenUiSegmentsEnvelopeRespectsBudgetAndUTF16Offsets() {
        let source = "한글\n```genui title=\"One\"\n{\"a\":1}\n```\n```genui\n{\"b\":2}\n```"
        let firstFenceOffset = ("한글\n" as String).utf8.count
        let secondFenceOffset = ("한글\n```genui title=\"One\"\n{\"a\":1}\n```\n" as String).utf8.count
        let envelopeJSON = """
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "endsInsideOpenFence": false,
            "segments": [
              { "type": "markdown", "id": "md-0", "text": "한글" },
              {
                "type": "richBlock",
                "id": "rich-1-gen-ui",
                "kind": "gen-ui",
                "languageTag": "genui",
                "meta": { "displayMode": "inline", "compact": false, "title": "One" },
                "rawContent": "{\\"a\\":1}",
                "isClosed": true,
                "startLine": 1,
                "endLine": 3,
                "sourceByteOffset": \(firstFenceOffset)
              },
              {
                "type": "richBlock",
                "id": "rich-2-gen-ui",
                "kind": "gen-ui",
                "languageTag": "genui",
                "meta": { "displayMode": "inline", "compact": false, "title": null },
                "rawContent": "{\\"b\\":2}",
                "isClosed": true,
                "startLine": 4,
                "endLine": 6,
                "sourceByteOffset": \(secondFenceOffset)
              }
            ]
          }
        }
        """

        let budget = GenUiBudget(cards: 1, bytes: 1024)
        guard let segments = RustRichContentBridge.decodeGenUiSegmentsEnvelope(
            envelopeJSON,
            sourceMarkdown: source,
            streaming: false,
            budget: budget
        ) else {
            return XCTFail("Expected GenUI segment envelope to decode")
        }
        let genuiCount = segments.filter { if case .genui = $0 { return true }; return false }.count
        XCTAssertEqual(genuiCount, 1, "Second card exceeding 1-card budget must degrade to markdown")
        if case .genui(let code, let lang, let title, let closed, let isFinal, let offset) = segments[1] {
            XCTAssertEqual(code, #"{"a":1}"#)
            XCTAssertEqual(lang, "genui")
            XCTAssertEqual(title, "One")
            XCTAssertTrue(closed)
            XCTAssertTrue(isFinal)
            XCTAssertEqual(offset, ("한글\n" as NSString).length, "UTF-8 byte offset must convert accurately to UTF-16 offset")
        } else {
            XCTFail("Expected second segment to be .genui")
        }
    }

    // MARK: - 2. rich_route_fence_json envelope decoding

    func testDecodeRouteFenceEnvelopeHandlesKebabCaseGenUiAndMetadata() {
        let json = #"""
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "route": "gen-ui",
            "kind": "gen-ui",
            "language": "interactive-card",
            "meta": { "displayMode": "wide", "compact": true, "title": "Deploy Card" }
          }
        }
        """#
        guard let routed = RustRichContentBridge.decodeRouteFenceEnvelope(json) else {
            return XCTFail("Expected route fence envelope to decode")
        }
        XCTAssertEqual(routed.route, .genUi)
        XCTAssertEqual(routed.kindRaw, "gen-ui")
        XCTAssertEqual(routed.language, "interactive-card")
        XCTAssertEqual(routed.meta.displayMode, .wide)
        XCTAssertEqual(routed.meta.title, "Deploy Card")
        XCTAssertTrue(routed.compact)

        XCTAssertNil(RustRichContentBridge.decodeRouteFenceEnvelope(#"{"schemaVersion":2,"ok":true,"data":{}}"#))
    }

    // MARK: - 3. rich_validate_genui_card_json Decodable parity (all node/binding/intent shapes)

    func testDecodeGenUiValidationEnvelopeHandlesFullCardAndFailures() throws {
        let okEnvelope = #"""
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "version": 1,
            "cardId": "card-1",
            "title": "Deploy",
            "dismissible": true,
            "initialState": {
              "flag": true,
              "count": 3,
              "empty": null,
              "note": "ok",
              "tags": ["a", "b"]
            },
            "bindings": [
              { "kind": "value", "nodeId": "in1", "stateKey": "note", "defaultValue": "hi" },
              { "kind": "visibility", "nodeId": "t1", "stateKey": "flag", "op": "truthy" },
              { "kind": "disabled", "nodeId": "b1", "stateKey": "count", "op": "not_equals", "compareTo": 0 },
              { "kind": "text_template", "nodeId": "t1", "template": "Count {{count}}" },
              { "kind": "computed", "targetKey": "total", "op": "sum", "sourceKeys": ["count"] }
            ],
            "intents": {
              "go": { "kind": "send_prompt", "promptTemplate": "ship" },
              "form": { "kind": "submit_form", "title": "Submit", "fields": ["note"] },
              "set": { "kind": "set_state", "stateKey": "flag", "value": false },
              "rst": { "kind": "reset_state" },
              "cp": { "kind": "copy_text", "textTemplate": "{{note}}" },
              "open": { "kind": "open_file", "relativePath": "Sources/App.swift", "line": 42 },
              "cmd": { "kind": "run_command_proposal", "commandTemplate": "swift test", "rationale": "verify" },
              "bye": { "kind": "dismiss" }
            },
            "root": {
              "type": "stack",
              "id": "root",
              "direction": "vertical",
              "gap": "compact",
              "children": [
                { "type": "text", "id": "t1", "text": "Hello", "style": "body", "tone": "info" },
                { "type": "text_input", "id": "in1", "label": "Note", "stateKey": "note", "multiline": false },
                { "type": "button", "id": "b1", "label": "Run", "intentId": "go", "variant": "primary" }
              ]
            }
          }
        }
        """#

        let spec = try RustRichContentBridge.decodeGenUiEnvelope(okEnvelope).get()
        XCTAssertEqual(spec.cardId, "card-1")
        XCTAssertEqual(spec.initialState["flag"], .bool(true))
        XCTAssertEqual(spec.initialState["count"], .number(3))
        XCTAssertEqual(spec.initialState["empty"], .null)
        XCTAssertEqual(spec.initialState["tags"], .stringList(["a", "b"]))
        XCTAssertEqual(spec.bindings.count, 5)
        XCTAssertEqual(spec.intents.count, 8)
        XCTAssertEqual(spec.intents["open"], .openFile(relativePath: "Sources/App.swift", line: 42))

        let errEnvelope = #"{"schemaVersion":1,"ok":false,"error":{"code":"invalid_json","message":"eof","incomplete":true}}"#
        guard case .failure(let err) = RustRichContentBridge.decodeGenUiEnvelope(errEnvelope) else {
            return XCTFail("Expected error envelope to fail")
        }
        XCTAssertEqual(err.code, "invalid_json")
        XCTAssertTrue(err.incomplete)

        let badVersion = #"{"schemaVersion":99,"ok":true,"data":{}}"#
        guard case .failure(let verErr) = RustRichContentBridge.decodeGenUiEnvelope(badVersion) else {
            return XCTFail("Expected unsupported schemaVersion to fail closed")
        }
        XCTAssertEqual(verErr.code, "ffi_decode_error")
    }

    // MARK: - 4. rich_build_live_html_document_json options encoding & HTML augmentation

    func testLiveHtmlOptionsEncodeHtmlRenderAsKebabCaseAndAugmentDocumentSafely() throws {
        let optionsJSON = try XCTUnwrap(
            RustRichContentBridge.encodeLiveHtmlOptions(
                mode: .htmlRender,
                palette: .dark,
                colorScheme: .dark,
                bridgeSecret: "sec-123",
                fontScale: 1.0,
                fullscreen: false,
                compact: true,
                isFinal: true,
                includeIsolatedBridgeScript: true
            )
        )
        let parsed = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(optionsJSON.utf8)) as? [String: Any])
        XCTAssertEqual(parsed["schemaVersion"] as? Int, 1)
        XCTAssertEqual(parsed["mode"] as? String, "html-render", "Rust expects kebab-case html-render, not html.render")
        XCTAssertEqual(parsed["includeIsolatedBridgeScript"] as? Bool, true)
        XCTAssertEqual(parsed["bridgeNonce"] as? String, "sec-123")

        let rustDocEnvelope = #"""
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "html": "<!doctype html><html class=\"dark\"><head><meta charset=\"utf-8\"></head><body><div id=\"goat-viz-root\"><p>Safe</p></div></body></html>",
            "csp": "default-src 'none'; script-src 'unsafe-inline'",
            "isolatedBridgeScript": "(function(){/*rust-isolated*/})();"
          }
        }
        """#
        let decoded = try XCTUnwrap(RustRichContentBridge.decodeLiveHtmlDocumentEnvelope(rustDocEnvelope))
        XCTAssertTrue(decoded.html.contains("<p>Safe</p>"))
        XCTAssertEqual(decoded.isolatedBridgeScript, "(function(){/*rust-isolated*/})();")

        let interactive = RustRichContentBridge.augmentLiveHtmlDocument(
            decoded.html,
            mode: .liveHtml,
            colorScheme: .dark,
            fullscreen: false,
            isFinal: true,
            includeChartRuntime: true
        )
        XCTAssertTrue(interactive.contains("window.goat"))
        XCTAssertTrue(interactive.contains("goat-viz-chart-runtime"))
        XCTAssertFalse(interactive.contains("sec-123"), "Bridge secret must never enter page-world HTML")

        let svgUnchanged = RustRichContentBridge.augmentLiveHtmlDocument(
            decoded.html,
            mode: .svg,
            colorScheme: .dark,
            fullscreen: false,
            isFinal: true,
            includeChartRuntime: true
        )
        XCTAssertFalse(svgUnchanged.contains("<script"), "SVG document must remain script-free")
    }

    // MARK: - 5. rich_navigation_decision_json fail-closed policy

    func testNavigationDecisionEncodingAndFailClosedDecoding() throws {
        let encoded = try XCTUnwrap(
            RustRichContentBridge.encodeNavigationDecisionInput(
                url: URL(string: "https://docs.goat.si/guide")!,
                isMainFrame: true,
                isUserLinkActivated: true,
                mode: .htmlRender,
                sourceURL: URL(string: "https://127.0.0.1:8080/app"),
                allowedFrameDomains: ["https://*.goat.si"]
            )
        )
        let obj = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(encoded.utf8)) as? [String: Any])
        XCTAssertEqual(obj["schemaVersion"] as? Int, 1)
        XCTAssertEqual(obj["mode"] as? String, "html-render")
        XCTAssertEqual(obj["sourceUrl"] as? String, "https://127.0.0.1:8080/app")

        XCTAssertEqual(
            RustRichContentBridge.decodeNavigationDecisionEnvelope(#"{"schemaVersion":1,"ok":true,"data":{"action":"allow"}}"#),
            .allow
        )
        XCTAssertEqual(
            RustRichContentBridge.decodeNavigationDecisionEnvelope(
                #"{"schemaVersion":1,"ok":true,"data":{"action":"open_external","url":"https://docs.goat.si/guide"}}"#
            ),
            .openExternal(URL(string: "https://docs.goat.si/guide")!)
        )
        XCTAssertEqual(
            RustRichContentBridge.decodeNavigationDecisionEnvelope(#"{"schemaVersion":1,"ok":true,"data":{"action":"block"}}"#),
            .block
        )
        // Corrupt/unknown/error payloads MUST fail closed to .block.
        XCTAssertEqual(RustRichContentBridge.decodeNavigationDecisionEnvelope("{bad"), .block)
        XCTAssertEqual(
            RustRichContentBridge.decodeNavigationDecisionEnvelope(#"{"schemaVersion":1,"ok":false,"error":{"code":"invalid_json","message":"x"}}"#),
            .block
        )
        XCTAssertEqual(
            RustRichContentBridge.decodeNavigationDecisionEnvelope(#"{"schemaVersion":1,"ok":true,"data":{"action":"open_external","url":""}}"#),
            .block
        )
    }

    // MARK: - 6. rich_parse_chart_json envelope decoding (bar/hbar/repaired/error)

    func testDecodeChartEnvelopeMapsNormalizedRustSpecAndHorizontalOrientation() {
        let okEnvelope = #"""
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "repaired": true,
            "spec": {
              "chartType": "bar",
              "orientation": "horizontal",
              "title": "Latency",
              "unit": "ms",
              "showValues": true,
              "showLegend": false,
              "labels": ["M1", "Linux"],
              "series": [
                {
                  "name": "p95",
                  "values": [12.5, null],
                  "color": "#2563EB",
                  "colorIndex": 0,
                  "valueSuffix": "ms"
                }
              ]
            }
          }
        }
        """#

        guard case .success(let spec, let repaired) = RustRichContentBridge.decodeChartEnvelope(okEnvelope, rawJSON: "{}") else {
            return XCTFail("Expected valid chart envelope to decode")
        }
        XCTAssertTrue(repaired)
        XCTAssertEqual(spec.kind, .horizontalBar)
        XCTAssertEqual(spec.title, "Latency")
        XCTAssertEqual(spec.unit, "ms")
        XCTAssertTrue(spec.showValues)
        XCTAssertEqual(spec.labels, ["M1", "Linux"])
        XCTAssertEqual(spec.series.count, 1)
        XCTAssertEqual(spec.series[0].values, [12.5, nil])
        XCTAssertEqual(spec.series[0].hexColor, "#2563EB")
        XCTAssertEqual(spec.series[0].valueSuffix, "ms")

        let errEnvelope = #"{"schemaVersion":1,"ok":false,"error":{"code":"invalid_chart_json","message":"Empty chart-json block"}}"#
        guard case .fallback(let reason, _) = RustRichContentBridge.decodeChartEnvelope(errEnvelope, rawJSON: " ") else {
            return XCTFail("Expected error envelope to return .fallback")
        }
        XCTAssertEqual(reason, "Empty chart-json block")

        func decoded(_ spec: String, rawJSON: String = "{}") -> GoatChartSpec? {
            let envelope = #"{"schemaVersion":1,"ok":true,"data":{"repaired":false,"spec":{"orientation":"vertical","showValues":false,"showLegend":false,"labels":[],"series":[],"#
                + spec + "}}}"
            guard case .success(let chart, _) = RustRichContentBridge.decodeChartEnvelope(envelope, rawJSON: rawJSON) else { return nil }
            return chart
        }
        let kpi = decoded(#""chartType":"kpi","format":"percent","kpiItems":[{"label":"Metric 1","value":94.5,"format":"percent","trend":"up","delta":"+2"},{"label":"State","text":"steady","trend":"neutral"}]"#)
        XCTAssertEqual(kpi?.format, "percent")
        XCTAssertEqual(kpi?.kpiItems.map(\.label), [GoatL10n.sourceText("Metric \(1)"), "State"])
        XCTAssertEqual(kpi?.kpiItems.map(\.formattedValue), ["94.5%", "steady"])
        XCTAssertEqual(kpi?.kpiItems.first?.trend, .up)
        let table = decoded(#""chartType":"table","table":{"columns":["Col 1","Rate"],"rows":[["a",12400],[true,null]]}"#, rawJSON: #"{"columns":["Col 1","Rate"]}"#)
        XCTAssertEqual(table?.tableColumns, ["Col 1", "Rate"])
        XCTAssertEqual(table?.tableRows, [["a", "12.4K"], [GoatL10n.sourceText("Yes"), "—"]])
        XCTAssertNil(RichBlockDetector.classifyFenceLanguage("chart-json extra"))
    }
}
