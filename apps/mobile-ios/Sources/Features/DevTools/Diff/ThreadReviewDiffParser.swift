import Foundation

// MARK: - Renderable Diff Models (RN `apps/mobile/src/features/review/reviewModel.ts`)

public enum ReviewChangeKind: String, Sendable, Equatable, Hashable {
    case context
    case add
    case delete

    public var changeMarker: String {
        switch self {
        case .add: return "+"
        case .delete: return "-"
        case .context: return " "
        }
    }
}

public struct ReviewRenderableLineRow: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let change: ReviewChangeKind
    public let oldLineNumber: Int?
    public let newLineNumber: Int?
    public let content: String

    public init(
        id: String,
        change: ReviewChangeKind,
        oldLineNumber: Int?,
        newLineNumber: Int?,
        content: String
    ) {
        self.id = id
        self.change = change
        self.oldLineNumber = oldLineNumber
        self.newLineNumber = newLineNumber
        self.content = content
    }

    public var unifiedLineNumber: Int? { newLineNumber ?? oldLineNumber }
    public var changeMarker: String { change.changeMarker }
}

public struct ReviewRenderableHunkRow: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let header: String
    public let context: String?

    public init(id: String, header: String, context: String? = nil) {
        self.id = id
        self.header = header
        self.context = context
    }
}

public enum ReviewRenderableRow: Identifiable, Sendable, Equatable, Hashable {
    case hunk(ReviewRenderableHunkRow)
    case line(ReviewRenderableLineRow)

    public var id: String {
        switch self {
        case .hunk(let row): return row.id
        case .line(let row): return row.id
        }
    }
}

public enum ReviewFilePreviewReason: String, Sendable, Equatable, Hashable {
    case nonText = "non-text"
    case large
}

public enum ReviewFilePreviewState: Sendable, Equatable, Hashable {
    case render
    case suppressed(
        reason: ReviewFilePreviewReason,
        title: String,
        message: String,
        actionLabel: String?
    )
}

public struct ReviewRenderableFile: Identifiable, Sendable, Equatable, Hashable {
    public static let largeDiffLineThreshold = 400
    public static let largeDiffCharacterThreshold = 24_000

    public static let nonTextExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "avif", "heic", "tif", "tiff",
        "mp3", "wav", "flac", "ogg", "m4a", "aac",
        "mp4", "mov", "avi", "mkv", "webm",
        "pdf", "zip", "gz", "tgz", "bz2", "7z", "rar",
        "woff", "woff2", "ttf", "otf", "eot",
        "wasm", "exe", "dll", "so", "dylib",
    ]

    public let id: String
    public let path: String
    public let previousPath: String?
    public let additions: Int
    public let deletions: Int
    public let rows: [ReviewRenderableRow]
    public let lineRows: [ReviewRenderableLineRow]
    public let previewState: ReviewFilePreviewState

    public init(
        id: String,
        path: String,
        previousPath: String? = nil,
        additions: Int,
        deletions: Int,
        rows: [ReviewRenderableRow]
    ) {
        self.id = id
        self.path = path
        self.previousPath = previousPath
        self.additions = additions
        self.deletions = deletions
        self.rows = rows
        let extractedLines: [ReviewRenderableLineRow] = rows.compactMap {
            if case .line(let line) = $0 { return line }
            return nil
        }
        self.lineRows = extractedLines
        self.previewState = Self.computePreviewState(path: path, rows: rows, lineCount: extractedLines.count)
    }

    public func updatingCounts(additions: Int, deletions: Int) -> ReviewRenderableFile {
        ReviewRenderableFile(
            id: id,
            path: path,
            previousPath: previousPath,
            additions: additions,
            deletions: deletions,
            rows: rows
        )
    }

    private static func computePreviewState(
        path: String,
        rows: [ReviewRenderableRow],
        lineCount: Int
    ) -> ReviewFilePreviewState {
        if let ext = fileExtension(for: path), nonTextExtensions.contains(ext) {
            return .suppressed(
                reason: .nonText,
                title: "Non-text file",
                message: "Diff preview is not available for this file format.",
                actionLabel: nil
            )
        }
        let charCount = rows.reduce(0) { total, row in
            switch row {
            case .line(let line): return total + line.content.count
            case .hunk(let hunk): return total + hunk.header.count
            }
        }
        if lineCount > largeDiffLineThreshold || charCount > largeDiffCharacterThreshold {
            return .suppressed(
                reason: .large,
                title: "Large diff",
                message: "Large diffs are not rendered by default.",
                actionLabel: "Load diff"
            )
        }
        return .render
    }

    private static func fileExtension(for path: String) -> String? {
        let filename = path.split(separator: "/").last.map(String.init) ?? path
        guard let dot = filename.lastIndex(of: "."), dot != filename.startIndex else { return nil }
        let ext = String(filename[filename.index(after: dot)...]).lowercased()
        guard !ext.isEmpty, ext.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }) else {
            return nil
        }
        return ext
    }
}

public enum ReviewParsedDiff: Sendable, Equatable {
    case empty
    case raw(text: String, reason: String, notice: String?)
    case files(
        files: [ReviewRenderableFile],
        fileCount: Int,
        additions: Int,
        deletions: Int,
        notice: String?
    )

    public var notice: String? {
        switch self {
        case .empty: return nil
        case .raw(_, _, let notice): return notice
        case .files(_, _, _, _, let notice): return notice
        }
    }

    public var files: [ReviewRenderableFile] {
        if case .files(let files, _, _, _, _) = self { return files }
        return []
    }
}

// MARK: - Unified Diff Parser

public enum ReviewDiffParser {
    public static func parse(
        diff: String?,
        section: ThreadReviewSectionPayload? = nil
    ) -> ReviewParsedDiff {
        guard let diff, !diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .empty
        }

        let (text, markerTruncated) = splitTruncationMarker(diff)
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .empty
        }

        let initialNotice = markerTruncated
            ? "Diff output hit the server size cap. Showing the available excerpt."
            : nil

        let scopePrefix = section?.id ?? "diff"
        let parsedDetails = RustDiffReadStoreBridge.parseUnifiedDiff(text, scope: .workingTree)
        let parsedFiles = parsedDetails.enumerated().map { index, detail in
            renderableFile(from: detail, fileIndex: index, scopePrefix: scopePrefix)
        }

        let baseParsed: ReviewParsedDiff
        if parsedFiles.isEmpty {
            let reason = markerTruncated
                ? "Diff was truncated before it could be parsed completely. Showing the raw excerpt."
                : "Unsupported diff format. Showing raw patch."
            baseParsed = .raw(text: text, reason: reason, notice: initialNotice)
        } else {
            let totalAdditions = parsedFiles.reduce(0) { $0 + $1.additions }
            let totalDeletions = parsedFiles.reduce(0) { $0 + $1.deletions }
            baseParsed = .files(
                files: parsedFiles,
                fileCount: parsedFiles.count,
                additions: totalAdditions,
                deletions: totalDeletions,
                notice: initialNotice
            )
        }

        return applyReviewDiffMetadata(baseParsed, section: section)
    }

    public static func applyReviewDiffMetadata(
        _ previewDiff: ReviewParsedDiff,
        section: ThreadReviewSectionPayload?
    ) -> ReviewParsedDiff {
        if case .empty = previewDiff { return .empty }
        let notice: String?
        if section?.truncated == true {
            let suffix = section?.files != nil ? " Counts include all changes." : ""
            notice = "This preview exceeds the size limit. Changes shown are incomplete.\(suffix)"
        } else {
            notice = previewDiff.notice
        }

        switch previewDiff {
        case .empty:
            return .empty
        case .raw(let text, let reason, _):
            return .raw(text: text, reason: reason, notice: notice)
        case .files(let files, let fileCount, let additions, let deletions, _):
            guard let sectionFiles = section?.files else {
                return .files(files: files, fileCount: fileCount, additions: additions, deletions: deletions, notice: notice)
            }
            let totalAdditions = sectionFiles.reduce(0) { $0 + $1.additions }
            let totalDeletions = sectionFiles.reduce(0) { $0 + $1.deletions }
            let statsByPath = Dictionary(sectionFiles.map { ($0.path, $0) }, uniquingKeysWith: { _, latest in latest })
            let updatedFiles = files.map { file -> ReviewRenderableFile in
                guard let stat = statsByPath[file.path] else { return file }
                return file.updatingCounts(additions: stat.additions, deletions: stat.deletions)
            }
            return .files(files: updatedFiles, fileCount: sectionFiles.count, additions: totalAdditions, deletions: totalDeletions, notice: notice)
        }
    }

    private static func splitTruncationMarker(_ diff: String) -> (String, Bool) {
        let pattern = #"(?:(?:\r?\n){1,2}|^)\[truncated\]\s*$"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return (diff, false) }
        let nsRange = NSRange(diff.startIndex..., in: diff)
        guard let match = regex.firstMatch(in: diff, range: nsRange),
              let range = Range(match.range, in: diff)
        else { return (diff, false) }
        return (String(diff[..<range.lowerBound]), true)
    }

    private static func renderableFile(
        from detail: DiffFileDetail,
        fileIndex: Int,
        scopePrefix: String
    ) -> ReviewRenderableFile {
        let fileID = "\(scopePrefix):f\(fileIndex)"
        var rows: [ReviewRenderableRow] = []
        var rowIndex = 0
        for (hunkIndex, hunk) in detail.hunks.enumerated() {
            rows.append(.hunk(ReviewRenderableHunkRow(
                id: "\(fileID):hunk:\(hunkIndex)",
                header: "@@ -\(hunk.oldStart),\(hunk.oldCount) +\(hunk.newStart),\(hunk.newCount) @@",
                context: hunk.heading
            )))
            for line in hunk.lines {
                let change: ReviewChangeKind
                switch line.kind {
                case .addition: change = .add
                case .deletion: change = .delete
                case .context: change = .context
                case .noNewline: continue
                }
                rows.append(.line(ReviewRenderableLineRow(
                    id: "\(fileID):row:\(rowIndex)",
                    change: change,
                    oldLineNumber: line.oldLine,
                    newLineNumber: line.newLine,
                    content: line.content
                )))
                rowIndex += 1
            }
        }
        return ReviewRenderableFile(
            id: "\(fileID):\(detail.summary.path)",
            path: detail.summary.path,
            previousPath: detail.summary.oldPath,
            additions: detail.summary.additions,
            deletions: detail.summary.deletions,
            rows: rows
        )
    }
}
