import Foundation

/// Per-client weak-keyed store tracking active/pending `change_thread` writes so effort/option edits,
/// rapid A -> B -> C writes, and cold `priorEngine == nil` card arrivals never snap `composerConfig` back.
final class LivePendingComposerConfigStore: @unchecked Sendable {
    struct Entry: Sendable {
        var writeID: UInt64
        var target: ComposerConfiguration
        var expectedOptions: [ProviderOptionSelection]
        var baseline: LiveThreadEngineConfig?
        var intermediateTargets: [(config: ComposerConfiguration, options: [ProviderOptionSelection])]
        var inFlight: Bool
        var baselineWasNil: Bool
        var preWriteMaxSeq: UInt64
    }

    private final class ClientBox {
        var nextWriteID: UInt64 = 0
        var entriesByScopedThread: [String: Entry] = [:]
    }

    static let shared = LivePendingComposerConfigStore()
    private let lock = NSLock()
    private let table = NSMapTable<LiveGoatCoreClient, ClientBox>.weakToStrongObjects()

    private func box(for client: LiveGoatCoreClient) -> ClientBox {
        if let existing = table.object(forKey: client) { return existing }
        let created = ClientBox()
        table.setObject(created, forKey: client)
        return created
    }

    func beginWrite(
        client: LiveGoatCoreClient,
        scoped: String,
        target: ComposerConfiguration,
        expectedOptions: [ProviderOptionSelection],
        priorEngine: LiveThreadEngineConfig?,
        preWriteMaxSeq: UInt64
    ) -> (writeID: UInt64, previous: Entry?) {
        lock.withLock {
            let b = box(for: client)
            b.nextWriteID &+= 1
            let writeID = b.nextWriteID
            let previous = b.entriesByScopedThread[scoped]
            var intermediates = previous?.intermediateTargets ?? []
            if let previous {
                intermediates.append((config: previous.target, options: previous.expectedOptions))
                if intermediates.count > 8 {
                    intermediates.removeFirst(intermediates.count - 8)
                }
            }
            let effectiveBaseline = previous?.baseline ?? priorEngine
            b.entriesByScopedThread[scoped] = Entry(
                writeID: writeID,
                target: target,
                expectedOptions: expectedOptions,
                baseline: effectiveBaseline,
                intermediateTargets: intermediates,
                inFlight: true,
                baselineWasNil: effectiveBaseline == nil,
                preWriteMaxSeq: preWriteMaxSeq
            )
            return (writeID, previous)
        }
    }

    func rollbackWrite(
        client: LiveGoatCoreClient,
        scoped: String,
        writeID: UInt64,
        previous: Entry?
    ) -> Bool {
        lock.withLock {
            let b = box(for: client)
            guard b.entriesByScopedThread[scoped]?.writeID == writeID else { return false }
            if let previous {
                b.entriesByScopedThread[scoped] = previous
            } else {
                b.entriesByScopedThread.removeValue(forKey: scoped)
            }
            return true
        }
    }

    func completeWrite(
        client: LiveGoatCoreClient,
        scoped: String,
        writeID: UInt64,
        postWriteEngine: LiveThreadEngineConfig?
    ) -> Bool {
        lock.withLock {
            let b = box(for: client)
            guard var entry = b.entriesByScopedThread[scoped], entry.writeID == writeID else { return false }
            if let postWriteEngine,
               postWriteEngine.matchesConfiguration(entry.target, expectedOptions: entry.expectedOptions) {
                b.entriesByScopedThread.removeValue(forKey: scoped)
                return false
            }
            entry.inFlight = false
            if let postWriteEngine {
                entry.baseline = postWriteEngine
                entry.baselineWasNil = false
            }
            b.entriesByScopedThread[scoped] = entry
            return true
        }
    }

    /// Evaluates whether a pending write should still override `engine` on `loadThreadDetail`.
    /// Returns the pending `ComposerConfiguration` if still authoritative, or `nil` (clearing the entry)
    /// when `engine` has caught up to `target` or represents a genuinely newer external change.
    func resolvePending(
        client: LiveGoatCoreClient,
        scoped: String,
        engine: LiveThreadEngineConfig,
        currentAppliedSeq: UInt64
    ) -> ComposerConfiguration? {
        lock.withLock {
            let b = box(for: client)
            guard var entry = b.entriesByScopedThread[scoped] else { return nil }
            if engine.matchesConfiguration(entry.target, expectedOptions: entry.expectedOptions) {
                b.entriesByScopedThread.removeValue(forKey: scoped)
                return nil
            }
            if entry.inFlight {
                if entry.baseline == nil {
                    entry.baseline = engine
                    entry.baselineWasNil = false
                    b.entriesByScopedThread[scoped] = entry
                }
                return entry.target
            }
            if let baseline = entry.baseline,
               baseline.matchesPendingWrite(current: engine, pending: entry.target) {
                return entry.target
            }
            if entry.intermediateTargets.contains(where: { engine.matchesConfiguration($0.config, expectedOptions: $0.options) }) {
                return entry.target
            }
            if entry.baselineWasNil && entry.baseline == nil && currentAppliedSeq <= entry.preWriteMaxSeq {
                entry.baseline = engine
                entry.baselineWasNil = false
                b.entriesByScopedThread[scoped] = entry
                return entry.target
            }
            b.entriesByScopedThread.removeValue(forKey: scoped)
            return nil
        }
    }

    func clear(client: LiveGoatCoreClient, scoped: String) {
        lock.withLock {
            let b = box(for: client)
            b.entriesByScopedThread.removeValue(forKey: scoped)
        }
    }
}
