package si.goat.mobile.ui.features.bots

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient

class BotsViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val onOpenThread: (String) -> Unit,
) {
    private data class LocalBotsState(
        val searchQuery: String = "",
        val selectedMachine: String? = null,
        val ownedAgentsOnly: Boolean = false,
        val pinnedBotIds: Set<String> = emptySet(),
        val quickPromptBotId: String? = null,
        val quickPromptText: String = "",
        val isLaunchingPrompt: Boolean = false,
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(LocalBotsState())

    val uiState: StateFlow<BotsUiState> = combine(
        coreClient.workspace,
        local,
    ) { workspace, localState ->
        val machineNames = (workspace.bots.map { it.environmentName } + workspace.hosts.map { it.name })
            .filter { it.isNotBlank() }
            .distinct()
        val effectiveMachine = localState.selectedMachine?.takeIf { it in machineNames }
        val filtered = filterBots(
            bots = workspace.bots,
            query = localState.searchQuery,
            ownedAgentsOnly = localState.ownedAgentsOnly,
            selectedMachine = effectiveMachine,
        )
        BotsUiState(
            connectionState = workspace.connectionState,
            isLoading = workspace.isLoading,
            searchQuery = localState.searchQuery,
            selectedMachine = effectiveMachine,
            ownedAgentsOnly = localState.ownedAgentsOnly,
            hosts = workspace.hosts,
            allBots = workspace.bots,
            visibleBots = filtered,
            pinnedBotIds = localState.pinnedBotIds,
            quickPromptBot = workspace.bots.find { it.id == localState.quickPromptBotId },
            quickPromptText = localState.quickPromptText,
            isLaunchingPrompt = localState.isLaunchingPrompt,
            feedbackMessage = localState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = BotsUiState(
            connectionState = coreClient.workspace.value.connectionState,
            isLoading = coreClient.workspace.value.isLoading,
            hosts = coreClient.workspace.value.hosts,
            allBots = coreClient.workspace.value.bots,
            visibleBots = coreClient.workspace.value.bots,
        ),
    )

    fun updateSearchQuery(query: String) {
        local.update { it.copy(searchQuery = query) }
    }

    fun selectMachine(machineName: String?) {
        local.update { it.copy(selectedMachine = machineName) }
    }

    fun toggleOwnedAgentsOnly() {
        local.update { it.copy(ownedAgentsOnly = !it.ownedAgentsOnly) }
    }

    fun togglePinBot(botId: String) {
        local.update { current ->
            val next = if (botId in current.pinnedBotIds) {
                current.pinnedBotIds - botId
            } else if (current.pinnedBotIds.size < MAX_PINNED_BOTS - 1) {
                current.pinnedBotIds + botId
            } else {
                current.pinnedBotIds
            }
            current.copy(pinnedBotIds = next)
        }
    }

    fun clearFilters() {
        local.update { it.copy(searchQuery = "", selectedMachine = null, ownedAgentsOnly = false) }
    }

    fun openQuickPrompt(bot: BotSummary) {
        local.update {
            it.copy(
                quickPromptBotId = bot.id,
                quickPromptText = "",
                feedbackMessage = null,
            )
        }
    }

    fun dismissQuickPrompt() {
        local.update {
            it.copy(
                quickPromptBotId = null,
                quickPromptText = "",
                isLaunchingPrompt = false,
            )
        }
    }

    fun updateQuickPromptText(text: String) {
        local.update { it.copy(quickPromptText = text, feedbackMessage = null) }
    }

    fun submitQuickPrompt() {
        val botId = local.value.quickPromptBotId ?: return
        val prompt = local.value.quickPromptText.trim()
        if (prompt.isEmpty()) {
            local.update { it.copy(feedbackMessage = "Enter a prompt to launch this bot.") }
            return
        }
        scope.launch {
            local.update { it.copy(isLaunchingPrompt = true, feedbackMessage = null) }
            val (result, threadId) = coreClient.launchBotQuickPrompt(botId, prompt)
            when (result) {
                CoreActionResult.Accepted -> {
                    local.update {
                        it.copy(
                            quickPromptBotId = null,
                            quickPromptText = "",
                            isLaunchingPrompt = false,
                            feedbackMessage = null,
                        )
                    }
                    if (threadId != null) {
                        onOpenThread(threadId)
                    }
                }
                is CoreActionResult.QueuedOffline -> local.update {
                    it.copy(
                        quickPromptBotId = null,
                        quickPromptText = "",
                        isLaunchingPrompt = false,
                        feedbackMessage = result.message,
                    )
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(isLaunchingPrompt = false, feedbackMessage = result.reason)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(isLaunchingPrompt = false, feedbackMessage = result.message)
                }
            }
        }
    }

    fun refresh() {
        scope.launch {
            try {
                when (val result = coreClient.refreshWorkspace()) {
                    CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                    is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                    is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                    is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
                }
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                val detail = t.message?.trim()?.takeIf { it.isNotEmpty() } ?: "Unable to refresh bots."
                local.update { it.copy(feedbackMessage = detail) }
            }
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }
}
