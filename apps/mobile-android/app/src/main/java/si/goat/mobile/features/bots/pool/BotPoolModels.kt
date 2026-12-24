package si.goat.mobile.features.bots.pool

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.string

/** A desktop of the Pool as the bot's views name it (packages/goat2-client/src/appState/poolBrain.ts PoolMachine). */
data class BotPoolMachine(val nodeId: String, val name: String, val online: Boolean)

/** `host_status.poolBrain.failover`: the primary computer sleeps. [answeredBy] is null when nobody can answer. */
data class BotPoolFailover(val id: String, val sleepingMachine: String, val answeredBy: String?)

/** `host_status.poolBrain` (crates/goat2-contracts/src/pool_brain.rs PoolBrainStatus). */
data class BotPoolBrain(
    val machine: String,
    /** The computer the owner named; null for Auto. */
    val primarySet: String? = null,
    /** The primary computer in effect. */
    val primary: String? = null,
    val answering: String? = null,
    val failover: BotPoolFailover? = null,
)

/** What the bot chat reads from one paired computer's host_status frame. */
data class BotHostStatus(
    val poolBrain: BotPoolBrain? = null,
    val executionMachineDefaults: Boolean = false,
    /** host_status carries poolOwner: the Hub picks who answers, and the host refuses pool_primary_set (poolBrain.ts). */
    val automaticHub: Boolean = false,
    /** The host keeps the stall ledger. Rows of a host that does not say so are not shown (BotStallDock.tsx). */
    val stallAlerts: Boolean = false,
    /** The host can stop exactly the stalled run (work_stall_stop). */
    val stallStop: Boolean = false,
    /** The host keeps limits on a bot's tools. One that does not would drop them and answer as if they were saved. */
    val botTools: Boolean = false,
    /** The host also takes a list of skills to leave out. */
    val botSkillsDenylist: Boolean = false,
    /** The host keeps a bot's prompt cache warm. One that does not would drop the setting. */
    val botCacheKeepwarm: Boolean = false,
)

internal fun parseBotHostStatus(frame: JSONObject): BotHostStatus = BotHostStatus(
    poolBrain = frame.optJSONObject("poolBrain")?.let(::parsePoolBrain),
    executionMachineDefaults = frame.optBoolean("executionMachineDefaults", false),
    automaticHub = frame.optJSONObject("poolOwner") != null,
    stallAlerts = frame.optBoolean("botStallAlerts", false),
    stallStop = frame.optBoolean("botStallStop", false),
    botTools = frame.optBoolean("botTools", false),
    botSkillsDenylist = frame.optBoolean("botSkillsDenylist", false),
    botCacheKeepwarm = frame.optBoolean("botTurnEconomy", false) && frame.optBoolean("botCacheKeepwarm", false),
)

private fun parsePoolBrain(obj: JSONObject): BotPoolBrain? {
    val failover = obj.optJSONObject("failover")?.let { notice ->
        val id = notice.string("id")
        val sleeping = notice.string("sleepingMachine")
        if (id == null || sleeping == null) null else BotPoolFailover(id, sleeping, notice.string("answeredBy"))
    }
    return BotPoolBrain(
        machine = obj.string("machine") ?: return null,
        primarySet = obj.string("primarySet"),
        primary = obj.string("primary"),
        answering = obj.string("answering"),
        failover = failover,
    )
}

/** poolBrain.ts PoolAvailabilityKind: who answers for the main bot, and whether the primary computer is awake. */
enum class BotPoolAvailabilityKind { PRIMARY, ELSEWHERE, STAND_IN, WAITING, STARTING }

data class BotPoolAvailability(val kind: BotPoolAvailabilityKind, val answering: String?, val primary: String?) {
    val primaryAsleep: Boolean
        get() = kind == BotPoolAvailabilityKind.STAND_IN || kind == BotPoolAvailabilityKind.WAITING
}

data class BotPoolChoice(val nodeId: String, val name: String, val online: Boolean, val local: Boolean)

/** Port of packages/goat2-client/src/appState/poolBrain.ts. */
object BotPoolRules {
    const val MAX_DISMISSED_FAILOVERS: Int = 16

    fun machineName(machines: List<BotPoolMachine>, nodeId: String): String =
        machines.firstOrNull { it.nodeId == nodeId }?.name?.takeIf { it.isNotBlank() } ?: nodeId

    fun availability(brain: BotPoolBrain): BotPoolAvailability {
        val failover = brain.failover
        if (failover != null) {
            val kind = if (failover.answeredBy != null) BotPoolAvailabilityKind.STAND_IN else BotPoolAvailabilityKind.WAITING
            return BotPoolAvailability(kind, failover.answeredBy, failover.sleepingMachine)
        }
        val kind = when (brain.answering) {
            null -> BotPoolAvailabilityKind.STARTING
            brain.primary -> BotPoolAvailabilityKind.PRIMARY
            else -> BotPoolAvailabilityKind.ELSEWHERE
        }
        return BotPoolAvailability(kind, brain.answering, brain.primary)
    }

    /** This computer first, then online ones by name. The current primary stays listed while it sleeps. */
    fun choices(brain: BotPoolBrain, machines: List<BotPoolMachine>): List<BotPoolChoice> {
        val byId = LinkedHashMap<String, BotPoolChoice>()
        for (machine in machines) {
            val local = machine.nodeId == brain.machine
            if (machine.online || local) {
                byId[machine.nodeId] = BotPoolChoice(machine.nodeId, machineName(machines, machine.nodeId), machine.online, local)
            }
        }
        for (nodeId in listOfNotNull(brain.machine, brain.primarySet, brain.primary)) {
            val local = nodeId == brain.machine
            byId.getOrPut(nodeId) { BotPoolChoice(nodeId, machineName(machines, nodeId), online = local, local = local) }
        }
        return byId.values.sortedWith(
            compareByDescending<BotPoolChoice> { it.local }.thenByDescending { it.online }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.name },
        )
    }

    /** `pool_primary_set` names a computer, or Auto by leaving `primary` out. */
    fun primarySetParams(machine: String?): JSONObject = JSONObject().apply { machine?.let { put("primary", it) } }

    /** The primary the host's record now names; null for Auto. */
    fun primaryFromAnswer(rawJson: String): String? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        return (root.optJSONObject("poolPrimary") ?: root.optJSONObject("value")?.optJSONObject("poolPrimary"))?.string("primarySet")
    }

    fun visibleFailover(brain: BotPoolBrain?, dismissed: List<String>): BotPoolFailover? =
        brain?.failover?.takeUnless { it.id in dismissed }

    fun parseDismissed(raw: String?): List<String> {
        val array = raw?.let { runCatching { JSONArray(it) }.getOrNull() } ?: return emptyList()
        return (0 until array.length()).mapNotNull { array.opt(it) as? String }.takeLast(MAX_DISMISSED_FAILOVERS)
    }

    fun addDismissed(ids: List<String>, id: String): List<String> =
        if (id in ids) ids else (ids + id).takeLast(MAX_DISMISSED_FAILOVERS)
}
