import Foundation

// Preview only. The synthetic body comes from RN memoryNativeHarness.tsx:494-521;
// the USER.md file shape comes from MemoryV2Screen.test.tsx:290-302.
enum PreviewMemoryFixture {
    static let path = "USER.md"
    static let content = "Synthetic memory body"
    static let revision = "00000000-0000-4000-8000-000000000004"
    static let updatedAt = "2026-10-15T00:00:00.000Z"

    static let file = GoatCoreMemoryFileEntry(
        path: path, kind: "l1", bytes: content.utf8.count, revision: revision,
        updatedAt: updatedAt, synced: true, virtualMerged: false, hasConflict: false,
        title: "User Profile"
    )

    static let document = GoatCoreMemoryFileDocument(
        path: path, kind: "l1", content: content, revision: revision, bytes: content.utf8.count,
        updatedAt: updatedAt, synced: true, virtualMerged: false, conflicts: []
    )
}

public extension PreviewGoatCoreClient {
    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        try checkForcedError()
        return memorySettings.subscribe(environmentID: environmentID)
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        try checkForcedError()
        memorySettings.update(environmentID: environmentID, patch: patch)
    }
    // memoryNativeHarness.tsx:495,649-675 advertises the legacy Memory protocol for this environment.
    func loadMemoryReachability() async throws -> [String: Bool] {
        try checkForcedError()
        return ["synthetic-selected-tunnel": true]
    }
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        try checkForcedError()
        return GoatCoreMemorySnapshot(status: nil, files: memoryFiles.list(environmentID: environmentID), available: true)
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        try checkForcedError()
        return try memoryFiles.read(environmentID: environmentID, path: path)
    }

    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        try checkForcedError()
        return memoryFiles.list(environmentID: environmentID)
    }

    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        try await readHostMemoryFile(environmentID: environmentID, path: path)
    }

    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        try checkForcedError()
        return try memoryFiles.remove(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        try checkForcedError()
        return try memoryFiles.write(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
    }

    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try checkForcedError()
        return memoryFiles.search(environmentID: environmentID, query: query)
    }

    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try checkForcedError()
        return memoryFiles.forget(environmentID: environmentID, path: path)
    }
}
