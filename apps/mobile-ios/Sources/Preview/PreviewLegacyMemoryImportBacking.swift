import Foundation

// apps/mobile/src/features/settings/MemoryRouteFixtures.ts:76-125 uses one synthetic Codex source.
final class PreviewLegacyMemoryImportBacking: @unchecked Sendable {
    private let lock = NSLock()
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private let source = "00000000-0000-4000-8000-000000000025"
    private var activeSession: String?
    private var sessionNewItems = 0
    private var sessionBodyBytes = 0
    private let itemKey = "key-0"
    private let fingerprint = String(repeating: "a", count: 64)
    private var discovered = false
    private var importedMemoryID: String?
    private var importedRevisionID: String?
    private var importedScope: GoatCoreLegacyMemoryScope?
    private var forgotten = false
    private var receipts: [String: (GoatCoreLegacyMemoryImportInput, GoatCoreLegacyMemoryImportReceipt)] = [:]

    func invalidateSession() { lock.withLock { activeSession = nil } }
    func noteForgotten(memoryID: String) {
        lock.withLock { if importedMemoryID == memoryID { forgotten = true } }
    }
    private func validate(environmentID: String, spaceID: String) throws {
        guard environmentID == environment, spaceID == space else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
    }
    private func status(memory: PreviewLegacyMemoryCollection, hub: PreviewLegacyMemoryHubBacking) throws -> GoatCoreLegacyMemorySyncStatus {
        let status = try hub.memoryStatus(environmentID: environment)
        return try PreviewLegacyMemoryStatusFixture.make(pendingSync: memory.pendingCount(environmentID: environment),
            includeRetainedLocalSpaceId: false, state: status.state, memorySpaceID: status.space,
            indexCoverage: memory.indexCoverage(environmentID: environment))
    }
    func perform(environmentID: String, input: GoatCoreLegacyMemoryImportInput, memory: PreviewLegacyMemoryCollection,
                 projects: PreviewLegacyMemoryProjectBacking, hub: PreviewLegacyMemoryHubBacking) throws -> GoatCoreLegacyMemoryImportResult {
        try lock.withLock {
            do { _ = try JSONEncoder().encode(input) }
            catch { throw GoatCoreLegacyMemoryError(code: .invalidOutput) }
            switch input {
            case .discover(let memorySpaceID, let format):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                guard format == "codex" else { return .discover(sources: []) }
                discovered = true
                return .discover(sources: [.init(sourceId: source, format: "codex", parserVersion: "1", profile: "synthetic-profile", label: "Synthetic Codex profile")])
            case .preview(let memorySpaceID, let sourceID, _):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                guard discovered, sourceID == source else { throw GoatCoreLegacyMemoryImportError(issue: .sourceMissing) }
                if activeSession == nil {
                    activeSession = UUID().uuidString.lowercased()
                    sessionNewItems = 0
                    sessionBodyBytes = 0
                }
                guard let session = activeSession else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
                let item = GoatCoreLegacyMemoryImportPreviewItem(sourceItemKey: itemKey, sourceFingerprint: forgotten ? nil : fingerprint,
                    byteCount: PreviewMemoryFixture.content.utf8.count, mappingRequired: true, title: forgotten ? nil : "Import memory 1", priorOutcome: forgotten ? "suppressed" : nil)
                return .preview(sourceId: source, sessionId: session, items: [item])
            case .status(let memorySpaceID, let operationID):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                guard let (_, receipt) = receipts[operationID] else { throw GoatCoreLegacyMemoryError(code: .notFound) }
                return .status(receipt: receipt, syncStatus: try status(memory: memory, hub: hub))
            case .apply(let memorySpaceID, let sourceID, let sessionID, let operationID, let items):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                if let (previous, receipt) = receipts[operationID] {
                    guard previous == input else { throw GoatCoreLegacyMemoryError(code: .operationIdReused) }
                    return .apply(receipt: receipt, syncStatus: try status(memory: memory, hub: hub))
                }
                guard try hub.memoryEnabled(environmentID: environmentID) else { throw GoatCoreLegacyMemoryImportError(issue: .bootstrapRequired, operationId: operationID) }
                guard sourceID == source else { throw GoatCoreLegacyMemoryImportError(issue: .sourceMissing, operationId: operationID) }
                guard sessionID == activeSession, items.count == 1, let item = items.first,
                      item.sourceItemKey == itemKey, item.sourceFingerprint == fingerprint else {
                    throw GoatCoreLegacyMemoryImportError(issue: .sourceChanged, operationId: operationID)
                }
                if case .project(let projectKey) = item.scope {
                    guard let project = item.project, project.environmentId == environmentID else { throw GoatCoreLegacyMemoryImportError(issue: .scopeUnmapped, operationId: operationID) }
                    let binding = try projects.get(environmentID: environmentID, input: .init(memorySpaceId: space, project: project))
                    guard binding.projectKey == projectKey else { throw GoatCoreLegacyMemoryImportError(issue: .mappingChanged, operationId: operationID) }
                }
                let result: GoatCoreLegacyMemoryImportItemResult
                var newCount = 0
                if forgotten {
                    result = .init(sourceItemKey: itemKey, outcome: "suppressed", memoryId: nil, revisionId: nil)
                } else if let existing = importedMemoryID {
                    let current = try memory.read(environmentID: environmentID, input: .init(memorySpaceId: space, memoryId: existing))
                    guard current.scope == item.scope, let revision = current.revision?.revisionId,
                          revision == importedRevisionID else { throw GoatCoreLegacyMemoryImportError(issue: .mappingChanged, operationId: operationID) }
                    result = .init(sourceItemKey: itemKey, outcome: "noop", memoryId: existing, revisionId: revision)
                } else {
                    let memoryID = UUID().uuidString.lowercased()
                    let mutation = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space, operationId: UUID().uuidString.lowercased(), memoryId: memoryID,
                        expectedHeads: [], scope: item.scope, assertionKind: "fact",
                        payload: .init(text: PreviewMemoryFixture.content, evidence: [.init(origin: "import", messageIds: [], importSourceId: source)], derivedFromMemoryRevisions: []), baseBoundary: nil)
                    let created = try memory.upsert(environmentID: environmentID, input: mutation)
                    result = .init(sourceItemKey: itemKey, outcome: "created", memoryId: memoryID, revisionId: created.revisionId)
                    importedMemoryID = memoryID; importedRevisionID = created.revisionId; importedScope = item.scope; newCount = 1
                }
                sessionNewItems += newCount
                if newCount == 1 { sessionBodyBytes += PreviewMemoryFixture.content.utf8.count }
                let receipt = GoatCoreLegacyMemoryImportReceipt(operationId: operationID, sourceId: source, sessionId: sessionID,
                    sessionNewItems: sessionNewItems, sessionBodyBytes: sessionBodyBytes, state: "completed", items: [result], remaining: 0)
                receipts[operationID] = (input, receipt)
                return .apply(receipt: receipt, syncStatus: try status(memory: memory, hub: hub))
            case .baseline(let memorySpaceID, let after):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                guard !forgotten, let memoryID = importedMemoryID, let importedScope else { return .baseline(sourceId: nil, items: [], next: nil) }
                if let after, itemKey <= after { return .baseline(sourceId: source, items: [], next: nil) }
                let current = try memory.read(environmentID: environmentID, input: .init(memorySpaceId: space, memoryId: memoryID))
                guard current.status == "active", let currentRevision = current.revision?.revisionId else { throw GoatCoreLegacyMemoryError(code: .notFound) }
                return .baseline(sourceId: source, items: [.init(sourceItemKey: itemKey, sourceFingerprint: fingerprint,
                    scope: importedScope, locallyEdited: currentRevision != importedRevisionID)], next: nil)
            case .compare(let memorySpaceID, let sourceID, let sessionID, let key, let expectedFingerprint):
                try validate(environmentID: environmentID, spaceID: memorySpaceID)
                guard !forgotten, sourceID == source, sessionID == activeSession, key == itemKey, expectedFingerprint == fingerprint,
                      let memoryID = importedMemoryID else { throw GoatCoreLegacyMemoryError(code: .notFound) }
                let item = try memory.read(environmentID: environmentID, input: .init(memorySpaceId: space, memoryId: memoryID))
                guard let saved = item.payload?.text else { throw GoatCoreLegacyMemoryError(code: .notFound) }
                return .compare(sourceText: PreviewMemoryFixture.content, savedText: saved)
            }
        }
    }
}
