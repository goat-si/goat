import Foundation
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Canonical Rust FFI route enum mirroring `goat2_client_rich::detector::RichFenceRoute`.
public enum RichRustFenceRoute: String, Sendable, Equatable, Hashable {
    case chart, mermaid, diff, math, code
    case liveHtml = "live-html"
    case genUi = "gen-ui"
}

/// Decoded result of `rich_route_fence_json`.
public struct RichRustFenceRouteResult: Sendable, Equatable, Hashable {
    public let route: RichRustFenceRoute
    public let kindRaw: String
    public let language: String?
    public let meta: RichFenceMetadata
    public let compact: Bool

    public init(route: RichRustFenceRoute, kindRaw: String, language: String?, meta: RichFenceMetadata, compact: Bool) {
        self.route = route; self.kindRaw = kindRaw; self.language = language; self.meta = meta; self.compact = compact
    }
}

/// Decoded result of `rich_build_live_html_document_json`.
public struct RichRustLiveHtmlDocument: Sendable, Equatable {
    public let html: String
    public let csp: String
    public let isolatedBridgeScript: String?
}

/// The core's refusal of a text over its limit. The sizes are nil where the core left them out.
public struct RichRustSizeRefusal: Sendable, Equatable {
    public let actualBytes: Int?
    public let maxBytes: Int?
}

/// Thin Swift facade over all 6 pure `wire_rich_ffi.rs` UniFFI functions.
public enum RustRichContentBridge {
    private static let schemaVersion = 1

    private struct FfiError: Decodable { let code: String; let message: String; let incomplete: Bool? }
    private struct FfiEnvelope<T: Decodable>: Decodable { let schemaVersion: Int; let ok: Bool; let data: T?; let error: FfiError? }
    private struct FfiFenceMeta: Decodable { let displayMode: String?; let compact: Bool?; let title: String? }
    private struct FfiSegment: Decodable {
        let type: String; let id: String; let text: String?; let kind: String?; let languageTag: String?
        let meta: FfiFenceMeta?; let rawContent: String?; let isClosed: Bool?; let startLine: Int?; let endLine: Int?; let sourceByteOffset: Int?
    }
    private struct FfiSegmentsData: Decodable { let segments: [FfiSegment]; let endsInsideOpenFence: Bool }
    private struct FfiRouteFenceData: Decodable { let route: String; let kind: String; let language: String?; let meta: FfiFenceMeta }
    private struct FfiLiveHtmlData: Decodable { let html: String; let csp: String; let isolatedBridgeScript: String? }
    private struct FfiSizeRefusal: Decodable {
        struct Detail: Decodable { let code: String?; let actualBytes: Int?; let maxBytes: Int?; let exceededLimit: Bool? }
        let schemaVersion: Int; let ok: Bool; let error: Detail?
        let actualBytes: Int?; let maxBytes: Int?; let exceededLimit: Bool?
    }
    private struct FfiNavDecisionData: Decodable { let action: String; let url: String? }
    private struct FfiChartPoint: Decodable {
        let x: Double; let y: Double; let label: String?
    }
    private struct FfiChartSeries: Decodable {
        let name: String; let values: [Double?]; let points: [FfiChartPoint]?; let color: String?; let colorIndex: Int; let valuePrefix: String?; let valueSuffix: String?
    }
    private struct FfiKpiItem: Decodable {
        let label: String; let value: Double?; let text: String?; let unit: String?; let format: String?
        let delta: String?; let trend: GoatKPITrend; let subtitle: String?
    }
    private enum FfiTableCell: Decodable {
        case empty, flag(Bool), number(Double), text(String)

        init(from decoder: any Decoder) throws {
            let c = try decoder.singleValueContainer()
            if c.decodeNil() { self = .empty }
            else if let flag = try? c.decode(Bool.self) { self = .flag(flag) }
            else if let number = try? c.decode(Double.self) { self = .number(number) }
            else { self = .text(try c.decode(String.self)) }
        }

        var shown: String {
            switch self {
            case .empty: return "—"
            case .flag(let flag): return flag ? GoatL10n.sourceText("Yes") : GoatL10n.sourceText("No")
            case .number(let number): return GoatChartValueFormatter.format(number)
            case .text(let text): return text
            }
        }
    }
    private struct FfiChartTable: Decodable { let columns: [String]; let rows: [[FfiTableCell]] }
    private struct FfiChartSpec: Decodable {
        let chartType: String; let orientation: String; let title: String?; let subtitle: String?; let footer: String?
        let unit: String?; let format: String?; let xLabel: String?; let yLabel: String?; let showValues: Bool; let showLegend: Bool
        let labels: [String]; let series: [FfiChartSeries]; let kpiItems: [FfiKpiItem]?; let table: FfiChartTable?
    }
    private struct FfiChartParseData: Decodable { let spec: FfiChartSpec; let repaired: Bool }

    // MARK: - Live UniFFI Entrypoints

    #if canImport(GoatClientCore)
    static func extractSegments(from markdown: String) -> (segments: [RichDocumentSegment], endsInsideOpenFence: Bool)? {
        decodeSegmentsEnvelope(GoatClientCore.richExtractSegmentsJson(markdown: markdown), sourceMarkdown: markdown)
    }

    static func splitGenUiSegments(from markdown: String, streaming: Bool, budget: GenUiBudget) -> [GenUiFenceSegment]? {
        decodeGenUiSegmentsEnvelope(GoatClientCore.richExtractSegmentsJson(markdown: markdown), sourceMarkdown: markdown, streaming: streaming, budget: budget)
    }

    static func routeFence(info: String?, isClosed: Bool, mathEnabled: Bool = true, genuiBudgeted: Bool = true) -> RichRustFenceRouteResult? {
        decodeRouteFenceEnvelope(GoatClientCore.richRouteFenceJson(info: info, isClosed: isClosed, mathEnabled: mathEnabled, genuiBudgeted: genuiBudgeted))
    }

    static func validateGenUiCard(_ raw: String, streaming: Bool) -> Result<GenUiCardSpec, GenUiParseFailure> {
        decodeGenUiEnvelope(GoatClientCore.richValidateGenuiCardJson(raw: raw, streaming: streaming))
    }

    static func buildLiveHtmlDocument(
        fragment: String, mode: LiveHtmlRenderMode, palette: GoatColorPalette, colorScheme: ColorScheme,
        bridgeSecret: String, fontScale: CGFloat, fullscreen: Bool, compact: Bool = false, isFinal: Bool, includeIsolatedBridgeScript: Bool
    ) -> RichRustLiveHtmlDocument? {
        guard let optionsJSON = encodeLiveHtmlOptions(
            mode: mode, palette: palette, colorScheme: colorScheme, bridgeSecret: bridgeSecret, fontScale: fontScale,
            fullscreen: fullscreen, compact: compact, isFinal: isFinal, includeIsolatedBridgeScript: includeIsolatedBridgeScript
        ) else { return nil }
        return decodeLiveHtmlDocumentEnvelope(GoatClientCore.richBuildLiveHtmlDocumentJson(fragment: fragment, optionsJson: optionsJSON))
    }

    static func buildIsolatedBridgeScript(bridgeSecret: String) -> String? {
        guard let optionsJSON = encodeJSONObject([
            "schemaVersion": schemaVersion,
            "mode": "live-html",
            "bridgeNonce": bridgeSecret,
            "includeIsolatedBridgeScript": true,
        ]) else { return nil }
        return decodeLiveHtmlDocumentEnvelope(
            GoatClientCore.richBuildLiveHtmlDocumentJson(fragment: "", optionsJson: optionsJSON)
        )?.isolatedBridgeScript
    }

    static func navigationDecision(
        for url: URL, isMainFrame: Bool, isUserLinkActivated: Bool, mode: LiveHtmlRenderMode, sourceURL: URL?, allowedFrameDomains: [String]
    ) -> LiveHtmlNavigationDecision {
        guard let inputJSON = encodeNavigationDecisionInput(
            url: url, isMainFrame: isMainFrame, isUserLinkActivated: isUserLinkActivated,
            mode: mode, sourceURL: sourceURL, allowedFrameDomains: allowedFrameDomains
        ) else { return .block }
        return decodeNavigationDecisionEnvelope(GoatClientCore.richNavigationDecisionJson(inputJson: inputJSON))
    }

    static func parseChartJson(_ raw: String, streaming: Bool) -> GoatChartParseResult {
        decodeChartEnvelope(GoatClientCore.richParseChartJson(raw: raw, streaming: streaming), rawJSON: raw)
    }
    #endif

    // MARK: - Envelope Encoders & Decoders

    static func rustRenderModeString(_ mode: LiveHtmlRenderMode) -> String {
        switch mode {
        case .liveHtml: return "live-html"
        case .htmlRender: return "html-render"
        case .svg: return "svg"
        case .mcpApp: return "mcp-app"
        }
    }

    static func decodeSegmentsEnvelope(_ json: String, sourceMarkdown: String) -> (segments: [RichDocumentSegment], endsInsideOpenFence: Bool)? {
        guard let payload = decodeOkEnvelope(FfiSegmentsData.self, from: json) else { return nil }
        let normalizedLines = sourceMarkdown.replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var output: [RichDocumentSegment] = [], markdownBuffer: [String] = [], segmentIndex = 0

        func flushMarkdown() {
            guard !markdownBuffer.isEmpty else { return }
            let joined = markdownBuffer.joined(separator: "\n")
            markdownBuffer.removeAll(keepingCapacity: true)
            if !joined.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                output.append(.markdown(id: "md-\(segmentIndex)", text: joined))
                segmentIndex += 1
            }
        }

        for segment in payload.segments {
            if segment.type == "markdown", let text = segment.text {
                markdownBuffer.append(text)
            } else if segment.type == "richBlock",
                      let kindRaw = segment.kind, let languageTag = segment.languageTag, let rawContent = segment.rawContent,
                      let isClosed = segment.isClosed, let startLine = segment.startLine, let endLine = segment.endLine {
                if let swiftKind = RichBlockKind(rawValue: kindRaw) {
                    flushMarkdown()
                    let clampedStart = max(0, startLine), clampedEnd = max(clampedStart, endLine)
                    let meta = RichFenceMetadata(displayMode: segment.meta?.displayMode == "wide" ? .wide : .inline, title: segment.meta?.title)
                    output.append(.richBlock(RichDetectedBlock(
                        id: "rich-\(segmentIndex)-\(swiftKind.rawValue)", kind: swiftKind, languageTag: languageTag,
                        meta: meta, rawContent: rawContent, isClosed: isClosed, lineRange: clampedStart...clampedEnd
                    )))
                    segmentIndex += 1
                } else if startLine >= 0, endLine >= startLine, endLine < normalizedLines.count {
                    markdownBuffer.append(normalizedLines[startLine...endLine].joined(separator: "\n"))
                } else {
                    markdownBuffer.append(GenUiFence.fencedCodeBlock(language: languageTag, code: rawContent))
                }
            }
        }
        flushMarkdown()
        return (output, payload.endsInsideOpenFence)
    }

    static func decodeGenUiSegmentsEnvelope(
        _ json: String, sourceMarkdown: String, streaming: Bool, budget: GenUiBudget
    ) -> [GenUiFenceSegment]? {
        guard let payload = decodeOkEnvelope(FfiSegmentsData.self, from: json) else { return nil }
        let utf8 = sourceMarkdown.utf8
        let nsSource = sourceMarkdown as NSString

        func utf16Offset(forUTF8ByteOffset byteOffset: Int) -> Int {
            let index = utf8.index(utf8.startIndex, offsetBy: max(0, min(byteOffset, utf8.count)))
            return sourceMarkdown[..<index].utf16.count
        }
        func lineStartUTF16Offset(_ lineIndex: Int) -> Int {
            guard lineIndex > 0 else { return 0 }
            var currentLine = 0, cursor = 0
            while currentLine < lineIndex, cursor < nsSource.length {
                let found = nsSource.range(of: "\n", range: NSRange(location: cursor, length: nsSource.length - cursor))
                if found.location == NSNotFound { return nsSource.length }
                cursor = found.location + 1; currentLine += 1
            }
            return cursor
        }

        var segments: [GenUiFenceSegment] = [], markdownStart = 0, cards = 0, usedBytes = 0
        for seg in payload.segments where seg.type == "richBlock" && seg.kind == "gen-ui" {
            guard let rawContent = seg.rawContent, let languageTag = seg.languageTag,
                  let isClosed = seg.isClosed, let startLine = seg.startLine, let endLine = seg.endLine else { continue }
            let fenceStart = seg.sourceByteOffset.map(utf16Offset) ?? lineStartUTF16Offset(startLine)
            let fenceEnd = isClosed ? lineStartUTF16Offset(endLine + 1) : nsSource.length
            let safeStart = max(markdownStart, min(fenceStart, nsSource.length))
            let safeEnd = max(safeStart, min(fenceEnd, nsSource.length))
            let bodySize = rawContent.utf8.count
            if cards >= budget.cards || usedBytes + bodySize > budget.bytes { continue }
            if safeStart > markdownStart {
                segments.append(.markdown(nsSource.substring(with: NSRange(location: markdownStart, length: safeStart - markdownStart)), sourceOffset: markdownStart))
            }
            cards += 1; usedBytes += bodySize
            segments.append(.genui(
                code: rawContent, language: GenUiValidator.asciiLowercased(languageTag),
                title: seg.meta?.title, closed: isClosed, isFinal: isClosed || !streaming, sourceOffset: safeStart
            ))
            markdownStart = safeEnd
        }
        if segments.isEmpty { return [.markdown(sourceMarkdown, sourceOffset: 0)] }
        if markdownStart < nsSource.length { segments.append(.markdown(nsSource.substring(from: markdownStart), sourceOffset: markdownStart)) }
        return segments
    }

    static func decodeRouteFenceEnvelope(_ json: String) -> RichRustFenceRouteResult? {
        guard let data = decodeOkEnvelope(FfiRouteFenceData.self, from: json),
              let route = RichRustFenceRoute(rawValue: data.route) else { return nil }
        let meta = RichFenceMetadata(displayMode: data.meta.displayMode == "wide" ? .wide : .inline, title: data.meta.title)
        return RichRustFenceRouteResult(route: route, kindRaw: data.kind, language: data.language, meta: meta, compact: data.meta.compact ?? false)
    }

    static func decodeGenUiEnvelope(_ json: String) -> Result<GenUiCardSpec, GenUiParseFailure> {
        guard let data = json.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(FfiEnvelope<GenUiCardSpec>.self, from: data),
              envelope.schemaVersion == schemaVersion else {
            return .failure(GenUiParseFailure(code: "ffi_decode_error", message: "invalid Rust GenUI FFI envelope"))
        }
        if envelope.ok, let spec = envelope.data { return .success(spec) }
        if let err = envelope.error {
            return .failure(GenUiParseFailure(code: err.code, message: err.message, incomplete: err.incomplete ?? false))
        }
        return .failure(GenUiParseFailure(code: "ffi_decode_error", message: "missing Rust GenUI validation result"))
    }

    static func encodeLiveHtmlOptions(
        mode: LiveHtmlRenderMode, palette: GoatColorPalette, colorScheme: ColorScheme, bridgeSecret: String,
        fontScale: CGFloat, fullscreen: Bool, compact: Bool, isFinal: Bool, includeIsolatedBridgeScript: Bool, surface: String? = nil
    ) -> String? {
        let clampedScale = Float(min(1.35, max(0.85, fontScale.isFinite ? fontScale : 1.0)))
        let tokens = Dictionary(
            LiveHtmlThemeTokens.cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale),
            uniquingKeysWith: { _, new in new }
        )
        var options: [String: Any] = [
            "schemaVersion": schemaVersion, "mode": rustRenderModeString(mode),
            "theme": ["mode": colorScheme == .dark ? "dark" : "light", "fontScale": clampedScale, "tokens": tokens],
            "bridgeNonce": bridgeSecret, "fullscreen": fullscreen, "compact": compact, "isFinal": isFinal,
            "includeIsolatedBridgeScript": includeIsolatedBridgeScript,
        ]
        // Without a surface the core keeps the limit of a visual in a chat.
        if let surface { options["surface"] = surface }
        return encodeJSONObject(options)
    }

    /// The surface with the limit of an artifact.
    static let artifactSurface = "artifact-document"

    static func artifactOptions(palette: GoatColorPalette, colorScheme: ColorScheme) -> String? {
        encodeLiveHtmlOptions(
            mode: .liveHtml, palette: palette, colorScheme: colorScheme, bridgeSecret: "", fontScale: 1, fullscreen: true, compact: false,
            isFinal: true, includeIsolatedBridgeScript: false, surface: artifactSurface
        )
    }

    /// The core's answer for an HTML artifact; nil in a build without the core.
    static func artifactEnvelope(html: String, palette: GoatColorPalette, colorScheme: ColorScheme) -> String? {
        #if canImport(GoatClientCore)
        guard let options = artifactOptions(palette: palette, colorScheme: colorScheme) else { return nil }
        return GoatClientCore.richBuildLiveHtmlDocumentJson(fragment: html, optionsJson: options)
        #else
        return nil
        #endif
    }

    /// The refusal in a `too_large` answer, with its sizes in the error or beside it; nil for every other answer.
    static func decodeSizeRefusal(_ json: String) -> RichRustSizeRefusal? {
        guard let answer = try? JSONDecoder().decode(FfiSizeRefusal.self, from: Data(json.utf8)),
              answer.schemaVersion == schemaVersion, !answer.ok,
              answer.error?.code == "too_large" || answer.error?.exceededLimit == true || answer.exceededLimit == true else { return nil }
        return RichRustSizeRefusal(
            actualBytes: answer.error?.actualBytes ?? answer.actualBytes, maxBytes: answer.error?.maxBytes ?? answer.maxBytes)
    }

    static func decodeLiveHtmlDocumentEnvelope(_ json: String) -> RichRustLiveHtmlDocument? {
        decodeOkEnvelope(FfiLiveHtmlData.self, from: json).map { RichRustLiveHtmlDocument(html: $0.html, csp: $0.csp, isolatedBridgeScript: $0.isolatedBridgeScript) }
    }

    static func augmentLiveHtmlDocument(
        _ rustHtml: String, mode: LiveHtmlRenderMode, colorScheme: ColorScheme, fullscreen: Bool, isFinal: Bool, includeChartRuntime: Bool
    ) -> String {
        guard mode != .svg, let headClose = rustHtml.range(of: "</head>", options: .caseInsensitive) else { return rustHtml }
        let extraCSS = "<style id=\"goat-kit-ios\">\(LiveHtmlDocumentBuilder.buildKitCSS(fullscreen: fullscreen))</style>"
        let bridgeTag = "<script>\(LiveHtmlDocumentBuilder.buildGoatBridgeScript(colorScheme: colorScheme))</script>"
        let chartTag = (isFinal && includeChartRuntime) ? "<script id=\"goat-viz-chart-runtime\">\(LiveHtmlDocumentBuilder.offlineChartRuntimeScript)</script>" : ""
        var augmented = rustHtml
        augmented.insert(contentsOf: "\(extraCSS)\(bridgeTag)\(chartTag)", at: headClose.lowerBound)
        return augmented
    }

    static func encodeNavigationDecisionInput(
        url: URL, isMainFrame: Bool, isUserLinkActivated: Bool, mode: LiveHtmlRenderMode, sourceURL: URL?, allowedFrameDomains: [String]
    ) -> String? {
        var payload: [String: Any] = [
            "schemaVersion": schemaVersion, "url": url.absoluteString, "isMainFrame": isMainFrame,
            "isUserLinkActivated": isUserLinkActivated, "mode": rustRenderModeString(mode), "allowedFrameDomains": allowedFrameDomains,
        ]
        if let sourceURL { payload["sourceUrl"] = sourceURL.absoluteString }
        return encodeJSONObject(payload)
    }

    static func decodeNavigationDecisionEnvelope(_ json: String) -> LiveHtmlNavigationDecision {
        guard let data = decodeOkEnvelope(FfiNavDecisionData.self, from: json) else { return .block }
        switch data.action {
        case "allow": return .allow
        case "open_external":
            if let raw = data.url, !raw.isEmpty, let parsed = URL(string: raw) { return .openExternal(parsed) }
            return .block
        default: return .block
        }
    }

    static func decodeChartEnvelope(_ json: String, rawJSON: String) -> GoatChartParseResult {
        guard let data = json.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(FfiEnvelope<FfiChartParseData>.self, from: data),
              envelope.schemaVersion == schemaVersion else {
            return .fallback(reason: "Invalid chart-json FFI envelope", rawJSON: rawJSON)
        }
        guard envelope.ok, let result = envelope.data else {
            return .fallback(reason: envelope.error?.message ?? "Invalid chart-json syntax", rawJSON: rawJSON)
        }
        guard let kind = mapChartKind(type: result.spec.chartType, orientation: result.spec.orientation) else {
            return .fallback(reason: "Unsupported chart kind \(result.spec.chartType)", rawJSON: rawJSON)
        }
        let series = result.spec.series.enumerated().map { idx, entry in
            let decodedPoints: [GoatChartPoint]
            if let rawPoints = entry.points {
                decodedPoints = rawPoints.enumerated().compactMap { ptIdx, pt in
                    guard pt.x.isFinite, pt.y.isFinite else { return nil }
                    return GoatChartPoint(id: "series-\(idx)-pt-\(ptIdx)", x: pt.x, y: pt.y, label: pt.label)
                }
            } else if kind == .scatter {
                decodedPoints = entry.values.enumerated().compactMap { ptIdx, yVal in
                    guard let yVal, yVal.isFinite else { return nil }
                    return GoatChartPoint(id: "series-\(idx)-pt-\(ptIdx)", x: Double(ptIdx), y: yVal, label: nil)
                }
            } else {
                decodedPoints = []
            }
            return GoatChartSeries(
                id: "series-\(idx)", name: GoatChartFallbackName.shown(entry.name, rawJSON: rawJSON), values: entry.values, points: decodedPoints, hexColor: entry.color,
                colorIndex: entry.colorIndex, valuePrefix: entry.valuePrefix, valueSuffix: entry.valueSuffix
            )
        }
        if kind == .scatter, series.allSatisfy({ $0.points.isEmpty }) {
            return .fallback(reason: "Scatter chart contains no finite coordinate points", rawJSON: rawJSON)
        }
        let kpiItems = (result.spec.kpiItems ?? []).enumerated().map { idx, item in
            GoatKPIItem(
                id: "kpi-\(idx)", label: GoatChartFallbackName.shown(item.label, rawJSON: rawJSON), numericValue: item.value,
                formattedValue: item.value.map { GoatChartValueFormatter.format($0, unit: item.unit, format: item.format) } ?? item.text ?? "—",
                delta: item.delta, trend: item.trend, subtitle: item.subtitle
            )
        }
        let spec = GoatChartSpec(
            kind: kind, title: result.spec.title, subtitle: result.spec.subtitle, footer: result.spec.footer,
            unit: result.spec.unit, format: result.spec.format, xLabel: result.spec.xLabel, yLabel: result.spec.yLabel,
            showValues: result.spec.showValues, showLegend: result.spec.showLegend,
            labels: result.spec.labels.map { $0 == "Other" ? GoatChartFallbackName.shown($0, rawJSON: rawJSON) : $0 }, series: series,
            kpiItems: kpiItems, tableColumns: (result.spec.table?.columns ?? []).map { GoatChartFallbackName.shown($0, rawJSON: rawJSON) },
            tableRows: (result.spec.table?.rows ?? []).map { $0.map(\.shown) }
        )
        return .success(spec, repaired: result.repaired)
    }

    private static func mapChartKind(type: String, orientation: String) -> GoatChartKind? {
        switch type {
        case "bar": return orientation == "horizontal" ? .horizontalBar : .bar
        case "grouped-bar": return .groupedBar
        case "stacked-bar": return .stackedBar
        case "line": return .line
        case "scatter": return .scatter
        case "area": return .area
        case "donut": return .donut
        case "pie": return .pie
        case "kpi": return .kpi
        case "table": return .table
        default: return nil
        }
    }

    private static func decodeOkEnvelope<T: Decodable>(_ type: T.Type, from json: String) -> T? {
        guard let data = json.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(FfiEnvelope<T>.self, from: data),
              envelope.schemaVersion == schemaVersion, envelope.ok else { return nil }
        return envelope.data
    }

    private static func encodeJSONObject(_ object: [String: Any]) -> String? {
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
              let text = String(data: data, encoding: .utf8) else { return nil }
        return text
    }
}
