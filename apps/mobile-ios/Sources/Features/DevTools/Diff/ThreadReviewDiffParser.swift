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
        let parsedFiles = parseGitDiffBlocks(from: text, scopePrefix: scopePrefix)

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

    private static func parseGitDiffBlocks(
        from text: String,
        scopePrefix: String
    ) -> [ReviewRenderableFile] {
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
        let rawLines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var blocks: [[String]] = []
        var current: [String] = []

        for line in rawLines {
            if line.hasPrefix("diff --git ") {
                if !current.isEmpty { blocks.append(current) }
                current = [line]
            } else if !current.isEmpty {
                current.append(line)
            }
        }
        if !current.isEmpty { blocks.append(current) }

        return blocks.enumerated().compactMap { index, block in
            parseFileBlock(block, fileIndex: index, scopePrefix: scopePrefix)
        }
    }

    private static func parseFileBlock(
        _ lines: [String],
        fileIndex: Int,
        scopePrefix: String
    ) -> ReviewRenderableFile? {
        guard let headerLine = lines.first else { return nil }
        let (headerOld, headerNew) = parseDiffGitHeader(headerLine)
        var oldPath: String? = headerOld
        var newPath: String? = headerNew
        var renameFrom: String?
        var renameTo: String?

        var rows: [ReviewRenderableRow] = []
        var hunkIndex = 0
        var rowIndex = 0
        var additions = 0
        var deletions = 0
        var inHunk = false
        var oldLine = 0
        var newLine = 0
        var remainingOld = 0
        var remainingNew = 0

        let fileID = "\(scopePrefix):f\(fileIndex)"

        for line in lines.dropFirst() {
            if let hunk = parseHunkHeader(line) {
                inHunk = true
                oldLine = hunk.oldStart
                newLine = hunk.newStart
                remainingOld = hunk.oldCount
                remainingNew = hunk.newCount
                rows.append(.hunk(ReviewRenderableHunkRow(
                    id: "\(fileID):hunk:\(hunkIndex)",
                    header: hunk.header,
                    context: hunk.context
                )))
                hunkIndex += 1
                continue
            }

            if !inHunk {
                if line.hasPrefix("rename from ") {
                    renameFrom = stripGitPathPrefix(String(line.dropFirst("rename from ".count)))
                } else if line.hasPrefix("rename to ") {
                    renameTo = stripGitPathPrefix(String(line.dropFirst("rename to ".count)))
                } else if line.hasPrefix("--- ") {
                    let raw = stripPatchTimestamp(String(line.dropFirst(4)))
                    oldPath = raw == "/dev/null" ? nil : stripGitPathPrefix(raw)
                } else if line.hasPrefix("+++ ") {
                    let raw = stripPatchTimestamp(String(line.dropFirst(4)))
                    newPath = raw == "/dev/null" ? nil : stripGitPathPrefix(raw)
                }
                continue
            }

            if line == #"\ No newline at end of file"# { continue }

            if line.hasPrefix("+") {
                rows.append(.line(ReviewRenderableLineRow(id: "\(fileID):row:\(rowIndex)", change: .add, oldLineNumber: nil, newLineNumber: newLine, content: String(line.dropFirst()))))
                rowIndex += 1
                newLine += 1
                remainingNew = max(0, remainingNew - 1)
                additions += 1
            } else if line.hasPrefix("-") {
                rows.append(.line(ReviewRenderableLineRow(id: "\(fileID):row:\(rowIndex)", change: .delete, oldLineNumber: oldLine, newLineNumber: nil, content: String(line.dropFirst()))))
                rowIndex += 1
                oldLine += 1
                remainingOld = max(0, remainingOld - 1)
                deletions += 1
            } else if line.hasPrefix(" ") || (line.isEmpty && (remainingOld > 0 || remainingNew > 0)) {
                let content = line.isEmpty ? "" : String(line.dropFirst())
                rows.append(.line(ReviewRenderableLineRow(id: "\(fileID):row:\(rowIndex)", change: .context, oldLineNumber: oldLine, newLineNumber: newLine, content: content)))
                rowIndex += 1
                oldLine += 1
                newLine += 1
                remainingOld = max(0, remainingOld - 1)
                remainingNew = max(0, remainingNew - 1)
            }
        }

        let resolvedPath = renameTo ?? newPath ?? oldPath ?? headerNew ?? headerOld ?? ""
        guard !resolvedPath.isEmpty else { return nil }
        let candidatePrev = renameFrom ?? oldPath
        let previousPath = (candidatePrev != nil && candidatePrev != resolvedPath) ? candidatePrev : nil

        return ReviewRenderableFile(
            id: "\(fileID):\(resolvedPath)",
            path: resolvedPath,
            previousPath: previousPath,
            additions: additions,
            deletions: deletions,
            rows: rows
        )
    }

    private struct ParsedHunk {
        let oldStart: Int
        let oldCount: Int
        let newStart: Int
        let newCount: Int
        let header: String
        let context: String?
    }

    private static func parseHunkHeader(_ line: String) -> ParsedHunk? {
        guard line.hasPrefix("@@ -") else { return nil }
        let pattern = #"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: (.*))?$"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return nil }
        let nsRange = NSRange(line.startIndex..., in: line)
        guard let match = regex.firstMatch(in: line, range: nsRange) else { return nil }

        func capture(_ idx: Int) -> String? {
            guard let range = Range(match.range(at: idx), in: line) else { return nil }
            return String(line[range])
        }

        guard let oldStart = capture(1).flatMap(Int.init),
              let newStart = capture(3).flatMap(Int.init)
        else { return nil }
        let oldCount = capture(2).flatMap(Int.init) ?? 1
        let newCount = capture(4).flatMap(Int.init) ?? 1
        let rawContext = capture(5)
        let context = (rawContext?.isEmpty == false) ? rawContext : nil
        return ParsedHunk(
            oldStart: oldStart,
            oldCount: oldCount,
            newStart: newStart,
            newCount: newCount,
            header: "@@ -\(oldStart),\(oldCount) +\(newStart),\(newCount) @@",
            context: context
        )
    }

    private static func parseDiffGitHeader(_ line: String) -> (String?, String?) {
        let rest = String(line.dropFirst("diff --git ".count))
        if rest.contains("\"") {
            let tokens = tokenizeQuotedHeader(rest)
            if tokens.count >= 2 {
                return (stripGitPathPrefix(tokens[0]), stripGitPathPrefix(tokens[1]))
            }
        }
        if let separatorRange = rest.range(of: " b/") {
            let aPart = String(rest[..<separatorRange.lowerBound])
            let bPart = String(rest[rest.index(after: separatorRange.lowerBound)...])
            return (stripGitPathPrefix(aPart), stripGitPathPrefix(bPart))
        }
        let parts = rest.split(separator: " ", maxSplits: 1).map(String.init)
        if parts.count == 2 {
            return (stripGitPathPrefix(parts[0]), stripGitPathPrefix(parts[1]))
        }
        return (nil, nil)
    }

    private static func tokenizeQuotedHeader(_ text: String) -> [String] {
        var result: [String] = []
        var current = ""
        var inQuotes = false
        var escaped = false
        for ch in text {
            if escaped {
                current.append(ch)
                escaped = false
            } else if ch == "\\" && inQuotes {
                current.append(ch)
                escaped = true
            } else if ch == "\"" {
                current.append(ch)
                inQuotes.toggle()
            } else if ch == " " && !inQuotes {
                if !current.isEmpty {
                    result.append(current)
                    current = ""
                }
            } else {
                current.append(ch)
            }
        }
        if !current.isEmpty { result.append(current) }
        return result
    }

    private static func stripPatchTimestamp(_ raw: String) -> String {
        if let tab = raw.firstIndex(of: "\t") { return String(raw[..<tab]) }
        return raw
    }

    private static func stripGitPathPrefix(_ raw: String) -> String {
        var cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.hasPrefix("\""), cleaned.hasSuffix("\""), cleaned.count >= 2 {
            cleaned = decodeGitQuotedPath(String(cleaned.dropFirst().dropLast()))
        }
        if cleaned.hasPrefix("a/") || cleaned.hasPrefix("b/") {
            return String(cleaned.dropFirst(2))
        }
        return cleaned
    }

    private static func decodeGitQuotedPath(_ inner: String) -> String {
        let utf8 = Array(inner.utf8)
        var bytes: [UInt8] = []
        bytes.reserveCapacity(utf8.count)
        var index = 0
        while index < utf8.count {
            let byte = utf8[index]
            if byte == 0x5C, index + 1 < utf8.count { // '\\'
                let next = utf8[index + 1]
                if index + 3 < utf8.count,
                   let d0 = octalDigit(next), d0 <= 3,
                   let d1 = octalDigit(utf8[index + 2]),
                   let d2 = octalDigit(utf8[index + 3]) {
                    bytes.append((d0 << 6) | (d1 << 3) | d2)
                    index += 4
                    continue
                }
                switch next {
                case 0x61: bytes.append(0x07) // \a
                case 0x62: bytes.append(0x08) // \b
                case 0x66: bytes.append(0x0C) // \f
                case 0x6E: bytes.append(0x0A) // \n
                case 0x72: bytes.append(0x0D) // \r
                case 0x74: bytes.append(0x09) // \t
                case 0x76: bytes.append(0x0B) // \v
                case 0x5C: bytes.append(0x5C) // \\
                case 0x22: bytes.append(0x22) // \"
                default: bytes.append(next)
                }
                index += 2
                continue
            }
            bytes.append(byte)
            index += 1
        }
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func octalDigit(_ byte: UInt8) -> UInt8? {
        guard byte >= 0x30 && byte <= 0x37 else { return nil } // '0'...'7'
        return byte - 0x30
    }
}
