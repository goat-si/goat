import Foundation

// MARK: - GOAT chart-json Schema & Rust-Backed Parser (`wire_rich_ffi.rs::rich_parse_chart_json`)

/// Canonical GOAT `chart-json` visual kinds matching RN `NativeChartCard` and `html.render`.
public enum GoatChartKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case bar, horizontalBar, groupedBar, stackedBar, line, area, scatter, donut, pie, kpi, table

    public var displayName: String {
        switch self {
        case .bar: return "Bar chart"
        case .horizontalBar: return "Horizontal bar chart"
        case .groupedBar: return "Grouped bar chart"
        case .stackedBar: return "Stacked bar chart"
        case .line: return "Line chart"
        case .area: return "Area chart"
        case .scatter: return "Scatter plot"
        case .donut: return "Donut chart"
        case .pie: return "Pie chart"
        case .kpi: return "KPI metrics"
        case .table: return "Data table"
        }
    }

    func localizedName(locale: Locale) -> String {
        switch self {
        case .bar: return GoatL10n.sourceText("Bar chart", locale: locale)
        case .horizontalBar: return GoatL10n.sourceText("Horizontal bar chart", locale: locale)
        case .groupedBar: return GoatL10n.sourceText("Grouped bar chart", locale: locale)
        case .stackedBar: return GoatL10n.sourceText("Stacked bar chart", locale: locale)
        case .line: return GoatL10n.sourceText("Line chart", locale: locale)
        case .area: return GoatL10n.sourceText("Area chart", locale: locale)
        case .scatter: return GoatL10n.sourceText("Scatter plot", locale: locale)
        case .donut: return GoatL10n.sourceText("Donut chart", locale: locale)
        case .pie: return GoatL10n.sourceText("Pie chart", locale: locale)
        case .kpi: return GoatL10n.sourceText("KPI metrics", locale: locale)
        case .table: return GoatL10n.sourceText("Data table", locale: locale)
        }
    }
}

/// The names a parser gives to series and slices without one, in the app's language. Names written in the chart stay as they are.
enum GoatChartFallbackName {
    static func shown(_ name: String, rawJSON: String) -> String {
        let text: String
        switch name {
        case "Value": text = GoatL10n.sourceText("Value")
        case "Other": text = GoatL10n.sourceText("Other")
        case "Share": text = GoatL10n.sourceTextInContext("chart", "Share")
        case "Points": text = GoatL10n.sourceTextInContext("chart", "Points")
        default:
            guard name.hasPrefix("Series "), let number = Int(name.dropFirst(7)) else { return name }
            text = GoatL10n.sourceText("Series \(number)")
        }
        return rawJSON.contains("\"\(name)\"") ? name : text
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

public struct GoatChartPoint: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let x: Double
    public let y: Double
    public let label: String?

    public init(id: String, x: Double, y: Double, label: String? = nil) {
        self.id = id
        self.x = x
        self.y = y
        self.label = label
    }
}

public struct GoatChartSeries: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let values: [Double?]
    public let points: [GoatChartPoint]
    public let hexColor: String?
    public let colorIndex: Int
    public let valuePrefix: String?
    public let valueSuffix: String?

    public init(
        id: String, name: String, values: [Double?], points: [GoatChartPoint] = [], hexColor: String? = nil,
        colorIndex: Int = 0, valuePrefix: String? = nil, valueSuffix: String? = nil
    ) {
        self.id = id; self.name = name; self.values = values; self.points = points; self.hexColor = hexColor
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
        let f = NumberFormatter(); f.numberStyle = .decimal; f.locale = Locale(identifier: "en_US_POSIX"); return f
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
        else { numStr = trimDecimal(value, maxPlaces: absVal >= 1 ? 2 : 3) }

        let p = prefix ?? "", s = suffix ?? ""
        if !p.isEmpty || !s.isEmpty { return "\(p)\(numStr)\(s)" }

        let effectiveUnit: String? = if let unit, !unit.isEmpty { unit } else {
            switch format?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "percent", "percentage", "%": "%"
            case "currency", "usd", "$": "$"
            case "krw", "₩": "₩"
            case "eur", "€": "€"
            default: nil
            }
        }
        guard let effectiveUnit, !effectiveUnit.isEmpty else { return numStr }
        if ["%", "°", "°C", "°F", "K"].contains(effectiveUnit) { return "\(numStr)\(effectiveUnit)" }
        if ["$", "€", "£", "¥", "₩"].contains(effectiveUnit) {
            return value < 0 ? "-\(effectiveUnit)\(numStr.hasPrefix("-") ? String(numStr.dropFirst()) : numStr)" : "\(effectiveUnit)\(numStr)"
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
/// Production iOS delegates all cartesian/radial parsing and streaming repair to Rust, keeping only
/// the iOS KPI/Table extension normalizers (and a compact `#else` fallback for headless SwiftPM tests).
public enum GoatChartParser {
    public static let maxBytes = 64 * 1024
    public static let maxSeries = 12
    public static let maxPoints = 500
    public static let maxTotalPrimitives = 2_400
    public static let maxPieSlices = 24
    public static let maxTitleChars = 120
    public static let maxLabelChars = 48
    public static let maxTableRows = 100
    public static let maxTableColumns = 12
    public static let maxRepresentableMagnitude: Double = 1e150

    public static func parse(_ rawJSON: String, streaming: Bool = false) -> GoatChartParseResult {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .fallback(reason: "Empty chart-json block", rawJSON: rawJSON) }
        guard trimmed.utf8.count <= maxBytes else {
            return .fallback(reason: "Chart JSON exceeds \(maxBytes) byte limit", rawJSON: rawJSON)
        }

        #if canImport(GoatClientCore)
        let rustResult = RustRichContentBridge.parseChartJson(rawJSON, streaming: streaming)
        if case .success = rustResult { return rustResult }
        // Fast-path skip: Rust owns all cartesian/radial kinds; only inspect KPI / Table extensions when hinted.
        let lower = trimmed.lowercased()
        guard lower.contains("kpi") || lower.contains("metric") || lower.contains("stat") || lower.contains("table") else {
            return rustResult
        }
        let directObject = decodeJSONObject(trimmed)
        let resolvedObject = directObject ?? (streaming ? tryRepairPartialJSON(trimmed).flatMap(decodeJSONObject) : nil)
        if let object = resolvedObject,
           let extKind = resolveExtensionKind(object["kind"] ?? object["type"] ?? object["chartType"])
        {
            return normalizeExtension(object, kind: extKind, rawJSON: rawJSON, repaired: directObject == nil)
        }
        return rustResult
        #else
        if let object = decodeJSONObject(trimmed) { return fallbackNormalize(object, rawJSON: rawJSON, repaired: false) }
        if streaming, let repairedJSON = tryRepairPartialJSON(trimmed), let object = decodeJSONObject(repairedJSON) {
            return fallbackNormalize(object, rawJSON: rawJSON, repaired: true)
        }
        return .fallback(reason: "Invalid chart-json syntax", rawJSON: rawJSON)
        #endif
    }

    /// Best-effort O(n) partial JSON repair (used for KPI/Table streaming extensions and headless SwiftPM tests).
    public static func tryRepairPartialJSON(_ raw: String) -> String? {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = input.first, first == "{" || first == "[" else { return nil }
        var inString = false, escaped = false
        for ch in input {
            if inString { if escaped { escaped = false } else if ch == "\\" { escaped = true } else if ch == "\"" { inString = false } }
            else if ch == "\"" { inString = true }
        }
        var candidate = input
        if inString {
            if escaped && !candidate.isEmpty { candidate.removeLast() }
            candidate.append("\"")
        }
        for _ in 0..<4 {
            let prev = candidate
            candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            if candidate.hasSuffix(",") || candidate.hasSuffix(".") || candidate.hasSuffix("-") { candidate.removeLast() }
            else if candidate.hasSuffix(":") {
                candidate.removeLast()
                candidate = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
                if candidate.hasSuffix("\""), let openQuote = candidate.dropLast().lastIndex(of: "\"") {
                    candidate = String(candidate[..<openQuote]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if candidate.hasSuffix(",") { candidate.removeLast() }
                }
            }
            if candidate == prev { break }
        }
        var stack: [Character] = []
        inString = false; escaped = false
        for ch in candidate {
            if inString { if escaped { escaped = false } else if ch == "\\" { escaped = true } else if ch == "\"" { inString = false } }
            else if ch == "\"" { inString = true }
            else if ch == "{" || ch == "[" { stack.append(ch) }
            else if ch == "}" || ch == "]", stack.last == (ch == "}" ? "{" : "[") { stack.removeLast() }
        }
        if inString { candidate.append("\"") }
        for opener in stack.reversed() { candidate.append(opener == "{" ? "}" : "]") }
        return candidate
    }

    private static func decodeJSONObject(_ text: String) -> [String: Any]? {
        guard let data = text.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])) as? [String: Any]
    }

    private static func resolveExtensionKind(_ rawKind: Any?) -> GoatChartKind? {
        guard let str = rawKind as? String else { return nil }
        switch str.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "kpi", "metric", "stat", "stats": return .kpi
        case "table": return .table
        default: return nil
        }
    }

    private static func normalizeExtension(_ obj: [String: Any], kind: GoatChartKind, rawJSON: String, repaired: Bool) -> GoatChartParseResult {
        let meta = obj["meta"] as? [String: Any]
        let title = clampString(obj["title"] ?? meta?["title"], maxChars: maxTitleChars)
        let subtitle = clampString(obj["subtitle"] ?? obj["description"] ?? meta?["subtitle"] ?? meta?["description"], maxChars: maxTitleChars)
        let footer = clampString(obj["footer"] ?? meta?["footer"], maxChars: maxTitleChars)
        let unit = clampString(obj["unit"] ?? obj["valueSuffix"] ?? meta?["unit"], maxChars: maxLabelChars)
        let format = clampString(obj["format"] ?? meta?["format"], maxChars: maxLabelChars)
        return kind == .kpi
            ? normalizeKPI(obj: obj, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, rawJSON: rawJSON, repaired: repaired)
            : normalizeTable(obj: obj, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, rawJSON: rawJSON, repaired: repaired)
    }

    private static func normalizeKPI(
        obj: [String: Any], title: String?, subtitle: String?, footer: String?, unit: String?, format: String?, rawJSON: String, repaired: Bool
    ) -> GoatChartParseResult {
        var items: [GoatKPIItem] = []
        if let rawItems = (obj["items"] ?? obj["metrics"] ?? obj["kpis"] ?? obj["data"]) as? [Any] {
            for (idx, element) in rawItems.prefix(12).enumerated() {
                guard let dict = element as? [String: Any] else { continue }
                let label = clampString(dict["label"] ?? dict["title"] ?? dict["name"], maxChars: maxLabelChars) ?? GoatL10n.sourceText("Metric \(idx + 1)")
                let itemUnit = clampString(dict["unit"], maxChars: 16) ?? unit
                let itemFormat = clampString(dict["format"], maxChars: 24) ?? format
                let numeric = readFiniteDouble(dict["value"])
                let formattedValue: String
                if let numeric { formattedValue = GoatChartValueFormatter.format(numeric, unit: itemUnit, format: itemFormat) }
                else if let textValue = clampString(dict["value"] ?? dict["formattedValue"], maxChars: maxLabelChars) { formattedValue = textValue }
                else { continue }
                let delta = clampString(dict["delta"] ?? dict["change"], maxChars: 24)
                items.append(GoatKPIItem(
                    id: "kpi-\(idx)", label: label, numericValue: numeric, formattedValue: formattedValue,
                    delta: delta, trend: parseTrend(dict["trend"], fallbackDelta: delta),
                    subtitle: clampString(dict["subtitle"] ?? dict["caption"], maxChars: maxLabelChars)
                ))
            }
        } else if let numeric = readFiniteDouble(obj["value"]) {
            let delta = clampString(obj["delta"] ?? obj["change"], maxChars: 24)
            items.append(GoatKPIItem(
                id: "kpi-0", label: clampString(obj["label"], maxChars: maxLabelChars) ?? title ?? GoatL10n.sourceText("Value"),
                numericValue: numeric, formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format),
                delta: delta, trend: parseTrend(obj["trend"], fallbackDelta: delta), subtitle: subtitle
            ))
        } else if let rawLabels = obj["labels"] as? [Any],
                  let rawValues = (obj["values"] as? [Any]) ?? ((obj["series"] as? [[String: Any]])?.first?["values"] as? [Any])
        {
            for idx in 0..<min(12, min(rawLabels.count, rawValues.count)) {
                guard let numeric = readFiniteDouble(rawValues[idx]) else { continue }
                items.append(GoatKPIItem(
                    id: "kpi-\(idx)", label: clampString(rawLabels[idx], maxChars: maxLabelChars) ?? GoatL10n.sourceText("Metric \(idx + 1)"),
                    numericValue: numeric, formattedValue: GoatChartValueFormatter.format(numeric, unit: unit, format: format)
                ))
            }
        }
        guard !items.isEmpty else { return .fallback(reason: "KPI chart contains no valid metrics", rawJSON: rawJSON) }
        return .success(GoatChartSpec(kind: .kpi, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, kpiItems: items), repaired: repaired)
    }

    private static func normalizeTable(
        obj: [String: Any], title: String?, subtitle: String?, footer: String?, unit: String?, format: String?, rawJSON: String, repaired: Bool
    ) -> GoatChartParseResult {
        var columns = (obj["columns"] as? [Any])?.prefix(maxTableColumns).enumerated().map { clampString($1, maxChars: maxLabelChars) ?? GoatL10n.sourceText("Col \($0 + 1)") } ?? []
        var rows: [[String]] = []
        if let rawRows = obj["rows"] as? [[Any]], !rawRows.isEmpty {
            rows = rawRows.prefix(maxTableRows).map { $0.prefix(maxTableColumns).map(stringifyTableCell) }
            if columns.isEmpty, let colCount = rows.first?.count { columns = (0..<colCount).map { GoatL10n.sourceText("Col \($0 + 1)") } }
        } else if let rawData = (obj["data"] as? [Any])?.compactMap({ $0 as? [String: Any] }), !rawData.isEmpty {
            if columns.isEmpty { columns = Array(rawData[0].keys.sorted().prefix(maxTableColumns)) }
            rows = rawData.prefix(maxTableRows).map { dict in columns.map { stringifyTableCell(dict[$0]) } }
        }
        guard !columns.isEmpty, !rows.isEmpty else { return .fallback(reason: "Table chart has no rows or columns", rawJSON: rawJSON) }
        return .success(GoatChartSpec(kind: .table, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format, tableColumns: columns, tableRows: rows), repaired: repaired)
    }

    private static func stringifyTableCell(_ value: Any?) -> String {
        if let b = readExplicitBool(value) { return b ? GoatL10n.sourceText("Yes") : GoatL10n.sourceText("No") }
        if let n = readFiniteDouble(value) { return GoatChartValueFormatter.format(n) }
        return clampString(value, maxChars: maxLabelChars) ?? "—"
    }

    private static func parseTrend(_ raw: Any?, fallbackDelta: String?) -> GoatKPITrend {
        switch (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "up", "positive", "good": return .up
        case "down", "negative", "bad": return .down
        case .some: return .neutral
        case .none:
            if let d = fallbackDelta { return d.hasPrefix("+") ? .up : (d.hasPrefix("-") ? .down : .neutral) }
            return .neutral
        }
    }

    private static func readExplicitBool(_ value: Any?) -> Bool? {
        guard let n = value as? NSNumber, CFGetTypeID(n) == CFBooleanGetTypeID() else { return nil }
        return n.boolValue
    }

    private static func readFiniteDouble(_ value: Any?) -> Double? {
        if let n = value as? NSNumber {
            guard CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
            let d = n.doubleValue; return d.isFinite ? d : nil
        }
        if let s = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty, let d = Double(s), d.isFinite { return d }
        return nil
    }

    private static func clampString(_ value: Any?, maxChars: Int) -> String? {
        guard let str = value as? String else { return nil }
        let collapsed = str.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        return collapsed.isEmpty ? nil : (collapsed.count > maxChars ? String(collapsed.prefix(maxChars)) : collapsed)
    }

    // MARK: - Headless SwiftPM Fallback (Compiled ONLY when `GoatClientCore` is absent)

    #if !canImport(GoatClientCore)
    private static let paletteColorCount = 6
    private static let hexColorRegex = try? NSRegularExpression(pattern: #"^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})$"#)

    private static func fallbackNormalize(_ obj: [String: Any], rawJSON: String, repaired: Bool) -> GoatChartParseResult {
        if let extKind = resolveExtensionKind(obj["kind"] ?? obj["type"] ?? obj["chartType"]) {
            return normalizeExtension(obj, kind: extKind, rawJSON: rawJSON, repaired: repaired)
        }
        guard let kind = resolveCartesianOrRadialKind(
            rawKind: obj["kind"] ?? obj["type"] ?? obj["chartType"],
            rawOrientation: obj["orientation"], rawLayout: obj["layout"], rawHorizontal: obj["horizontal"]
        ) else { return .fallback(reason: "Unsupported or missing chart kind", rawJSON: rawJSON) }

        let meta = obj["meta"] as? [String: Any]
        let title = clampString(obj["title"] ?? meta?["title"], maxChars: maxTitleChars)
        let subtitle = clampString(obj["subtitle"] ?? obj["description"] ?? meta?["subtitle"] ?? meta?["description"], maxChars: maxTitleChars)
        let footer = clampString(obj["footer"] ?? meta?["footer"], maxChars: maxTitleChars)
        let unit = clampString(obj["unit"] ?? obj["valueSuffix"] ?? meta?["unit"], maxChars: maxLabelChars)
        let format = clampString(obj["format"] ?? meta?["format"], maxChars: maxLabelChars)
        let xLabel = clampString(obj["xLabel"] ?? obj["xAxisLabel"] ?? meta?["xAxisLabel"], maxChars: maxLabelChars)
        let yLabel = clampString(obj["yLabel"] ?? obj["yAxisLabel"] ?? meta?["yAxisLabel"], maxChars: maxLabelChars)
        let showValues = readExplicitBool(obj["showValues"]) ?? false
        let explicitLegend = readExplicitBool(obj["showLegend"])
        let xKey = clampString(obj["xKey"] ?? obj["nameKey"] ?? obj["labelKey"], maxChars: maxLabelChars)
        let yKey = clampString(obj["yKey"] ?? obj["valueKey"], maxChars: maxLabelChars)

        var labels: [String] = (obj["labels"] as? [Any])?.prefix(maxPoints).enumerated().map {
            clampString($1, maxChars: maxLabelChars) ?? readFiniteDouble($1).map { GoatChartValueFormatter.format($0) } ?? "#\($0 + 1)"
        } ?? []

        let rawDataArray = obj["data"] as? [Any]
        let rawDataObjects = rawDataArray?.compactMap { $0 as? [String: Any] }
        let rawSeries = (obj["series"] as? [Any])?.compactMap { $0 as? [String: Any] }
        let rawSlices = (obj["slices"] as? [Any])?.compactMap { $0 as? [String: Any] }
        var series: [GoatChartSeries] = []

        if kind == .scatter {
            series = extractScatterSeries(
                rawSeries: rawSeries,
                rawData: rawDataObjects,
                xKey: xKey,
                yKey: yKey,
                fallbackName: yLabel ?? title ?? "Points"
            )
            let allPoints = series.flatMap(\.points)
            guard !allPoints.isEmpty else {
                return .fallback(reason: "Scatter chart contains no finite coordinate points", rawJSON: rawJSON)
            }
            let xs = allPoints.map(\.x), ys = allPoints.map(\.y)
            if let xLo = xs.min(), let xHi = xs.max(), !(xHi - xLo).isFinite {
                return .fallback(reason: "Chart value span is not representable", rawJSON: rawJSON)
            }
            if let yLo = ys.min(), let yHi = ys.max(), !(yHi - yLo).isFinite {
                return .fallback(reason: "Chart value span is not representable", rawJSON: rawJSON)
            }
            return .success(GoatChartSpec(
                kind: .scatter, title: title, subtitle: subtitle, footer: footer, unit: unit, format: format,
                xLabel: xLabel, yLabel: yLabel, showValues: showValues,
                showLegend: explicitLegend ?? (series.count > 1),
                labels: [], series: series
            ), repaired: repaired)
        }

        if let rawData = rawDataObjects, !rawData.isEmpty {
            let rows = Array(rawData.prefix(maxPoints)), firstRow = rows[0], firstKeys = firstRow.keys.sorted()
            let resolvedXKey = xKey ?? preferredXKey(in: firstRow) ?? firstKeys.first(where: { firstRow[$0] is String }) ?? firstKeys.first
            if labels.isEmpty, let resolvedXKey {
                labels = rows.enumerated().map {
                    clampString($1[resolvedXKey], maxChars: maxLabelChars) ?? readFiniteDouble($1[resolvedXKey]).map { GoatChartValueFormatter.format($0) } ?? "#\($0 + 1)"
                }
            }
            if let rawSeries, !rawSeries.isEmpty {
                for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                    let dataKey = clampString(entry["dataKey"] ?? entry["key"] ?? entry["yKey"], maxChars: maxLabelChars)
                    series.append(GoatChartSeries(
                        id: "series-\(sIdx)", name: clampString(entry["name"] ?? entry["label"] ?? dataKey, maxChars: maxLabelChars) ?? "Series \(sIdx + 1)",
                        values: rows.map { row in dataKey.flatMap { readFiniteDouble(row[$0]) } },
                        hexColor: sanitizeHexColor(entry["color"]), colorIndex: sIdx % paletteColorCount,
                        valuePrefix: clampString(entry["valuePrefix"], maxChars: 16), valueSuffix: clampString(entry["valueSuffix"], maxChars: 16)
                    ))
                }
            } else if let resolvedYKey = yKey ?? preferredYKey(in: firstRow, excluding: resolvedXKey) {
                series.append(GoatChartSeries(
                    id: "series-0", name: yLabel ?? clampString(resolvedYKey, maxChars: maxLabelChars) ?? "Value",
                    values: rows.map { readFiniteDouble($0[resolvedYKey]) }, hexColor: sanitizeHexColor(obj["color"]), colorIndex: 0
                ))
            }
        } else if let rawSlices, !rawSlices.isEmpty, kind == .pie || kind == .donut {
            labels = rawSlices.prefix(maxPoints).enumerated().map { clampString($1["label"] ?? $1["name"], maxChars: maxLabelChars) ?? "#\($0 + 1)" }
            series.append(GoatChartSeries(id: "series-0", name: title ?? "Share", values: rawSlices.prefix(maxPoints).map { readFiniteDouble($0["value"]) }, colorIndex: 0))
        } else if let rawSeries, !rawSeries.isEmpty {
            for (sIdx, entry) in rawSeries.prefix(maxSeries).enumerated() {
                let rawValues = (entry["values"] ?? entry["data"] ?? entry["points"]) as? [Any] ?? []
                series.append(GoatChartSeries(
                    id: "series-\(sIdx)", name: clampString(entry["name"] ?? entry["label"], maxChars: maxLabelChars) ?? "Series \(sIdx + 1)",
                    values: parseSeriesValues(rawValues, xKey: xKey, yKey: yKey, fallbackLabels: &labels),
                    hexColor: sanitizeHexColor(entry["color"]), colorIndex: sIdx % paletteColorCount,
                    valuePrefix: clampString(entry["valuePrefix"], maxChars: 16), valueSuffix: clampString(entry["valueSuffix"], maxChars: 16)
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
                let head = Array(pairs.prefix(maxPieSlices - 1)), otherSum = pairs.dropFirst(maxPieSlices - 1).reduce(0.0) { $0 + $1.1 }
                pairs = otherSum > 0 ? head + [("Other", otherSum)] : head
            }
            labels = pairs.map(\.0)
            series = [GoatChartSeries(id: first.id, name: first.name, values: pairs.map { Optional($0.1) }, hexColor: first.hexColor, colorIndex: first.colorIndex, valuePrefix: first.valuePrefix, valueSuffix: first.valueSuffix)]
        } else {
            let maxLen = min(maxPoints, max(labels.count, series.map(\.values.count).max() ?? 0))
            guard maxLen > 0, !series.isEmpty else { return .fallback(reason: "Chart has no data series", rawJSON: rawJSON) }
            while labels.count < maxLen { labels.append("#\(labels.count + 1)") }
            labels = Array(labels.prefix(maxLen))
            series = series.map { entry in
                if entry.values.count == maxLen { return entry }
                var padded = Array(entry.values.prefix(maxLen))
                while padded.count < maxLen { padded.append(nil) }
                return GoatChartSeries(id: entry.id, name: entry.name, values: padded, hexColor: entry.hexColor, colorIndex: entry.colorIndex, valuePrefix: entry.valuePrefix, valueSuffix: entry.valueSuffix)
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

    private static func resolveCartesianOrRadialKind(rawKind: Any?, rawOrientation: Any?, rawLayout: Any?, rawHorizontal: Any?) -> GoatChartKind? {
        guard let str = rawKind as? String else { return nil }
        let normalized = str.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "_", with: "-").replacingOccurrences(of: " ", with: "-")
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
        case "scatter": return .scatter
        case "donut", "doughnut": return .donut
        case "pie": return .pie
        default: return nil
        }
    }

    private static func readScatterCoordinate(_ value: Any?) -> Double? {
        guard let d = readFiniteDouble(value), d.isFinite, abs(d) <= maxRepresentableMagnitude else { return nil }
        return d
    }

    private static func extractScatterSeries(
        rawSeries: [[String: Any]]?,
        rawData: [[String: Any]]?,
        xKey: String?,
        yKey: String?,
        fallbackName: String
    ) -> [GoatChartSeries] {
        let resolvedXKey = xKey ?? "x"
        let resolvedYKey = yKey ?? "y"
        var result: [GoatChartSeries] = []
        if let rawSeries, !rawSeries.isEmpty {
            let limited = Array(rawSeries.prefix(maxSeries))
            let maxPts = min(maxPoints, max(1, maxTotalPrimitives / max(1, limited.count)))
            for (sIdx, entry) in limited.enumerated() {
                let rawPts = (entry["points"] ?? entry["data"]) as? [Any] ?? []
                var pts: [GoatChartPoint] = []
                for (idx, item) in rawPts.prefix(maxPts).enumerated() {
                    if let pair = item as? [Any], pair.count >= 2,
                       let x = readScatterCoordinate(pair[0]), let y = readScatterCoordinate(pair[1]) {
                        pts.append(GoatChartPoint(id: "series-\(sIdx)-pt-\(idx)", x: x, y: y, label: nil))
                    } else if let dict = item as? [String: Any],
                              let x = readScatterCoordinate(dict[resolvedXKey]),
                              let y = readScatterCoordinate(dict[resolvedYKey]) {
                        let lbl = clampString(dict["label"] ?? dict["name"], maxChars: maxLabelChars)
                        pts.append(GoatChartPoint(id: "series-\(sIdx)-pt-\(idx)", x: x, y: y, label: lbl))
                    }
                }
                guard !pts.isEmpty else { continue }
                result.append(GoatChartSeries(
                    id: "series-\(sIdx)",
                    name: clampString(entry["name"] ?? entry["label"], maxChars: maxLabelChars) ?? "Series \(sIdx + 1)",
                    values: pts.map { Optional($0.y) },
                    points: pts,
                    hexColor: sanitizeHexColor(entry["color"]),
                    colorIndex: sIdx % paletteColorCount,
                    valuePrefix: clampString(entry["valuePrefix"], maxChars: 16),
                    valueSuffix: clampString(entry["valueSuffix"], maxChars: 16)
                ))
            }
        } else if let rawData, !rawData.isEmpty {
            var pts: [GoatChartPoint] = []
            for (idx, row) in rawData.prefix(maxPoints).enumerated() {
                if let x = readScatterCoordinate(row[resolvedXKey]),
                   let y = readScatterCoordinate(row[resolvedYKey]) {
                    let lbl = clampString(row["label"] ?? row["name"], maxChars: maxLabelChars)
                    pts.append(GoatChartPoint(id: "series-0-pt-\(idx)", x: x, y: y, label: lbl))
                }
            }
            if !pts.isEmpty {
                result.append(GoatChartSeries(
                    id: "series-0", name: fallbackName, values: pts.map { Optional($0.y) },
                    points: pts, hexColor: nil, colorIndex: 0
                ))
            }
        }
        return result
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
        ["label", "name", "category", "x", "date", "month", "quarter"].compactMap { key in row.keys.first { $0.lowercased() == key } }.first
    }

    private static func preferredYKey(in row: [String: Any], excluding xKey: String?) -> String? {
        for c in ["value", "y", "count", "amount", "total", "score"] {
            if let m = row.keys.first(where: { $0.lowercased() == c && $0 != xKey }), readFiniteDouble(row[m]) != nil { return m }
        }
        return row.keys.sorted().first { $0 != xKey && readFiniteDouble(row[$0]) != nil }
    }

    private static func sanitizeHexColor(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let regex = hexColorRegex, regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil else { return nil }
        return trimmed
    }
    #endif
}
