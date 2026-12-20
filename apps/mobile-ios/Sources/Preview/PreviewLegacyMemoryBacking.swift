import Foundation

/// Synthetic cases from apps/mobile/src/testing/memoryNativeHarness.tsx:495-521 and
/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.test.tsx:517-545.
public enum PreviewLegacyMemoryFixture: Sendable {
    case userAuthored
    case threadEvidence
    case resolutionHistory
}

// apps/mobile/src/testing/memoryNativeHarness.tsx:495-521 and
// apps/mobile/src/features/settings/MemoryRouteFixtures.ts:176-185.
final class PreviewLegacyMemoryBacking: @unchecked Sendable {
    private typealias ChangeContinuation = AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error>.Continuation
    private enum Completed {
        case forget(GoatCoreLegacyMemoryForgetInput, GoatCoreLegacyMemoryMutationReceipt)
        case upsert(GoatCoreLegacyMemoryUpsertInput, GoatCoreLegacyMemoryMutationReceipt)
        case move(GoatCoreLegacyMemoryMoveInput, GoatCoreLegacyMemoryMutationReceipt)
        case revert(GoatCoreLegacyMemoryRevertInput, GoatCoreLegacyMemoryRevertResult)
    }
    private let lock = NSLock()
    private var forgotten = false
    private var pendingSync = false
    private var projectionWatermark = 1
    private var scope: GoatCoreLegacyMemoryScope = .user
    private var assertionKind = "fact"
    private var scopeVersion = 0
    private var revision = "00000000-0000-4000-8000-000000000004"
    private var revisionOperationId = "00000000-0000-4000-8000-000000000005"
    private var revisionParents: [String] = []
    private var deleteOperationId: String?
    private var payload: GoatCoreLegacyMemoryPayload?
    private var completed: [String: Completed] = [:]
    private var historyRecords: [GoatCoreLegacyMemoryHistoryRevision] = []
    private var resolutionRecords: [GoatCoreLegacyMemoryHistoryResolution] = []
    private var revertRecords: [GoatCoreLegacyMemoryRevertResult] = []
    private let memoryID: String
    private let now: @Sendable () -> Date
    private var changeSubscribers: [UUID: ChangeContinuation] = [:]

    init(fixture: PreviewLegacyMemoryFixture, now: @escaping @Sendable () -> Date,
         memoryID: String = "00000000-0000-4000-8000-000000000002") {
        self.now = now
        self.memoryID = memoryID
        let evidence: GoatCoreLegacyMemoryEvidence
        switch fixture {
        case .userAuthored, .resolutionHistory:
            evidence = .init(origin: "user", messageIds: [])
        case .threadEvidence:
            evidence = .init(origin: "thread", sourceThread: .init(environmentId: "synthetic-selected-tunnel", threadId: "synthetic-source-thread"),
                watermark: .init(fromEventId: "e1", toEventId: "e2", throughSequence: 2), messageIds: ["synthetic-message"])
        }
        let seed = GoatCoreLegacyMemoryPayload(text: "Synthetic memory body", evidence: [evidence], derivedFromMemoryRevisions: [])
        payload = seed
        switch fixture {
        case .resolutionHistory:
            seedResolution(payload: seed)
        case .userAuthored, .threadEvidence: break
        }
    }

    convenience init(created input: GoatCoreLegacyMemoryUpsertInput, now: @escaping @Sendable () -> Date) {
        self.init(fixture: .userAuthored, now: now, memoryID: input.memoryId)
        payload = input.payload
        scope = input.scope
        assertionKind = input.assertionKind
        revision = UUID().uuidString.lowercased()
        revisionOperationId = input.operationId
        revisionParents = input.expectedHeads
        pendingSync = true
        let receipt = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId, memoryId: input.memoryId,
            outcome: "accepted", revisionId: revision, pendingSync: true)
        completed[input.operationId] = .upsert(input, receipt)
    }

    // apps/mobile/src/features/settings/MemoryRouteFixtures.ts:37-73; Preview's clock controls the deadline.
    private func seedResolution(payload: GoatCoreLegacyMemoryPayload) {
        let space = "00000000-0000-4000-8000-000000000001"
        let memory = memoryID
        let ids = ["00000000-0000-4000-8000-000000000003", "00000000-0000-4000-8000-000000000007"]
        let provenance = GoatCoreLegacyMemoryProvenance(environmentId: "synthetic-selected-tunnel", unverified: nil,
            originThreadId: nil, upsertRequestDigest: nil, providerInstanceId: nil, provider: nil, requestedModelSelection: nil,
            effectiveModel: nil, sourceThread: nil, sourceWatermark: nil, importSource: nil)
        historyRecords = ids.map { id in
            let previous = GoatCoreLegacyMemoryRevision(memorySpaceId: space, memoryId: memory, revisionId: id,
                operationId: revisionOperationId, parents: [], scope: .user, payloadRef: id, assertionKind: "fact",
                provenance: provenance, createdAtUtc: "2026-10-15T00:00:00.000Z")
            return GoatCoreLegacyMemoryHistoryRevision(revision: previous, payload: payload)
        }
        let resolutionId = "00000000-0000-4000-8000-000000000006"
        let resolution = GoatCoreLegacyMemoryResolution(resolutionId: resolutionId, memorySpaceId: space, memoryId: memory,
            inputRevisionIds: ids, inputPayloadRefs: ids, judgmentRef: resolutionId,
            requestedModelSelection: .init(instanceId: "codex", model: "synthetic", options: []), effectiveProvider: "codex",
            effectiveModel: "synthetic", resolvingEnvironmentId: "synthetic-selected-tunnel", fencingToken: 1,
            resultRevisionId: revision, appliedAtUtc: "2000-01-01T00:00:00.000Z", revertDeadlineUtc: "2000-01-31T00:00:00.000Z",
            revertsResolutionId: nil)
        resolutionRecords = [.init(resolution: resolution, payload: .init(resolutionId: resolutionId, judgment: "Synthetic resolution"))]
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
                  input.memoryId == memoryID else {
                throw GoatCoreLegacyMemoryError(code: .notFound)
            }
            guard !forgotten else { throw GoatCoreLegacyMemoryError(code: .forgotten) }
            guard input.cursor == nil, (1...100).contains(input.limit),
                  input.sourceThread == .init(environmentId: environmentID, threadId: "synthetic-source-thread"),
                  input.messageIds == ["synthetic-message"],
                  let evidence = payload?.evidence.first(where: { $0.origin == "thread" && $0.sourceThread == input.sourceThread && $0.messageIds == input.messageIds }),
                  let watermark = evidence.watermark else {
                throw GoatCoreLegacyMemoryError(code: .sourceUnavailable)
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
              input.memoryId == memoryID else {
            throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
        }
        if forgotten {
            guard let deleteOperationId else { throw GoatCoreError.rpcFailure(message: "Preview tombstone is unavailable") }
            let tombstone = GoatCoreLegacyMemoryTombstone(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
                deleteOperationId: deleteOperationId, deletingEnvironmentId: environmentID,
                deletedAtUtc: "2026-10-15T00:00:00.000Z", suppressedSourceKeys: [], suppressedContent: [], sourceExclusions: [])
            let availability = GoatCoreLegacyMemoryAvailability(exposure: "forgotten", reasons: [], deferred: [], cleanupPending: false)
            return GoatCoreLegacyMemoryItem(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
                pendingSync: pendingSync, localAvailability: availability, status: "forgotten", tombstone: tombstone)
        }
        guard let payload else { throw GoatCoreError.rpcFailure(message: "Preview memory body is unavailable") }
        let availability = GoatCoreLegacyMemoryAvailability(exposure: "visible", reasons: [], deferred: [], cleanupPending: false)
        let provenance = GoatCoreLegacyMemoryProvenance(environmentId: environmentID, unverified: nil, originThreadId: nil,
            upsertRequestDigest: nil, providerInstanceId: nil, provider: nil, requestedModelSelection: nil, effectiveModel: nil,
            sourceThread: nil, sourceWatermark: nil, importSource: nil)
        let current = GoatCoreLegacyMemoryRevision(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId,
            revisionId: revision, operationId: revisionOperationId, parents: revisionParents, scope: scope,
            payloadRef: revision, assertionKind: assertionKind, provenance: provenance, createdAtUtc: "2026-10-15T00:00:00.000Z")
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
                memoryId: memoryID, includeMarks: input.includeMarks,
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
                memoryId: memoryID, includeMarks: input.includeMarks,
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
            let results = input.includeRefusedReverts == true ? revertRecords : revertRecords.filter { $0.status != "refused" }
            let count = historyRecords.count + resolutionRecords.count + results.count + (current.tombstone == nil ? 0 : 1)
            guard count <= input.limit else { throw GoatCoreError.rpcFailure(message: "Preview memory history requires pagination") }
            return GoatCoreLegacyMemoryHistoryPage(memoryId: input.memoryId, revisions: historyRecords, resolutions: resolutionRecords,
                tombstone: current.tombstone, reports: [], revertResults: results, localAvailability: current.localAvailability, nextCursor: nil)
        }
    }

    func confirmSync(environmentID: String, memorySpaceID: String, expectedRevision: String) throws -> Bool {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", memorySpaceID == "00000000-0000-4000-8000-000000000001" else {
                throw GoatCoreLegacyMemoryError(code: .unavailable)
            }
            guard !forgotten else { throw GoatCoreLegacyMemoryError(code: .forgotten) }
            guard revision == expectedRevision else { throw GoatCoreLegacyMemoryError(code: .revisionChanged) }
            let changed = pendingSync
            pendingSync = false
            return changed
        }
    }

    func confirmForget(environmentID: String, memorySpaceID: String, expectedOperationID: String) throws -> Bool {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", memorySpaceID == "00000000-0000-4000-8000-000000000001" else {
                throw GoatCoreLegacyMemoryError(code: .unavailable)
            }
            guard forgotten else { throw GoatCoreLegacyMemoryError(code: .notFound) }
            guard deleteOperationId == expectedOperationID else { throw GoatCoreLegacyMemoryError(code: .revisionChanged) }
            let changed = pendingSync
            pendingSync = false
            return changed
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
                  input.memoryId == memoryID else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
            }
            if let previous = completed[input.operationId] {
                guard case .forget(let prior, let result) = previous, prior == input else { throw GoatCoreLegacyMemoryError(code: .operationIdReused) }
                return result
            }
            guard !forgotten else { throw GoatCoreLegacyMemoryError(code: .forgotten) }
            guard input.expectedHeads == [revision] else { throw GoatCoreLegacyMemoryError(code: .revisionChanged) }
            forgotten = true
            pendingSync = true
            projectionWatermark += 1
            deleteOperationId = input.operationId
            payload = nil
            historyRecords = historyRecords.map { .init(revision: $0.revision, payload: nil, marks: $0.marks) }
            resolutionRecords = resolutionRecords.map { .init(resolution: $0.resolution, payload: nil) }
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
                  input.memoryId == memoryID else { throw GoatCoreLegacyMemoryError(code: .notFound) }
            if let previous = completed[input.operationId] {
                guard case .upsert(let prior, let result) = previous, prior == input else { throw GoatCoreLegacyMemoryError(code: .operationIdReused) }
                return result
            }
            guard !forgotten else { throw GoatCoreLegacyMemoryError(code: .forgotten) }
            guard input.scope == scope,
                  input.assertionKind == assertionKind, input.baseBoundary == nil,
                  !input.payload.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let existing = payload, input.payload.evidence == existing.evidence,
                  input.payload.derivedFromMemoryRevisions == existing.derivedFromMemoryRevisions else {
                throw GoatCoreLegacyMemoryError(code: .unsupportedOperation)
            }
            guard input.expectedHeads == [revision] else { throw GoatCoreLegacyMemoryError(code: .revisionChanged) }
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
                  input.memoryId == memoryID else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
            }
            if let previous = completed[input.operationId] {
                guard case .move(let prior, let result) = previous, prior == input else { throw GoatCoreLegacyMemoryError(code: .operationIdReused) }
                return result
            }
            guard !receiptOnly else { throw GoatCoreLegacyMemoryError(code: .moveReceiptMissing) }
            guard !forgotten, !pendingSync, input.expectedHeads == [revision], input.expectedScopeVersion == scopeVersion,
                  input.fromScope == scope, input.toScope != scope else {
                throw GoatCoreLegacyMemoryError(code: .revisionChanged)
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

    func revert(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) throws -> GoatCoreLegacyMemoryRevertResult {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == memoryID,
                  input.expectedHeads.count == 1,
                  let resolution = resolutionRecords.first(where: { $0.resolution.resolutionId == input.resolutionId })?.resolution,
                  resolution.inputRevisionIds.contains(input.restoredRevisionId) else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory resolution")
            }
            if let previous = completed[input.operationId] {
                guard case .revert(let prior, let result) = previous, prior == input else { throw GoatCoreLegacyMemoryError(code: .operationIdReused) }
                return result
            }
            let formatter = ISO8601DateFormatter()
            formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            guard let deadline = formatter.date(from: resolution.revertDeadlineUtc) else {
                throw GoatCoreError.rpcFailure(message: "Preview memory revert deadline is invalid")
            }
            let status: String
            if forgotten { status = "forgotten" }
            else if !(now() < deadline) { status = "revert_expired" } // not >=: the iOS 27 runtime lacks Date.>=
            else if input.expectedHeads != [revision] { status = "revision_changed" }
            else { status = "accepted" }
            if status != "accepted" {
                let result = GoatCoreLegacyMemoryRevertResult(operationId: input.operationId, memoryId: input.memoryId,
                    resolutionId: input.resolutionId, revertDeadlineUtc: resolution.revertDeadlineUtc, status: status)
                completed[input.operationId] = .revert(input, result)
                revertRecords.append(result)
                return result
            }
            guard !pendingSync, let restored = historyRecords.first(where: { $0.revision.revisionId == input.restoredRevisionId }),
                  restored.revision.scope == scope, let restoredPayload = restored.payload else {
                throw GoatCoreError.rpcFailure(message: "Preview memory original is unavailable")
            }
            let current = try readLocked(environmentID: environmentID,
                input: .init(memorySpaceId: input.memorySpaceId, memoryId: input.memoryId))
            guard let previousRevision = current.revision, let previousPayload = current.payload else {
                throw GoatCoreError.rpcFailure(message: "Preview memory revision is unavailable")
            }
            historyRecords.append(.init(revision: previousRevision, payload: previousPayload))
            revisionParents = input.expectedHeads
            revisionOperationId = input.operationId
            revision = UUID().uuidString.lowercased()
            payload = restoredPayload
            pendingSync = false
            projectionWatermark += 1
            let receipt = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId, memoryId: input.memoryId,
                outcome: "accepted", revisionId: revision, pendingSync: false)
            let result = GoatCoreLegacyMemoryRevertResult(operationId: input.operationId, memoryId: input.memoryId,
                resolutionId: input.resolutionId, revertDeadlineUtc: resolution.revertDeadlineUtc, status: "accepted",
                receipt: receipt, localAvailability: current.localAvailability)
            completed[input.operationId] = .revert(input, result)
            revertRecords.append(result)
            emit(kind: "upsert", memorySpaceID: input.memorySpaceId, memoryID: input.memoryId)
            return result
        }
    }
}
