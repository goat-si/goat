import Foundation

/// Preview file mutations follow apps/mobile/src/features/settings/Goat2Memory.ts:20-32, including empty-revision restore.
final class PreviewMemoryFilesBacking: @unchecked Sendable {
    private static let botPath = "bots/ops-bot/MEMORY.md"
    private let lock = NSLock()
    private var files: [String: [String: GoatCoreMemoryFileDocument]] = [:]
    private var forgotten: [String: Set<String>] = [:]
    private var histories: [String: [String: [GoatCoreMemoryHistoryEntry]]] = [:]

    private func documents(_ environmentID: String) -> [String: GoatCoreMemoryFileDocument] {
        files[environmentID] ?? [PreviewMemoryFixture.path: PreviewMemoryFixture.document]
    }

    func list(environmentID: String) -> [GoatCoreMemoryFileEntry] {
        lock.withLock {
            documents(environmentID).values.sorted { $0.path < $1.path }.map { document in
                GoatCoreMemoryFileEntry(path: document.path, kind: document.kind, bytes: document.bytes,
                    revision: document.revision, updatedAt: document.updatedAt, synced: document.synced,
                    virtualMerged: document.virtualMerged, hasConflict: !document.conflicts.isEmpty,
                    title: document.path == PreviewMemoryFixture.path ? "User Profile" : nil)
            }
        }
    }

    func read(environmentID: String, path: String, includeHistory: Bool) throws -> GoatCoreMemoryFileDocument {
        try lock.withLock {
            guard let document = documents(environmentID)[path] else {
                throw GoatCoreError.rpcFailure(message: "Memory file not found: \(path)")
            }
            guard includeHistory else { return document }
            return GoatCoreMemoryFileDocument(path: document.path, kind: document.kind, content: document.content,
                revision: document.revision, bytes: document.bytes, updatedAt: document.updatedAt, synced: document.synced,
                virtualMerged: document.virtualMerged, conflicts: document.conflicts, history: histories[environmentID]?[path] ?? [])
        }
    }

    private func remember(_ document: GoatCoreMemoryFileDocument, environmentID: String) {
        let entry = GoatCoreMemoryHistoryEntry(revision: document.revision, at: document.updatedAt,
            actor: "ui", content: document.content)
        histories[environmentID, default: [:]][document.path, default: []].append(entry)
    }

    func current(environmentID: String, path: String) -> GoatCoreMemoryFileDocument? {
        lock.withLock { documents(environmentID)[path] }
    }

    func wasForgotten(environmentID: String, path: String) -> Bool {
        lock.withLock { forgotten[environmentID]?.contains(path) == true }
    }

    func remove(environmentID: String, path: String, baseRevision: String) throws -> GoatCoreMemoryRemoveResult {
        try lock.withLock {
            var current = documents(environmentID)
            guard let document = current[path], document.revision == baseRevision else {
                throw GoatCoreError.rpcFailure(message: "Memory revision conflict")
            }
            remember(document, environmentID: environmentID)
            current.removeValue(forKey: path)
            files[environmentID] = current
            return GoatCoreMemoryRemoveResult(path: path, runId: UUID().uuidString, removed: true)
        }
    }

    func write(environmentID: String, path: String, content: String, baseRevision: String) throws -> GoatCoreMemoryEditResult {
        try lock.withLock {
            var current = documents(environmentID)
            let old = current[path]
            guard (old?.revision ?? "") == baseRevision, path == PreviewMemoryFixture.path || path == Self.botPath else {
                throw GoatCoreError.rpcFailure(message: "Memory revision conflict")
            }
            if let old { remember(old, environmentID: environmentID) }
            let revision = UUID().uuidString
            let kind = old?.kind ?? (path == Self.botPath ? "bot" : PreviewMemoryFixture.document.kind)
            let updated = GoatCoreMemoryFileDocument(path: path, kind: kind,
                content: content, revision: revision, bytes: content.utf8.count,
                updatedAt: ISO8601DateFormatter().string(from: Date()), synced: true, virtualMerged: false, conflicts: [])
            current[path] = updated
            files[environmentID] = current
            return GoatCoreMemoryEditResult(path: path, revision: revision, previousRevision: old?.revision,
                bytes: updated.bytes, created: old == nil)
        }
    }

    func search(environmentID: String, query: String) -> GoatCoreMemoryFullSearchResult {
        lock.withLock {
            let current = documents(environmentID)
            var hits: [GoatCoreMemorySearchHit] = []
            if !query.isEmpty {
                for document in current.values.sorted(by: { $0.path < $1.path }) {
                    for (index, line) in document.content.components(separatedBy: "\n").enumerated()
                    where line.localizedCaseInsensitiveContains(query) {
                        hits.append(GoatCoreMemorySearchHit(path: document.path, kind: document.kind,
                            line: index + 1, endLine: index + 1, excerpt: line, matchKind: "exact", score: 1,
                            revision: document.revision, updatedAt: document.updatedAt, externalSource: nil))
                    }
                }
            }
            return GoatCoreMemoryFullSearchResult(query: query, hits: hits, incomplete: false,
                incompleteReasons: [], scannedFiles: current.count)
        }
    }

    func forget(environmentID: String, path: String) -> GoatCoreMemoryForgetResult {
        lock.withLock {
            var current = documents(environmentID)
            let existed = current.removeValue(forKey: path) != nil
            let scrubbed = histories[environmentID]?.removeValue(forKey: path)?.count ?? 0
            files[environmentID] = current
            forgotten[environmentID, default: []].insert(path)
            return GoatCoreMemoryForgetResult(tombstoneId: UUID().uuidString,
                removedFiles: existed ? [path] : [], updatedFiles: [], scrubbedHistoryEntries: scrubbed,
                purgedOps: 0, removedConflicts: 0, noop: !existed && scrubbed == 0, externalUntouched: nil)
        }
    }

    // apps/mobile/src/features/settings/MemoryV2Screen.test.tsx:311-324 supplies the bot path; no Preview session uses that bot.
    func resetBot(environmentID: String, botID: String) throws -> GoatCoreMemoryBotResetResult {
        try lock.withLock {
            guard botID == "ops-bot" else { throw GoatCoreError.rpcFailure(message: "Unknown Preview bot") }
            var current = documents(environmentID)
            let prefix = "bots/\(botID)/"
            let removed = current.keys.filter { $0.hasPrefix(prefix) }.sorted()
            for path in removed { current.removeValue(forKey: path) }
            var priorHistory = histories[environmentID] ?? [:]
            let historyPaths = priorHistory.keys.filter { $0.hasPrefix(prefix) }
            var scrubbed = 0
            for path in historyPaths { scrubbed += priorHistory.removeValue(forKey: path)?.count ?? 0 }
            files[environmentID] = current
            histories[environmentID] = priorHistory
            return GoatCoreMemoryBotResetResult(botId: botID, removedFiles: removed, removedCount: removed.count,
                scrubbedHistoryEntries: scrubbed, sessionsInvalidated: 0)
        }
    }
}
