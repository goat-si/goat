import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thin Swift bridge over Rust `FilesStoreHandle` (`crates/goat2-client-ffi/src/domains_mvp_ffi/files.rs`).
/// Routes 100% of tree, preview cache, line slicing, search, and invalidation through Rust when
/// `GoatClientCore` is linked, with a minimal pure-Swift fallback for SwiftPM tests/previews.
public final class RustFilesStoreBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.FilesStoreHandle
    #else
    private let lock = NSLock()
    private var entriesByDir: [String: [FileTreeEntryItem]] = [:]
    private var expandedDirs: Set<String> = []
    private var previewsByPath: [String: (lines: [String], isBinary: Bool, totalBytes: UInt64)] = [:]
    private var rev: UInt64 = 0
    #endif
    public let maxPreviewBytes: UInt64
    public let maxSliceLines: UInt32

    public init(maxPreviewBytes: UInt64 = 2 * 1024 * 1024, maxSliceLines: UInt32 = 200) {
        self.maxPreviewBytes = maxPreviewBytes
        self.maxSliceLines = max(1, maxSliceLines)
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.FilesStoreHandle(
            maxPreviewBytes: maxPreviewBytes,
            maxSliceLines: max(1, maxSliceLines)
        )
        #endif
    }

    @discardableResult
    public func setDirectoryEntries(dirPath: String, entries: [FileTreeEntryItem]) -> [FileTreeEntryItem] {
        #if canImport(GoatClientCore)
        let inputs = entries.map {
            GoatClientCore.FfiFileTreeEntryInput(
                path: $0.path,
                kind: Self.toFfiKind($0.kind),
                sizeBytes: $0.sizeBytes,
                ignored: $0.ignored
            )
        }
        return (try? handle.setDirectoryEntries(dirPath: dirPath, entries: inputs).map(Self.fromFfiEntry)) ?? entries
        #else
        return lock.withLock {
            rev &+= 1
            entriesByDir[dirPath] = entries
            return entries
        }
        #endif
    }

    /// Syncs a full snapshot's visible entries into Rust grouped by parent directory.
    public func syncSnapshot(_ snapshot: FilesSnapshot) {
        var grouped: [String: [FileTreeEntryItem]] = [:]
        var expanded: [String] = []
        for entry in snapshot.visibleEntries {
            let parent = (entry.path as NSString).deletingLastPathComponent
            let dirKey = parent == "." ? "" : parent
            grouped[dirKey, default: []].append(entry)
            if entry.kind == .directory, entry.expanded {
                expanded.append(entry.path)
            }
        }
        for (dir, list) in grouped.sorted(by: { $0.key.count < $1.key.count }) {
            _ = setDirectoryEntries(dirPath: dir, entries: list)
        }
        for dir in expanded {
            _ = setDirExpanded(dirPath: dir, expanded: true)
        }
    }

    @discardableResult
    public func setDirExpanded(dirPath: String, expanded: Bool) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.setDirExpanded(dirPath: dirPath, expanded: expanded)) ?? false
        #else
        return lock.withLock {
            rev &+= 1
            if expanded { expandedDirs.insert(dirPath) } else { expandedDirs.remove(dirPath) }
            return true
        }
        #endif
    }

    public func visibleTree() -> [FileTreeEntryItem] {
        #if canImport(GoatClientCore)
        return (try? handle.visibleTree().map(Self.fromFfiEntry)) ?? []
        #else
        return lock.withLock {
            func collect(_ dir: String) -> [FileTreeEntryItem] {
                var out: [FileTreeEntryItem] = []
                for entry in entriesByDir[dir] ?? [] {
                    let isExpanded = expandedDirs.contains(entry.path) || entry.expanded
                    out.append(FileTreeEntryItem(
                        path: entry.path, name: entry.name, kind: entry.kind, depth: entry.depth,
                        sizeBytes: entry.sizeBytes, ignored: entry.ignored, expanded: isExpanded,
                        loaded: entriesByDir[entry.path] != nil || entry.loaded
                    ))
                    if entry.kind == .directory, isExpanded { out.append(contentsOf: collect(entry.path)) }
                }
                return out
            }
            return collect("")
        }
        #endif
    }

    @discardableResult
    public func cacheFilePreview(
        path: String,
        content: String,
        isBinary: Bool,
        totalBytes: UInt64
    ) -> FilePreviewMetaItem? {
        #if canImport(GoatClientCore)
        guard let meta = try? handle.cacheFilePreview(
            path: path, content: content, isBinary: isBinary, totalBytes: totalBytes
        ) else { return nil }
        return FilePreviewMetaItem(
            path: meta.path, totalBytes: meta.totalBytes, totalLines: Int(meta.totalLines),
            isBinary: meta.isBinary, truncated: meta.truncated, maxPreviewBytes: maxPreviewBytes
        )
        #else
        guard totalBytes <= maxPreviewBytes else { return nil }
        let lines = isBinary ? [] : content.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let trimmedLines = (lines.last == "" && content.hasSuffix("\n")) ? Array(lines.dropLast()) : lines
        return lock.withLock {
            rev &+= 1
            previewsByPath[path] = (trimmedLines, isBinary, totalBytes)
            return FilePreviewMetaItem(
                path: path, totalBytes: totalBytes, totalLines: trimmedLines.count,
                isBinary: isBinary, truncated: false, maxPreviewBytes: maxPreviewBytes
            )
        }
        #endif
    }

    public func sliceFileLines(path: String, startLine: Int, endLine: Int) -> FileLineSliceItem? {
        let clampedStart = max(1, startLine)
        let clampedEnd = min(max(clampedStart, endLine), clampedStart + Int(maxSliceLines) - 1)
        #if canImport(GoatClientCore)
        guard let slice = try? handle.sliceFileLines(
            path: path, startLine: UInt32(clampedStart), endLine: UInt32(clampedEnd)
        ) else { return nil }
        return FileLineSliceItem(
            path: slice.path, startLine: Int(slice.startLine), endLine: Int(slice.endLine),
            totalLines: Int(slice.totalLines), isBinary: slice.isBinary, hasMore: slice.hasMore,
            lines: slice.lines.map { FileLineItem(lineNumber: Int($0.lineNumber), text: $0.text) }
        )
        #else
        return lock.withLock {
            guard let cached = previewsByPath[path] else { return nil }
            let total = cached.lines.count
            guard !cached.isBinary, total > 0, clampedStart <= total else {
                return FileLineSliceItem(path: path, startLine: clampedStart, endLine: clampedStart, totalLines: total, isBinary: cached.isBinary, hasMore: false, lines: [])
            }
            let effectiveEnd = min(clampedEnd, total)
            let items = (clampedStart...effectiveEnd).map { FileLineItem(lineNumber: $0, text: cached.lines[$0 - 1]) }
            return FileLineSliceItem(
                path: path, startLine: clampedStart, endLine: effectiveEnd,
                totalLines: total, isBinary: false, hasMore: effectiveEnd < total, lines: items
            )
        }
        #endif
    }

    public func searchFiles(query: String, limit: Int) -> [FileSearchMatchItem] {
        let clampedLimit = UInt32(max(1, limit))
        #if canImport(GoatClientCore)
        return (try? handle.searchFiles(query: query, limit: clampedLimit).map {
            FileSearchMatchItem(path: $0.path, name: $0.name, kind: Self.fromFfiKind($0.kind), score: Int($0.score))
        }) ?? []
        #else
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return [] }
        return lock.withLock {
            entriesByDir.values.flatMap { $0 }
                .filter { $0.path.lowercased().contains(q) || $0.name.lowercased().contains(q) }
                .prefix(Int(clampedLimit))
                .map { FileSearchMatchItem(path: $0.path, name: $0.name, kind: $0.kind, score: $0.name.lowercased() == q ? 100 : 50) }
        }
        #endif
    }

    @discardableResult
    public func invalidatePath(_ path: String) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.invalidatePath(path: path)) ?? false
        #else
        return lock.withLock {
            rev &+= 1
            let removedPreview = previewsByPath.removeValue(forKey: path) != nil
            let removedDir = entriesByDir.removeValue(forKey: path) != nil
            return removedPreview || removedDir
        }
        #endif
    }

    public func clear() {
        #if canImport(GoatClientCore)
        try? handle.clear()
        #else
        lock.withLock {
            rev &+= 1
            entriesByDir.removeAll()
            expandedDirs.removeAll()
            previewsByPath.removeAll()
        }
        #endif
    }

    #if canImport(GoatClientCore)
    private static func toFfiKind(_ kind: FileEntryKind) -> GoatClientCore.FfiFileEntryKind {
        switch kind {
        case .file: return .file
        case .directory: return .directory
        case .symlink: return .symlink
        }
    }

    private static func fromFfiKind(_ kind: GoatClientCore.FfiFileEntryKind) -> FileEntryKind {
        switch kind {
        case .file: return .file
        case .directory: return .directory
        case .symlink: return .symlink
        }
    }

    private static func fromFfiEntry(_ entry: GoatClientCore.FfiFileTreeEntry) -> FileTreeEntryItem {
        FileTreeEntryItem(
            path: entry.path, name: entry.name, kind: fromFfiKind(entry.kind), depth: Int(entry.depth),
            sizeBytes: entry.sizeBytes, ignored: entry.ignored, expanded: entry.expanded, loaded: entry.loaded
        )
    }
    #endif
}
