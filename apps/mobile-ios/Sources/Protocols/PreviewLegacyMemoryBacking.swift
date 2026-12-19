import Foundation

// memoryNativeHarness.tsx:495-521 and MemoryRouteFixtures.ts:176-185.
final class PreviewLegacyMemoryBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var forgotten = false
    private var completed: [String: (GoatCoreLegacyMemoryForgetInput, GoatCoreLegacyMemoryMutationReceipt)] = [:]

    func forget(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) throws -> GoatCoreLegacyMemoryMutationReceipt {
        try lock.withLock {
            guard environmentID == "synthetic-selected-tunnel", input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.memoryId == "00000000-0000-4000-8000-000000000002" else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory")
            }
            if let (previous, result) = completed[input.operationId] {
                guard previous == input else { throw GoatCoreError.rpcFailure(message: "Memory operation ID reused") }
                return result
            }
            guard !forgotten, input.expectedHeads == ["00000000-0000-4000-8000-000000000004"] else {
                throw GoatCoreError.rpcFailure(message: "Memory revision changed")
            }
            forgotten = true
            let result = GoatCoreLegacyMemoryMutationReceipt(operationId: input.operationId,
                memoryId: input.memoryId, outcome: "deleted", revisionId: nil, pendingSync: true)
            completed[input.operationId] = (input, result)
            return result
        }
    }
}
