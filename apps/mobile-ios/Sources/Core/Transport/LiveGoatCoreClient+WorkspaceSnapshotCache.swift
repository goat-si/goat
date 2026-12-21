import Foundation

struct WorkspaceSnapshotCacheKey: Equatable, Sendable {
    let clientStateGeneration: UInt64
    let framesDataRevision: UInt64
    let activeMachineID: String?
    let connectedEnvs: Set<String>
    let remotePoolBotsRefreshInFlight: Bool
}

extension LiveGoatCoreClient {
    /// Non-blocking async workspace snapshot builder that caches the latest projected snapshot
    /// keyed by `(clientStateGeneration, framesDataRevision, activeMachineID, connectedEnvs)` and
    /// coalesces concurrent builds single-flight so idle/steady-state ticks return in O(1) without
    /// repeating O(9,622) projections.
    func buildWorkspaceSnapshotAsync(
        shellCards: [NativeShellCardRecord]? = nil
    ) async -> WorkspaceSnapshot {
        if shellCards == nil {
            let cacheKey = currentWorkspaceSnapshotCacheKey()
            if let hit = lock.withLock({ () -> WorkspaceSnapshot? in
                guard cachedWorkspaceSnapshotKey == cacheKey else { return nil }
                return cachedWorkspaceSnapshot
            }) {
                return hit
            }
            let existingFlight = lock.withLock { () -> Task<WorkspaceSnapshot, Never>? in
                guard let flight = inFlightWorkspaceSnapshotTask, flight.key == cacheKey else { return nil }
                return flight.task
            }
            if let existingFlight {
                return await existingFlight.value
            }
            let flightID: UInt64 = lock.withLock {
                inFlightWorkspaceSnapshotFlightID &+= 1
                return inFlightWorkspaceSnapshotFlightID
            }
            let task = Task<WorkspaceSnapshot, Never> { [weak self] in
                guard let self else {
                    return WorkspaceSnapshot(
                        accountInitials: "G2",
                        activeMachine: nil,
                        machines: [],
                        bots: [],
                        threads: [],
                        inboxItems: [],
                        librarySections: []
                    )
                }
                let built = await self.computeWorkspaceSnapshotAsync(shellCards: nil)
                self.lock.withLock {
                    if !Task.isCancelled && self.currentWorkspaceSnapshotCacheKeyLocked() == cacheKey {
                        self.cachedWorkspaceSnapshotKey = cacheKey
                        self.cachedWorkspaceSnapshot = built
                    }
                    if self.inFlightWorkspaceSnapshotTask?.id == flightID {
                        self.inFlightWorkspaceSnapshotTask = nil
                    }
                }
                return built
            }
            let superseded: Task<WorkspaceSnapshot, Never>? = lock.withLock {
                let prev = inFlightWorkspaceSnapshotTask?.task
                inFlightWorkspaceSnapshotTask = (id: flightID, key: cacheKey, task: task)
                return prev
            }
            superseded?.cancel()
            return await task.value
        }
        return await computeWorkspaceSnapshotAsync(shellCards: shellCards)
    }

    private func currentWorkspaceSnapshotCacheKey() -> WorkspaceSnapshotCacheKey {
        lock.withLock { currentWorkspaceSnapshotCacheKeyLocked() }
    }

    private func currentWorkspaceSnapshotCacheKeyLocked() -> WorkspaceSnapshotCacheKey {
        var connected = Set<String>()
        for envID in machineOrder {
            guard pairedMachines[envID] != nil else { continue }
            let status = connectionStatusByEnv[envID] ?? .offline
            if status == .online && socketIDByEnv[envID] != nil {
                connected.insert(envID)
            }
        }
        return WorkspaceSnapshotCacheKey(
            clientStateGeneration: workspaceStateGeneration,
            framesDataRevision: frames.workspaceDataRevision,
            activeMachineID: activeMachineID,
            connectedEnvs: connected,
            remotePoolBotsRefreshInFlight: remotePoolBotsRefreshInFlight
        )
    }
}
