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

/// The names the core gives to series, slices, metrics and columns without one, in the app's language. Names written in the chart stay as they are.
enum GoatChartFallbackName {
    static func shown(_ name: String, rawJSON: String) -> String {
        let text: String
        switch name {
        case "Value": text = GoatL10n.sourceText("Value")
        case "Other": text = GoatL10n.sourceText("Other")
        case "Share": text = GoatL10n.sourceTextInContext("chart", "Share")
        case "Points": text = GoatL10n.sourceTextInContext("chart", "Points")
        default:
            let words = name.split(separator: " ")
            guard words.count == 2, let number = Int(words[1]), number > 0 else { return name }
            switch words[0] {
            case "Series": text = GoatL10n.sourceText("Series \(number)")
            case "Metric": text = GoatL10n.sourceText("Metric \(number)")
            case "Col": text = GoatL10n.sourceText("Col \(number)")
            default: return name
            }
        }
        return rawJSON.contains("\"\(name)\"") ? name : text
    }
}

public enum GoatKPITrend: String, Sendable, Equatable, Hashable, Decodable { case up, down, neutral }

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

/// The Rust core reads charts (`rich_parse_chart_json`).
public enum GoatChartParser {
    /// In a build without the core every chart is refused, so it shows its source.
    public static func parse(_ rawJSON: String, streaming: Bool = false) -> GoatChartParseResult {
        #if canImport(GoatClientCore)
        return RustRichContentBridge.parseChartJson(rawJSON, streaming: streaming)
        #else
        return .fallback(reason: "Charts need the Rust core", rawJSON: rawJSON)
        #endif
    }
}
