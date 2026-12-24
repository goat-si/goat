package si.goat.mobile.features.bots.pool

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.UUID
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope

/** A connected computer of the same Pool that can answer for the main bot while its home is away. */
internal data class BotHomeMoveTarget(val environmentId: String, val nodeId: String, val name: String)

/** In Automatic Hub mode the Pool moves the bot itself and the host refuses pool_primary_set, so nothing is offered. */
internal fun botHomeMoveTarget(
    homeId: String?,
    hosts: List<HostConnectionSummary>,
    statuses: Map<String, BotHostStatus>,
): BotHomeMoveTarget? = hosts.firstNotNullOfOrNull { host ->
    val status = statuses[host.id]?.takeUnless { it.automaticHub || !host.isOnline || host.id == homeId }
    val brain = status?.poolBrain
    val samePool = homeId != null && brain != null && homeId in setOf(brain.primary, brain.primarySet, brain.failover?.sleepingMachine)
    if (brain != null && samePool) BotHomeMoveTarget(host.id, brain.machine, host.name) else null
}

@Composable
internal fun rememberBotHomeMoveTarget(snapshot: GoatBotFullSnapshot?): BotHomeMoveTarget? {
    val client = LocalRichContentScope.current?.host as? GoatCoreClient ?: return null
    val workspace by client.workspace.collectAsStateWithLifecycle()
    val statuses by BotHostStatusStore.statuses.collectAsStateWithLifecycle()
    if (snapshot == null || snapshot.isOnline || snapshot.isMember) return null
    return botHomeMoveTarget(snapshot.environmentId, workspace.hosts, statuses)
}

/** Null when the Pool took the change, else why it did not. */
internal suspend fun LiveViewHostRpc.moveBotHome(target: BotHomeMoveTarget): String? {
    val params = BotPoolRules.primarySetParams(target.nodeId)
    val answer = performLiveViewRpc(target.environmentId, "pool_primary_set", params, "crq-${UUID.randomUUID()}")
    return (answer as? CoreValueResult.Failure)?.message
}
