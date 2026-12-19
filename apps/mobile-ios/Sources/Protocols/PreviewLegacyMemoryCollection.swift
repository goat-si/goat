import Foundation
import CryptoKit

/// Preview collection coordinates the fixture-backed records and their single change feed.
final class PreviewLegacyMemoryCollection: @unchecked Sendable {
    private typealias Continuation = AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error>.Continuation
    private enum Operation: Equatable {
        case upsert(GoatCoreLegacyMemoryUpsertInput)
        case forget(GoatCoreLegacyMemoryForgetInput)
        case move(GoatCoreLegacyMemoryMoveInput)
        case revert(GoatCoreLegacyMemoryRevertInput)
        case redacted(String)
    }
    private struct SearchBinding: Equatable {
        let scope: GoatCoreLegacyMemoryScope
        let origin: GoatCoreLegacyMemoryThreadRef?
        let queryDigest: String
        let mode: String
    }
    private struct SearchCursor { let binding: SearchBinding; let afterMemoryID: String }
    private let lock = NSLock()
    private var cursors: [String: SearchCursor] = [:]
    private var cursorOrder: [String] = []
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private let now: @Sendable () -> Date
    private var records: [String: PreviewLegacyMemoryBacking]
    private var operations: [String: Operation] = [:]
    private var subscribers: [UUID: Continuation] = [:]
    private var watermark = 1

    init(fixture: PreviewLegacyMemoryFixture, now: @escaping @Sendable () -> Date) {
        self.now = now
        records = ["00000000-0000-4000-8000-000000000002": .init(fixture: fixture, now: now)]
    }
    private func validate(_ environmentID: String, _ spaceID: String) throws {
        guard environmentID == environment, spaceID == space else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
    }
    private func record(_ memoryID: String) throws -> PreviewLegacyMemoryBacking {
        guard let result = records[memoryID] else { throw GoatCoreLegacyMemoryError(code: .notFound) }
        return result
    }
    private func checkOperation(_ id: String, _ operation: Operation, memoryID: String) throws -> Bool {
        guard let previous = operations[id] else { return false }
        if previous == operation { return true }
        if case .redacted(let forgottenID) = previous, forgottenID == memoryID { throw GoatCoreLegacyMemoryError(code: .forgotten) }
        throw GoatCoreLegacyMemoryError(code: .operationIdReused)
    }
    private func emit(_ kind: String, _ memoryID: String) {
        watermark += 1
        let signal = GoatCoreLegacyMemoryChangeSignal(memorySpaceId: space, projectionWatermark: watermark, kind: kind, memoryId: memoryID)
        for continuation in subscribers.values { continuation.yield(signal) }
    }
    func subscribe(environmentID: String, memorySpaceID: String) throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        try validate(environmentID, memorySpaceID)
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock { subscribers[id] = continuation }
            continuation.onTermination = { [weak self] _ in self?.removeSubscriber(id) }
        }
    }
    private func removeSubscriber(_ id: UUID) { lock.withLock { _ = subscribers.removeValue(forKey: id) } }
    func finishChangeSubscriptions() {
        let current = lock.withLock { let values = Array(subscribers.values); subscribers.removeAll(); cursors.removeAll(); cursorOrder.removeAll(); return values }
        for continuation in current { continuation.finish() }
    }
    func read(environmentID: String, input: GoatCoreLegacyMemoryReadInput) throws -> GoatCoreLegacyMemoryItem {
        try lock.withLock { try validate(environmentID, input.memorySpaceId); return try record(input.memoryId).read(environmentID: environmentID, input: input) }
    }
    func history(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) throws -> GoatCoreLegacyMemoryHistoryPage {
        try lock.withLock { try validate(environmentID, input.memorySpaceId); return try record(input.memoryId).history(environmentID: environmentID, input: input) }
    }
    func readSource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) throws -> GoatCoreLegacyMemorySourcePage {
        try lock.withLock { try validate(environmentID, input.memorySpaceId); return try record(input.memoryId).readSource(environmentID: environmentID, input: input) }
    }
    func confirmSync(environmentID: String, memorySpaceID: String, memoryID: String, expectedRevision: String) throws {
        try lock.withLock {
            try validate(environmentID, memorySpaceID)
            let changed = try record(memoryID).confirmSync(environmentID: environmentID, memorySpaceID: memorySpaceID, expectedRevision: expectedRevision)
            if changed { emit("invalidate", memoryID) }
        }
    }
    func confirmForget(environmentID: String, memorySpaceID: String, memoryID: String, expectedOperationID: String) throws {
        try lock.withLock {
            try validate(environmentID, memorySpaceID)
            let changed = try record(memoryID).confirmForget(environmentID: environmentID, memorySpaceID: memorySpaceID, expectedOperationID: expectedOperationID)
            if changed { emit("forget", memoryID) }
        }
    }
    func pendingCount(environmentID: String) throws -> Int {
        try lock.withLock { try validate(environmentID, space); return try records.values.reduce(0) { try $0 + $1.pendingCount(environmentID: environmentID) } }
    }
    private func items(environmentID: String, scope: GoatCoreLegacyMemoryScope?, includeScopeVersion: Bool?, includeMarks: Bool?) throws -> [GoatCoreLegacyMemoryItem] {
        try records.keys.sorted().flatMap { id in
            try record(id).list(environmentID: environmentID, input: .init(memorySpaceId: space, limit: 100,
                scope: scope, includeQuarantined: true, includeMarks: includeMarks, includeScopeVersion: includeScopeVersion)).items
        }
    }
    private func coverage(_ items: [GoatCoreLegacyMemoryItem]) -> GoatCoreLegacyMemoryIndexCoverage {
        let eligible = items.filter { $0.status == "active" }.count
        return .init(status: "available", eligibleItems: eligible, indexedItems: eligible,
                     unindexedItems: 0, projectionWatermark: watermark)
    }
    func indexCoverage(environmentID: String) throws -> GoatCoreLegacyMemoryIndexCoverage {
        try lock.withLock {
            try validate(environmentID, space)
            return coverage(try items(environmentID: environmentID, scope: nil, includeScopeVersion: nil, includeMarks: nil))
        }
    }
    private func listPage(_ items: [GoatCoreLegacyMemoryItem], limit: Int, cursor: String?) throws -> GoatCoreLegacyMemoryPage {
        guard (1...100).contains(limit), cursor.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true else {
            throw GoatCoreLegacyMemoryError(code: .invalidCursor)
        }
        let eligible = cursor.map { after in items.filter { $0.memoryId > after } } ?? items
        let result = Array(eligible.prefix(limit))
        return .init(items: result, projectionWatermark: watermark, nextCursor: result.count == limit ? result.last?.memoryId : nil)
    }
    private func searchPage(_ items: [GoatCoreLegacyMemoryItem], limit: Int, cursor: String?, binding: SearchBinding,
                            coverage: GoatCoreLegacyMemoryIndexCoverage) throws -> GoatCoreLegacyMemoryPage {
        guard (1...100).contains(limit) else { throw GoatCoreLegacyMemoryError(code: .invalidCursor) }
        var eligible = items
        if let cursor {
            guard let state = cursors[cursor], state.binding == binding else { throw GoatCoreLegacyMemoryError(code: .invalidCursor) }
            eligible = items.filter { $0.memoryId > state.afterMemoryID }
        }
        let result = Array(eligible.prefix(limit))
        var next: String?
        if eligible.count > result.count, let last = result.last {
            let key = UUID().uuidString.lowercased()
            if cursorOrder.count >= 256 { cursors.removeValue(forKey: cursorOrder.removeFirst()) }
            cursorOrder.append(key); cursors[key] = .init(binding: binding, afterMemoryID: last.memoryId); next = key
        }
        return .init(items: result, projectionWatermark: watermark, nextCursor: next, indexCoverage: coverage)
    }
    private func matches(_ item: GoatCoreLegacyMemoryItem, scope: GoatCoreLegacyMemoryScope?, origin: GoatCoreLegacyMemoryThreadRef?) -> Bool {
        if let scope, item.scope != scope { return false }
        if let origin, item.payload?.evidence.contains(where: { $0.sourceThread == origin }) != true { return false }
        return true
    }
    func list(environmentID: String, input: GoatCoreLegacyMemoryListInput) throws -> GoatCoreLegacyMemoryPage {
        try lock.withLock {
            try validate(environmentID, input.memorySpaceId)
            let scope = input.scope ?? .user
            let all = try items(environmentID: environmentID, scope: scope, includeScopeVersion: input.includeScopeVersion, includeMarks: input.includeMarks)
            return try listPage(all.filter { matches($0, scope: nil, origin: input.origin) }, limit: input.limit, cursor: input.cursor)
        }
    }
    func search(environmentID: String, input: GoatCoreLegacyMemorySearchInput) throws -> GoatCoreLegacyMemoryPage {
        try lock.withLock {
            try validate(environmentID, input.memorySpaceId)
            let query = input.query.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !query.isEmpty, ["fts", "substring"].contains(input.mode) else { throw GoatCoreLegacyMemoryError(code: .invalidOutput) }
            let scope = input.scope ?? .user
            let all = try items(environmentID: environmentID, scope: scope, includeScopeVersion: input.includeScopeVersion, includeMarks: input.includeMarks)
            let terms = query.split(whereSeparator: \.isWhitespace)
            let found = all.filter { item in
                guard matches(item, scope: nil, origin: input.origin), let text = item.payload?.text else { return false }
                return input.mode == "substring" ? text.localizedCaseInsensitiveContains(query) : terms.allSatisfy { text.localizedCaseInsensitiveContains(String($0)) }
            }
            let digest = SHA256.hash(data: Data(query.utf8)).map { String(format: "%02x", $0) }.joined()
            let binding = SearchBinding(scope: scope, origin: input.origin, queryDigest: digest, mode: input.mode)
            return try searchPage(found, limit: input.limit, cursor: input.cursor, binding: binding, coverage: coverage(all))
        }
    }
    private func validPayload(_ payload: GoatCoreLegacyMemoryPayload, assertionKind: String) -> Bool {
        guard !payload.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, payload.text.utf8.count <= 16384,
              payload.evidence.count <= 100, payload.derivedFromMemoryRevisions.count <= 1000,
              Set(payload.derivedFromMemoryRevisions).count == payload.derivedFromMemoryRevisions.count,
              payload.derivedFromMemoryRevisions.allSatisfy(GoatCoreMemoryWireValidation.isMemoryID),
              let encoded = try? JSONEncoder().encode(payload), encoded.count <= 65536,
              ["fact", "inference"].contains(assertionKind),
              assertionKind == "inference" || payload.evidence.contains(where: { $0.origin != "model" }) else { return false }
        return payload.evidence.allSatisfy { evidence in
            guard ["user", "thread", "import", "model"].contains(evidence.origin), evidence.messageIds.count <= 100,
                  Set(evidence.messageIds).count == evidence.messageIds.count,
                  evidence.messageIds.allSatisfy(GoatCoreMemoryWireValidation.isEnvironmentID) else { return false }
            if evidence.origin == "thread" {
                guard let thread = evidence.sourceThread, let watermark = evidence.watermark,
                      GoatCoreMemoryWireValidation.isEnvironmentID(thread.environmentId),
                      GoatCoreMemoryWireValidation.isEnvironmentID(thread.threadId), watermark.throughSequence >= 0,
                      GoatCoreMemoryWireValidation.isEnvironmentID(watermark.fromEventId),
                      GoatCoreMemoryWireValidation.isEnvironmentID(watermark.toEventId) else { return false }
            }
            if evidence.origin == "import" { return evidence.importSourceId.map(GoatCoreMemoryWireValidation.isMemoryID) == true }
            return true
        }
    }
    func upsert(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            try validate(environmentID, input.memorySpaceId)
            let operation = Operation.upsert(input)
            let replay = try checkOperation(input.operationId, operation, memoryID: input.memoryId)
            guard GoatCoreMemoryWireValidation.isMemoryID(input.memoryId), GoatCoreMemoryWireValidation.isMemoryID(input.operationId),
                  validPayload(input.payload, assertionKind: input.assertionKind) else { throw GoatCoreLegacyMemoryError(code: .invalidOutput) }
            let result: GoatCoreLegacyMemoryMutationReceipt
            if let existing = records[input.memoryId] {
                result = try existing.upsert(environmentID: environmentID, input: input)
            } else {
                guard !replay, input.expectedHeads.isEmpty, input.baseBoundary == nil else {
                    throw GoatCoreLegacyMemoryError(code: .invalidOutput)
                }
                let created = PreviewLegacyMemoryBacking(created: input, now: now)
                result = try created.upsert(environmentID: environmentID, input: input)
                records[input.memoryId] = created
            }
            if !replay { operations[input.operationId] = operation; emit("upsert", input.memoryId) }
            return result
        }
    }
    func forget(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            try validate(environmentID, input.memorySpaceId)
            let operation = Operation.forget(input)
            let replay = try checkOperation(input.operationId, operation, memoryID: input.memoryId)
            let result = try record(input.memoryId).forget(environmentID: environmentID, input: input)
            if !replay {
                let redact = operations.compactMap { id, entry -> String? in
                    switch entry {
                    case .upsert(let previous): return previous.memoryId == input.memoryId ? id : nil
                    case .move(let previous): return previous.memoryId == input.memoryId ? id : nil
                    case .revert(let previous): return previous.memoryId == input.memoryId ? id : nil
                    case .forget, .redacted: return nil
                    }
                }
                for id in redact { operations[id] = .redacted(input.memoryId) }
                operations[input.operationId] = operation
                emit("forget", input.memoryId)
            }
            return result
        }
    }
    func move(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            let input: GoatCoreLegacyMemoryMoveInput
            let receiptOnly: Bool
            switch request { case .move(let value): input = value; receiptOnly = false; case .receiptFor(let value): input = value; receiptOnly = true }
            try validate(environmentID, input.memorySpaceId)
            let operation = Operation.move(input)
            let replay = try checkOperation(input.operationId, operation, memoryID: input.memoryId)
            let result = try record(input.memoryId).move(environmentID: environmentID, request: request)
            if !replay && !receiptOnly { operations[input.operationId] = operation; emit("invalidate", input.memoryId) }
            return result
        }
    }
    func revert(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) throws -> GoatCoreLegacyMemoryRevertResult {
        try lock.withLock {
            try validate(environmentID, input.memorySpaceId)
            let operation = Operation.revert(input)
            let replay = try checkOperation(input.operationId, operation, memoryID: input.memoryId)
            let result = try record(input.memoryId).revert(environmentID: environmentID, input: input)
            if !replay { operations[input.operationId] = operation; if result.status == "accepted" { emit("upsert", input.memoryId) } }
            return result
        }
    }
}
