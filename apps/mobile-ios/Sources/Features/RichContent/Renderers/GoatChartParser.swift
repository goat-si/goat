import Foundation

// MARK: - GOAT chart-json Schema & Strict Safe Parser

/// Canonical GOAT `chart-json` visual kinds matching RN `NativeChartCard` and `html.render`.
public enum GoatChartKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case bar, horizontalBar, groupedBar, stackedBar, line, area, donut, pie, kpi, table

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

public enum GoatKPITrend: String, Sendable, Equatable, Hashable { case up, down, neutral }

public struct GoatKPIItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let numericValue: Double?
    public let formattedValue: String
    public let delta: String?
    public let trend: GoatKPITrend
    public let subtitle: String?

    public init(
        id: String, label: String, numericValue: Double?, formattedValue: String,
        delta: String? = nil, trend: GoatKPITrend = .neutral, subtitle: String? = nil
    ) {
        self.id = id; self.label = label; self.numericValue = numericValue
        self.formattedValue = formattedValue; self.delta = delta; self.trend = trend; self.subtitle = subtitle
    }
}

public struct GoatChartSeries: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let values: [Double?]
    public let hexColor: String?
    public let colorIndex: Int
    public let valuePrefix: String?
    public let valueSuffix: String?

    public init(
        id: String, name: String, values: [Double?], hexColor: String? = nil,
        colorIndex: Int = 0, valuePrefix: String? = nil, valueSuffix: String? = nil
    ) {
        self.id = id; self.name = name; self.values = values; self.hexColor = hexColor
        self.colorIndex = colorIndex; self.valuePrefix = valuePrefix; self.valueSuffix = valueSuffix
    }
}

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
        kind: GoatChartKind, title: String? = nil, subtitle: String? = nil, footer: String? = nil,
        unit: String? = nil, format: String? = nil, xLabel: String? = nil, yLabel: String? = nil,
        showValues: Bool = false, showLegend: Bool = false, labels: [String] = [],
        series: [GoatChartSeries] = [], kpiItems: [GoatKPIItem] = [],
        tableColumns: [String] = [], tableRows: [[String]] = []
    ) {
        self.kind = kind; self.title = title; self.subtitle = subtitle; self.footer = footer
        self.unit = unit; self.format = format; self.xLabel = xLabel; self.yLabel = yLabel
        self.showValues = showValues; self.showLegend = showLegend; self.labels = labels
        self.series = series; self.kpiItems = kpiItems; self.tableColumns = tableColumns; self.tableRows = tableRows
    }
}

public enum GoatChartParseResult: Sendable, Equatable {
    case success(GoatChartSpec, repaired: Bool)
    case fallback(reason: String, rawJSON: String)
}

/// Compact, tabular-friendly numeric formatter matching `@goat2/shared/chartJson` `formatChartValue`.
public enum GoatChartValueFormatter {
    private static let integerFormatter: NumberFormatter = {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.locale = Locale(identifier: "en_US_POSIX")
        return formatter
    }()

    public static func format(
        _ value: Double, unit: String? = nil, format: String? = nil, prefix: String? = nil, suffix: String? = nil
    ) -> String {
        guard value.isFinite else { return "—" }
        let absVal = abs(value)
        let numStr: String
        if absVal >= 1e15 { numStr = String(format: "%.2e", value) }
        else if absVal >= 1_000_000_000 { numStr = trimDecimal(value / 1_000_000_000, maxPlaces: 2) + "B" }
        else if absVal >= 1_000_000 { numStr = trimDecimal(value / 1_000_000, maxPlaces: 2) + "M" }
        else if absVal >= 10_000 { numStr = trimDecimal(value / 1_000, maxPlaces: 1) + "K" }
        else if value.rounded() == value && absVal < 1_000_000_000 {
            numStr = integerFormatter.string(from: NSNumber(value: Int64(value.rounded()))) ?? String(Int64(value.rounded()))
        } else if absVal >= 100 { numStr = String(format: "%.1f", value) }
        else if absVal >= 1 { numStr = trimDecimal(value, maxPlaces: 2) }
        else { numStr = trimDecimal(value, maxPlaces: 3) }

        let p = prefix ?? "", s = suffix ?? ""
        if !p.isEmpty || !s.isEmpty { return "\(p)\(numStr)\(s)" }

        let effectiveUnit: String?
        if let unit, !unit.isEmpty { effectiveUnit = unit }
        else if let format = format?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            switch format {
            case "percent", "percentage", "%": effectiveUnit = "%"
            case "currency", "usd", "$": effectiveUnit = "$"
            case "krw", "₩": effectiveUnit = "₩"
            case "eur", "€": effectiveUnit = "€"
            default: effectiveUnit = nil
            }
        } else { effectiveUnit = nil }

        guard let effectiveUnit, !effectiveUnit.isEmpty else { return numStr }
        if ["%", "°", "°C", "°F", "K"].contains(effectiveUnit) { return "\(numStr)\(effectiveUnit)" }
        if ["$", "€", "£", "¥", "₩"].contains(effectiveUnit) {
            if value < 0 {
                let unsigned = numStr.hasPrefix("-") ? String(numStr.dropFirst()) : numStr
                return "-\(effectiveUnit)\(unsigned)"
            }
            return "\(effectiveUnit)\(numStr)"
        }
        return "\(numStr) \(effectiveUnit)"
    }

    private static func trimDecimal(_ value: Double, maxPlaces: Int) -> String {
        var out = String(format: "%.\(maxPlaces)f", value)
        guard out.contains(".") else { return out }
        while out.hasSuffix("0") { out.removeLast() }
        if out.hasSuffix(".") { out.removeLast() }
        return out == "-0" ? "0" : out
    }
}

/// Strict, bounds-checked `chart-json` parser backed by Rust `wire_rich_ffi.rs::rich_parse_chart_json`.
public enum GoatChartParser {
    public static let maxBytes = 64 * 1024
    public static let maxSeries = 12
    public static let maxPoints = 500
    public static let maxPieSlices = 24
    public static let maxTitleChars = 120
    public static let maxLabelChars = 48
    public static let maxTableRows = 100
    public static let maxTableColumns = 12
    public static let maxRepresentableMagnitude: Double = 1e150
    private static let paletteColorCount = 6

    public static func parse(_ rawJSON: String, streaming: Bool = false) -> GoatChartParseResult {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .fallback(reason: "Empty chart-json block", rawJSON: rawJSON) }
        guard trimmed.utf8.count <= maxBytes else {
            return .fallback(reason: "Chart JSON exceeds \(maxBytes) byte limit", rawJSON: rawJSON)
        }

        #if canImport(GoatClientCore)
        let rustResult = RustRichContentBridge.parseChartJson(rawJSON, streaming: streaming)
        if case .success = rustResult { return rustResult }
        // Rust owns all cartesian/radial chart kinds; only check KPI / Table extensions if raw JSON specifies them.
        let directObject = decodeJSONObject(trimmed)
        let resolvedObject = directObject ?? (streaming ? tryRepairPartialJSON(trimmed).flatMap(decodeJSONObject) : nil)
        if let object = resolvedObject,
           let extKind = resolveKind(rawKind: object["kind"] ?? object["type"] ?? object["chartType"],
                                     rawOrientation: object["orientation"], rawLayout: object["layout"], rawHorizontal: object["horizontal"]),
           extKind == .kpi || extKind == .table {
            return normalize(object, rawJSON: rawJSON, repaired: directObject == nil)
        }
        return rustResult
        #else
        if let object = decodeJSONObject(trimmed) { return normalize(object, rawJSON: rawJSON, repaired: false) }
        if streaming, let repairedJSON = tryRepairPartialJSON(trimmed), let object = decodeJSONObject(repairedJSON) {
            return normalize(object, rawJSON: rawJSON, repaired: true)
        }
        return .fallback(reason: "Invalid chart-json syntax", rawJSON: rawJSON)
        #endif
    }

    /// Best-effort O(n) partial JSON repair for streaming `chart-json` fences.
    public static func tryRepairPartialJSON(_ raw: String) -> String? {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = input.first, first == "{" || first == "[" else { return nil }
        var inString = false, escaped = false
        for ch in input {
            if inString {
                if escaped { escaped = false } else if ch == "\\" { escaped = true } else if ch == "\"" { inString = false }
            } else if ch == "\"" { inString = true }
        }
        var candidate = input
        if inString {
            if escaped && !candidate.isEmpty { candidate.removeLast() }
            candidate.append("\"")
        }
        for _ in 0..<4 {
            let previous = candidate
            candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            if candidate.hasSuffix(",") { candidate.removeLast() }
            else if candidate.hasSuffix(":") {
                candidate.removeLast()
                candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
                if candidate.hasSuffix("\""), let openQuote = candidate.dropLast().lastIndex(of: "\"") {
                    candidate = String(candidate[..<openQuote]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if candidate.hasSuffix(",") { candidate.removeLast() }
                }
            } else if candidate.hasSuffix(".") || candidate.hasSuffix("-") { candidate.removeLast() }
            if candidate == previous { break }
        }
        var stack: [Character] = []
        inString = false; escaped = false
        for ch in candidate {
            if inString {
                if escaped { escaped = false } else if ch == "\\" { escaped = true } else if ch == "\"" { inString = false }
            } else if ch == "\"" { inString = true }
            else if ch == "{" || ch == "[" { stack.append(ch) }
            else if ch == "}" || ch == "]" {
                if stack.last == (ch == "}" ? "{" : "[") { stack.removeLast() }
            }
        }
        if inString { candidate.append("\"") }
        for opener in stack.reversed() { candidate.append(opener == "{" ? "}" : "]") }
        return candidate
    }

    private static func decodeJSONObject(_ text: String) -> [String: Any]? {
        guard let data = text.data(using: .utf8),
              let dict = (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])) as? [String: Any] else {
            return nil
        }
        return dict
    }

    private static func normalize(_ obj: [String: Any], rawJSON: String, repaired: Bool) -> GoatChartParseResult {
        let meta = obj["meta"] as? [String: Any]
        guard let kind = resolveKind(
            rawKind: obj["kind"] ?? obj["type"] ?? obj["chartType"],
            rawOrientation: obj["orientation"], rawLayout: obj["layout"], rawHorizontal: obj["horizontal"]
        ) else {
            return .fallback(reason: "Unsupported or missing chart kind", rawJSON: rawJSON)
        }

        let title = clampString(obj["title"] ?? meta?["title"], maxChars: maxTitleChars)
        let subtitle = clampString(obj["subtitle"] ?? obj["description"] ?? meta?["subtitle"] ?? meta?["description"], maxChars: maxTitleChars)
        let footer = clampString(obj["footer"] ?? meta?["footer"], maxChars: maxTitleChars)
        let unit = clampString(obj["unit"] ?? obj["valueSuffix"] ?? meta?["unit"], maxChars: maxLabelChars)
        let format = clampString(obj["format"] ?? meta?["format"], maxChars: maxLabelChars)
        let xLabel = clampString(obj["xLabel"] ?? obj["xAxisLabel"] ?? meta?["xAxisLabel"], maxChars: maxLabelChars)
        let yLabel = clampString(obj["yLabel"] ?? obj["yAxisLabel"] ?? meta?["yAxisLabel"], maxChars: maxLabelChars)

        if kind == .kpi {
            return normalizeKPI(obj: obj, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, rawJSON: rawJSON, repaired: repaired)
        }
        if kind == .table {
            return normalizeTable(obj: obj, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, rawJSON: rawJSON, repaired: repaired)
        }

        #if canImport(GoatClientCore)
        return .fallback(reason: "Invalid chart-json syntax", rawJSON: rawJSON)
        #else
        return normalizeCartesianOrRadial(
            obj: obj, kind: kind, title: title, subtitle: subtitle, footer: footer, unit: unit,
            format: format, xLabel: xLabel, yLabel: yLabel, rawJSON: rawJSON, repaired: repaired
        )
        #endif
    }

    #if !canImport(GoatClientCore)
    private static func normalizeCartesianOrRadial(
        obj: [String: Any], kind: GoatChartKind, title: String?, subtitle: String?, footer: String?,
        unit: String?, format: String?, xLabel: String?, yLabel: String?, rawJSON: String, repaired: Bool
    ) -> GoatChartParseResult {
        let showValues = readExplicitBool(obj["showValues"]) ?? false
        let explicitLegend = readExplicitBool(obj["showLegend"])
        let xKey = clampString(obj["xKey"] ?? obj["nameKey"] ?? obj["labelKey"], maxChars: maxLabelChars)
        let yKey = clampString(obj["yKey"] ?? obj["valueKey"], maxChars: maxLabelChars)

        var labels: [String] = (obj["labels"] as? [Any])?.prefix(maxPoints).enumerated().map { idx, item in
            clampString(item, maxChars: maxLabelChars)
                ?? readFiniteDouble(item).map { GoatChartValueFormatter.format($0) }
                ?? "#\(idx + 1)"
        } ?? []

        let rawDataArray = obj["data"] as? [Any]
        let rawDataObjects = rawDataArray?.compactMap { $0 as? [String: Any] }
        let rawSeries = (obj["series"] as? [Any])?.compactMap { $0 as? [String: Any] }
        let rawSlices = (obj["slices"] as? [Any])?.compactMap { $0 as? [String: Any] }
        var series: [GoatChartSeries] = []

        if let rawData = rawDataObjects, !rawData.isEmpty {
            let rows = Array(rawData.prefix(maxPoints))
            let firstRow = rows[0]
            let firstKeys = firstRow.keys.sorted()
            let resolvedXKey = xKey ?? preferredXKey(in: firstRow) ?? firstKeys.first(where: { firstRow[$0] is String }) ?? firstKeys.first
            if labels.isEmpty, let resolvedXKey {
                labels = rows.enumerated().map { idx, row in
                    clampString(row[resolvedXKey], maxChars: maxLabelChars)
                        ?? readFiniteDouble(row[resolvedXKey]).map { GoatChartValueFormatter.format($0) }
                        ?? "#\(idx + 1)"
                }
            }
            if let rawSeries, !rawSeries.isEmpty {
                for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                    let dataKey = clampString(entry["dataKey"] ?? entry["key"] ?? entry["yKey"], maxChars: maxLabelChars)
                    let name = clampString(entry["name"] ?? entry["label"] ?? dataKey, maxChars: maxLabelChars) ?? "Series \(sIdx + 1)"
                    series.append(GoatChartSeries(
                        id: "series-\(sIdx)", name: name,
                        values: rows.map { row in dataKey.flatMap { readFiniteDouble(row[$0]) } },
                        hexColor: sanitizeHexColor(entry["color"]), colorIndex: sIdx % paletteColorCount,
                        valuePrefix: clampString(entry["valuePrefix"], maxChars: 16),
                        valueSuffix: clampString(entry["valueSuffix"], maxChars: 16)
                    ))
                }
            } else if let resolvedYKey = yKey ?? preferredYKey(in: firstRow, excluding: resolvedXKey) {
                series.append(GoatChartSeries(
                    id: "series-0", name: yLabel ?? clampString(resolvedYKey, maxChars: maxLabelChars) ?? "Value",
                    values: rows.map { readFiniteDouble($0[resolvedYKey]) },
                    hexColor: sanitizeHexColor(obj["color"]), colorIndex: 0
                ))
            }
        } else if let rawSlices, !rawSlices.isEmpty, (kind == .pie || kind == .donut) {
            labels = rawSlices.prefix(maxPoints).enumerated().map { idx, slice in
                clampString(slice["label"] ?? slice["name"], maxChars: maxLabelChars) ?? "#\(idx + 1)"
            }
            series.append(GoatChartSeries(id: "series-0", name: title ?? "Share",
                                          values: rawSlices.prefix(maxPoints).map { readFiniteDouble($0["value"]) }, colorIndex: 0))
        } else if let rawSeries, !rawSeries.isEmpty {
            for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                let rawValues = (entry["values"] ?? entry["data"] ?? entry["points"]) as? [Any] ?? []
                series.append(GoatChartSeries(
                    id: "series-\(sIdx)",
                    name: clampString(entry["name"] ?? entry["label"], maxChars: maxLabelChars) ?? "Series \(sIdx + 1)",
                    values: parseSeriesValues(rawValues, xKey: xKey, yKey: yKey, fallbackLabels: &labels),
                    hexColor: sanitizeHexColor(entry["color"]), colorIndex: sIdx % paletteColorCount,
                    valuePrefix: clampString(entry["valuePrefix"], maxChars: 16),
                    valueSuffix: clampString(entry["valueSuffix"], maxChars: 16)
                ))
            }
        } else if let rawValues = (obj["values"] as? [Any]) ?? (obj["points"] as? [Any]) ?? rawDataArray, !rawValues.isEmpty {
            series.append(GoatChartSeries(
                id: "series-0", name: yLabel ?? title ?? "Value",
                values: parseSeriesValues(rawValues, xKey: xKey, yKey: yKey, fallbackLabels: &labels),
                hexColor: sanitizeHexColor(obj["color"]), colorIndex: 0
            ))
        }

        if kind == .pie || kind == .donut {
            guard let first = series.first else { return .fallback(reason: "Radial chart requires numeric values", rawJSON: rawJSON) }
            let count = max(labels.count, first.values.count)
            var pairs: [(String, Double)] = (0..<count).map { idx in
                let v = (idx < first.values.count ? first.values[idx] : nil) ?? 0
                return (idx < labels.count ? labels[idx] : "#\(idx + 1)", v > 0 ? v : 0)
            }
            guard pairs.contains(where: { $0.1 > 0 }) else { return .fallback(reason: "Radial chart has no positive values", rawJSON: rawJSON) }
            if pairs.count > maxPieSlices {
                let head = Array(pairs.prefix(maxPieSlices - 1))
                let otherSum = pairs.dropFirst(maxPieSlices - 1).reduce(0.0) { $0 + $1.1 }
                pairs = otherSum > 0 ? head + [("Other", otherSum)] : head
            }
            labels = pairs.map(\.0)
            series = [GoatChartSeries(id: first.id, name: first.name, values: pairs.map { Optional($0.1) },
                                      hexColor: first.hexColor, colorIndex: first.colorIndex,
                                      valuePrefix: first.valuePrefix, valueSuffix: first.valueSuffix)]
        } else {
            let maxLen = min(maxPoints, max(labels.count, series.map(\.values.count).max() ?? 0))
            guard maxLen > 0, !series.isEmpty else { return .fallback(reason: "Chart has no data series", rawJSON: rawJSON) }
            while labels.count < maxLen { labels.append("#\(labels.count + 1)") }
            labels = Array(labels.prefix(maxLen))
            series = series.map { entry in
                if entry.values.count == maxLen { return entry }
                var padded = Array(entry.values.prefix(maxLen))
                while padded.count < maxLen { padded.append(nil) }
                return GoatChartSeries(id: entry.id, name: entry.name, values: padded, hexColor: entry.hexColor,
                                       colorIndex: entry.colorIndex, valuePrefix: entry.valuePrefix, valueSuffix: entry.valueSuffix)
            }
        }

        let allValues = series.flatMap { $0.values.compactMap { $0 } }
        guard !allValues.isEmpty else { return .fallback(reason: "Chart contains no finite numeric values", rawJSON: rawJSON) }
        if allValues.contains(where: { !$0.isFinite || abs($0) > maxRepresentableMagnitude }) {
            return .fallback(reason: "Chart contains out-of-range numeric values", rawJSON: rawJSON)
        }
        if let lo = allValues.min(), let hi = allValues.max(), !(hi - lo).isFinite {
            return .fallback(reason: "Chart value span is not representable", rawJSON: rawJSON)
        }
        return .success(GoatChartSpec(
            kind: kind, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format,
            xLabel: xLabel, yLabel: yLabel, showValues: showValues,
            showLegend: explicitLegend ?? (kind == .pie || kind == .donut || series.count > 1),
            labels: labels, series: series
        ), repaired: repaired)
    }

    private static func parseSeriesValues(_ rawValues: [Any], xKey: String?, yKey: String?, fallbackLabels: inout [String]) -> [Double?] {
        var result: [Double?] = [], extractedLabels: [String] = []
        for (idx, item) in rawValues.prefix(maxPoints).enumerated() {
            if let num = readFiniteDouble(item) { result.append(num) }
            else if let dict = item as? [String: Any] {
                result.append(readFiniteDouble(dict[yKey ?? "y"] ?? dict["value"]))
                if fallbackLabels.isEmpty {
                    extractedLabels.append(clampString(dict[xKey ?? "label"] ?? dict["x"] ?? dict["name"], maxChars: maxLabelChars) ?? "#\(idx + 1)")
                }
            } else { result.append(nil) }
        }
        if fallbackLabels.isEmpty && !extractedLabels.isEmpty { fallbackLabels = extractedLabels }
        return result
    }

    private static func preferredXKey(in row: [String: Any]) -> String? {
        for key in ["label", "name", "category", "x", "date", "month", "quarter"] {
            if let matched = row.keys.first(where: { $0.lowercased() == key }) { return matched }
        }
        return nil
    }

    private static func preferredYKey(in row: [String: Any], excluding xKey: String?) -> String? {
        for candidate in ["value", "y", "count", "amount", "total", "score"] {
            if let matched = row.keys.first(where: { $0.lowercased() == candidate && $0 != xKey }),
               readFiniteDouble(row[matched]) != nil { return matched }
        }
        return row.keys.sorted().first { $0 != xKey && readFiniteDouble(row[$0]) != nil }
    }

    private static let hexColorRegex = try? NSRegularExpression(pattern: #"^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})$"#)

    private static func sanitizeHexColor(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let regex = hexColorRegex, regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil else { return nil }
        return trimmed
    }
    #endif

    private static func normalizeKPI(
        obj: [String: Any], title: String?, subtitle: String?, footer: String?, unit: String?, format: String?, rawJSON: String, repaired: Bool
    ) -> GoatChartParseResult {
        var items: [GoatKPIItem] = []
        if let rawItems = (obj["items"] ?? obj["metrics"] ?? obj["kpis"] ?? obj["data"]) as? [Any] {
            for (idx, element) in rawItems.prefix(12).enumerated() {
                guard let dict = element as? [String: Any] else { continue }
                let label = clampString(dict["label"] ?? dict["title"] ?? dict["name"], maxChars: maxLabelChars) ?? "Metric \(idx + 1)"
                let itemUnit = clampString(dict["unit"], maxChars: 16) ?? unit
                let itemFormat = clampString(dict["format"], maxChars: 24) ?? format
                let numeric = readFiniteDouble(dict["value"])
                let formattedValue: String
                if let numeric { formattedValue = GoatChartValueFormatter.format(numeric, unit: itemUnit, format: itemFormat) }
                else if let textValue = clampString(dict["value"] ?? dict["formattedValue"], maxChars: maxLabelChars) { formattedValue = textValue }
                else { continue }
                let delta = clampString(dict["delta"] ?? dict["change"], maxChars: 24)
                items.append(GoatKPIItem(id: "kpi-\(idx)", label: label, numericValue: numeric, formattedValue: formattedValue,
                                         delta: delta, trend: parseTrend(dict["trend"], fallbackDelta: delta),
                                         subtitle: clampString(dict["subtitle"] ?? dict["caption"], maxChars: maxLabelChars)))
            }
        } else if let numeric = readFiniteDouble(obj["value"]) {
            let delta = clampString(obj["delta"] ?? obj["change"], maxChars: 24)
            items.append(GoatKPIItem(id: "kpi-0", label: clampString(obj["label"], maxChars: maxLabelChars) ?? title ?? "Value",
                                     numericValue: numeric, formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format),
                                     delta: delta, trend: parseTrend(obj["trend"], fallbackDelta: delta), subtitle: subtitle))
        } else if let rawLabels = obj["labels"] as? [Any],
                  let rawValues = (obj["values"] as? [Any]) ?? ((obj["series"] as? [[String: Any]])?.first?["values"] as? [Any]) {
            for idx in 0..<min(12, min(rawLabels.count, rawValues.count)) {
                guard let numeric = readFiniteDouble(rawValues[idx]) else { continue }
                items.append(GoatKPIItem(id: "kpi-\(idx)", label: clampString(rawLabels[idx], maxChars: maxLabelChars) ?? "Metric \(idx + 1)",
                                         numericValue: numeric, formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format)))
            }
        }
        guard !items.isEmpty else { return .fallback(reason: "KPI chart contains no valid metrics", rawJSON: rawJSON) }
        return .success(GoatChartSpec(kind: .kpi, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, kpiItems: items), repaired: repaired)
    }

    private static func normalizeTable(
        obj: [String: Any], title: String?, subtitle: String?, footer: String?, unit: String?, format: String?, rawJSON: String, repaired: Bool
    ) -> GoatChartParseResult {
        var columns = (obj["columns"] as? [Any])?.prefix(maxTableColumns).enumerated().map { idx, item in
            clampString(item, maxChars: maxLabelChars) ?? "Col \(idx + 1)"
        } ?? []
        var rows: [[String]] = []
        if let rawRows = obj["rows"] as? [[Any]], !rawRows.isEmpty {
            rows = rawRows.prefix(maxTableRows).map { $0.prefix(maxTableColumns).map(stringifyTableCell) }
            if columns.isEmpty, let colCount = rows.first?.count { columns = (0..<colCount).map { "Col \($0 + 1)" } }
        } else if let rawData = (obj["data"] as? [Any])?.compactMap({ $0 as? [String: Any] }), !rawData.isEmpty {
            if columns.isEmpty { columns = Array(rawData[0].keys.sorted().prefix(maxTableColumns)) }
            rows = rawData.prefix(maxTableRows).map { dict in columns.map { stringifyTableCell(dict[$0]) } }
        }
        guard !columns.isEmpty, !rows.isEmpty else { return .fallback(reason: "Table chart has no rows or columns", rawJSON: rawJSON) }
        return .success(GoatChartSpec(kind: .table, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format,
                                      tableColumns: columns, tableRows: rows), repaired: repaired)
    }

    private static func stringifyTableCell(_ value: Any?) -> String {
        if let boolVal = readExplicitBool(value) { return boolVal ? "Yes" : "No" }
        if let num = readFiniteDouble(value) { return GoatChartValueFormatter.format(num) }
        return clampString(value, maxChars: maxLabelChars) ?? "—"
    }

    private static func parseTrend(_ raw: Any?, fallbackDelta: String?) -> GoatKPITrend {
        if let str = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            switch str {
            case "up", "positive", "good": return .up
            case "down", "negative", "bad": return .down
            default: return .neutral
            }
        }
        if let delta = fallbackDelta {
            if delta.hasPrefix("+") { return .up }
            if delta.hasPrefix("-") { return .down }
        }
        return .neutral
    }

    private static func resolveKind(rawKind: Any?, rawOrientation: Any?, rawLayout: Any?, rawHorizontal: Any?) -> GoatChartKind? {
        guard let str = rawKind as? String else { return nil }
        let normalized = str.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            .replacingOccurrences(of: "_", with: "-").replacingOccurrences(of: " ", with: "-")
        let isHorizontal = ((rawOrientation as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "horizontal")
            || (readExplicitBool(rawHorizontal) == true)
            || ((rawLayout as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "vertical")
        switch normalized {
        case "bar", "column": return isHorizontal ? .horizontalBar : .bar
        case "horizontal-bar", "horizontalbar", "hbar": return .horizontalBar
        case "grouped-bar", "groupedbar", "grouped-column", "groupedcolumn", "grouped": return .groupedBar
        case "stacked-bar", "stackedbar", "stacked-column", "stackedcolumn", "stacked": return .stackedBar
        case "line": return .line
        case "area": return .area
        case "donut", "doughnut": return .donut
        case "pie": return .pie
        case "kpi", "metric", "stat", "stats": return .kpi
        case "table": return .table
        default: return nil
        }
    }

    private static func readExplicitBool(_ value: Any?) -> Bool? {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
        return number.boolValue
    }

    private static func readFiniteDouble(_ value: Any?) -> Double? {
        if let number = value as? NSNumber {
            guard CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
            let d = number.doubleValue
            return d.isFinite ? d : nil
        }
        if let str = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !str.isEmpty, let d = Double(str), d.isFinite { return d }
        return nil
    }

    private static func clampString(_ value: Any?, maxChars: Int) -> String? {
        guard let str = value as? String else { return nil }
        let collapsed = str.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        guard !collapsed.isEmpty else { return nil }
        return collapsed.count > maxChars ? String(collapsed.prefix(maxChars)) : collapsed
    }
}
