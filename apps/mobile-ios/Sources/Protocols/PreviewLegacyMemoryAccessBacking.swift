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

    private func remove(_ id: UUID) { lock.withLock { _ = subscribers.removeValue(forKey: id) } }
}
