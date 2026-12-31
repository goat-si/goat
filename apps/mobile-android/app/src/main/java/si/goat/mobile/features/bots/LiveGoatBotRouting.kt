package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId

/**
 * Pool-aware bot routing, canonical owner resolution, scoped workspace bot matching, and
 * wire thread-id normalization for [LiveGoatBotFullService] and [LiveGoatBotFullSupport].
 */
internal object LiveGoatBotRouting {

    fun resolveRoute(
        botId: String?,
        rosterEnvironmentId: String?,
        runtime: LiveGoatCoreClientRuntime,
    ): BotTargetRoute {
        val cleanBotId = botId?.trim()?.takeIf { it.isNotEmpty() }
        val explicit = rosterEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        val requested = explicit ?: resolveCanonicalOwnerEnvId(cleanBotId, runtime) ?: runtime.activeEnvironmentId
        if (requested != null && runtime.isDirectlyConnected(requested)) {
            val status = runtime.frames.fleetState.hostStatus(requested)
            val poolOwner = status?.poolOwner
            val poolMain = status?.poolMain
            val ownerIsLocal = poolOwner != null && runtime.frames.isLocalEnvironmentNode(requested, poolOwner.nodeId)
            val rosterOwnsBot = cleanBotId != null && poolOwner != null && (
                poolOwner.roster.containsKey(cleanBotId) ||
                    poolOwner.roster.containsValue(cleanBotId) ||
                    (cleanBotId == "goat" && (poolMain == null || poolMain.nodeId == poolOwner.nodeId)) ||
                    (poolMain != null && poolMain.botId == cleanBotId && poolMain.nodeId == poolOwner.nodeId)
                )
            if (poolOwner != null && !ownerIsLocal && (cleanBotId == null || rosterOwnsBot)) {
                val directHubEnv = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[poolOwner.nodeId]
                    ?.takeIf { it != requested && runtime.isDirectlyConnected(it) }
                if (directHubEnv != null) {
                    val hubStatus = runtime.frames.fleetState.hostStatus(directHubEnv)
                    val hubOwner = hubStatus?.poolOwner
                    val hubAgrees = hubStatus != null &&
                        hubStatus.poolMain == null &&
                        hubOwner != null &&
                        hubOwner.isReady &&
                        hubOwner.clusterId == poolOwner.clusterId &&
                        hubOwner.nodeId == poolOwner.nodeId &&
                        hubOwner.generation == poolOwner.generation &&
                        hubOwner.rosterRevision == poolOwner.rosterRevision
                    if (poolOwner.isReady && hubAgrees) {
                        return BotTargetRoute(
                            transportEnvId = directHubEnv,
                            targetNodeId = directHubEnv,
                            isRemoteHub = false,
                            expectedPoolOwner = hubOwner,
                            hostStatus = hubStatus,
                        )
                    }
                }
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolOwner.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner.takeIf { it.isReady },
                    hostStatus = status,
                )
            }
            val mainIsLocal = poolMain != null && runtime.frames.isLocalEnvironmentNode(requested, poolMain.nodeId)
            if (poolMain != null && !mainIsLocal && (cleanBotId == null || cleanBotId == "goat" || cleanBotId == poolMain.botId)) {
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolMain.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner?.takeIf { it.isReady && it.nodeId == poolMain.nodeId },
                    hostStatus = status,
                )
            }
            return BotTargetRoute(
                transportEnvId = requested,
                targetNodeId = requested,
                isRemoteHub = false,
                expectedPoolOwner = poolOwner?.takeIf { it.isReady && ownerIsLocal },
                hostStatus = status,
            )
        }
        if (requested != null) {
            val relay = runtime.frames.fleetState.findTransportForPoolHub(requested, runtime::isDirectlyConnected)
            if (relay != null) {
                val (transportEnv, status) = relay
                val poolOwner = status.poolOwner?.takeIf { it.isReady && it.nodeId == requested }
                return BotTargetRoute(
                    transportEnvId = transportEnv,
                    targetNodeId = requested,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner,
                    hostStatus = status,
                )
            }
            // The outbox drains by paired environment, which can differ from the bot's node ID.
            val paired = runtime.hostLookup(requested) ?: runtime.allHostsProvider().firstOrNull { it.nodeId == requested }
            return BotTargetRoute(
                transportEnvId = paired?.environmentId ?: requested,
                targetNodeId = requested,
                isRemoteHub = paired == null,
                expectedPoolOwner = null,
                hostStatus = runtime.frames.fleetState.hostStatus(paired?.environmentId ?: requested),
            )
        }
        val fallbackEnv = runtime.resolveAttachedSocket(null)?.environmentId
        val status = fallbackEnv?.let { runtime.frames.fleetState.hostStatus(it) }
        val fallbackLocalOwner = fallbackEnv != null && status?.poolOwner?.let {
            it.isReady && runtime.frames.isLocalEnvironmentNode(fallbackEnv, it.nodeId)
        } == true
        return BotTargetRoute(
            transportEnvId = fallbackEnv,
            targetNodeId = fallbackEnv,
            isRemoteHub = false,
            expectedPoolOwner = if (fallbackLocalOwner) status?.poolOwner else null,
            hostStatus = status,
        )
    }

    fun withConfirmedOwner(
        route: BotTargetRoute,
        botId: String?,
        lastPoolRoute: BotTargetRoute?,
        connected: Boolean,
        currentStatus: Boolean,
        runtime: LiveGoatCoreClientRuntime,
    ): BotTargetRoute {
        val paired = route.transportEnvId ?: return route
        val previous = lastPoolRoute?.takeIf { it.targetNodeId == route.targetNodeId }
        val local = route.hostStatus?.poolOwner
        fun unavailable() = route.copy(transportEnvId = null, isRemoteHub = true, expectedPoolOwner = null)
        if (route.hostStatus?.invalidPoolOwner == true) return unavailable()

        if (!route.isRemoteHub && previous == null && local == null) {
            // A manual pool moves only its main. The other bots still belong to this computer.
            val main = route.hostStatus?.poolMain ?: return route
            if (!currentStatus || runtime.frames.isLocalEnvironmentNode(paired, main.nodeId)) return unavailable()
            // A link can name the pairing's node ID and omit the bot. Never substitute the first local profile.
            if (botId.isNullOrBlank() || botId == "goat" || botId == main.botId) return unavailable()
            val machine = runtime.frames.botRoster.machines.value[paired] ?: return unavailable()
            val member = machine.profiles[botId]?.entry ?: return unavailable()
            return if (machine.socket == route.hostStatus.sourceSocketId && !member.isMain) route else unavailable()
        }
        // A cached status can identify an offline queue, but only this socket can confirm a live owner.
        if (currentStatus && (route.isRemoteHub || route.expectedPoolOwner != null)) return route
        if (connected) return unavailable()
        if (route.isRemoteHub) return route
        val source = previous?.transportEnvId ?: paired
        val status = runtime.frames.fleetState.hostStatus(source)
        val owner = status?.poolOwner
        val advertised = status?.poolMain?.nodeId
        if (owner == null || !owner.isReady || !runtime.frames.isLocalEnvironmentNode(paired, owner.nodeId) ||
            (advertised != null && advertised != owner.nodeId) || route.hostStatus?.poolMain != null ||
            (previous != null && previous.expectedPoolOwner != owner) || (local != null && local != owner)
        ) {
            return unavailable()
        }
        return route.copy(expectedPoolOwner = owner)
    }

    private fun resolveCanonicalOwnerEnvId(cleanBotId: String?, runtime: LiveGoatCoreClientRuntime): String? {
        val machines = runtime.frames.botRoster.machines.value
        val activeEnv = runtime.activeEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (activeEnv != null) {
            if (runtime.frames.botRoster.isPoolSecondary(activeEnv)) {
                val owner = runtime.frames.botRoster.poolOwnerFor(activeEnv)
                if (owner != null && owner.isReady) {
                    val directHubEnv = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[owner.nodeId]
                        ?.takeIf { it != activeEnv && (runtime.isDirectlyConnected(it) || machines[it]?.ready == true) }
                    if (directHubEnv != null) return directHubEnv
                }
                if (runtime.isDirectlyConnected(activeEnv)) return activeEnv
            } else {
                val activeMachine = machines[activeEnv]
                val activeMatches = activeMachine != null &&
                    (runtime.isDirectlyConnected(activeEnv) || activeMachine.ready) &&
                    if (cleanBotId == null) activeMachine.profiles.values.any { it.entry.isMain }
                    else activeMachine.profiles.containsKey(cleanBotId)
                if (activeMatches) return activeEnv
            }
        }
        val directMatch = machines.entries.firstOrNull { (envId, machine) ->
            !runtime.frames.botRoster.isPoolSecondary(envId) &&
                (runtime.isDirectlyConnected(envId) || machine.ready) &&
                if (cleanBotId == null) machine.profiles.values.any { it.entry.isMain }
                else machine.profiles.containsKey(cleanBotId)
        }?.key
        if (directMatch != null) return directMatch
        val wsBots = runtime.workspaceFlow.value.bots
        return wsBots.firstOrNull { bot ->
            !bot.rosterEnvironmentId.isNullOrBlank() &&
                !runtime.frames.botRoster.isPoolSecondary(bot.rosterEnvironmentId) &&
                if (cleanBotId == null) bot.isMain else bot.id == cleanBotId
        }?.rosterEnvironmentId
    }

    fun matchWorkspaceBot(
        bots: List<BotSummary>,
        botId: String?,
        effectiveEnvId: String?,
    ): BotSummary? {
        val scoped = if (effectiveEnvId != null) {
            bots.filter { it.rosterEnvironmentId == effectiveEnvId || it.rosterEnvironmentId.isNullOrBlank() }
        } else {
            bots
        }
        return if (botId.isNullOrBlank()) {
            scoped.firstOrNull { it.isMain } ?: scoped.firstOrNull()
        } else {
            scoped.firstOrNull { it.id == botId }
        }
    }

    fun stripRawThreadId(raw: String): String {
        val trimmed = raw.trim()
        val unscoped = HostScopedThreadId.parse(trimmed).threadId
        decodeRemoteMachineThreadId(unscoped)?.let { return it.threadId }
        if (unscoped.startsWith("remote:")) {
            val secondColon = unscoped.indexOf(':', startIndex = "remote:".length)
            if (secondColon > 0 && secondColon + 1 < unscoped.length) {
                return unscoped.substring(secondColon + 1)
            }
        }
        return unscoped
    }

    /**
     * Resolves a directly-connected Hub environment id for 1-hop frames (`update_scheduled_task`,
     * `run_scheduled_task`, `list_bot_proposals`, `resolve_bot_proposal`, `list_bot_artifacts`,
     * `read_bot_artifact`, `artifact_list`, `artifact_get`, `artifact_read_text`) that carry no
     * `machine` relay field (`S1-P1-17`, `S2-P1-8`).
     *
     * Never returns a local secondary transport when targeting a remote Pool Hub.
     */
    fun resolveDirectHubEnvironmentId(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
    ): String? {
        if (!route.isRemoteHub) {
            return route.transportEnvId?.takeIf { runtime.isDirectlyConnected(it) }
        }
        val target = route.targetNodeId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (runtime.isDirectlyConnected(target)) return target
        val mapped = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[target]
        if (mapped != null && runtime.isDirectlyConnected(mapped)) return mapped
        return null
    }

    fun hubDisplayName(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
    ): String {
        val ws = runtime.workspaceFlow.value
        val target = route.targetNodeId?.trim()
        return ws.hosts.firstOrNull { it.id == target }?.name
            ?: route.effectiveEnvId?.let { eff -> ws.hosts.firstOrNull { it.id == eff }?.name }
            ?: "the bot's computer"
    }

    fun JSONObject.withRoute(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        includeExpectedPoolOwner: Boolean,
    ): JSONObject {
        if (route.isRemoteHub && !route.targetNodeId.isNullOrBlank()) {
            put("machine", runtime.machineRefJson(route.targetNodeId))
        }
        if (includeExpectedPoolOwner && route.expectedPoolOwner != null) {
            put("expectedPoolOwner", route.expectedPoolOwner.toExpectedPoolOwnerJson())
        }
        return this
    }
}
