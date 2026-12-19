import Foundation

/// Preview-only settings feed; values follow MemoryV2Screen.test.tsx:247-256.
final class PreviewMemorySettingsBacking: @unchecked Sendable {
    typealias Continuation = AsyncThrowingStream<GoatCoreMemorySettingsState, any Error>.Continuation
    private let lock = NSLock()
    private var settings: [String: GoatCoreMemorySettings] = [:]
    private var subscribers: [String: [UUID: Continuation]] = [:]

    private static let initial = GoatCoreMemorySettings(memoryEnabled: true, episodicRetention: "90d", dreamEnabled: true,
        dreamRequireL1Approval: true, dreamAuthorizedProviders: [])

    func subscribe(environmentID: String) -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock {
                subscribers[environmentID, default: [:]][id] = continuation
                continuation.yield(.init(state: "writable", settings: settings[environmentID] ?? Self.initial))
            }
            continuation.onTermination = { [weak self] _ in self?.remove(environmentID: environmentID, id: id) }
        }
    }

    private func remove(environmentID: String, id: UUID) {
        lock.withLock { _ = subscribers[environmentID]?.removeValue(forKey: id) }
    }

    func update(environmentID: String, patch: GoatCoreMemorySettingsPatch) {
        lock.withLock {
            let old = settings[environmentID] ?? Self.initial
            let updated = GoatCoreMemorySettings(memoryEnabled: patch.memoryEnabled ?? old.memoryEnabled,
                episodicRetention: patch.memoryEpisodicRetention ?? old.episodicRetention,
                dreamEnabled: patch.memoryDreamEnabled ?? old.dreamEnabled,
                dreamRequireL1Approval: patch.memoryDreamRequireL1Approval ?? old.dreamRequireL1Approval,
                dreamAuthorizedProviders: patch.memoryDreamAuthorizedProviders ?? old.dreamAuthorizedProviders)
            settings[environmentID] = updated
            for continuation in subscribers[environmentID]?.values ?? [:].values {
                continuation.yield(.init(state: "writable", settings: updated))
            }
        }
    }
}
