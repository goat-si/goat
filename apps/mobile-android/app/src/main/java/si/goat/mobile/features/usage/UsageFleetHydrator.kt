package si.goat.mobile.features.usage

import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.PersistedPairedHost

/**
 * Populates live [UsageFleetOverview] and [UsagePeerMachine] lists for Android Usage
 * (mirroring RN `apps/mobile/src/features/usage/usagePeers.ts` & `UsageFleetSection.tsx`).
 */
internal object UsageFleetHydrator {

    /**
     * Builds baseline [UsageFleetOverview] from paired [targetHosts] and live connection status
     * inside [LiveGoatCoreClientUsageAndCatalog.buildUsageSnapshot].
     *
     * Never infers peer membership from quota/limit rows (RN `usagePeers.ts:11`).
     */
    fun buildDefaultFleetOverview(
        targetHosts: List<PersistedPairedHost>,
        connectedEnvIds: Set<String>,
    ): UsageFleetOverview {
        if (targetHosts.isEmpty()) return UsageFleetOverview()
        val machines = targetHosts.map { host ->
            val online = host.environmentId in connectedEnvIds
            UsageFleetMachine(
                id = host.environmentId,
                environmentId = host.environmentId,
                label = host.label.ifBlank { host.environmentId },
                answering = online,
                connectionLabel = host.routeKind.label,
            )
        }
        return UsageFleetOverview(machines = machines)
    }

    /**
     * What a load answered, with the parts the workspace follows live put on top: which machines are connected, and no
     * threads of theirs, which the workspace lists itself.
     */
    fun withLiveWorkspace(fleet: UsageFleetOverview?, workspace: WorkspaceSnapshot): UsageFleetOverview? {
        val online = workspace.hosts.associate { it.id to it.isOnline }
        return fleet?.copy(
            machines = fleet.machines.map { machine ->
                val connected = online[machine.id] ?: machine.environmentId?.let(online::get) ?: return@map machine
                machine.copy(answering = connected, threads = emptyList())
            },
        )
    }

    fun withLiveWorkspace(base: UsageSnapshotData, workspace: WorkspaceSnapshot): UsageSnapshotData {
        val online = workspace.hosts.associate { it.id to it.isOnline }
        return base.copy(
            environments = base.environments.map { it.copy(connected = online[it.environmentId] ?: it.connected) },
            peers = base.peers.map { it.copy(online = online[it.nodeId] ?: it.online) },
            fleetOverview = withLiveWorkspace(base.fleetOverview, workspace) ?: base.fleetOverview,
        )
    }

    /**
     * Hydrates a live [UsageSnapshotData] with real multi-host [UsageFleetOverview] and
     * [UsagePeerMachine] data from `loadFleetUsageSnapshot()`, [workspace], and [catalog].
     *
     * Strictly scoped to the environments present in [base] (matching RN `usagePeers.ts:11-33`):
     * - Peer membership comes exclusively from [base.peers] and live [catalog] fleet peers
     *   relayed through selected direct environments (excluding direct & sibling direct hosts).
     * - [fleetResult] machines are filtered strictly to known direct + peer machine identities
     *   and deduplicated by canonical node/environment key so `localNodeId != environmentId`
     *   never produces duplicate machine rows.
     */
    fun hydrateUsageSnapshot(
        base: UsageSnapshotData,
        fleetResult: UsageFleetOverview?,
        workspace: WorkspaceSnapshot,
        catalog: NewTaskCatalog,
    ): UsageSnapshotData {
        if (base.environments.isEmpty()) return base

        val directEnvIds = base.environments.mapTo(LinkedHashSet()) { it.environmentId }
        val canonicalKeyByAlias = LinkedHashMap<String, String>()
        val directNodeIds = LinkedHashSet<String>().apply {
            for (env in base.environments) {
                add(env.environmentId)
                canonicalKeyByAlias[env.environmentId] = env.environmentId
                env.localNodeId?.trim()?.takeIf { it.isNotEmpty() }?.let { nodeId ->
                    add(nodeId)
                    canonicalKeyByAlias[nodeId] = env.environmentId
                }
            }
        }
        // Any direct (non-relayed) environment in catalog is never a peer, even if filtered out of `base`.
        val allDirectCatalogIds = if (catalog.attached) {
            catalog.environments.filter { it.fleet == null }.mapTo(HashSet()) { it.environmentId }
        } else {
            emptySet()
        }

        // 1. Discover mesh peers (RN `usagePeers.ts:13-33`): preserve existing peers, then add
        //    relayed catalog fleet peers for selected direct hubs only.
        val peersById = LinkedHashMap<String, UsagePeerMachine>()
        for (peer in base.peers) {
            peersById[peer.nodeId] = peer
            canonicalKeyByAlias.putIfAbsent(peer.nodeId, peer.nodeId)
        }
        if (catalog.attached) {
            for (env in catalog.environments) {
                val fleet = env.fleet ?: continue
                if (fleet.status == NewTaskFleetStatus.SWITCHED_OFF) continue
                if (fleet.transportEnvironmentId !in directEnvIds) continue
                if (env.environmentId in directNodeIds || env.environmentId in allDirectCatalogIds) continue
                val online = fleet.status == NewTaskFleetStatus.ONLINE
                val prev = peersById[env.environmentId]
                if (prev != null && (prev.online || !online)) continue
                peersById[env.environmentId] = UsagePeerMachine(
                    nodeId = env.environmentId,
                    name = env.label.ifBlank { env.environmentId },
                    viaEnvironmentId = fleet.transportEnvironmentId,
                    online = online,
                    stale = fleet.status == NewTaskFleetStatus.OFFLINE,
                    limitGroups = prev?.limitGroups.orEmpty(),
                )
                canonicalKeyByAlias.putIfAbsent(env.environmentId, env.environmentId)
            }
        }
        val mergedPeers = peersById.values.toList()
        val peerNodeIds = peersById.keys
        val allowedMachineIds = LinkedHashSet<String>(directNodeIds.size + peerNodeIds.size).apply {
            addAll(directNodeIds)
            addAll(peerNodeIds)
        }

        // Only merge fleetResult when it belongs to this client's direct environments.
        val applicableFleet = fleetResult?.takeIf { fleet ->
            fleet.machines.any { m ->
                m.id in directNodeIds || (m.environmentId != null && m.environmentId in directNodeIds)
            }
        }

        // 2. Merge FleetOverview machines + active/attention threads from workspace using canonical keys.
        val threadsByEnv = workspace.threads.groupBy {
            HostScopedThreadId.parse(it.id, it.environmentId).environmentId
        }
        val hostsById = workspace.hosts.associateBy { it.id }

        fun workspaceFleetThreads(envId: String, fallbackLabel: String): List<UsageFleetThread> =
            threadsByEnv[envId].orEmpty()
                .filter { it.isRunning || it.needsAttention }
                .map { t ->
                    UsageFleetThread(
                        threadId = t.id,
                        environmentId = envId,
                        title = t.title.ifBlank { t.id },
                        state = if (t.needsAttention) UsageFleetThreadState.ATTENTION else UsageFleetThreadState.RUNNING,
                        agentLabel = fleetAgentName(t, workspace) ?: t.projectName.ifBlank { fallbackLabel },
                    )
                }

        fun notLoadedOn(envId: String, listed: List<UsageFleetThread>): Int =
            ((hostsById[envId]?.activeThreadCount ?: 0) - listed.count { it.state == UsageFleetThreadState.RUNNING }).coerceAtLeast(0)

        fun canonicalMachineKey(machine: UsageFleetMachine): String =
            canonicalKeyByAlias[machine.id]
                ?: machine.environmentId?.let { canonicalKeyByAlias[it] }
                ?: machine.id

        val machinesById = LinkedHashMap<String, UsageFleetMachine>()
        fun upsertMachine(candidate: UsageFleetMachine, preferCandidate: Boolean) {
            val key = canonicalMachineKey(candidate)
            val existing = machinesById[key]
            if (existing == null) {
                machinesById[key] = candidate
                return
            }
            val mergedThreads = when {
                // The workspace is live, and a loaded overview is as old as its load.
                !preferCandidate && candidate.threads.isNotEmpty() -> candidate.threads
                preferCandidate && candidate.threads.isNotEmpty() -> candidate.threads
                existing.threads.isNotEmpty() -> existing.threads
                else -> candidate.threads
            }
            machinesById[key] = if (preferCandidate) {
                candidate.copy(
                    id = existing.id,
                    environmentId = candidate.environmentId ?: existing.environmentId,
                    threads = mergedThreads,
                    connectionLabel = candidate.connectionLabel.ifBlank { existing.connectionLabel },
                    subtitle = candidate.subtitle ?: existing.subtitle,
                )
            } else {
                existing.copy(
                    threads = mergedThreads,
                    notLoadedCount = maxOf(existing.notLoadedCount, candidate.notLoadedCount),
                    connectionLabel = existing.connectionLabel.ifBlank { candidate.connectionLabel },
                    subtitle = existing.subtitle ?: candidate.subtitle,
                )
            }
        }

        base.fleetOverview.machines.forEach { upsertMachine(it, preferCandidate = true) }
        applicableFleet?.machines.orEmpty()
            .filter { it.id in allowedMachineIds || (it.environmentId != null && it.environmentId in allowedMachineIds) }
            .forEach { upsertMachine(it, preferCandidate = true) }

        for (env in base.environments) {
            val host = hostsById[env.environmentId]
            val envThreads = workspaceFleetThreads(env.environmentId, env.label)
            upsertMachine(
                UsageFleetMachine(
                    id = env.environmentId,
                    environmentId = env.environmentId,
                    label = env.label.ifBlank { host?.name ?: env.environmentId },
                    answering = env.connected || (host?.isOnline == true),
                    connectionLabel = host?.routeKind?.label ?: if (env.connected) "Connected" else "Offline",
                    threads = envThreads,
                    notLoadedCount = notLoadedOn(env.environmentId, envThreads),
                ),
                preferCandidate = false,
            )
        }
        for (peer in mergedPeers) {
            val peerThreads = workspaceFleetThreads(peer.nodeId, peer.name)
            upsertMachine(
                UsageFleetMachine(
                    id = peer.nodeId,
                    environmentId = peer.nodeId,
                    label = peer.name,
                    answering = peer.online,
                    connectionLabel = if (peer.online) "Relay" else "Offline",
                    threads = peerThreads,
                    notLoadedCount = notLoadedOn(peer.nodeId, peerThreads),
                ),
                preferCandidate = false,
            )
        }

        val mergedFleet = UsageFleetOverview(
            machines = machinesById.values.map { it.withoutStaleWork() },
            cloudRuns = base.fleetOverview.cloudRuns.ifEmpty { applicableFleet?.cloudRuns.orEmpty() },
            hubNotices = base.fleetOverview.hubNotices.ifEmpty { applicableFleet?.hubNotices.orEmpty() },
            sshLaunchCount = maxOf(base.fleetOverview.sshLaunchCount, applicableFleet?.sshLaunchCount ?: 0),
            checkingRemoteHosts = base.fleetOverview.checkingRemoteHosts || (applicableFleet?.checkingRemoteHosts == true),
        )

        // Preserve original env.hubEnabled so late-arriving peers expose the Fleet tab via
        // `showsFleetTab(environments, peers)` without yanking the user off Remaining (`usageTabs.ts:43-56`).
        return base.copy(
            peers = mergedPeers,
            fleetOverview = mergedFleet,
        )
    }
}
