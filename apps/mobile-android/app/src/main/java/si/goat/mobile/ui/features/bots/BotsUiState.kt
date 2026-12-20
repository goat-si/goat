package si.goat.mobile.ui.features.bots

import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.HostConnectionSummary

internal const val MAX_PINNED_BOTS = 6

data class BotsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val searchQuery: String = "",
    val selectedMachine: String? = null,
    val ownedAgentsOnly: Boolean = false,
    val hosts: List<HostConnectionSummary> = emptyList(),
    val allBots: List<BotSummary> = emptyList(),
    val visibleBots: List<BotSummary> = emptyList(),
    val pinnedBotIds: Set<String> = emptySet(),
    val quickPromptBot: BotSummary? = null,
    val quickPromptText: String = "",
    val isLaunchingPrompt: Boolean = false,
    val feedbackMessage: String? = null,
) {
    val activeRunningCount: Int
        get() = allBots.count { it.status == BotRunStatus.RUNNING }

    val attentionCount: Int
        get() = allBots.count { it.status == BotRunStatus.NEEDS_ATTENTION }

    val totalScheduleCount: Int
        get() = allBots.sumOf { it.schedules.size }

    val hasActiveFilters: Boolean
        get() = searchQuery.isNotBlank() || ownedAgentsOnly || selectedMachine != null
}

internal fun filterBots(
    bots: List<BotSummary>,
    query: String,
    ownedAgentsOnly: Boolean,
    selectedMachine: String? = null,
): List<BotSummary> {
    val normalized = query.trim().lowercase()
    return bots.filter { bot ->
        if (selectedMachine != null && bot.environmentName != selectedMachine) return@filter false
        if (ownedAgentsOnly && !bot.isOwnedByMe) return@filter false
        if (normalized.isEmpty()) return@filter true
        bot.name.lowercase().contains(normalized) ||
            bot.environmentName.lowercase().contains(normalized) ||
            bot.statusDetail.lowercase().contains(normalized) ||
            bot.roleSummary.lowercase().contains(normalized) ||
            bot.schedules.any { it.name.lowercase().contains(normalized) }
    }
}

/**
 * Splits visible bots into the top pinned face hero grid (main bot always first, max 6) and
 * the unpinned roster rows below, mirroring RN `BotsTabScreen.tsx` `rosterSections`.
 */
internal fun partitionBotRoster(
    bots: List<BotSummary>,
    customPinnedIds: Set<String>,
): Pair<List<BotSummary>, List<BotSummary>> {
    if (bots.size <= 1) return bots to emptyList()
    val main = bots.first()
    val extras = bots.drop(1)
    val pinnedExtras = extras
        .filter { it.id in customPinnedIds }
        .take(MAX_PINNED_BOTS - 1)
    val pinnedIds = buildSet {
        add(main.id)
        pinnedExtras.forEach { add(it.id) }
    }
    val pinned = listOf(main) + pinnedExtras
    val unpinned = extras.filterNot { it.id in pinnedIds }
        .sortedByDescending { it.status == BotRunStatus.NEEDS_ATTENTION }
    return pinned to unpinned
}
