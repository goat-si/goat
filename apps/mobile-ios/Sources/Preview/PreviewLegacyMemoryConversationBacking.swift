import Foundation

// apps/mobile/src/testing/memoryNativeHarness.tsx:656-676 and MemoryGenerationSettings.tsx:36-109.
final class PreviewLegacyMemoryConversationBacking: @unchecked Sendable {
    private typealias Continuation = AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error>.Continuation
    private let lock = NSLock()
    private var current = GoatCoreLegacyMemoryConversationSettings(conversationMemoryEnabled: true, memoryEnabled: true,
        enableAgentMemoryAccess: true, supportsConversationMemoryControl: false)
    private var subscribers: [UUID: Continuation] = [:]

    private func validate(_ environmentID: String) throws {
        guard environmentID == "synthetic-selected-tunnel" else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
    }
    func subscribe(environmentID: String) throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        try validate(environmentID)
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock { subscribers[id] = continuation; continuation.yield(current) }
            continuation.onTermination = { [weak self] _ in self?.remove(id) }
        }
    }
    func update(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) throws {
        try validate(environmentID)
        let (updated, listeners) = lock.withLock { () -> (GoatCoreLegacyMemoryConversationSettings, [Continuation]) in
            guard patch.conversationMemoryEnabled != nil || patch.memoryEnabled != nil || patch.enableAgentMemoryAccess != nil else {
                return (current, [])
            }
            current = .init(conversationMemoryEnabled: patch.conversationMemoryEnabled ?? current.conversationMemoryEnabled,
                memoryEnabled: patch.memoryEnabled ?? current.memoryEnabled,
                enableAgentMemoryAccess: patch.enableAgentMemoryAccess ?? current.enableAgentMemoryAccess,
                supportsConversationMemoryControl: current.supportsConversationMemoryControl,
                configuredModelSelection: current.configuredModelSelection)
            return (current, Array(subscribers.values))
        }
        for listener in listeners { listener.yield(updated) }
    }
    /// Simulates a host config update; SettingsMemoryRouteScreen.tsx:560-565 uses this selection as a refresh key.
    func setConfiguredModel(environmentID: String, selection: GoatCoreLegacyMemoryModelSelection?) throws {
        try validate(environmentID)
        let (updated, listeners) = lock.withLock { () -> (GoatCoreLegacyMemoryConversationSettings, [Continuation]) in
            current = .init(conversationMemoryEnabled: current.conversationMemoryEnabled, memoryEnabled: current.memoryEnabled,
                enableAgentMemoryAccess: current.enableAgentMemoryAccess,
                supportsConversationMemoryControl: current.supportsConversationMemoryControl, configuredModelSelection: selection)
            return (current, Array(subscribers.values))
        }
        for listener in listeners { listener.yield(updated) }
    }
    func finish() {
        let listeners = lock.withLock { let result = Array(subscribers.values); subscribers.removeAll(); return result }
        for listener in listeners { listener.finish() }
    }
    private func remove(_ id: UUID) { lock.withLock { _ = subscribers.removeValue(forKey: id) } }
}
