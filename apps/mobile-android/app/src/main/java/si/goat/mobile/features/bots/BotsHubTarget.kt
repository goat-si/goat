package si.goat.mobile.features.bots

/**
 * Pure Fleet Hub targeting for Bot creation and active-computer routing, matching RN
 * `apps/mobile/src/state/execution-machine/mobileExecutionMachine.ts:72-125`,
 * `apps/mobile/src/features/goat-bot/useBotCreationMachine.tsx:26-129`, and
 * `apps/mobile/src/features/goat-bot/mobilePoolOwner.ts:173-176` (#6860 / #6827).
 */
data class BotExecutionMachineCandidate(
    val environmentId: String,
    val nodeId: String,
    val name: String,
    val available: Boolean,
    val isDirectPaired: Boolean,
    val nodeIds: Set<String> = setOf(nodeId),
) {
    fun matchesNode(targetNodeId: String): Boolean =
        targetNodeId == environmentId || targetNodeId == nodeId || targetNodeId in nodeIds
}

/** Pool ownership reading for a single environment (`mobilePoolOwner.ts:42-48`). */
sealed interface BotPoolOwnerReading {
    data object Standalone : BotPoolOwnerReading
    data object Waiting : BotPoolOwnerReading
    data class Ready(val ownerNodeId: String) : BotPoolOwnerReading
}

/** Resolved Auto-Hub bot creation target (`mobileExecutionMachine.ts:72-77`). */
sealed interface PoolBotCreationTarget {
    data object Standalone : PoolBotCreationTarget
    data object Waiting : PoolBotCreationTarget
    data class Direct(val environmentId: String) : PoolBotCreationTarget
    data class Offline(val name: String) : PoolBotCreationTarget
    data class Unpaired(val name: String) : PoolBotCreationTarget
}

/**
 * Combined hub-target resolution returned by [GoatBotRosterClient.resolveBotCreationTarget]
 * for New Bot creation UI and RPC dispatch.
 */
data class BotCreationHubResolution(
    val target: PoolBotCreationTarget,
    val resolvedEnvironmentId: String?,
    val selectableDirectEnvironmentIds: Set<String>?,
    val blockedMessage: String?,
) {
    companion object {
        fun standalone(environmentId: String?): BotCreationHubResolution = BotCreationHubResolution(
            target = PoolBotCreationTarget.Standalone,
            resolvedEnvironmentId = environmentId,
            selectableDirectEnvironmentIds = null,
            blockedMessage = null,
        )
    }
}

object BotsHubTargetResolver {

    const val WAITING_MESSAGE = "Finding your default machine…"

    fun offlineMessage(machineName: String): String = "$machineName is offline."

    fun unpairedMessage(machineName: String): String =
        "Bots on $machineName are created from a computer, or pair this phone with it."

    fun blockedMessage(target: PoolBotCreationTarget): String? = when (target) {
        PoolBotCreationTarget.Standalone,
        is PoolBotCreationTarget.Direct,
        -> null
        PoolBotCreationTarget.Waiting -> WAITING_MESSAGE
        is PoolBotCreationTarget.Offline -> offlineMessage(target.name)
        is PoolBotCreationTarget.Unpaired -> unpairedMessage(target.name)
    }

    /**
     * In an Auto-Hub fleet, bot creation MUST target the directly paired Hub owner (#6827 / #6860).
     * An explicit standalone primary is never hijacked by an unrelated pooled environment.
     */
    fun resolvePoolBotCreationTarget(
        primaryEnvironmentId: String?,
        machines: List<BotExecutionMachineCandidate>,
        readings: Map<String, BotPoolOwnerReading>,
    ): PoolBotCreationTarget {
        val primaryEntryPresent = primaryEnvironmentId != null && readings.containsKey(primaryEnvironmentId)
        val pooled: BotPoolOwnerReading = if (primaryEntryPresent) {
            readings[primaryEnvironmentId] ?: BotPoolOwnerReading.Standalone
        } else {
            readings.values.firstOrNull { it !is BotPoolOwnerReading.Standalone }
                ?: BotPoolOwnerReading.Standalone
        }
        return when (pooled) {
            BotPoolOwnerReading.Standalone -> PoolBotCreationTarget.Standalone
            BotPoolOwnerReading.Waiting -> PoolBotCreationTarget.Waiting
            is BotPoolOwnerReading.Ready -> {
                val hubNodeId = pooled.ownerNodeId
                val directHub = machines.firstOrNull { candidate ->
                    candidate.isDirectPaired && candidate.matchesNode(hubNodeId)
                }
                if (directHub != null) {
                    if (!directHub.available) {
                        return PoolBotCreationTarget.Offline(directHub.name)
                    }
                    when (val hubReading = readings[directHub.environmentId]) {
                        BotPoolOwnerReading.Waiting -> PoolBotCreationTarget.Waiting
                        is BotPoolOwnerReading.Ready -> if (hubReading.ownerNodeId != hubNodeId) {
                            PoolBotCreationTarget.Waiting
                        } else {
                            PoolBotCreationTarget.Direct(directHub.environmentId)
                        }
                        BotPoolOwnerReading.Standalone,
                        null,
                        -> PoolBotCreationTarget.Direct(directHub.environmentId)
                    }
                } else {
                    val listedHub = machines.firstOrNull { candidate ->
                        candidate.matchesNode(hubNodeId)
                    }
                    PoolBotCreationTarget.Unpaired(listedHub?.name ?: hubNodeId)
                }
            }
        }
    }

    /**
     * Bot commands without a `machine` field (such as `create_bot`) can only run on a direct
     * connection to a standalone host or the Pool Hub owner itself (`mobilePoolOwner.ts:173-176`).
     */
    fun localBotCommandsAllowed(
        environmentId: String,
        localNodeIds: Set<String>,
        reading: BotPoolOwnerReading?,
    ): Boolean = when (reading) {
        null,
        BotPoolOwnerReading.Standalone,
        -> true
        BotPoolOwnerReading.Waiting -> false
        is BotPoolOwnerReading.Ready -> reading.ownerNodeId == environmentId || reading.ownerNodeId in localNodeIds
    }

    /**
     * Filters machines eligible for the `"Runs on"` direct picker (`useBotCreationMachine.tsx:35-40`).
     */
    fun filterDirectBotCreationMachines(
        machines: List<BotExecutionMachineCandidate>,
        localNodeIdsByEnv: Map<String, Set<String>>,
        readings: Map<String, BotPoolOwnerReading>,
    ): List<BotExecutionMachineCandidate> = machines.filter { candidate ->
        candidate.available &&
            candidate.isDirectPaired &&
            localBotCommandsAllowed(
                environmentId = candidate.environmentId,
                localNodeIds = localNodeIdsByEnv[candidate.environmentId].orEmpty() + candidate.nodeIds + candidate.nodeId,
                reading = readings[candidate.environmentId],
            )
    }

    /**
     * Builds the full [BotCreationHubResolution] for [preferredEnvironmentId].
     */
    fun resolveHubCreation(
        preferredEnvironmentId: String?,
        machines: List<BotExecutionMachineCandidate>,
        localNodeIdsByEnv: Map<String, Set<String>>,
        readings: Map<String, BotPoolOwnerReading>,
    ): BotCreationHubResolution {
        val target = resolvePoolBotCreationTarget(preferredEnvironmentId, machines, readings)
        val selectable = filterDirectBotCreationMachines(machines, localNodeIdsByEnv, readings)
            .mapTo(LinkedHashSet()) { it.environmentId }
        val resolvedEnvId = when (target) {
            PoolBotCreationTarget.Standalone -> preferredEnvironmentId?.takeIf { envId ->
                val directMatch = machines.firstOrNull { it.environmentId == envId && it.isDirectPaired }
                directMatch != null || envId in selectable
            }
            is PoolBotCreationTarget.Direct -> target.environmentId
            PoolBotCreationTarget.Waiting,
            is PoolBotCreationTarget.Offline,
            is PoolBotCreationTarget.Unpaired,
            -> null
        }
        return BotCreationHubResolution(
            target = target,
            resolvedEnvironmentId = resolvedEnvId,
            selectableDirectEnvironmentIds = selectable,
            blockedMessage = blockedMessage(target),
        )
    }
}
