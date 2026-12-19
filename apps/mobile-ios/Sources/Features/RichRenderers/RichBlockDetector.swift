import Foundation

// MARK: - Rich Fenced Block Detection

/// Supported rich visual fence types matching shipping GOAT 2 Mobile RN renderers.
public enum RichBlockKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case chartJson = "chart-json"
    case liveHtml = "live-html"
    case html = "html"
    case mermaid = "mermaid"
    case svg = "svg"
}

/// Display layout mode parsed from fence info string metadata (`mode=wide` vs default `inline`).
public enum RichBlockDisplayMode: String, Sendable, Equatable, Hashable {
    case inline
    case wide
}

/// Optional metadata parsed from a rich block fence info line (e.g. `live-html mode=wide title="Build Matrix"`).
public struct RichFenceMetadata: Sendable, Equatable, Hashable {
    public let displayMode: RichBlockDisplayMode
    public let title: String?

    public init(displayMode: RichBlockDisplayMode = .inline, title: String? = nil) {
        self.displayMode = displayMode
        self.title = title
    }
}

/// A detected rich visual block extracted from assistant markdown.
public struct RichDetectedBlock: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: RichBlockKind
    public let languageTag: String
    public let meta: RichFenceMetadata
    public let rawContent: String
    public let isClosed: Bool
    public let lineRange: ClosedRange<Int>

    public init(
        id: String,
        kind: RichBlockKind,
        languageTag: String,
        meta: RichFenceMetadata,
        rawContent: String,
        isClosed: Bool,
        lineRange: ClosedRange<Int>
    ) {
        self.id = id
        self.kind = kind
        self.languageTag = languageTag
        self.meta = meta
        self.rawContent = rawContent
        self.isClosed = isClosed
        self.lineRange = lineRange
    }
}

/// Partitioned markdown document segment preserving prose/code order alongside rich visual blocks.
public enum RichDocumentSegment: Identifiable, Sendable, Equatable {
    case markdown(id: String, text: String)
    case richBlock(RichDetectedBlock)

    public var id: String {
        switch self {
        case .markdown(let id, _):
            return id
        case .richBlock(let block):
            return block.id
        }
    }
}

/// Parses fenced `chart-json`, `live-html`, `html`, `mermaid`, and `svg` blocks from markdown.
public enum RichBlockDetector {
    /// Classifies a normalized fence language tag into a rich visual renderer kind.
    public static func classifyFenceLanguage(_ rawLanguage: String) -> RichBlockKind? {
        let normalized = rawLanguage
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "_", with: "-")
        switch normalized {
        case "chart-json", "chartjson", "chart":
            return .chartJson
        case "live-html", "livehtml":
            return .liveHtml
        case "html", "html-render":
            return .html
        case "mermaid":
            return .mermaid
        case "svg":
            return .svg
        default:
            return nil
        }
    }

    /// Parses fence metadata matching `@goat2/client` `parseLiveHtmlFenceMeta`.
    public static func parseFenceMetadata(_ rawMeta: String) -> RichFenceMetadata {
        let trimmed = rawMeta.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return RichFenceMetadata()
        }

        let modePattern = #"(?:^|\s)(?:mode=)?wide(?:\s|$)"#
        let isWide = (try? NSRegularExpression(pattern: modePattern, options: [.caseInsensitive]))
            .flatMap { regex in
                regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed))
            } != nil

        let titlePattern = #"(?:^|\s)title=(?:"([^"]+)"|'([^']+)'|(\S+))"#
        var parsedTitle: String?
        if let regex = try? NSRegularExpression(pattern: titlePattern, options: [.caseInsensitive]),
           let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) {
            for groupIndex in 1...3 {
                let nsRange = match.range(at: groupIndex)
                if nsRange.location != NSNotFound, let range = Range(nsRange, in: trimmed) {
                    let candidate = String(trimmed[range]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !candidate.isEmpty {
                        parsedTitle = String(candidate.prefix(200))
                        break
                    }
                }
            }
        }

        return RichFenceMetadata(
            displayMode: isWide ? .wide : .inline,
            title: parsedTitle
        )
    }

    /// Returns all rich blocks detected in `markdown` in document order.
    public static func detectBlocks(in markdown: String) -> [RichDetectedBlock] {
        extractSegments(from: markdown).compactMap { segment in
            if case .richBlock(let block) = segment {
                return block
            }
            return nil
        }
    }

    /// Splits `markdown` into interleaved plain markdown segments and detected rich visual blocks.
    public static func extractSegments(from markdown: String) -> [RichDocumentSegment] {
        guard !markdown.isEmpty else { return [] }
        let normalized = markdown
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)

        var segments: [RichDocumentSegment] = []
        var markdownBuffer: [String] = []
        var segmentCounter = 0

        func flushMarkdown() {
            let text = markdownBuffer.joined(separator: "\n")
            markdownBuffer.removeAll(keepingCapacity: true)
            if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                segments.append(.markdown(id: "md-\(segmentCounter)", text: text))
                segmentCounter += 1
            }
        }

        var index = 0
        while index < lines.count {
            let line = lines[index]
            if let opener = parseFenceOpener(line) {
                if let kind = classifyFenceLanguage(opener.language) {
                    flushMarkdown()
                    let startLine = index
                    var contentLines: [String] = []
                    var isClosed = false
                    index += 1
                    while index < lines.count {
                        if isFenceCloser(lines[index], marker: opener.marker, minLength: opener.length) {
                            isClosed = true
                            break
                        }
                        contentLines.append(lines[index])
                        index += 1
                    }
                    let endLine = isClosed ? index : max(startLine, lines.count - 1)
                    let block = RichDetectedBlock(
                        id: "rich-\(segmentCounter)-\(kind.rawValue)",
                        kind: kind,
                        languageTag: opener.language,
                        meta: parseFenceMetadata(opener.meta),
                        rawContent: contentLines.joined(separator: "\n"),
                        isClosed: isClosed,
                        lineRange: startLine...endLine
                    )
                    segments.append(.richBlock(block))
                    segmentCounter += 1
                    if isClosed {
                        index += 1
                    }
                    continue
                } else {
                    markdownBuffer.append(line)
                    index += 1
                    while index < lines.count {
                        let innerLine = lines[index]
                        markdownBuffer.append(innerLine)
                        if isFenceCloser(innerLine, marker: opener.marker, minLength: opener.length) {
                            index += 1
                            break
                        }
                        index += 1
                    }
                    continue
                }
            }

            markdownBuffer.append(line)
            index += 1
        }

        flushMarkdown()
        return segments
    }

    private struct FenceOpener {
        let marker: Character
        let length: Int
        let language: String
        let meta: String
    }

    private static func parseFenceOpener(_ line: String) -> FenceOpener? {
        var leadingSpaces = 0
        var cursor = line.startIndex
        while cursor < line.endIndex && line[cursor] == " " && leadingSpaces < 3 {
            leadingSpaces += 1
            cursor = line.index(after: cursor)
        }
        guard cursor < line.endIndex else { return nil }
        let marker = line[cursor]
        guard marker == "`" || marker == "~" else { return nil }

        var count = 0
        while cursor < line.endIndex && line[cursor] == marker {
            count += 1
            cursor = line.index(after: cursor)
        }
        guard count >= 3 else { return nil }

        let info = String(line[cursor...]).trimmingCharacters(in: .whitespaces)
        if marker == "`" && info.contains("`") {
            return nil
        }

        let parts = info.split(maxSplits: 1, whereSeparator: { $0.isWhitespace })
        let language = parts.first.map(String.init) ?? ""
        let meta = parts.count > 1 ? String(parts[1]) : ""
        return FenceOpener(marker: marker, length: count, language: language, meta: meta)
    }

    private static func isFenceCloser(_ line: String, marker: Character, minLength: Int) -> Bool {
        var leadingSpaces = 0
        var cursor = line.startIndex
        while cursor < line.endIndex && line[cursor] == " " && leadingSpaces < 3 {
            leadingSpaces += 1
            cursor = line.index(after: cursor)
        }
        guard cursor < line.endIndex, line[cursor] == marker else { return false }
        var count = 0
        while cursor < line.endIndex && line[cursor] == marker {
            count += 1
            cursor = line.index(after: cursor)
        }
        guard count >= minLength else { return false }
        return line[cursor...].allSatisfy { $0 == " " || $0 == "\t" }
    }
}

// MARK: - GOAT chart-json Schema & Strict Safe Parser

/// Canonical GOAT `chart-json` visual kinds matching RN `NativeChartCard` and `html.render`.
public enum GoatChartKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case bar
    case horizontalBar
    case groupedBar
    case stackedBar
    case line
    case area
    case donut
    case pie
    case kpi
    case table

    public var displayName: String {
        switch self {
        case .bar: return "Bar chart"
        case .horizontalBar: return "Horizontal bar chart"
        case .groupedBar: return "Grouped bar chart"
        case .stackedBar: return "Stacked bar chart"
        case .line: return "Line chart"
        case .area: return "Area chart"
        case .donut: return "Donut chart"
        case .pie: return "Pie chart"
        case .kpi: return "KPI metrics"
        case .table: return "Data table"
        }
    }
}

/// Direction indicator for a KPI metric delta.
public enum GoatKPITrend: String, Sendable, Equatable, Hashable {
    case up
    case down
    case neutral
}

/// Single KPI tile inside a `kpi` chart-json specification.
public struct GoatKPIItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let numericValue: Double?
    public let formattedValue: String
    public let delta: String?
    public let trend: GoatKPITrend
    public let subtitle: String?

    public init(
        id: String,
        label: String,
        numericValue: Double?,
        formattedValue: String,
        delta: String? = nil,
        trend: GoatKPITrend = .neutral,
        subtitle: String? = nil
    ) {
        self.id = id
        self.label = label
        self.numericValue = numericValue
        self.formattedValue = formattedValue
        self.delta = delta
        self.trend = trend
        self.subtitle = subtitle
    }
}

/// Normalized numeric data series for cartesian and radial charts.
public struct GoatChartSeries: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let values: [Double?]
    public let hexColor: String?
    public let colorIndex: Int
    public let valuePrefix: String?
    public let valueSuffix: String?

    public init(
        id: String,
        name: String,
        values: [Double?],
        hexColor: String? = nil,
        colorIndex: Int = 0,
        valuePrefix: String? = nil,
        valueSuffix: String? = nil
    ) {
        self.id = id
        self.name = name
        self.values = values
        self.hexColor = hexColor
        self.colorIndex = colorIndex
        self.valuePrefix = valuePrefix
        self.valueSuffix = valueSuffix
    }
}

/// Normalized, bounds-checked GOAT `chart-json` specification safe to render without throwing.
public struct GoatChartSpec: Sendable, Equatable, Hashable {
    public let kind: GoatChartKind
    public let title: String?
    public let subtitle: String?
    public let footer: String?
    public let unit: String?
    public let format: String?
    public let xLabel: String?
    public let yLabel: String?
    public let showValues: Bool
    public let showLegend: Bool
    public let labels: [String]
    public let series: [GoatChartSeries]
    public let kpiItems: [GoatKPIItem]
    public let tableColumns: [String]
    public let tableRows: [[String]]

    public init(
        kind: GoatChartKind,
        title: String? = nil,
        subtitle: String? = nil,
        footer: String? = nil,
        unit: String? = nil,
        format: String? = nil,
        xLabel: String? = nil,
        yLabel: String? = nil,
        showValues: Bool = false,
        showLegend: Bool = false,
        labels: [String] = [],
        series: [GoatChartSeries] = [],
        kpiItems: [GoatKPIItem] = [],
        tableColumns: [String] = [],
        tableRows: [[String]] = []
    ) {
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.footer = footer
        self.unit = unit
        self.format = format
        self.xLabel = xLabel
        self.yLabel = yLabel
        self.showValues = showValues
        self.showLegend = showLegend
        self.labels = labels
        self.series = series
        self.kpiItems = kpiItems
        self.tableColumns = tableColumns
        self.tableRows = tableRows
    }
}

/// Non-throwing result returned by `GoatChartParser.parse`.
public enum GoatChartParseResult: Sendable, Equatable {
    case success(GoatChartSpec, repaired: Bool)
    case fallback(reason: String, rawJSON: String)
}

/// Compact, tabular-friendly numeric formatter matching `@goat2/shared/chartJson` `formatChartValue`.
public enum GoatChartValueFormatter {
    public static func format(
        _ value: Double,
        unit: String? = nil,
        format: String? = nil,
        prefix: String? = nil,
        suffix: String? = nil
    ) -> String {
        guard value.isFinite else { return "—" }

        let absVal = abs(value)
        let numStr: String
        if absVal >= 1e15 {
            numStr = String(format: "%.2e", value)
        } else if absVal >= 1_000_000_000 {
            numStr = trimDecimal(value / 1_000_000_000, maxPlaces: 2) + "B"
        } else if absVal >= 1_000_000 {
            numStr = trimDecimal(value / 1_000_000, maxPlaces: 2) + "M"
        } else if absVal >= 10_000 {
            numStr = trimDecimal(value / 1_000, maxPlaces: 1) + "K"
        } else if value.rounded() == value && absVal < 1_000_000_000 {
            numStr = formatInteger(Int64(value.rounded()))
        } else if absVal >= 100 {
            numStr = String(format: "%.1f", value)
        } else if absVal >= 1 {
            numStr = trimDecimal(value, maxPlaces: 2)
        } else {
            numStr = trimDecimal(value, maxPlaces: 3)
        }

        let resolvedPrefix = prefix ?? ""
        let resolvedSuffix = suffix ?? ""
        if !resolvedPrefix.isEmpty || !resolvedSuffix.isEmpty {
            return "\(resolvedPrefix)\(numStr)\(resolvedSuffix)"
        }

        let effectiveUnit: String?
        if let unit, !unit.isEmpty {
            effectiveUnit = unit
        } else if let format = format?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            switch format {
            case "percent", "percentage", "%":
                effectiveUnit = "%"
            case "currency", "usd", "$":
                effectiveUnit = "$"
            case "krw", "₩":
                effectiveUnit = "₩"
            case "eur", "€":
                effectiveUnit = "€"
            default:
                effectiveUnit = nil
            }
        } else {
            effectiveUnit = nil
        }

        guard let effectiveUnit, !effectiveUnit.isEmpty else {
            return numStr
        }

        if effectiveUnit == "%" || effectiveUnit == "°" || effectiveUnit == "°C" || effectiveUnit == "°F" || effectiveUnit == "K" {
            return "\(numStr)\(effectiveUnit)"
        }
        if effectiveUnit == "$" || effectiveUnit == "€" || effectiveUnit == "£" || effectiveUnit == "¥" || effectiveUnit == "₩" {
            if value < 0 {
                let unsigned = numStr.hasPrefix("-") ? String(numStr.dropFirst()) : numStr
                return "-\(effectiveUnit)\(unsigned)"
            }
            return "\(effectiveUnit)\(numStr)"
        }
        return "\(numStr) \(effectiveUnit)"
    }

    private static func trimDecimal(_ value: Double, maxPlaces: Int) -> String {
        let formatted = String(format: "%.\(maxPlaces)f", value)
        guard formatted.contains(".") else { return formatted }
        var out = formatted
        while out.hasSuffix("0") {
            out.removeLast()
        }
        if out.hasSuffix(".") {
            out.removeLast()
        }
        return out == "-0" ? "0" : out
    }

    private static func formatInteger(_ value: Int64) -> String {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.locale = Locale(identifier: "en_US_POSIX")
        return formatter.string(from: NSNumber(value: value)) ?? String(value)
    }
}

/// Strict, bounds-checked `chart-json` parser with streaming partial-JSON repair and safe fallback.
public enum GoatChartParser {
    public static let maxBytes = 64 * 1024
    public static let maxSeries = 12
    public static let maxPoints = 500
    public static let maxPieSlices = 24
    public static let maxTitleChars = 120
    public static let maxLabelChars = 48
    public static let maxTableRows = 100
    public static let maxTableColumns = 12

    /// Upper bound preventing `hi - lo` Double overflow when computing chart ticks and coordinates.
    public static let maxRepresentableMagnitude: Double = 1e150

    private static let paletteColorCount = 6

    public static func parse(_ rawJSON: String, streaming: Bool = false) -> GoatChartParseResult {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .fallback(reason: "Empty chart-json block", rawJSON: rawJSON)
        }
        guard trimmed.utf8.count <= maxBytes else {
            return .fallback(reason: "Chart JSON exceeds \(maxBytes) byte limit", rawJSON: rawJSON)
        }

        if let object = decodeJSONObject(trimmed) {
            return normalize(object, rawJSON: rawJSON, repaired: false)
        }

        if streaming, let repairedJSON = tryRepairPartialJSON(trimmed), let object = decodeJSONObject(repairedJSON) {
            return normalize(object, rawJSON: rawJSON, repaired: true)
        }

        return .fallback(reason: "Invalid chart-json syntax", rawJSON: rawJSON)
    }

    /// Best-effort O(n) partial JSON repair for streaming `chart-json` fences.
    public static func tryRepairPartialJSON(_ raw: String) -> String? {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = input.first, first == "{" || first == "[" else {
            return nil
        }

        var inString = false
        var escaped = false
        for ch in input {
            if inString {
                if escaped {
                    escaped = false
                } else if ch == "\\" {
                    escaped = true
                } else if ch == "\"" {
                    inString = false
                }
            } else if ch == "\"" {
                inString = true
            }
        }

        var candidate = input
        if inString {
            if escaped && !candidate.isEmpty {
                candidate.removeLast()
            }
            candidate.append("\"")
        }

        for _ in 0..<4 {
            let previous = candidate
            candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            if candidate.hasSuffix(",") {
                candidate.removeLast()
            } else if candidate.hasSuffix(":") {
                candidate.removeLast()
                candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
                if candidate.hasSuffix("\""), let openQuote = candidate.dropLast().lastIndex(of: "\"") {
                    candidate = String(candidate[..<openQuote]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if candidate.hasSuffix(",") {
                        candidate.removeLast()
                    }
                }
            } else if candidate.hasSuffix(".") || candidate.hasSuffix("-") {
                candidate.removeLast()
            }
            if candidate == previous {
                break
            }
        }

        var stack: [Character] = []
        inString = false
        escaped = false
        for ch in candidate {
            if inString {
                if escaped {
                    escaped = false
                } else if ch == "\\" {
                    escaped = true
                } else if ch == "\"" {
                    inString = false
                }
            } else if ch == "\"" {
                inString = true
            } else if ch == "{" || ch == "[" {
                stack.append(ch)
            } else if ch == "}" || ch == "]" {
                let expected: Character = ch == "}" ? "{" : "["
                if stack.last == expected {
                    stack.removeLast()
                }
            }
        }
        if inString {
            candidate.append("\"")
        }
        for opener in stack.reversed() {
            candidate.append(opener == "{" ? "}" : "]")
        }
        return candidate
    }

    private static func decodeJSONObject(_ text: String) -> [String: Any]? {
        guard let data = text.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]),
              let dict = parsed as? [String: Any] else {
            return nil
        }
        return dict
    }

    private static func normalize(_ obj: [String: Any], rawJSON: String, repaired: Bool) -> GoatChartParseResult {
        let meta = obj["meta"] as? [String: Any]
        guard let kind = resolveKind(
            rawKind: obj["kind"] ?? obj["type"] ?? obj["chartType"],
            rawOrientation: obj["orientation"],
            rawLayout: obj["layout"],
            rawHorizontal: obj["horizontal"]
        ) else {
            return .fallback(reason: "Unsupported or missing chart kind", rawJSON: rawJSON)
        }

        let title = clampString(obj["title"] ?? meta?["title"], maxChars: maxTitleChars)
        let subtitle = clampString(
            obj["subtitle"] ?? obj["description"] ?? meta?["subtitle"] ?? meta?["description"],
            maxChars: maxTitleChars
        )
        let footer = clampString(obj["footer"] ?? meta?["footer"], maxChars: maxTitleChars)
        let unit = clampString(obj["unit"] ?? obj["valueSuffix"] ?? meta?["unit"], maxChars: maxLabelChars)
        let format = clampString(obj["format"] ?? meta?["format"], maxChars: maxLabelChars)
        let xLabel = clampString(obj["xLabel"] ?? obj["xAxisLabel"] ?? meta?["xAxisLabel"], maxChars: maxLabelChars)
        let yLabel = clampString(obj["yLabel"] ?? obj["yAxisLabel"] ?? meta?["yAxisLabel"], maxChars: maxLabelChars)
        let showValues = readExplicitBool(obj["showValues"]) ?? false
        let explicitLegend = readExplicitBool(obj["showLegend"])

        if kind == .kpi {
            return normalizeKPI(
                obj: obj,
                title: title,
                subtitle: subtitle,
                footer: footer,
                unit: unit,
                format: format,
                rawJSON: rawJSON,
                repaired: repaired
            )
        }

        if kind == .table {
            return normalizeTable(
                obj: obj,
                title: title,
                subtitle: subtitle,
                footer: footer,
                unit: unit,
                format: format,
                rawJSON: rawJSON,
                repaired: repaired
            )
        }

        let xKey = clampString(obj["xKey"] ?? obj["nameKey"] ?? obj["labelKey"], maxChars: maxLabelChars)
        let yKey = clampString(obj["yKey"] ?? obj["valueKey"], maxChars: maxLabelChars)

        var labels: [String] = []
        if let rawLabels = obj["labels"] as? [Any] {
            labels = rawLabels.prefix(maxPoints).enumerated().map { idx, item in
                if let str = clampString(item, maxChars: maxLabelChars) {
                    return str
                }
                if let num = readFiniteDouble(item) {
                    return GoatChartValueFormatter.format(num)
                }
                return "#\(idx + 1)"
            }
        }

        let rawDataArray = obj["data"] as? [Any]
        let rawDataObjects = rawDataArray?.compactMap { $0 as? [String: Any] }
        let hasObjectDataRows = (rawDataObjects?.isEmpty == false)
        let rawSeries = (obj["series"] as? [Any])?.compactMap { $0 as? [String: Any] }
        let rawSlices = (obj["slices"] as? [Any])?.compactMap { $0 as? [String: Any] }

        var series: [GoatChartSeries] = []

        if hasObjectDataRows, let rawData = rawDataObjects {
            let rows = Array(rawData.prefix(maxPoints))
            let firstRow = rows[0]
            let firstKeys = firstRow.keys.sorted()

            let resolvedXKey = xKey
                ?? preferredXKey(in: firstRow)
                ?? firstKeys.first(where: { firstRow[$0] is String })
                ?? firstKeys.first

            if labels.isEmpty, let resolvedXKey {
                labels = rows.enumerated().map { idx, row in
                    if let s = clampString(row[resolvedXKey], maxChars: maxLabelChars) {
                        return s
                    }
                    if let n = readFiniteDouble(row[resolvedXKey]) {
                        return GoatChartValueFormatter.format(n)
                    }
                    return "#\(idx + 1)"
                }
            }

            if let rawSeries, !rawSeries.isEmpty {
                for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                    let dataKey = clampString(entry["dataKey"] ?? entry["key"] ?? entry["yKey"], maxChars: maxLabelChars)
                    let name = clampString(entry["name"] ?? entry["label"] ?? dataKey, maxChars: maxLabelChars) ?? "Series \(sIdx + 1)"
                    let hexColor = sanitizeHexColor(entry["color"])
                    let prefix = clampString(entry["valuePrefix"], maxChars: 16)
                    let suffix = clampString(entry["valueSuffix"], maxChars: 16)
                    let values: [Double?] = rows.map { row in
                        guard let dataKey else { return nil }
                        return readFiniteDouble(row[dataKey])
                    }
                    series.append(
                        GoatChartSeries(
                            id: "series-\(sIdx)",
                            name: name,
                            values: values,
                            hexColor: hexColor,
                            colorIndex: sIdx % paletteColorCount,
                            valuePrefix: prefix,
                            valueSuffix: suffix
                        )
                    )
                }
            } else {
                let resolvedYKey = yKey
                    ?? preferredYKey(in: firstRow, excluding: resolvedXKey)
                if let resolvedYKey {
                    let values = rows.map { readFiniteDouble($0[resolvedYKey]) }
                    series.append(
                        GoatChartSeries(
                            id: "series-0",
                            name: yLabel ?? clampString(resolvedYKey, maxChars: maxLabelChars) ?? "Value",
                            values: values,
                            hexColor: sanitizeHexColor(obj["color"]),
                            colorIndex: 0
                        )
                    )
                }
            }
        } else if let rawSlices, !rawSlices.isEmpty, (kind == .pie || kind == .donut) {
            var sliceLabels: [String] = []
            var sliceValues: [Double?] = []
            for (idx, slice) in rawSlices.prefix(maxPoints).enumerated() {
                sliceLabels.append(clampString(slice["label"] ?? slice["name"], maxChars: maxLabelChars) ?? "#\(idx + 1)")
                sliceValues.append(readFiniteDouble(slice["value"]))
            }
            labels = sliceLabels
            series.append(
                GoatChartSeries(
                    id: "series-0",
                    name: title ?? "Share",
                    values: sliceValues,
                    colorIndex: 0
                )
            )
        } else if let rawSeries, !rawSeries.isEmpty {
            for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                let name = clampString(entry["name"] ?? entry["label"], maxChars: maxLabelChars) ?? "Series \(sIdx + 1)"
                let hexColor = sanitizeHexColor(entry["color"])
                let prefix = clampString(entry["valuePrefix"], maxChars: 16)
                let suffix = clampString(entry["valueSuffix"], maxChars: 16)
                let rawValues = (entry["values"] ?? entry["data"] ?? entry["points"]) as? [Any] ?? []
                let values = parseSeriesValues(rawValues, xKey: xKey, yKey: yKey, fallbackLabels: &labels)
                series.append(
                    GoatChartSeries(
                        id: "series-\(sIdx)",
                        name: name,
                        values: values,
                        hexColor: hexColor,
                        colorIndex: sIdx % paletteColorCount,
                        valuePrefix: prefix,
                        valueSuffix: suffix
                    )
                )
            }
        } else if let rawValues = (obj["values"] as? [Any]) ?? (obj["points"] as? [Any]) ?? rawDataArray, !rawValues.isEmpty {
            let values = parseSeriesValues(rawValues, xKey: xKey, yKey: yKey, fallbackLabels: &labels)
            series.append(
                GoatChartSeries(
                    id: "series-0",
                    name: yLabel ?? title ?? "Value",
                    values: values,
                    hexColor: sanitizeHexColor(obj["color"]),
                    colorIndex: 0
                )
            )
        }

        if kind == .pie || kind == .donut {
            guard let first = series.first else {
                return .fallback(reason: "Radial chart requires numeric values", rawJSON: rawJSON)
            }
            let count = max(labels.count, first.values.count)
            var pairs: [(String, Double)] = []
            for idx in 0..<count {
                let value = (idx < first.values.count ? first.values[idx] : nil) ?? 0
                let clamped = value > 0 ? value : 0
                let label = idx < labels.count ? labels[idx] : "#\(idx + 1)"
                pairs.append((label, clamped))
            }
            guard pairs.contains(where: { $0.1 > 0 }) else {
                return .fallback(reason: "Radial chart has no positive values", rawJSON: rawJSON)
            }
            if pairs.count > maxPieSlices {
                let head = Array(pairs.prefix(maxPieSlices - 1))
                let otherSum = pairs.dropFirst(maxPieSlices - 1).reduce(0.0) { $0 + $1.1 }
                pairs = otherSum > 0 ? head + [("Other", otherSum)] : head
            }
            labels = pairs.map(\.0)
            series = [
                GoatChartSeries(
                    id: first.id,
                    name: first.name,
                    values: pairs.map { Optional($0.1) },
                    hexColor: first.hexColor,
                    colorIndex: first.colorIndex,
                    valuePrefix: first.valuePrefix,
                    valueSuffix: first.valueSuffix
                )
            ]
        } else {
            let maxLen = min(maxPoints, max(labels.count, series.map(\.values.count).max() ?? 0))
            guard maxLen > 0, !series.isEmpty else {
                return .fallback(reason: "Chart has no data series", rawJSON: rawJSON)
            }
            while labels.count < maxLen {
                labels.append("#\(labels.count + 1)")
            }
            if labels.count > maxLen {
                labels = Array(labels.prefix(maxLen))
            }
            series = series.map { entry in
                if entry.values.count == maxLen { return entry }
                var padded = Array(entry.values.prefix(maxLen))
                while padded.count < maxLen {
                    padded.append(nil)
                }
                return GoatChartSeries(
                    id: entry.id,
                    name: entry.name,
                    values: padded,
                    hexColor: entry.hexColor,
                    colorIndex: entry.colorIndex,
                    valuePrefix: entry.valuePrefix,
                    valueSuffix: entry.valueSuffix
                )
            }
        }

        // Guard against extreme magnitudes whose span would overflow Double arithmetic during layout.
        let allValues = series.flatMap { $0.values.compactMap { $0 } }
        guard !allValues.isEmpty else {
            return .fallback(reason: "Chart contains no finite numeric values", rawJSON: rawJSON)
        }
        if allValues.contains(where: { !$0.isFinite || abs($0) > maxRepresentableMagnitude }) {
            return .fallback(reason: "Chart contains out-of-range numeric values", rawJSON: rawJSON)
        }
        if let lo = allValues.min(), let hi = allValues.max(), !(hi - lo).isFinite {
            return .fallback(reason: "Chart value span is not representable", rawJSON: rawJSON)
        }

        let defaultLegend = (kind == .pie || kind == .donut || series.count > 1)
        let showLegend = explicitLegend ?? defaultLegend

        let spec = GoatChartSpec(
            kind: kind,
            title: title,
            subtitle: subtitle,
            footer: footer,
            unit: unit,
            format: format,
            xLabel: xLabel,
            yLabel: yLabel,
            showValues: showValues,
            showLegend: showLegend,
            labels: labels,
            series: series
        )
        return .success(spec, repaired: repaired)
    }

    private static func normalizeKPI(
        obj: [String: Any],
        title: String?,
        subtitle: String?,
        footer: String?,
        unit: String?,
        format: String?,
        rawJSON: String,
        repaired: Bool
    ) -> GoatChartParseResult {
        var items: [GoatKPIItem] = []

        let rawItems = (obj["items"] ?? obj["metrics"] ?? obj["kpis"] ?? obj["data"]) as? [Any]
        if let rawItems {
            for (idx, element) in rawItems.prefix(12).enumerated() {
                guard let dict = element as? [String: Any] else { continue }
                let label = clampString(dict["label"] ?? dict["title"] ?? dict["name"], maxChars: maxLabelChars) ?? "Metric \(idx + 1)"
                let itemUnit = clampString(dict["unit"], maxChars: 16) ?? unit
                let itemFormat = clampString(dict["format"], maxChars: 24) ?? format
                let numeric = readFiniteDouble(dict["value"])
                let formattedValue: String
                if let numeric {
                    formattedValue = GoatChartValueFormatter.format(numeric, unit: itemUnit, format: itemFormat)
                } else if let textValue = clampString(dict["value"] ?? dict["formattedValue"], maxChars: maxLabelChars) {
                    formattedValue = textValue
                } else {
                    continue
                }
                let delta = clampString(dict["delta"] ?? dict["change"], maxChars: 24)
                let trend = parseTrend(dict["trend"], fallbackDelta: delta)
                let itemSubtitle = clampString(dict["subtitle"] ?? dict["caption"], maxChars: maxLabelChars)
                items.append(
                    GoatKPIItem(
                        id: "kpi-\(idx)",
                        label: label,
                        numericValue: numeric,
                        formattedValue: formattedValue,
                        delta: delta,
                        trend: trend,
                        subtitle: itemSubtitle
                    )
                )
            }
        } else if let numeric = readFiniteDouble(obj["value"]) {
            let label = clampString(obj["label"], maxChars: maxLabelChars) ?? title ?? "Value"
            let delta = clampString(obj["delta"] ?? obj["change"], maxChars: 24)
            let trend = parseTrend(obj["trend"], fallbackDelta: delta)
            items.append(
                GoatKPIItem(
                    id: "kpi-0",
                    label: label,
                    numericValue: numeric,
                    formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format),
                    delta: delta,
                    trend: trend,
                    subtitle: subtitle
                )
            )
        } else if let rawLabels = obj["labels"] as? [Any],
                  let rawValues = (obj["values"] as? [Any]) ?? ((obj["series"] as? [[String: Any]])?.first?["values"] as? [Any]) {
            let count = min(12, min(rawLabels.count, rawValues.count))
            for idx in 0..<count {
                guard let numeric = readFiniteDouble(rawValues[idx]) else { continue }
                let label = clampString(rawLabels[idx], maxChars: maxLabelChars) ?? "Metric \(idx + 1)"
                items.append(
                    GoatKPIItem(
                        id: "kpi-\(idx)",
                        label: label,
                        numericValue: numeric,
                        formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format)
                    )
                )
            }
        }

        guard !items.isEmpty else {
            return .fallback(reason: "KPI chart contains no valid metrics", rawJSON: rawJSON)
        }

        return .success(
            GoatChartSpec(
                kind: .kpi,
                title: title,
                subtitle: subtitle,
                footer: footer,
                unit: unit,
                format: format,
                kpiItems: items
            ),
            repaired: repaired
        )
    }

    private static func normalizeTable(
        obj: [String: Any],
        title: String?,
        subtitle: String?,
        footer: String?,
        unit: String?,
        format: String?,
        rawJSON: String,
        repaired: Bool
    ) -> GoatChartParseResult {
        var columns: [String] = []
        var rows: [[String]] = []

        if let rawColumns = obj["columns"] as? [Any] {
            columns = rawColumns.prefix(maxTableColumns).enumerated().map { idx, item in
                clampString(item, maxChars: maxLabelChars) ?? "Col \(idx + 1)"
            }
        }

        if let rawRows = obj["rows"] as? [[Any]], !rawRows.isEmpty {
            rows = rawRows.prefix(maxTableRows).map { row in
                row.prefix(maxTableColumns).map { stringifyTableCell($0, unit: nil) }
            }
            if columns.isEmpty, let colCount = rows.first?.count {
                columns = (0..<colCount).map { "Col \($0 + 1)" }
            }
        } else if let rawData = (obj["data"] as? [Any])?.compactMap({ $0 as? [String: Any] }), !rawData.isEmpty {
            if columns.isEmpty {
                let firstKeys = rawData[0].keys.sorted()
                columns = Array(firstKeys.prefix(maxTableColumns))
            }
            rows = rawData.prefix(maxTableRows).map { dict in
                columns.map { key in
                    stringifyTableCell(dict[key], unit: nil)
                }
            }
        }

        guard !columns.isEmpty, !rows.isEmpty else {
            return .fallback(reason: "Table chart has no rows or columns", rawJSON: rawJSON)
        }

        return .success(
            GoatChartSpec(
                kind: .table,
                title: title,
                subtitle: subtitle,
                footer: footer,
                unit: unit,
                format: format,
                tableColumns: columns,
                tableRows: rows
            ),
            repaired: repaired
        )
    }

    private static func stringifyTableCell(_ value: Any?, unit: String?) -> String {
        if let boolVal = readExplicitBool(value) {
            return boolVal ? "Yes" : "No"
        }
        if let num = readFiniteDouble(value) {
            return GoatChartValueFormatter.format(num, unit: unit)
        }
        if let str = clampString(value, maxChars: maxLabelChars) {
            return str
        }
        return "—"
    }

    private static func parseTrend(_ raw: Any?, fallbackDelta: String?) -> GoatKPITrend {
        if let str = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            switch str {
            case "up", "positive", "good":
                return .up
            case "down", "negative", "bad":
                return .down
            default:
                return .neutral
            }
        }
        if let delta = fallbackDelta {
            if delta.hasPrefix("+") { return .up }
            if delta.hasPrefix("-") { return .down }
        }
        return .neutral
    }

    private static func parseSeriesValues(
        _ rawValues: [Any],
        xKey: String?,
        yKey: String?,
        fallbackLabels: inout [String]
    ) -> [Double?] {
        var result: [Double?] = []
        var extractedLabels: [String] = []
        for (idx, item) in rawValues.prefix(maxPoints).enumerated() {
            if let num = readFiniteDouble(item) {
                result.append(num)
            } else if let dict = item as? [String: Any] {
                let y = readFiniteDouble(dict[yKey ?? "y"] ?? dict["value"])
                result.append(y)
                if fallbackLabels.isEmpty {
                    let lbl = clampString(dict[xKey ?? "label"] ?? dict["x"] ?? dict["name"], maxChars: maxLabelChars) ?? "#\(idx + 1)"
                    extractedLabels.append(lbl)
                }
            } else if item is NSNull {
                result.append(nil)
            } else {
                result.append(nil)
            }
        }
        if fallbackLabels.isEmpty && !extractedLabels.isEmpty {
            fallbackLabels = extractedLabels
        }
        return result
    }

    private static func resolveKind(
        rawKind: Any?,
        rawOrientation: Any?,
        rawLayout: Any?,
        rawHorizontal: Any?
    ) -> GoatChartKind? {
        guard let str = rawKind as? String else { return nil }
        let normalized = str
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "_", with: "-")
            .replacingOccurrences(of: " ", with: "-")

        let isHorizontalFlag =
            ((rawOrientation as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "horizontal")
            || (readExplicitBool(rawHorizontal) == true)
            || ((rawLayout as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "vertical")

        switch normalized {
        case "bar", "column":
            return isHorizontalFlag ? .horizontalBar : .bar
        case "horizontal-bar", "horizontalbar", "hbar":
            return .horizontalBar
        case "grouped-bar", "groupedbar", "grouped-column", "groupedcolumn", "grouped":
            return .groupedBar
        case "stacked-bar", "stackedbar", "stacked-column", "stackedcolumn", "stacked":
            return .stackedBar
        case "line":
            return .line
        case "area":
            return .area
        case "donut", "doughnut":
            return .donut
        case "pie":
            return .pie
        case "kpi", "metric", "stat", "stats":
            return .kpi
        case "table":
            return .table
        default:
            return nil
        }
    }

    private static func preferredXKey(in row: [String: Any]) -> String? {
        let candidates = ["label", "name", "category", "x", "date", "month", "quarter"]
        for key in candidates {
            if let matched = row.keys.first(where: { $0.lowercased() == key }) {
                return matched
            }
        }
        return nil
    }

    private static func preferredYKey(in row: [String: Any], excluding xKey: String?) -> String? {
        let preferred = ["value", "y", "count", "amount", "total", "score"]
        for candidate in preferred {
            if let matched = row.keys.first(where: { $0.lowercased() == candidate && $0 != xKey }),
               readFiniteDouble(row[matched]) != nil {
                return matched
            }
        }
        return row.keys.sorted().first { key in
            key != xKey && readFiniteDouble(row[key]) != nil
        }
    }

    /// Distinguishes genuine JSON booleans (`CFBoolean`) from numeric `0`/`1` (`NSNumber`).
    private static func readExplicitBool(_ value: Any?) -> Bool? {
        guard let value else { return nil }
        if let number = value as? NSNumber {
            guard CFGetTypeID(number) == CFBooleanGetTypeID() else {
                return nil
            }
            return number.boolValue
        }
        return nil
    }

    /// Reads finite numeric JSON values while accepting numeric `0` and `1` and rejecting JSON booleans.
    private static func readFiniteDouble(_ value: Any?) -> Double? {
        guard let value else { return nil }
        if let number = value as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                return nil
            }
            let doubleVal = number.doubleValue
            return doubleVal.isFinite ? doubleVal : nil
        }
        if let str = value as? String {
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty, let parsed = Double(trimmed), parsed.isFinite {
                return parsed
            }
        }
        return nil
    }

    private static func clampString(_ value: Any?, maxChars: Int) -> String? {
        guard let str = value as? String else { return nil }
        let collapsed = str
            .components(separatedBy: .whitespacesAndNewlines)
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        guard !collapsed.isEmpty else { return nil }
        return collapsed.count > maxChars ? String(collapsed.prefix(maxChars)) : collapsed
    }

    private static func sanitizeHexColor(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        let pattern = #"^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})$"#
        guard let regex = try? NSRegularExpression(pattern: pattern),
              regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil else {
            return nil
        }
        return trimmed
    }
}
