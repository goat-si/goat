package si.goat.mobile.features.bots

import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFailure
import si.goat.mobile.features.bots.chat.GoatBotFailureKind
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ToolCallPayload

/** A failed run or step as one sentence. What the agent process or the tool printed stays behind Details. */
internal object LiveGoatBotFailures {
    fun entry(item: ThreadFeedItem, tool: ToolCallPayload, atMillis: Long): GoatBotEntry.Bot {
        val kind = when {
            tool.isUsageLimit -> GoatBotFailureKind.USAGE_LIMIT
            tool.itemType == "error" -> GoatBotFailureKind.RUN
            else -> GoatBotFailureKind.STEP
        }
        val sentence = when (kind) {
            GoatBotFailureKind.USAGE_LIMIT -> "The usage limit is reached."
            GoatBotFailureKind.RUN -> "The run ended with an error."
            GoatBotFailureKind.STEP -> "A step failed."
        }
        val said = listOf(tool.summary, tool.outputPreview, tool.errorLog.orEmpty()).map(String::trim).filter { it.isNotEmpty() && it !in OWN_WORDS }
        val raw = said.filterIndexed { index, text -> said.withIndex().none { (other, longer) -> other != index && text in longer && (text != longer || other < index) } }
        return GoatBotEntry.Bot(item.id, sentence, atMillis, tone = GoatBotBotTone.FAILURE, failure = GoatBotFailure(kind, raw.joinToString("\n\n").ifEmpty { null }))
    }

    /** What this app itself puts where the computer gave no reason (core/rpc/RunEndRows.kt, LiveGoatCoreClientItemParser.kt). */
    private val OWN_WORDS = setOf("The run failed.", "Error", "Usage limit reached.")
}
