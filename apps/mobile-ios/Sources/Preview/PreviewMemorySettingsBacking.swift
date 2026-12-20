import Foundation

/// Preview-only settings feed; values follow apps/mobile/src/features/settings/MemoryV2Screen.test.tsx:247-256.
final class PreviewMemorySettingsBacking: @unchecked Sendable {
    typealias Continuation = AsyncThrowingStream<GoatCoreMemorySettingsState, any Error>.Continuation
    typealias StatusContinuation = AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error>.Continuation
    private let lock = NSLock()
    private var settings: [String: GoatCoreMemorySettings] = [:]
    private var accessStates: [String: String] = [:]
    private var subscribers: [String: [UUID: Continuation]] = [:]
    private var statusSubscribers: [String: [UUID: StatusContinuation]] = [:]
    private var tombstoneCounts: [String: Int] = [:]

    private static let initial = GoatCoreMemorySettings(memoryEnabled: true, episodicRetention: "90d", dreamEnabled: true,
        dreamRequireL1Approval: true, dreamAuthorizedProviders: [])

    // crates/goat2-contracts/src/settings.rs:1164-1197.
    private static func cleanProviders(_ entries: [String]) throws -> [String] {
        guard entries.count <= 128 else { throw GoatCoreError.rpcFailure(message: "Too many Preview memory provider entries") }
        var seen = Set<String>()
        var result: [String] = []
        for raw in entries {
            let value = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if value != "!*" {
                let id = value.hasPrefix("!") ? String(value.dropFirst()) : value
                let bytes = Array(id.utf8)
                let firstIsLetter = bytes.first.map { (65...90).contains($0) || (97...122).contains($0) } == true
                let restValid = bytes.dropFirst().allSatisfy { (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 95 || $0 == 45 }
                guard bytes.count <= 64, firstIsLetter, restValid else {
                    throw GoatCoreError.rpcFailure(message: "Invalid Preview memory provider entry")
                }
            }
            if seen.insert(value).inserted { result.append(value) }
        }
        return result
    }

    // apps/mobile/src/features/settings/Goat2Memory.test.ts:12-38; settings values track the Preview feed.
    private static func status(_ settings: GoatCoreMemorySettings, tombstones: Int) -> GoatCoreMemoryLiveStatus {
        GoatCoreMemoryLiveStatus(enabled: settings.memoryEnabled, syncEnabled: true, deviceId: "device-1",
            tombstoneCount: tombstones, indexError: nil,
            budget: GoatCoreMemoryBudget(filesBytes: 120, filesHardBytes: 2048, historyBytes: 64,
                indexBytes: 32, syncJournalBytes: 16, syncJournalHardBytes: 256, inboxBytes: 0),
            sync: GoatCoreMemorySync(peers: []), semantic: nil, episodicRetention: settings.episodicRetention,
            dreamEnabled: settings.dreamEnabled, dreamRequireL1Approval: settings.dreamRequireL1Approval,
            dreamLeaderDevice: nil, dreamPendingSessions: nil, dreamLastRunAt: nil, dreamStage: nil, hasGitDir: nil)
    }

    func subscribe(environmentID: String) -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock {
                subscribers[environmentID, default: [:]][id] = continuation
                continuation.yield(.init(state: accessStates[environmentID] ?? "writable", settings: settings[environmentID] ?? Self.initial))
            }
            continuation.onTermination = { [weak self] _ in self?.remove(environmentID: environmentID, id: id) }
        }
    }

    private func remove(environmentID: String, id: UUID) {
        lock.withLock { _ = subscribers[environmentID]?.removeValue(forKey: id) }
    }

    func subscribeStatus(environmentID: String) -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        let id = UUID()
        return AsyncThrowingStream { continuation in
            lock.withLock {
                statusSubscribers[environmentID, default: [:]][id] = continuation
                continuation.yield(Self.status(settings[environmentID] ?? Self.initial, tombstones: tombstoneCounts[environmentID] ?? 0))
            }
            continuation.onTermination = { [weak self] _ in self?.removeStatus(environmentID: environmentID, id: id) }
        }
    }

    private func removeStatus(environmentID: String, id: UUID) {
        lock.withLock { _ = statusSubscribers[environmentID]?.removeValue(forKey: id) }
    }

    func update(environmentID: String, patch: GoatCoreMemorySettingsPatch) throws {
        try lock.withLock {
            guard (accessStates[environmentID] ?? "writable") == "writable" else {
                throw GoatCoreError.rpcFailure(message: "Preview memory settings are read-only")
            }
            if let retention = patch.memoryEpisodicRetention, !["never", "30d", "90d"].contains(retention) {
                throw GoatCoreError.rpcFailure(message: "Invalid Preview memory retention")
            }
            let providers = try patch.memoryDreamAuthorizedProviders.map(Self.cleanProviders)
            let old = settings[environmentID] ?? Self.initial
            let updated = GoatCoreMemorySettings(memoryEnabled: patch.memoryEnabled ?? old.memoryEnabled,
                episodicRetention: patch.memoryEpisodicRetention ?? old.episodicRetention,
                dreamEnabled: patch.memoryDreamEnabled ?? old.dreamEnabled,
                dreamRequireL1Approval: patch.memoryDreamRequireL1Approval ?? old.dreamRequireL1Approval,
                dreamAuthorizedProviders: providers ?? old.dreamAuthorizedProviders)
            settings[environmentID] = updated
            for continuation in subscribers[environmentID]?.values ?? [:].values {
                continuation.yield(.init(state: "writable", settings: updated))
            }
            for continuation in statusSubscribers[environmentID]?.values ?? [:].values {
                continuation.yield(Self.status(updated, tombstones: tombstoneCounts[environmentID] ?? 0))
            }
        }
    }

    func setAccess(environmentID: String, state: String) throws {
        guard ["writable", "no_permission", "outdated"].contains(state) else {
            throw GoatCoreError.rpcFailure(message: "Invalid Preview memory settings access")
        }
        lock.withLock {
            accessStates[environmentID] = state
            let current = settings[environmentID] ?? Self.initial
            for continuation in subscribers[environmentID]?.values ?? [:].values {
                continuation.yield(.init(state: state, settings: current))
            }
        }
    }

    func notifyFileChange(environmentID: String, newTombstone: Bool = false) {
        lock.withLock {
            if newTombstone { tombstoneCounts[environmentID, default: 0] += 1 }
            let value = Self.status(settings[environmentID] ?? Self.initial, tombstones: tombstoneCounts[environmentID] ?? 0)
            for continuation in statusSubscribers[environmentID]?.values ?? [:].values { continuation.yield(value) }
        }
    }
}
