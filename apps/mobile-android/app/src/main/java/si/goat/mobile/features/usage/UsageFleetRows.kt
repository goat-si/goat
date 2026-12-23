package si.goat.mobile.features.usage

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot

/** Who works in a thread: the bot it belongs to, else the agent that runs it. Null when the computer names neither. */
internal fun fleetAgentName(thread: ThreadSummary, workspace: WorkspaceSnapshot): String? {
    val bot = thread.botId?.let { id -> workspace.bots.firstOrNull { it.id == id }?.name }
    if (!bot.isNullOrBlank()) return bot
    val provider = thread.providerId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    // An added account's provider instance is named after its provider, such as "codex_work".
    return (UsageProviderKind.fromId(provider) ?: UsageProviderKind.fromId(provider.substringBefore('_')))?.label ?: provider
}

/** The least that is left of each provider's limits on a machine, in the app's provider order. */
internal fun UsageSnapshotData.remainingLimitsOn(machine: UsageFleetMachine): List<Pair<UsageProviderKind, Int>> {
    val ids = setOfNotNull(machine.id, machine.environmentId)
    val groups = environments.firstOrNull { it.environmentId in ids || it.localNodeId in ids }?.limitGroups
        ?: peers.firstOrNull { it.nodeId in ids && it.online && !it.stale }?.limitGroups
        ?: return emptyList()
    return groups.groupBy { it.provider }.mapNotNull { (provider, ofProvider) ->
        // The best account counts: work moves to an account that still has room.
        val accounts = ofProvider.flatMap { it.accounts }.mapNotNull { account -> account.windows.minOfOrNull { it.remainingPercent } }
        val left = accounts.maxOrNull() ?: ofProvider.flatMap { it.groupWindows }.minOfOrNull { it.remainingPercent }
        left?.let { provider to it }
    }.sortedBy { UsageProviderKind.displayOrder.indexOf(it.first) }
}

@Composable
internal fun fleetLimitLine(limits: List<Pair<UsageProviderKind, Int>>): String? {
    if (limits.isEmpty()) return null
    val parts = limits.map { (provider, left) -> stringResource(R.string.b22_fleet_limit_left, provider.label, left.toString()) }
    return parts.joinToString(" · ")
}

/** A computer that does not answer keeps cached cards. What they say may be over, so none of it counts as running. */
internal fun UsageFleetMachine.withoutStaleWork(): UsageFleetMachine =
    if (answering) this else copy(threads = emptyList(), notLoadedCount = 0)
