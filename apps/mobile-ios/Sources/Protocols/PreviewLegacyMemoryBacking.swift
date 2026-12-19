import Foundation

/// Synthetic cases from apps/mobile/src/testing/memoryNativeHarness.tsx:495-521 and
/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.test.tsx:517-545.
public enum PreviewLegacyMemoryFixture: Sendable {
    case userAuthored
    case threadEvidence
}

// apps/mobile/src/testing/memoryNativeHarness.tsx:495-521 and
// apps/mobile/src/features/settings/MemoryRouteFixtures.ts:176-185.
final class PreviewLegacyMemoryBacking: @unchecked Sendable {
    private typealias ChangeContinuation = AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error>.Continuation
    private enum Completed {
        case forget(GoatCoreLegacyMemoryForgetInput, GoatCoreLegacyMemoryMutationReceipt)
        case upsert(GoatCoreLegacyMemoryUpsertInput, GoatCoreLegacyMemoryMutationReceipt)
        case move(GoatCoreLegacyMemoryMoveInput, GoatCoreLegacyMemoryMutationReceipt)
    }
    private let lock = NSLock()
    private var forgotten = false
    private var pendingSync = false
    private var projectionWatermark = 1
    private var scope: GoatCoreLegacyMemoryScope = .user
    private var scopeVersion = 0
    private var revision = "00000000-0000-4000-8000-000000000004"
    private var revisionOperationId = "00000000-0000-4000-8000-000000000005"
    private var revisionParents: [String] = []
    private var deleteOperationId: String?
    private var payload: GoatCoreLegacyMemoryPayload?
    private var completed: [String: Completed] = [:]
    private var historyRecords: [GoatCoreLegacyMemoryHistoryRevision] = []
    private var changeSubscribers: [UUID: ChangeContinuation] = [:]

    init(fixture: PreviewLegacyMemoryFixture) {
        let evidence: GoatCoreLegacyMemoryEvidence
        switch fixture {
        case .userAuthored:
            evidence = .init(origin: "user", messageIds: [])
        case .threadEvidence:
            evidence = .init(origin: "thread", sourceThread: .init(environmentId: "synthetic-selected-tunnel", threadId: "synthetic-source-thread"),
                watermark: .init(fromEventId: "e1", toEventId: "e2", throughSequence: 2), messageIds: ["synthetic-message"])
        }
        payload = .init(text: "Synthetic memory body", evidence: [evidence], derivedFromMemoryRevisions: [])
    }

    func subscribe(environmentID: String, memorySpaceID: String) throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        guard environmentID == "synthetic-selected-tunnel", memorySpaceID == "00000000-0000-4000-8000-000000000001" else {
            throw GoatCoreError.rpcFailure(message: "Unknown Preview memory space")
        }
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock { changeSubscribers[id] = continuation }
            continuation.onTermination = { [weak self] _ in self?.removeSubscriber(id) }
        }
    }

    private func removeSubscriber(_ id: UUID) {
        lock.withLock { _ = changeSubscribers.removeValue(forKey: id) }
    }

    func finishChangeSubscriptions() {
        let continuations = lock.withLock {
            let current = Array(changeSubscribers.values)
            changeSubscribers.removeAll()
            return current
        }
        for continuation in continuations { continuation.finish() }
    }

    private func emit(kind: String, memorySpaceID: String, memoryID: String) {
        let signal = GoatCoreLegacyMemoryChangeSignal(memorySpaceId: memorySpaceID, projectionWatermark: projectionWatermark,
            kind: kind, memoryId: memoryID)
        for continuation in changeSubscribers.values { continuation.yield(signal) }
    }

    func readSource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) throws -> GoatCoreLegacyMemorySourcePage {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002", input.cursor == nil, (1...100).contains(input.limit),
                  input.sourceThread == .init(environmentId: environmentID, threadId: "synthetic-source-thread"),
                  input.messageIds == ["synthetic-message"], !forgotten,
                  let evidence = payload?.evidence.first(where: { $0.origin == "thread" && $0.sourceThread == input.sourceThread && $0.messageIds == input.messageIds }),
                  let watermark = evidence.watermark else {
                throw GoatCoreError.rpcFailure(message: "Preview memory source is unavailable")
            }
            return GoatCoreLegacyMemorySourcePage(sourceThread: input.sourceThread, watermark: watermark,
                messages: [.init(messageId: "synthetic-message", text: "Synthetic original body")], nextCursor: nil)
        }
    }

    func read(environmentID: String, input: GoatCoreLegacyMemoryReadInput) throws -> GoatCoreLegacyMemoryItem {
        try lock.withLock { try readLocked(environmentID: environmentID, input: input) }
    }

    private func readLocked(environmentID: String, input: GoatCoreLegacyMemoryReadInput) throws -> GoatCoreLegacyMemoryItem {
        guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
              input.memoryId == "00000000-0000-4000-8000-000000000002" else {
            throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
        }
        if forgotten {
            guard let deleteOperationId else { throw GoatCoreError.rpcFailure(message: "Preview tombstone is unavailable") }
            let tombstone = GoatCoreLegacyMemoryTombstone(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
                deleteOperationId: deleteOperationId, deletingEnvironmentId: environmentID,
                deletedAtUtc: "2026-10-15T00:00:00.000Z", suppressedSourceKeys: [], suppressedContent: [], sourceExclusions: [])
            let availability = GoatCoreLegacyMemoryAvailability(exposure: "forgotten", reasons: [], deferred: [], cleanupPending: false)
            return GoatCoreLegacyMemoryItem(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
                pendingSync: true, localAvailability: availability, status: "forgotten", tombstone: tombstone)
        }
        guard let payload else { throw GoatCoreError.rpcFailure(message: "Preview memory body is unavailable") }
        let availability = GoatCoreLegacyMemoryAvailability(exposure: "visible", reasons: [], deferred: [], cleanupPending: false)
        let provenance = GoatCoreLegacyMemoryProvenance(environmentId: environmentID, unverified: nil, originThreadId: nil,
            upsertRequestDigest: nil, providerInstanceId: nil, provider: nil, requestedModelSelection: nil, effectiveModel: nil,
            sourceThread: nil, sourceWatermark: nil, importSource: nil)
        let current = GoatCoreLegacyMemoryRevision(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
            revisionId: revision, operationId: revisionOperationId, parents: revisionParents, scope: scope,
            payloadRef: revision, assertionKind: "fact", provenance: provenance, createdAtUtc: "2026-10-15T00:00:00.000Z")
        return GoatCoreLegacyMemoryItem(scopeVersion: input.includeScopeVersion == true ? scopeVersion : nil,
            memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
            pendingSync: pendingSync, localAvailability: availability, status: "active", scope: scope,
            revision: current, payload: payload)
    }

    func list(environmentID: String, input: GoatCoreLegacyMemoryListInput) throws -> GoatCoreLegacyMemoryPage {
        try lock.withLock {
            guard (1...100).contains(input.limit), input.cursor == nil, input.origin == nil else {
                throw GoatCoreError.rpcFailure(message: "Unsupported Preview memory list request")
            }
            let request = GoatCoreLegacyMemoryReadInput(memorySpaceId: input.memorySpaceId,
                memoryId: "00000000-0000-4000-8000-000000000002", includeMarks: input.includeMarks,
                includeScopeVersion: input.includeScopeVersion)
            let item = try readLocked(environmentID: environmentID, input: request)
            let matches = input.scope == nil || input.scope == scope
            return GoatCoreLegacyMemoryPage(items: matches ? [item] : [], projectionWatermark: projectionWatermark, nextCursor: nil)
        }
    }

    func search(environmentID: String, input: GoatCoreLegacyMemorySearchInput) throws -> GoatCoreLegacyMemoryPage {
        try lock.withLock {
            let query = input.query.trimmingCharacters(in: .whitespacesAndNewlines)
            guard (1...100).contains(input.limit), input.cursor == nil, input.origin == nil,
                  !query.isEmpty, input.mode == "fts" || input.mode == "substring" else {
                throw GoatCoreError.rpcFailure(message: "Unsupported Preview memory search request")
            }
            let request = GoatCoreLegacyMemoryReadInput(memorySpaceId: input.memorySpaceId,
                memoryId: "00000000-0000-4000-8000-000000000002", includeMarks: input.includeMarks,
                includeScopeVersion: input.includeScopeVersion)
            let item = try readLocked(environmentID: environmentID, input: request)
            let scopeMatches = input.scope == nil || input.scope == scope
            let terms = query.split(whereSeparator: \.isWhitespace)
            let textMatches = item.payload.map { body in
                input.mode == "substring" ? body.text.localizedCaseInsensitiveContains(query)
                    : terms.allSatisfy { body.text.localizedCaseInsensitiveContains(String($0)) }
            } ?? false
            return GoatCoreLegacyMemoryPage(items: scopeMatches && textMatches ? [item] : [],
                projectionWatermark: projectionWatermark, nextCursor: nil)
        }
    }

    func history(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) throws -> GoatCoreLegacyMemoryHistoryPage {
        try lock.withLock {
            guard (1...100).contains(input.limit), input.cursor == nil, input.resolutionInputsFor == nil else {
                throw GoatCoreError.rpcFailure(message: "Unsupported Preview memory history request")
            }
            let request = GoatCoreLegacyMemoryReadInput(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId, includeMarks: input.includeMarks)
            let current = try readLocked(environmentID: environmentID, input: request)
            guard historyRecords.count <= input.limit else { throw GoatCoreError.rpcFailure(message: "Preview memory history requires pagination") }
            return GoatCoreLegacyMemoryHistoryPage(memoryId: input.memoryId, revisions: historyRecords, resolutions: [],
                tombstone: current.tombstone, reports: [], revertResults: [], localAvailability: current.localAvailability, nextCursor: nil)
        }
    }

    func pendingCount(environmentID: String) throws -> Int {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel" else { throw GoatCoreError.rpcFailure(message: "Unknown Preview memory environment") }
            return pendingSync ? 1 : 0
        }
    }

    func forget(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002" else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
            }
            if let previous = completed[input.operationId] {
                guard case .forget(let prior, let result) = previous, prior == input else { throw GoatCoreError.rpcFailure(message: "Memory operation ID reused") }
                return result
            }
            guard !forgotten, input.expectedHeads == [revision] else {
                throw GoatCoreError.rpcFailure(message: "Memory revision changed")
            }
            forgotten = true
            pendingSync = true
            projectionWatermark += 1
            deleteOperationId = input.operationId
            payload = nil
            historyRecords = historyRecords.map { .init(revision: $0.revision, payload: nil, marks: $0.marks) }
            completed = completed.filter { _, entry in
                if case .forget = entry { return true }
                return false
            }
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "deleted", revisionId: nil, pendingSync: true)
            completed[input.operationId] = .forget(input, result)
            emit(kind: "forget", memorySpaceID: input.memorySpaceId, memoryID: input.memoryId)
            return result
        }
    }

    func upsert(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002", input.scope == scope,
                  input.assertionKind == "fact", input.baseBoundary == nil,
                  !input.payload.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let existing = payload, input.payload.evidence == existing.evidence,
                  input.payload.derivedFromMemoryRevisions == existing.derivedFromMemoryRevisions else {
                throw GoatCoreError.rpcFailure(message: "Unsupported Preview memory edit")
            }
            if let previous = completed[input.operationId] {
                guard case .upsert(let prior, let result) = previous, prior == input else { throw GoatCoreError.rpcFailure(message: "Memory operation ID reused") }
                return result
            }
            guard !forgotten, input.expectedHeads == [revision] else { throw GoatCoreError.rpcFailure(message: "Memory revision changed") }
            let before = try readLocked(environmentID: environmentID,
                input: .init(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId))
            guard let previousRevision = before.revision, let previousPayload = before.payload else {
                throw GoatCoreError.rpcFailure(message: "Preview memory revision is unavailable")
            }
            historyRecords.append(.init(revision: previousRevision, payload: previousPayload))
            revisionParents = input.expectedHeads
            pendingSync = true
            projectionWatermark += 1
            revisionOperationId = input.operationId
            revision = UUID().uuidString.lowercased()
            payload = input.payload
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "accepted", revisionId: revision, pendingSync: true)
            completed[input.operationId] = .upsert(input, result)
            emit(kind: "upsert", memorySpaceID: input.memorySpaceId, memoryID: input.memoryId)
            return result
        }
    }

    func move(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            let input: GoatCoreLegacyMemoryMoveInput
            let receiptOnly: Bool
            switch request {
            case .move(let value): input = value; receiptOnly = false
            case .receiptFor(let value): input = value; receiptOnly = true
            }
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002" else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
            }
            if let previous = completed[input.operationId] {
                guard case .move(let prior, let result) = previous, prior == input else { throw GoatCoreError.rpcFailure(message: "Memory operation ID reused") }
                return result
            }
            guard !receiptOnly else { throw GoatCoreError.rpcFailure(message: "Memory move receipt is missing") }
            guard !forgotten, !pendingSync, input.expectedHeads == [revision], input.expectedScopeVersion == scopeVersion,
                  input.fromScope == scope, input.toScope != scope else {
                throw GoatCoreError.rpcFailure(message: "Memory scope or revision changed")
            }
            scope = input.toScope
            scopeVersion += 1
            projectionWatermark += 1
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "accepted", revisionId: nil, pendingSync: false)
            completed[input.operationId] = .move(input, result)
            emit(kind: "invalidate", memorySpaceID: input.memorySpaceId, memoryID: input.memoryId)
            return result
        }
    }
}
