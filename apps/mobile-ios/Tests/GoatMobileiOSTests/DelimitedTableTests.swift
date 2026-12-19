import XCTest
@testable import GoatMobileiOSCore

final class DelimitedTableTests: XCTestCase {
    // MARK: - filePreviewDelimiter (packages/goat2-client/src/shared/delimitedPreview.test.ts:4-7)

    func testFilePreviewDelimiterFallsBackToFileNameUnderGenericMimeTypes() {
        XCTAssertEqual(filePreviewDelimiter(name: "a.csv", mimeType: "binary/octet-stream"), ",")
        XCTAssertEqual(filePreviewDelimiter(name: "a.tsv", mimeType: "application/unknown"), "\t")
        XCTAssertEqual(filePreviewDelimiter(name: "data.txt", mimeType: "text/csv; charset=utf-8"), ",")
        XCTAssertEqual(filePreviewDelimiter(name: "data.txt", mimeType: "text/tab-separated-values"), "\t")
        XCTAssertEqual(filePreviewDelimiter(name: "a.csv", mimeType: "text/plain"), ",")
        XCTAssertNil(filePreviewDelimiter(name: "a.csv", mimeType: "application/pdf"))
    }

    // MARK: - Quoting, escapes, blank cells, BOM, CRLF (delimitedPreview.test.ts:8-22)

    func testPreservesQuotedSeparatorsEscapedQuotesBlankCellsAndLineBreaks() {
        let csv = "\u{FEFF}name,notes,empty\r\n\"A, B\",\"say \"\"hi\"\"\nagain\",\r\n"
        XCTAssertEqual(
            parseDelimitedPreview(csv, delimiter: ","),
            DelimitedPreviewTable(
                rows: [
                    ["name", "notes", "empty"],
                    ["A, B", "say \"hi\"\nagain", ""],
                ],
                truncated: false
            )
        )

        let tsv = "one\ttwo\n\tthree"
        XCTAssertEqual(
            parseDelimitedPreview(tsv, delimiter: "\t").rows,
            [
                ["one", "two"],
                ["", "three"],
            ]
        )
    }

    // MARK: - Final quoted empty records, empty input, row limit (delimitedPreview.test.ts:23-47)

    func testPreservesFinalQuotedEmptyRecordWithoutRequiringLineEnding() {
        for delimiter: Character in [",", "\t"] {
            for ending in ["", "\n", "\r\n"] {
                let parsed = parseDelimitedPreview("name\r\nAlice\r\n\"\"\(ending)", delimiter: delimiter)
                XCTAssertEqual(
                    parsed,
                    DelimitedPreviewTable(rows: [["name"], ["Alice"], [""]], truncated: false),
                    "delimiter=\(delimiter) ending=\(ending.debugDescription)"
                )
            }
            XCTAssertEqual(
                parseDelimitedPreview("\"\"", delimiter: delimiter),
                DelimitedPreviewTable(rows: [[""]], truncated: false)
            )
        }
    }

    func testDoesNotInventRecordsForEmptyInputOrTrailingLineEnding() {
        for delimiter: Character in [",", "\t"] {
            for prefix in ["", "\u{FEFF}"] {
                XCTAssertEqual(parseDelimitedPreview(prefix, delimiter: delimiter).rows, [])
                XCTAssertEqual(parseDelimitedPreview("\(prefix)name\r\n", delimiter: delimiter).rows, [["name"]])
                XCTAssertEqual(parseDelimitedPreview("\(prefix)\"\"", delimiter: delimiter).rows, [[""]])
            }
        }
    }

    func testKeepsQuotedEmptyRecordAtRowLimit() {
        for delimiter: Character in [",", "\t"] {
            let text = String(repeating: "name\n", count: 99) + "\"\""
            let preview = parseDelimitedPreview(text, delimiter: delimiter)
            XCTAssertEqual(preview.rows.count, 100)
            XCTAssertEqual(preview.rows.last, [""])
            XCTAssertFalse(preview.truncated)
            XCTAssertTrue(parseDelimitedPreview("\(text)\nextra", delimiter: delimiter).truncated)
        }
    }

    // MARK: - Limits, ragged rows, unterminated quotes (delimitedPreview.test.ts:48-55)

    func testBoundsRowsColumnsAndCellLengthAndReportsPartialContent() throws {
        let cell = String(repeating: "x", count: 2001)
        let row = Array(repeating: cell, count: 31).joined(separator: ",")
        let input = Array(repeating: row, count: 101).joined(separator: "\n")
        let table = parseDelimitedPreview(input, delimiter: ",")
        XCTAssertTrue(table.truncated)
        XCTAssertEqual(table.rows.count, 100)
        let firstRow = try XCTUnwrap(table.rows.first)
        XCTAssertEqual(firstRow.count, 30)
        XCTAssertEqual(try XCTUnwrap(firstRow.first).utf16.count, 2000)

        XCTAssertTrue(parseDelimitedPreview("a,\"unfinished", delimiter: ",").truncated)
    }

    func testPreservesRaggedRowsAndComputesMaxColumnCount() {
        let table = parseDelimitedPreview("a,b,c\n1\n2,3,4,5", delimiter: ",")
        XCTAssertEqual(table.rows, [["a", "b", "c"], ["1"], ["2", "3", "4", "5"]])
        XCTAssertEqual(table.columnCount, 4)
        XCTAssertFalse(table.truncated)
    }

    // MARK: - Unicode surrogate pairs at cell limit (delimitedPreview.test.ts:56-91)

    func testDoesNotSplitSurrogatePairsInQuotedOrUnquotedCells() {
        let prefix = String(repeating: "x", count: 1999)
        let value = "\(prefix)😀tail"
        for delimiter: Character in [",", "\t"] {
            for quoted in [false, true] {
                let encoded = quoted ? "\"\(value)\"" : value
                let input = "\(encoded)\(delimiter)next\nlast"
                XCTAssertEqual(
                    parseDelimitedPreview(input, delimiter: delimiter),
                    DelimitedPreviewTable(rows: [[prefix, "next"], ["last"]], truncated: true)
                )
            }
        }
    }

    func testKeepsSurrogatePairsThatFitAndTruncatesLaterCharacters() {
        let value = String(repeating: "x", count: 1998) + "😀"
        for delimiter: Character in [",", "\t"] {
            XCTAssertEqual(
                parseDelimitedPreview(value, delimiter: delimiter),
                DelimitedPreviewTable(rows: [[value]], truncated: false)
            )
            XCTAssertEqual(
                parseDelimitedPreview("\(value)tail", delimiter: delimiter),
                DelimitedPreviewTable(rows: [[value]], truncated: true)
            )
        }
    }

    func testKeepsEscapedQuotesAndBMPTextAtSameLimit() {
        let prefix = String(repeating: "x", count: 1999)
        for delimiter: Character in [",", "\t"] {
            XCTAssertEqual(
                parseDelimitedPreview("\"\(prefix)\"\"tail\"", delimiter: delimiter),
                DelimitedPreviewTable(rows: [["\(prefix)\""]], truncated: true)
            )
            XCTAssertEqual(
                parseDelimitedPreview("\(prefix)éextra", delimiter: delimiter),
                DelimitedPreviewTable(rows: [["\(prefix)é"]], truncated: true)
            )
        }
    }

    // MARK: - Custom limits (delimitedPreview.test.ts:92-117)

    func testReadsPagesBeyondDefaultRowColumnAndCellLimits() {
        let text = (0..<128).map { row in
            (0..<40).map { col in "\(row):\(col)" }.joined(separator: ",")
        }.joined(separator: "\n")
        let result = parseDelimitedPreview(
            text,
            delimiter: ",",
            limits: DelimitedPreviewLimits(maxRows: 128, maxColumns: 40, maxCellLength: 4096)
        )
        XCTAssertEqual(result.rows.count, 128)
        XCTAssertEqual(result.rows.last?.last, "127:39")
        XCTAssertFalse(result.truncated)

        let wideCell = parseDelimitedPreview(
            "\"\(String(repeating: "x", count: 3000))\"",
            delimiter: ",",
            limits: DelimitedPreviewLimits(maxRows: 1, maxColumns: 1, maxCellLength: 4096)
        )
        XCTAssertEqual(wideCell.rows.first?.first?.utf16.count, 3000)
        XCTAssertFalse(wideCell.truncated)
    }

    // MARK: - DelimitedTableView layout & notice (DelimitedFilePreview.test.tsx:66-96)

    func testTableLayoutWidthAndTruncationNoticeMatchRN() {
        let rows = (0..<100).map { r in (0..<30).map { c in "r\(r)c\(c)" } }
        let truncatedTable = DelimitedPreviewTable(rows: rows, truncated: true)
        XCTAssertEqual(truncatedTable.columnCount, 30)
        XCTAssertEqual(DelimitedTableView.cellWidth, 192)
        XCTAssertEqual(DelimitedTableView.estimatedRowHeight, 38)
        XCTAssertEqual(truncatedTable.tableWidth(viewportWidth: 390), 30 * 192)
        XCTAssertEqual(
            DelimitedTableView.truncationNoticeText,
            "Table limited to the first 100 rows and 30 columns. Source shows the rest."
        )

        let narrowTable = DelimitedPreviewTable(rows: [["only"]], truncated: false)
        XCTAssertEqual(narrowTable.tableWidth(viewportWidth: 390), 390)
    }
}
