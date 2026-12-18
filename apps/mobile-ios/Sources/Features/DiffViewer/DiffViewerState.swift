import Foundation

public enum DiffViewerLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(DiffSnapshot)
    case failed(String)
}

public enum DiffFileLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(DiffFileDetail)
    case failed(String)
}

public enum DiffReviewFilter: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all = "All"
    case unreviewed = "Unreviewed"
    case reviewed = "Reviewed"

    public var id: String { rawValue }
}

/// Formats a `DiffFileDetail` or single `DiffHunkItem` into clean unified patch text for clipboard copy.
public enum DiffClipboardFormatter {
    public static func formatFile(_ detail: DiffFileDetail) -> String {
        var lines: [String] = []
        let oldHeader = detail.summary.oldPath ?? detail.summary.path
        lines.append("--- a/\(oldHeader)")
        lines.append("+++ b/\(detail.summary.path)")
        for hunk in detail.hunks {
            lines.append(formatHunk(hunk))
        }
        return lines.joined(separator: "\n")
    }

    public static func formatHunk(_ hunk: DiffHunkItem) -> String {
        var out: [String] = [hunk.header]
        for line in hunk.lines {
            let prefix: String
            switch line.kind {
            case .addition: prefix = "+"
            case .deletion: prefix = "-"
            case .context: prefix = " "
            case .noNewline: prefix = "\\"
            }
            out.append("\(prefix)\(line.content)")
        }
        return out.joined(separator: "\n")
    }
}
