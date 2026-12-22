import Foundation

/// A table's text for the clipboard.
enum MarkdownTableClipboard {
    static func markdown(
        headers: [String], alignments: [MarkdownTableAlignment], rows: [[String]], spans: RustRichTableCellSpans?
    ) -> String { "" }

    static func csv(headers: [String], rows: [[String]], spans: RustRichTableCellSpans?) -> String { "" }
}
