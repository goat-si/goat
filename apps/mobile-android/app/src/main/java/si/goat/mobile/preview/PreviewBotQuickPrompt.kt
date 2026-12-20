package si.goat.mobile.preview

import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot

internal fun previewBotQuickPrompt(
    botId: String, prompt: String, workspace: MutableStateFlow<WorkspaceSnapshot>,
    sequence: AtomicInteger, threadStore: PreviewThreadStore,
): Pair<CoreActionResult, String?> {
    val trimmed = prompt.trim()
    if (trimmed.isEmpty()) {
        return CoreActionResult.Rejected("Enter a prompt to launch this bot.") to null
    }
    val bot = workspace.value.bots.find { it.id == botId }
        ?: return CoreActionResult.Rejected("Bot not found.") to null

    val threadId = "thread-bot-${sequence.incrementAndGet()}"
    val summary = ThreadSummary(
        id = threadId,
        title = trimmed.take(48),
        projectName = "goat",
        environmentName = bot.environmentName,
        updatedRelativeLabel = "now",
        isRunning = true,
        isOwnedByMe = true,
        botId = bot.id,
        lastMessagePreview = trimmed,
        updatedEpochMs = 1_700_001_000_000L + sequence.get(),
    )
    workspace.update { current ->
        current.copy(
            threads = listOf(summary) + current.threads,
            bots = current.bots.map {
                if (it.id == botId) {
                    it.copy(
                        status = BotRunStatus.RUNNING,
                        statusDetail = "Running quick prompt",
                        activeThreadCount = it.activeThreadCount + 1,
                    )
                } else {
                    it
                }
            },
        )
    }
    threadStore.putThread(
        threadId = threadId,
        snapshot = ThreadDetailSnapshot(
            threadId = threadId,
            title = summary.title,
            environmentName = bot.environmentName,
            modelLabel = bot.defaultModelLabel,
            isStreaming = true,
            availableModels = PreviewFixtures.defaultModels,
            suggestions = PreviewFixtures.defaultSuggestions,
            items = listOf(
                ThreadFeedItem(
                    id = "reply-${sequence.incrementAndGet()}",
                    kind = ThreadMessageKind.ASSISTANT,
                    authorLabel = bot.name,
                    body = "Started run for: $trimmed",
                    timestampLabel = "now",
                    isStreaming = true,
                ),
                ThreadFeedItem(
                    id = "prompt-${sequence.incrementAndGet()}",
                    kind = ThreadMessageKind.USER,
                    authorLabel = "You",
                    body = trimmed,
                    timestampLabel = "now",
                ),
            ),
        ),
    )
    return CoreActionResult.Accepted to threadId
}
