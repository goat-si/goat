import Foundation

/// Synthetic grant changes for Preview only (memoryNativeHarness.tsx:637-656,748-767).
final class PreviewLegacyMemoryAccessBacking: @unchecked Sendable {
    private typealias Continuation = AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error>.Continuation
    private static let standard = GoatCoreLegacyMemoryAccessSnapshot(authenticated: true,
        permissions: ["memory:read", "memory:write", "orchestration:read", "filesystem:read", "settings:write"],
        proxiedByHub: false, isGoat2Pen: false)
    private static let goat2 = GoatCoreLegacyMemoryAccessSnapshot(authenticated: true,
        permissions: ["memory:read", "memory:write", "orchestration:read", "filesystem:read", "settings:write"],
        proxiedByHub: false, isGoat2Pen: true)
    private let lock = NSLock()
    private var snapshots: [String: GoatCoreLegacyMemoryAccessSnapshot] = [
        "synthetic-selected-tunnel": PreviewLegacyMemoryAccessBacking.standard,
        "synthetic-device": PreviewLegacyMemoryAccessBacking.standard,
        "mac-studio": PreviewLegacyMemoryAccessBacking.goat2,
        "macbookpro2": PreviewLegacyMemoryAccessBacking.goat2
    ]
    private var subscribers: [String: [UUID: Continuation]] = [:]

    private func snapshot(_ environmentID: String) throws -> GoatCoreLegacyMemoryAccessSnapshot {
        guard let snapshot = snapshots[environmentID] else { throw GoatCoreError.rpcFailure(message: "Unknown Preview memory environment") }
        return snapshot
    }
    func subscribe(environmentID: String) throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        let id = UUID()
        return try lock.withLock {
            let current = try snapshot(environmentID)
            return AsyncThrowingStream { continuation in
                subscribers[environmentID, default: [:]][id] = continuation
                continuation.yield(current)
                continuation.onTermination = { [weak self] _ in self?.remove(environmentID, id) }
            }
        }
    }
    func set(environmentID: String, snapshot updated: GoatCoreLegacyMemoryAccessSnapshot) throws {
        let listeners = try lock.withLock { () throws -> [Continuation] in
            _ = try snapshot(environmentID)
            snapshots[environmentID] = updated
            return Array((subscribers[environmentID] ?? [:]).values)
        }
        for listener in listeners { listener.yield(updated) }
    }
    /// Keep the environment's grant stable until the synthetic operation completes.
    func withAuthorization<Value>(environmentID: String, operation: GoatCoreLegacyMemoryOperation,
                                  _ body: () throws -> Value) throws -> Value {
        try lock.withLock {
            let current = try snapshot(environmentID)
            if let failure = current.authorizationFailure(for: operation) { throw failure }
            return try body()
        }
    }
    func withVisibleMemory<Value>(environmentID: String, _ body: () throws -> Value) throws -> Value {
        try lock.withLock {
            let current = try snapshot(environmentID)
            guard current.allows(.read) || current.allows(.write) || current.allows(.administer) else {
                if let failure = current.authorizationFailure(for: .read) { throw failure }
                throw GoatCoreError.rpcFailure(message: "Memory is unavailable")
            }
            return try body()
        }
    }
    private func remove(_ environmentID: String, _ id: UUID) {
        lock.withLock {
            subscribers[environmentID]?.removeValue(forKey: id)
            if subscribers[environmentID]?.isEmpty == true { subscribers.removeValue(forKey: environmentID) }
        }
    }
}
