import Foundation

/// RN `ThreadFilesRouteScreen.tsx:751-863` with `ThreadFilesHeaders.tsx:121-138`: the File actions menu's titles and
/// SF Symbols, and the Preview / Source pair as an inline section that marks the active mode.
enum FileActionsMenu {
    struct ModeItem: Equatable {
        let mode: FilePresentation.Mode
        let title: String
        let symbol: String
    }

    /// RN `preview` and `source` (`:757-774`): a delimited file calls Preview "Table".
    static func modeItems(_ presentation: FilePresentation) -> [ModeItem] {
        guard presentation.canToggleMode else { return [] }
        let table = presentation.delimiter != nil
        return [
            ModeItem(mode: .preview, title: table ? GoatL10n.sourceText("Table") : GoatL10n.sourceText("Preview"), symbol: table ? "tablecells" : "eye"),
            ModeItem(mode: .source, title: GoatL10n.sourceText("Source"), symbol: "doc.text"),
        ]
    }

    /// RN icons for the non-inline actions (`:775-863`).
    static func symbol(for action: FileScreenViewModel.Action) -> String {
        switch action {
        case .preview: return "eye"
        case .source: return "doc.text"
        case .edit: return "pencil"
        case .find: return "magnifyingglass"
        case .goToLine: return "arrow.right.to.line"
        case .wordWrap: return "text.alignleft"
        case .selectText: return "character.cursor.ibeam"
        case .copyPath, .copyContents, .copyPreview: return "doc.on.doc"
        case .openPDF: return "arrow.up.left.and.arrow.down.right"
        case .openSafari: return "safari"
        case .quickLook: return "eye"
        case .share: return "square.and.arrow.up"
        case .refresh: return "arrow.clockwise"
        }
    }
}
