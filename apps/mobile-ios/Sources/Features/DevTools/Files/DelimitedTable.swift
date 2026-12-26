import Foundation
import SwiftUI

/// Bounds matching `packages/goat2-client/src/shared/delimitedPreview.ts:13-21`.
public struct DelimitedPreviewLimits: Sendable, Equatable {
    public let maxRows: Int
    public let maxColumns: Int
    public let maxCellLength: Int

    public static let `default` = DelimitedPreviewLimits(
        maxRows: 100,
        maxColumns: 30,
        maxCellLength: 2000
    )

    public init(maxRows: Int, maxColumns: Int, maxCellLength: Int) {
        self.maxRows = maxRows
        self.maxColumns = maxColumns
        self.maxCellLength = maxCellLength
    }
}

/// Parsed delimited preview table matching `parseDelimitedPreview` in `@goat2/client`.
public struct DelimitedPreviewTable: Sendable, Equatable {
    public let rows: [[String]]
    public let truncated: Bool

    public init(rows: [[String]], truncated: Bool) {
        self.rows = rows
        self.truncated = truncated
    }

    public var columnCount: Int {
        rows.reduce(0) { max($0, $1.count) }
    }

    /// RN `DelimitedFilePreview.tsx:46`: `Math.max(columnCount * CELL_WIDTH, visibleWidth)`.
    public func tableWidth(viewportWidth: CGFloat) -> CGFloat {
        max(CGFloat(columnCount) * DelimitedTableView.cellWidth, viewportWidth)
    }
}

private let delimitedGenericMimeTypes: Set<String> = [
    "application/octet-stream",
    "binary/octet-stream",
    "application/unknown",
    "video/mp2t",
    "video/vnd.dlna.mpeg-tts",
]

/// Direct port of `filePreviewDelimiter` (`packages/goat2-client/src/shared/delimitedPreview.ts:3-11`).
public func filePreviewDelimiter(name: String, mimeType: String? = nil) -> Character? {
    let mime = mimeType?
        .split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
        .first?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
    if mime == "text/csv" { return "," }
    if mime == "text/tab-separated-values" { return "\t" }
    if let mime, !mime.isEmpty, mime != "text/plain", !delimitedGenericMimeTypes.contains(mime) {
        return nil
    }
    let lowered = name.lowercased()
    if lowered.hasSuffix(".csv") { return "," }
    if lowered.hasSuffix(".tsv") { return "\t" }
    return nil
}

/// Direct port of `parseDelimitedPreview` (`packages/goat2-client/src/shared/delimitedPreview.ts:13-78`)
/// using UTF-16 code units so CRLF, BOM, and surrogate-pair truncation match JS bit-for-bit.
public func parseDelimitedPreview(_ contents: String, delimiter: Character) -> DelimitedPreviewTable {
    parseDelimitedPreview(contents, delimiter: delimiter, limits: .default)
}

public func parseDelimitedPreview(
    _ contents: String,
    delimiter: Character,
    limits: DelimitedPreviewLimits
) -> DelimitedPreviewTable {
    let units = Array(contents.utf16)
    let delimiterUnits = Array(String(delimiter).utf16)
    let singleDelimiterUnit: UInt16? = delimiterUnits.count == 1 ? delimiterUnits[0] : nil
    let quoteUnit: UInt16 = 0x0022 // '"'
    let lfUnit: UInt16 = 0x000A // '\n'
    let crUnit: UInt16 = 0x000D // '\r'
    let bomUnit: UInt16 = 0xFEFF

    var rows: [[String]] = []
    var row: [String] = []
    var cellUnits: [UInt16] = []
    var quoted = false
    var truncated = false
    var rowStart = (!units.isEmpty && units[0] == bomUnit) ? 1 : 0

    func endCell() {
        var sliceEnd = cellUnits.count
        if sliceEnd > limits.maxCellLength {
            var end = limits.maxCellLength
            if end > 0 && end < cellUnits.count {
                let before = cellUnits[end - 1]
                let after = cellUnits[end]
                if before >= 0xD800 && before <= 0xDBFF && after >= 0xDC00 && after <= 0xDFFF {
                    end -= 1
                }
            }
            sliceEnd = max(0, end)
            truncated = true
        }
        let cell = String(decoding: cellUnits.prefix(sliceEnd), as: UTF16.self)
        if row.count < limits.maxColumns {
            row.append(cell)
        } else {
            truncated = true
        }
        cellUnits.removeAll(keepingCapacity: true)
    }

    var index = rowStart
    while index < units.count {
        let unit = units[index]
        if unit == quoteUnit {
            if quoted && index + 1 < units.count && units[index + 1] == quoteUnit {
                if cellUnits.count <= limits.maxCellLength {
                    cellUnits.append(quoteUnit)
                } else {
                    truncated = true
                }
                index += 2
                continue
            }
            if quoted || cellUnits.isEmpty {
                quoted.toggle()
                index += 1
                continue
            }
        }

        let isDelimiter: Bool
        if let single = singleDelimiterUnit {
            isDelimiter = (unit == single)
        } else if !delimiterUnits.isEmpty && index + delimiterUnits.count <= units.count {
            isDelimiter = Array(units[index..<(index + delimiterUnits.count)]) == delimiterUnits
        } else {
            isDelimiter = false
        }

        if !quoted && (isDelimiter || unit == lfUnit || unit == crUnit) {
            endCell()
            if isDelimiter {
                index += max(1, delimiterUnits.count)
            } else {
                rows.append(row)
                row = []
                if unit == crUnit && index + 1 < units.count && units[index + 1] == lfUnit {
                    index += 1
                }
                rowStart = index + 1
                if rows.count == limits.maxRows {
                    return DelimitedPreviewTable(
                        rows: rows,
                        truncated: truncated || index < units.count - 1
                    )
                }
                index += 1
            }
        } else {
            if cellUnits.count <= limits.maxCellLength {
                cellUnits.append(unit)
            } else {
                truncated = true
            }
            index += 1
        }
    }

    if rowStart < units.count {
        endCell()
        rows.append(row)
    }
    return DelimitedPreviewTable(rows: rows, truncated: truncated || quoted)
}

/// RN `features/files/DelimitedFilePreview.tsx`: horizontally and vertically scrollable delimited table with
/// lazy rows, fixed 192pt columns, selectable text cells, and a viewport-wide truncation notice banner.
public struct DelimitedTableView: View {
    @Environment(\.locale) private var locale
    public nonisolated static let cellWidth: CGFloat = 192
    public nonisolated static let estimatedRowHeight: CGFloat = 38
    public nonisolated static let truncationNoticeText =
        "Table limited to the first 100 rows and 30 columns. Source shows the rest."

    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let contents: String
    public let delimiter: Character
    private let table: DelimitedPreviewTable

    public init(contents: String, delimiter: Character) {
        self.contents = contents
        self.delimiter = delimiter
        self.table = parseDelimitedPreview(contents, delimiter: delimiter)
    }

    internal init(table: DelimitedPreviewTable) {
        self.contents = ""
        self.delimiter = ","
        self.table = table
    }

    public var body: some View {
        if table.rows.isEmpty {
            GoatEmptyStateView(
                symbolName: "tablecells",
                title: GoatL10n.sourceText("Empty table", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                subtitle: GoatL10n.sourceText("This file has no rows to display.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            )
            .background(palette.sheet.color)
        } else {
            GeometryReader { geometry in
                let viewportWidth = max(geometry.size.width, 320)
                let tableWidth = table.tableWidth(viewportWidth: viewportWidth)
                ScrollView(.horizontal) {
                    ScrollView(.vertical) {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            if table.truncated {
                                truncationNotice
                                    .frame(width: viewportWidth, alignment: .leading)
                            }
                            ForEach(Array(table.rows.enumerated()), id: \.offset) { rowIndex, cells in
                                DelimitedTableRowView(
                                    cells: cells,
                                    isHeader: rowIndex == 0,
                                    palette: palette
                                )
                            }
                        }
                        .frame(width: tableWidth, alignment: .leading)
                    }
                    .frame(width: tableWidth)
                }
                .background(palette.sheet.color)
            }
        }
    }

    private var warningSurface: Color {
        colorScheme == .dark
            ? Color(red: 0.20, green: 0.15, blue: 0.07)
            : Color(red: 0.99, green: 0.96, blue: 0.89)
    }

    private var truncationNotice: some View {
        Text(GoatL10n.sourceText("Table limited to the first 100 rows and 30 columns. Source shows the rest.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.warning.color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(warningSurface)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(palette.warning.color.opacity(0.35))
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }
    }
}

private struct DelimitedTableRowView: View {
    let cells: [String]
    let isHeader: Bool
    let palette: GoatColorPalette

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                Text(cell.isEmpty ? " " : cell)
                    .font(.system(size: 14, weight: isHeader ? .semibold : .regular))
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .frame(width: DelimitedTableView.cellWidth, alignment: .topLeading)
                    .frame(
                        minHeight: DelimitedTableView.estimatedRowHeight,
                        maxHeight: .infinity,
                        alignment: .topLeading
                    )
                    .overlay(alignment: .trailing) {
                        Rectangle()
                            .fill(palette.border.color)
                            .frame(width: GoatTokens.Layout.hairlineWidth)
                    }
                    .overlay(alignment: .bottom) {
                        Rectangle()
                            .fill(palette.border.color)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                    }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        // RN `DelimitedFilePreview.tsx:20-21`: only the header row is filled (`bg-subtle`) and it spans the table width;
        // data rows stay on the screen background, so a short (ragged) row shows no odd patch where its cells end.
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(isHeader ? palette.groupedCard.color : Color.clear)
    }
}
