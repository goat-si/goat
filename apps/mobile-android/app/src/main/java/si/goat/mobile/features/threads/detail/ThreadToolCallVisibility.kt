package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * The "Tool calls" setting applied to a feed (RN `threadActivity.toolCallVisibility.ts`). A failed call, an approval, a
 * question and an app or page a call made stay in every mode. Zen also folds the replies that only narrate the work.
 */
internal object ThreadToolCallVisibility {
    private val HIDEABLE = setOf(
        ThreadFeedItemKind.COMMAND_EXECUTION, ThreadFeedItemKind.FILE_CHANGE, ThreadFeedItemKind.FILE_SEARCH,
        ThreadFeedItemKind.WEB_SEARCH, ThreadFeedItemKind.DYNAMIC_TOOL,
    )
    private val ZEN_KINDS = setOf(
        ThreadFeedItemKind.COMPACTION, ThreadFeedItemKind.HANDOFF, ThreadFeedItemKind.NOTIFICATION,
        ThreadFeedItemKind.APPROVAL_REQUEST, ThreadFeedItemKind.USER_INPUT_REQUEST, ThreadFeedItemKind.ERROR,
        ThreadFeedItemKind.THREAD_CREATED,
    )

    fun apply(source: ThreadFeedSource, visibility: SettingsToolCallVisibility): ThreadFeedSource {
        if (visibility == SettingsToolCallVisibility.SHOW_ALL) return source
        val answers = if (visibility == SettingsToolCallVisibility.ZEN) zenAnswers(source) else null
        val entries = source.entries.filter { entry ->
            when (entry) {
                is ThreadFeedSourceEntry.Activity -> shows(entry.activity, visibility)
                is ThreadFeedSourceEntry.Message -> answers == null ||
                    entry.message.item.kind != ThreadMessageKind.ASSISTANT || entry.message.item.id in answers
            }
        }
        return if (entries.size == source.entries.size) source else source.copy(entries = entries)
    }

    fun shows(activity: ThreadFeedActivity, visibility: SettingsToolCallVisibility): Boolean {
        val keptAlways = activity.isProminent || activity.questionAnswer != null || activity.inlineAppItemId != null ||
            activity.outcome == ThreadFeedActivityOutcome.FAILURE || ThreadHtmlRenderDetector.detect(activity) != null
        if (keptAlways) return true
        return when (visibility) {
            SettingsToolCallVisibility.SHOW_ALL -> true
            SettingsToolCallVisibility.HIDE_SUCCESSFUL ->
                activity.kind !in HIDEABLE || activity.lifecycle != ThreadFeedLifecycle.COMPLETED
            SettingsToolCallVisibility.HIDE_ALL -> activity.kind !in HIDEABLE
            SettingsToolCallVisibility.ZEN -> activity.kind in ZEN_KINDS
        }
    }

    /** The replies zen shows: the last one of each response, the first answer to a steer, and every final answer. */
    private fun zenAnswers(source: ThreadFeedSource): Set<String> {
        val messages = source.entries.mapNotNull { (it as? ThreadFeedSourceEntry.Message)?.message }
        val activeRunId = source.latestRun?.takeIf { it.isUnsettled }?.runId
        val lastByResponse = LinkedHashMap<String, ThreadFeedMessage>()
        val kept = HashSet<String>()
        var prompts = 0
        var awaitingReply = false
        for (message in messages) when (message.item.kind) {
            ThreadMessageKind.USER -> {
                prompts += 1
                awaitingReply = message.intent.isSteer
            }
            ThreadMessageKind.ASSISTANT -> {
                lastByResponse[message.runId ?: "runless:$prompts"] = message
                val settled = message.lifecycle == ThreadFeedLifecycle.COMPLETED && !message.item.isStreaming
                val isAnswer = message.phase == ThreadFeedAnswerPhase.FINAL_ANSWER ||
                    (message.phase == null && settled && isSubstantiveReply(message.item.body))
                if (isAnswer || awaitingReply) kept.add(message.item.id)
                awaitingReply = false
            }
            else -> Unit
        }
        lastByResponse.forEach { (response, message) -> if (response != activeRunId) kept.add(message.item.id) }
        return kept
    }
}
