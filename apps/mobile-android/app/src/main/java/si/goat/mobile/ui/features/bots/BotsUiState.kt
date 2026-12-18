package si.goat.mobile.ui.features.bots

import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreConnectionState

data class BotsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val searchQuery: String = "",
    val ownedAgentsOnly: Boolean = false,
    val allBots: List<BotSummary> = emptyList(),
    val visibleBots: List<BotSummary> = emptyList(),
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
        get() = searchQuery.isNotBlank() || ownedAgentsOnly
}

internal fun filterBots(
    bots: List<BotSummary>,
    query: String,
    ownedAgentsOnly: Boolean,
): List<BotSummary> {
    val normalized = query.trim().lowercase()
    return bots.filter { bot ->
        if (ownedAgentsOnly && !bot.isOwnedByMe) return@filter false
        if (normalized.isEmpty()) return@filter true
        bot.name.lowercase().contains(normalized) ||
            bot.environmentName.lowercase().contains(normalized) ||
            bot.statusDetail.lowercase().contains(normalized) ||
            bot.roleSummary.lowercase().contains(normalized) ||
            bot.schedules.any { it.name.lowercase().contains(normalized) }
    }
}
