import Foundation

/// Synthetic grant changes for Preview only (memoryNativeHarness.tsx:637-656).
final class PreviewLegacyMemoryAccessBacking: @unchecked Sendable {
    private typealias Continuation = AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error>.Continuation
    private let lock = NSLock()
    private var snapshot = GoatCoreLegacyMemoryAccessSnapshot(authenticated: true,
        permissions: ["memory:read", "memory:write", "orchestration:read", "filesystem:read", "settings:write"],
        proxiedByHub: false, isGoat2Pen: false)
    private var subscribers: [UUID: Continuation] = [:]

    private func validate(_ environmentID: String) throws {
        guard environmentID == "synthetic-selected-tunnel" else { throw GoatCoreError.rpcFailure(message: "Unknown Preview memory environment") }
    }

    func subscribe(environmentID: String) throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        try validate(environmentID)
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock { subscribers[id] = continuation; continuation.yield(snapshot) }
            continuation.onTermination = { [weak self] _ in self?.remove(id) }
        }
    }

    func set(environmentID: String, snapshot: GoatCoreLegacyMemoryAccessSnapshot) throws {
        try validate(environmentID)
        lock.withLock {
            self.snapshot = snapshot
            for continuation in subscribers.values { continuation.yield(snapshot) }
        }
    }

    /// Keep the grant stable until the synthetic operation completes.
    func withAuthorization<Value>(environmentID: String, operation: GoatCoreLegacyMemoryOperation,
                                  _ body: () throws -> Value) throws -> Value {
        try validate(environmentID)
        return try lock.withLock {
            if let failure = snapshot.authorizationFailure(for: operation) { throw failure }
            return try body()
        }
    }

    /// The legacy screen can open with read, write, or settings administration access.
    func withVisibleMemory<Value>(environmentID: String, _ body: () throws -> Value) throws -> Value {
        try validate(environmentID)
        return try lock.withLock {
            guard snapshot.allows(.read) || snapshot.allows(.write) || snapshot.allows(.administer) else {
                if let failure = snapshot.authorizationFailure(for: .read) { throw failure }
                throw GoatCoreError.rpcFailure(message: "Memory is unavailable")
            }
            return try body()
        }
    }

    private func remove(_ id: UUID) { lock.withLock { _ = subscribers.removeValue(forKey: id) } }
}
