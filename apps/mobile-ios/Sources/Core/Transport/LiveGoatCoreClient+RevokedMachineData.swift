import Foundation

/// Purges that still run. Pairing the same computer again waits for its purge, so the purge cannot delete what the new
/// pairing saves.
final class LiveRevokedMachinePurges: @unchecked Sendable {
    static let shared = LiveRevokedMachinePurges()
    private struct Key: Hashable { let client: ObjectIdentifier; let environmentID: String }
    private let lock = NSLock()
    private var running: [Key: (id: UInt64, task: Task<Void, Never>)] = [:]
    private var lastID: UInt64 = 0

    func start(client: LiveGoatCoreClient, environmentID: String, _ work: @escaping @Sendable () async -> Void) {
        let key = Key(client: ObjectIdentifier(client), environmentID: environmentID)
        lock.withLock {
            lastID &+= 1
            let id = lastID, previous = running[key]?.task
            running[key] = (id, Task {
                await previous?.value
                await work()
                self.finish(key, id: id)
            })
        }
    }

    func wait(client: LiveGoatCoreClient, environmentID: String) async {
        let key = Key(client: ObjectIdentifier(client), environmentID: environmentID)
        await lock.withLock { running[key]?.task }?.value
    }

    private func finish(_ key: Key, id: UInt64) {
        lock.withLock { if running[key]?.id == id { running.removeValue(forKey: key) } }
    }
}

extension LiveGoatCoreClient {
    /// A computer removed this phone (Pen 4401 "unlisted"): everything this phone saved from it goes, as when the person
    /// removes the computer here (RN `revocation-wipe.ts`). The pairing row stays and says why it is not connected.
    func purgeDataAfterRevocation(environmentID id: String) {
        LiveRemovedMachines.shared.note(client: self, environmentID: id)
        let hubOwnerNodeID = frames.catalog.poolOwner(for: id)?.nodeID
        lock.withLock {
            cachedBotsRawJSONByEnv.removeValue(forKey: id)
            cachedRemotePoolBotsByHub.removeValue(forKey: id)
            if let hubOwnerNodeID { cachedRemotePoolBotsByHub.removeValue(forKey: hubOwnerNodeID) }
            botsCacheGenerationByEnv[id] = (botsCacheGenerationByEnv[id] ?? 0) &+ 1
            subscribedThreadsByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
        }
        clearLoadedData(environmentID: id)
        sealedPush.forget(pairedAs: id)
        dropFromSavedShell(environmentID: id)
        pruneStaleRemotePoolBots()
        LiveRevokedMachinePurges.shared.start(client: self, environmentID: id) { [self] in
            await GoatClientCacheStorage.live.removeMachineFiles(environmentID: id)
            await clearCachedArtifacts(machineID: id)
            BotRosterDiskCache.shared.removeMachine(id)
            await BotKnownFaces.shared.removeMachine(id)
            await discardOwnedData(ofRemovedMachine: id)
            notifyWorkspaceChanged()
        }
    }

    /// What this run holds in memory of one machine.
    func clearLoadedData(environmentID id: String) {
        frames.clearEnvironment(id)
        historyPages.clearEnvironment(id)
        clearCachedTerminals(environmentID: id)
        notifyTerminalsChanged()
        fileTreeCache.clearEnvironment(id)
        presenceAndPush.clearEnvironment(id)
        unregisterMediaProxyRoutes(environmentID: id)
    }

    /// The first screen saved for the next launch, and the lists that mix machines.
    func dropFromSavedShell(environmentID id: String) {
        lock.withLock {
            cachedUsageLedgerByEnv.removeValue(forKey: id)
            cachedPRListPagesByKey.removeAll()
            cachedPRStatsByKey.removeAll()
            if let existingHotShell = cachedHotShellSnapshot {
                let pruned = existingHotShell.removingMachine(id: id)
                cachedHotShellSnapshot = pruned
                hotShellLastPersistKey = ""
                hotShellLastPreBuildKey = ""
                hotShellStore.writeAsync(pruned)
            }
            workspaceStateGeneration &+= 1
        }
    }
}
