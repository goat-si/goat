import Foundation

// memoryNativeHarness.tsx:495-521 and MemoryRouteFixtures.ts:176-185.
final class PreviewLegacyMemoryBacking: @unchecked Sendable {
    private enum Completed {
        case forget(GoatCoreLegacyMemoryForgetInput, GoatCoreLegacyMemoryMutationReceipt)
        case upsert(GoatCoreLegacyMemoryUpsertInput, GoatCoreLegacyMemoryMutationReceipt)
    }
    private let lock = NSLock()
    private var forgotten = false
    private var revision = "00000000-0000-4000-8000-000000000004"
    private var payload: GoatCoreLegacyMemoryPayload? = .init(text: "Synthetic memory body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: [])
    private var completed: [String: Completed] = [:]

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
            payload = nil
            completed = completed.filter { _, entry in
                if case .forget = entry { return true }
                return false
            }
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "deleted", revisionId: nil, pendingSync: true)
            completed[input.operationId] = .forget(input, result)
            return result
        }
    }

    func upsert(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002", input.scope == .user,
                  input.assertionKind == "fact", input.baseBoundary == nil, !input.payload.text.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Unsupported Preview memory edit")
            }
            if let previous = completed[input.operationId] {
                guard case .upsert(let prior, let result) = previous, prior == input else { throw GoatCoreError.rpcFailure(message: "Memory operation ID reused") }
                return result
            }
            guard !forgotten, input.expectedHeads == [revision] else { throw GoatCoreError.rpcFailure(message: "Memory revision changed") }
            revision = UUID().uuidString.lowercased()
            payload = input.payload
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "accepted", revisionId: revision, pendingSync: true)
            completed[input.operationId] = .upsert(input, result)
            return result
        }
    }
}
