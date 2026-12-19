import Foundation

/// Mutable in-memory backing store for M4-A developer surfaces owned by `PreviewGoatCoreClient`.
final class PreviewDevSurfaceBacking: @unchecked Sendable {
    var diffFilesByScope: [DiffScope: [DiffFileDetail]]
    var diffReviewComments: [PrReviewCommentItem]
    var diffRevision: UInt64 = 1

    var directoryEntries: [String: [FileTreeEntryItem]]
    var expandedDirectories: Set<String>
    var filePreviews: [String: FilePreviewResult]
    var filesRevision: UInt64 = 1

    var terminalSessions: [TerminalSessionItem]
    var activeTerminalSessionID: String?
    var terminalRevision: UInt64 = 1
    var nextLineCounter: Int = 100

    var prDetailsByID: [String: PrDetailItem]
    var prOrder: [String]
    var prRevision: UInt64 = 1

    init() {
        self.diffFilesByScope = PreviewDevSurfaceFixtures.sampleDiffFilesByScope()
        self.diffReviewComments = PreviewDevSurfaceFixtures.sampleDiffReviewComments()
        self.directoryEntries = PreviewDevSurfaceFixtures.sampleDirectoryEntries()
        self.expandedDirectories = ["apps", "apps/mobile-ios"]
        self.filePreviews = PreviewDevSurfaceFixtures.sampleFilePreviews()
        let sessions = PreviewDevSurfaceFixtures.sampleTerminalSessions()
        self.terminalSessions = sessions
        self.activeTerminalSessionID = sessions.first?.sessionID
        let details = PreviewDevSurfaceFixtures.samplePullRequestDetails()
        self.prDetailsByID = Dictionary(uniqueKeysWithValues: details.map { ($0.summary.prID, $0) })
        self.prOrder = details.map(\.summary.prID)
    }

    func buildVisibleFileTree() -> [FileTreeEntryItem] {
        var result: [FileTreeEntryItem] = []
        func appendChildren(of dir: String) {
            guard let children = directoryEntries[dir] else { return }
            for entry in children {
                let isExpanded = entry.kind == .directory && expandedDirectories.contains(entry.path)
                result.append(
                    FileTreeEntryItem(
                        path: entry.path,
                        name: entry.name,
                        kind: entry.kind,
                        depth: entry.depth,
                        sizeBytes: entry.sizeBytes,
                        ignored: entry.ignored,
                        expanded: isExpanded,
                        loaded: entry.loaded
                    )
                )
                if isExpanded {
                    appendChildren(of: entry.path)
                }
            }
        }
        appendChildren(of: "")
        return result
    }
}

extension PreviewGoatCoreClient {
    // MARK: - Diff Viewer

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try checkForcedError()
        return lock.withLock {
            let files = devSurfaces.diffFilesByScope[scope] ?? []
            let summaries = files.map(\.summary)
            return DiffSnapshot(
                scope: scope,
                revision: devSurfaces.diffRevision,
                totalFiles: summaries.count,
                reviewedFiles: summaries.filter(\.reviewed).count,
                totalAdditions: summaries.reduce(0) { $0 + $1.additions },
                totalDeletions: summaries.reduce(0) { $0 + $1.deletions },
                files: summaries
            )
        }
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        try checkForcedError()
        return try lock.withLock {
            guard let found = (devSurfaces.diffFilesByScope[scope] ?? []).first(where: { $0.summary.path == path }) else {
                throw GoatCoreError.rpcFailure(message: "Diff file '\(path)' not found in \(scope.rawValue).")
            }
            return found
        }
    }

    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        try checkForcedError()
        return try lock.withLock {
            guard var files = devSurfaces.diffFilesByScope[scope],
                  let idx = files.firstIndex(where: { $0.summary.path == path }) else {
                throw GoatCoreError.rpcFailure(message: "Diff file '\(path)' not found.")
            }
            let current = files[idx]
            let nextReviewed = !current.summary.reviewed
            let nextSummary = DiffFileSummaryItem(
                path: current.summary.path,
                oldPath: current.summary.oldPath,
                status: current.summary.status,
                additions: current.summary.additions,
                deletions: current.summary.deletions,
                isBinary: current.summary.isBinary,
                isTruncated: current.summary.isTruncated,
                reviewed: nextReviewed,
                syntaxHint: current.summary.syntaxHint
            )
            files[idx] = DiffFileDetail(
                summary: nextSummary,
                truncationReason: current.truncationReason,
                hunks: current.hunks
            )
            devSurfaces.diffFilesByScope[scope] = files
            devSurfaces.diffRevision &+= 1
            return nextReviewed
        }
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        try checkForcedError()
        return lock.withLock {
            devSurfaces.diffReviewComments.filter { $0.path == path }
        }
    }

    // MARK: - Files Browser

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try checkForcedError()
        try Self.validateRelativePath(dirPath, allowEmpty: true)
        return lock.withLock {
            FilesSnapshot(
                revision: devSurfaces.filesRevision,
                cachedDirectoryCount: devSurfaces.directoryEntries.count,
                cachedPreviewCount: devSurfaces.filePreviews.count,
                visibleEntries: devSurfaces.buildVisibleFileTree()
            )
        }
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try checkForcedError()
        try Self.validateRelativePath(dirPath, allowEmpty: false)
        return lock.withLock {
            if expanded {
                devSurfaces.expandedDirectories.insert(dirPath)
            } else {
                devSurfaces.expandedDirectories.remove(dirPath)
            }
            devSurfaces.filesRevision &+= 1
            return FilesSnapshot(
                revision: devSurfaces.filesRevision,
                cachedDirectoryCount: devSurfaces.directoryEntries.count,
                cachedPreviewCount: devSurfaces.filePreviews.count,
                visibleEntries: devSurfaces.buildVisibleFileTree()
            )
        }
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: false)
        return try lock.withLock {
            guard let preview = devSurfaces.filePreviews[path] else {
                throw GoatCoreError.rpcFailure(message: "File '\(path)' not found.")
            }
            if preview.meta.isBinary || preview.meta.exceedsSizeLimit {
                return FilePreviewResult(meta: preview.meta, slice: nil, syntaxHint: preview.syntaxHint)
            }
            guard let fullSlice = preview.slice else { return preview }
            let clampedStart = max(1, startLine)
            let maxSpan = 200
            let clampedEnd = min(max(clampedStart, endLine), clampedStart + maxSpan - 1)
            let filtered = fullSlice.lines.filter { $0.lineNumber >= clampedStart && $0.lineNumber <= clampedEnd }
            let slice = FileLineSliceItem(
                path: fullSlice.path,
                startLine: clampedStart,
                endLine: filtered.last?.lineNumber ?? clampedStart,
                totalLines: fullSlice.totalLines,
                isBinary: false,
                hasMore: (filtered.last?.lineNumber ?? clampedEnd) < fullSlice.totalLines,
                lines: filtered
            )
            return FilePreviewResult(meta: preview.meta, slice: slice, syntaxHint: preview.syntaxHint)
        }
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try checkForcedError()
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return [] }
        return lock.withLock {
            let allEntries = devSurfaces.directoryEntries.values.flatMap { $0 }
            let matches: [FileSearchMatchItem] = allEntries.compactMap { entry in
                let lowerName = entry.name.lowercased()
                let lowerPath = entry.path.lowercased()
                if lowerName == needle {
                    return FileSearchMatchItem(path: entry.path, name: entry.name, kind: entry.kind, score: 100)
                }
                if lowerName.contains(needle) {
                    return FileSearchMatchItem(path: entry.path, name: entry.name, kind: entry.kind, score: 75)
                }
                if lowerPath.contains(needle) {
                    return FileSearchMatchItem(path: entry.path, name: entry.name, kind: entry.kind, score: 50)
                }
                return nil
            }
            return Array(matches.sorted { $0.score > $1.score || ($0.score == $1.score && $0.path < $1.path) }.prefix(max(1, limit)))
        }
    }

    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: true)
        return lock.withLock {
            devSurfaces.filesRevision &+= 1
            return FilesSnapshot(
                revision: devSurfaces.filesRevision,
                cachedDirectoryCount: devSurfaces.directoryEntries.count,
                cachedPreviewCount: devSurfaces.filePreviews.count,
                visibleEntries: devSurfaces.buildVisibleFileTree()
            )
        }
    }

    public func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: false)
        return try lock.withLock {
            guard let entry = devSurfaces.directoryEntries.values.lazy.flatMap({ $0 }).first(where: { $0.path == path }) else {
                throw GoatCoreError.rpcFailure(message: "File '\(path)' not found.")
            }
            return entry.kind
        }
    }

    public func canWriteFiles(scope: FilesScope) async throws -> Bool {
        try checkForcedError()
        return true
    }

    public func canReadFiles(scope: FilesScope) async throws -> Bool {
        try checkForcedError()
        return true
    }

    public func createDirectory(scope: FilesScope, path: String) async throws {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: false)
        let parts = path.split(separator: "/").map(String.init)
        guard !parts.isEmpty, !parts.contains(".") else {
            throw GoatCoreError.rpcFailure(message: "Invalid folder name.")
        }
        try lock.withLock {
            var parent = ""
            for (index, part) in parts.enumerated() {
                let next = parent.isEmpty ? part : "\(parent)/\(part)"
                if let existing = devSurfaces.directoryEntries[parent]?.first(where: { $0.name == part }) {
                    guard existing.kind == .directory, index < parts.count - 1 else {
                        throw GoatCoreError.rpcFailure(message: "An entry already exists at \(next).")
                    }
                } else {
                    let entry = FileTreeEntryItem(path: next, name: part, kind: .directory, depth: index)
                    devSurfaces.directoryEntries[parent, default: []].append(entry)
                    devSurfaces.directoryEntries[next] = []
                }
                parent = next
            }
            devSurfaces.filesRevision &+= 1
        }
    }

    public func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: false)
        if path == "fixtures/example.html" { return GoatFileContent(contents: PreviewFileFixtures.html, truncated: false) }
        return try lock.withLock {
            guard let preview = devSurfaces.filePreviews[path], !preview.isBinaryBlocked,
                  !preview.isOversizedBlocked, let slice = preview.slice else {
                throw GoatCoreError.rpcFailure(message: "File '\(path)' is unavailable.")
            }
            return GoatFileContent(contents: slice.lines.map(\.text).joined(separator: "\n"), truncated: preview.meta.truncated)
        }
    }

    public func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        try checkForcedError()
        try Self.validateRelativePath(path, allowEmpty: false)
        if ["fixtures/example.html", "fixtures/example.pdf"].contains(path),
           let url = URL(string: "https://preview.invalid/api/assets/\(path)") { return url }
        guard path == "assets/goat-icon.png", let url = Bundle.module.url(forResource: "PreviewFile", withExtension: "png") else {
            throw GoatCoreError.rpcFailure(message: "No preview asset is available for '\(path)'.")
        }
        return url
    }

    private static func validateRelativePath(_ path: String, allowEmpty: Bool) throws {
        if path.isEmpty {
            if allowEmpty { return }
            throw GoatCoreError.rpcFailure(message: "Path cannot be empty.")
        }
        if path.contains("\0")
            || path.contains("\\")
            || path.hasPrefix("/")
            || path.split(separator: "/").contains("..") {
            throw GoatCoreError.rpcFailure(message: "Invalid workspace path '\(path)': traversal rejected.")
        }
    }

    // MARK: - Scoped tree (previews show the same fixture tree for a project or a thread)

    public func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot {
        try await loadFilesSnapshot(threadID: scope.threadId, dirPath: dirPath)
    }

    public func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await setDirectoryExpanded(threadID: scope.threadId, dirPath: dirPath, expanded: expanded)
    }

    public func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await searchFiles(threadID: scope.threadId, query: query, limit: limit)
    }

    public func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot {
        try await invalidateFilePath(threadID: scope.threadId, path: path)
    }
}
