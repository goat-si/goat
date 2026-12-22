import Foundation

/// A bot's reply as the thread feed reads one: list markers, inline styles, table alignment and GitHub alerts come from the
/// parsed document, which plain blocks cannot carry.
enum GoatBotReplyDocument {
    /// While the reply streams, an open last fence waits for its end. A finished reply has no more text to wait for.
    static func document(_ text: String, isStreaming: Bool) -> RustRichMarkdownParsedDocument {
        let parsed = RustRichMarkdownBridge.parseDocumentCached(text)
        guard !isStreaming, parsed.trailingFenceOpen else { return parsed }
        return RustRichMarkdownParsedDocument(
            blocks: parsed.blocks,
            tableAlignmentsByBlockID: parsed.tableAlignmentsByBlockID,
            inlineSpansByBlockID: parsed.inlineSpansByBlockID,
            listItemSpansByBlockID: parsed.listItemSpansByBlockID,
            listItemMarkersByBlockID: parsed.listItemMarkersByBlockID,
            tableCellSpansByBlockID: parsed.tableCellSpansByBlockID,
            detailsChildBlocksByBlockID: parsed.detailsChildBlocksByBlockID,
            blockquoteAlertByBlockID: parsed.blockquoteAlertByBlockID,
            trailingFenceOpen: false
        )
    }
}
