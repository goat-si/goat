import Foundation

/// Per-scope file tree cache for `LiveGoatCoreClient` so expanding or collapsing a directory
/// merges its direct children into the existing tree without wiping parent or sibling entries.
final class LiveFileTreeCache: @unchecked Sendable {
    private struct ScopeTree {
        var entriesByDir: [String: [FileTreeEntryItem]] = [:]
        var expandedDirs: Set<String> = []
        var revision: UInt64 = 0
    }

    private let lock = NSLock()
    private let maxScopes: Int
    private var scopes: [String: ScopeTree] = [:]
    private var scopeOrder: [String] = []

    init(maxScopes: Int = 32) {
        self.maxScopes = max(1, maxScopes)
    }

    static func normalizeDirPath(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed == "." || trimmed == "/" { return "" }
        return trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    static func scopeKey(environmentID: String, cwd: String, rawThreadID: String?) -> String {
        "\(environmentID)\u{0000}\(cwd)\u{0000}\(rawThreadID ?? "")"
    }

    func hasDirectory(scopeKey: String, dirPath: String) -> Bool {
        let dir = Self.normalizeDirPath(dirPath)
        return lock.withLock { scopes[scopeKey]?.entriesByDir[dir] != nil }
    }

    func storeListing(
        scopeKey: String,
        dirPath: String,
        entries: [FileTreeEntryItem],
        serverRevision: UInt64?,
        markExpanded: Bool = false
    ) -> FilesSnapshot {
        let dir = Self.normalizeDirPath(dirPath)
        return lock.withLock {
            var tree = scopes[scopeKey] ?? ScopeTree()
            tree.entriesByDir[dir] = entries
            if markExpanded && !dir.isEmpty {
                tree.expandedDirs.insert(dir)
                // Keep every ancestor in the chain expanded so nested children stay visible.
                var ancestor = ""
                for part in dir.split(separator: "/").dropLast() {
                    ancestor = ancestor.isEmpty ? String(part) : "\(ancestor)/\(part)"
                    tree.expandedDirs.insert(ancestor)
                }
            }
            tree.revision = max(tree.revision &+ 1, serverRevision ?? 1)
            scopes[scopeKey] = tree
            touchScopeLocked(scopeKey)
            return buildSnapshot(from: tree, fallbackDir: dir)
        }
    }

    private func touchScopeLocked(_ scopeKey: String) {
        if let idx = scopeOrder.firstIndex(of: scopeKey) {
            scopeOrder.remove(at: idx)
        }
        scopeOrder.append(scopeKey)
        while scopeOrder.count > maxScopes {
            let evicted = scopeOrder.removeFirst()
            scopes.removeValue(forKey: evicted)
        }
    }

    func trimMemory() {
        lock.withLock {
            scopes.removeAll()
            scopeOrder.removeAll()
        }
    }

    var cachedScopeCount: Int {
        lock.withLock { scopes.count }
    }

    func setCollapsed(scopeKey: String, dirPath: String) -> FilesSnapshot? {
        let dir = Self.normalizeDirPath(dirPath)
        return lock.withLock {
            guard var tree = scopes[scopeKey] else { return nil }
            tree.expandedDirs.remove(dir)
            tree.revision &+= 1
            scopes[scopeKey] = tree
            return buildSnapshot(from: tree, fallbackDir: "")
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)\u{0000}"
        lock.withLock {
            scopes = scopes.filter { !$0.key.hasPrefix(prefix) }
            scopeOrder.removeAll { $0.hasPrefix(prefix) }
        }
    }

    private func buildSnapshot(from tree: ScopeTree, fallbackDir: String) -> FilesSnapshot {
        let rootDir = tree.entriesByDir[""] != nil ? "" : fallbackDir
        var visible: [FileTreeEntryItem] = []
        var visitedDirs: Set<String> = []
        appendChildren(of: rootDir, in: tree, visited: &visitedDirs, into: &visible)
        return FilesSnapshot(
            revision: tree.revision,
            cachedDirectoryCount: tree.entriesByDir.count,
            cachedPreviewCount: 0,
            visibleEntries: visible
        )
    }

    private func appendChildren(
        of dir: String,
        in tree: ScopeTree,
        visited: inout Set<String>,
        into out: inout [FileTreeEntryItem]
    ) {
        guard visited.insert(dir).inserted, let children = tree.entriesByDir[dir] else { return }
        for entry in children {
            let normalizedPath = Self.normalizeDirPath(entry.path)
            let isExpanded = entry.kind == .directory && tree.expandedDirs.contains(normalizedPath)
            let depth = max(0, normalizedPath.split(separator: "/").count - 1)
            out.append(
                FileTreeEntryItem(
                    path: normalizedPath,
                    name: entry.name,
                    kind: entry.kind,
                    depth: depth,
                    sizeBytes: entry.sizeBytes,
                    ignored: entry.ignored,
                    expanded: isExpanded,
                    loaded: entry.kind != .directory || tree.entriesByDir[normalizedPath] != nil
                )
            )
            if isExpanded {
                appendChildren(of: normalizedPath, in: tree, visited: &visited, into: &out)
            }
        }
    }
}

/// Canonical `CommandValue` & `HostFrame` unwrapping helpers for `Diff` and `Files` surfaces.
enum LiveDevSurfacesCodec {
    static func unwrapObject(_ raw: String?, keys: [String]) -> [String: Any]? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        for key in keys {
            if let nested = root[key] as? [String: Any] { return nested }
            if let valueObj = root["value"] as? [String: Any],
               let nested = valueObj[key] as? [String: Any] {
                return nested
            }
        }
        return root
    }

    static func parseEntries(from container: [String: Any]?) -> [FileTreeEntryItem] {
        let entriesArr = (container?["entries"] as? [[String: Any]]) ?? []
        return entriesArr.compactMap { dict in
            guard let rawPath = (dict["path"] as? String) ?? (dict["relativePath"] as? String),
                  !rawPath.isEmpty else {
                return nil
            }
            let path = LiveFileTreeCache.normalizeDirPath(rawPath)
            guard !path.isEmpty else { return nil }
            let name = (dict["name"] as? String) ?? URL(fileURLWithPath: path).lastPathComponent
            let kindStr = ((dict["kind"] as? String) ?? "file").lowercased()
            let kind: FileEntryKind = (kindStr == "directory" || kindStr == "dir")
                ? .directory
                : (kindStr == "symlink" ? .symlink : .file)
            let depth = max(0, path.split(separator: "/").count - 1)
            return FileTreeEntryItem(
                path: path,
                name: name,
                kind: kind,
                depth: depth,
                sizeBytes: LiveGoatCoreClientProjections.uint64Value(dict["sizeBytes"]),
                ignored: (dict["ignored"] as? Bool) ?? false,
                expanded: false,
                loaded: true
            )
        }
    }

    /// Computes unified diff hunks from canonical `DiffFileContents` (`oldContents` / `newContents`)
    /// using Swift's built-in `CollectionDifference` with 3 lines of surrounding context.
    static func buildUnifiedHunks(
        oldContents: String,
        newContents: String,
        contextLines: Int = 3
    ) -> [DiffHunkItem] {
        let oldLines = splitLines(oldContents)
        let newLines = splitLines(newContents)
        if oldLines == newLines { return [] }

        let diff = newLines.difference(from: oldLines)
        var removedOldIndices = Set<Int>()
        var insertedNewIndices = Set<Int>()
        for change in diff {
            switch change {
            case .remove(let offset, _, _): removedOldIndices.insert(offset)
            case .insert(let offset, _, _): insertedNewIndices.insert(offset)
            }
        }

        // Walk old & new indices in order, emitting matched context, deletions, and additions.
        var timeline: [DiffLineItem] = []
        timeline.reserveCapacity(max(oldLines.count, newLines.count) + removedOldIndices.count)
        var oldIdx = 0
        var newIdx = 0
        while oldIdx < oldLines.count || newIdx < newLines.count {
            if oldIdx < oldLines.count && removedOldIndices.contains(oldIdx) {
                timeline.append(DiffLineItem(kind: .deletion, oldLine: oldIdx + 1, newLine: nil, content: oldLines[oldIdx]))
                oldIdx += 1
            } else if newIdx < newLines.count && insertedNewIndices.contains(newIdx) {
                timeline.append(DiffLineItem(kind: .addition, oldLine: nil, newLine: newIdx + 1, content: newLines[newIdx]))
                newIdx += 1
            } else if oldIdx < oldLines.count && newIdx < newLines.count {
                timeline.append(DiffLineItem(kind: .context, oldLine: oldIdx + 1, newLine: newIdx + 1, content: newLines[newIdx]))
                oldIdx += 1
                newIdx += 1
            } else if oldIdx < oldLines.count {
                timeline.append(DiffLineItem(kind: .deletion, oldLine: oldIdx + 1, newLine: nil, content: oldLines[oldIdx]))
                oldIdx += 1
            } else {
                timeline.append(DiffLineItem(kind: .addition, oldLine: nil, newLine: newIdx + 1, content: newLines[newIdx]))
                newIdx += 1
            }
        }

        let changedIndices = timeline.indices.filter { timeline[$0].kind != .context }
        guard !changedIndices.isEmpty else { return [] }

        // Group changed indices into contiguous hunk windows with `contextLines` padding.
        var windows: [(start: Int, end: Int)] = []
        for idx in changedIndices {
            let winStart = max(0, idx - contextLines)
            let winEnd = min(timeline.count - 1, idx + contextLines)
            if let last = windows.last, winStart <= last.end + 1 {
                windows[windows.count - 1].end = max(last.end, winEnd)
            } else {
                windows.append((winStart, winEnd))
            }
        }

        return windows.map { window in
            let slice = Array(timeline[window.start...window.end])
            let oldCount = slice.filter { $0.kind != .addition }.count
            let newCount = slice.filter { $0.kind != .deletion }.count
            let oldStart = slice.compactMap(\.oldLine).first ?? (oldCount == 0 ? 0 : 1)
            let newStart = slice.compactMap(\.newLine).first ?? (newCount == 0 ? 0 : 1)
            let header = "@@ -\(oldStart),\(oldCount) +\(newStart),\(newCount) @@"
            return DiffHunkItem(
                header: header,
                heading: nil,
                oldStart: oldStart,
                oldCount: oldCount,
                newStart: newStart,
                newCount: newCount,
                lines: slice
            )
        }
    }

    private static func splitLines(_ text: String) -> [String] {
        guard !text.isEmpty else { return [] }
        var lines = text.components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
        return lines
    }
}
