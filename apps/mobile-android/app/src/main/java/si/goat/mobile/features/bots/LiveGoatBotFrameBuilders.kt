package si.goat.mobile.features.bots

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.chat.GoatBotSessionCleared
import si.goat.mobile.features.threads.ThreadFeedItem

/**
 * Closed-schema bot client-frame builders (`clear_session`, `reset_bot_memory`, `bot_chat_tab`,
 * `create_scheduled_task`, `respond_approval`) and session-cleared transcript marker helpers for
 * [LiveGoatBotFullService].
 */
internal object LiveGoatBotFrameBuilders {

    fun clearSessionParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        cid: String,
        rawTid: String,
    ): JSONObject = buildParams(
        sessionAdapter,
        JSONObject()
            .put("schemaVersion", sessionAdapter.schemaVersion())
            .put("kind", "clear_session")
            .put("reqId", cid)
            .put("clientRequestId", cid)
            .put("threadId", rawTid)
            .put("reason", GoatBotSessionCleared.BOT_RESET_REASON),
    )

    fun resetBotMemoryParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        cid: String,
        botId: String,
    ): JSONObject = buildParams(
        sessionAdapter,
        JSONObject()
            .put("schemaVersion", sessionAdapter.schemaVersion())
            .put("kind", "reset_bot_memory")
            .put("reqId", cid)
            .put("clientRequestId", cid)
            .put("botId", botId),
    )

    fun botChatTabParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        cid: String,
        botId: String,
        op: String,
        closeThreadId: String?,
        sessionThreadId: String?,
    ): JSONObject {
        val actionObj = JSONObject().put("op", op).apply {
            if (closeThreadId != null) {
                put("threadId", closeThreadId)
                sessionThreadId?.let { put("sessionThreadId", it) }
            }
        }
        return buildParams(
            sessionAdapter,
            JSONObject()
                .put("schemaVersion", sessionAdapter.schemaVersion())
                .put("kind", "bot_chat_tab")
                .put("reqId", cid)
                .put("clientRequestId", cid)
                .put("botId", botId)
                .put("action", actionObj),
        )
    }

    fun respondApprovalParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        cid: String,
        rawTid: String,
        requestId: String,
        decision: String,
        optionId: String,
    ): JSONObject = buildParams(
        sessionAdapter,
        JSONObject()
            .put("schemaVersion", sessionAdapter.schemaVersion())
            .put("kind", "respond_approval")
            .put("reqId", cid)
            .put("clientRequestId", cid)
            .put("threadId", rawTid)
            .put("requestId", requestId)
            .put("decision", decision)
            .apply { if (decision == "decided") put("optionId", optionId) },
    )

    fun createRoutineParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        cid: String,
        prompt: String,
    ): JSONObject {
        val trimmed = prompt.trim()
        return buildParams(
            sessionAdapter,
            JSONObject()
                .put("schemaVersion", sessionAdapter.schemaVersion())
                .put("kind", "create_scheduled_task")
                .put("reqId", cid)
                .put("clientRequestId", cid)
                .put("prompt", trimmed.ifEmpty { "Scheduled check-in" })
                .put("schedule", JSONObject().put("type", "fixed_time").put("timeOfDay", "09:00"))
                .apply { trimmed.take(48).takeIf { it.isNotEmpty() }?.let { put("title", it) } },
        )
    }

    fun mergeThreadPageWithSessionCleared(
        existingItems: List<ThreadFeedItem>,
        pageItems: List<ThreadFeedItem>,
        rawLines: JSONArray?,
        cachedMarkers: List<ThreadFeedItem>,
        prependOlder: Boolean,
        fallbackTsMs: Long,
        /** Rows the newest page does not have yet, oldest first ([LiveGoatBotPageMerge.newerRows]). */
        newerRows: List<ThreadFeedItem> = emptyList(),
    ): List<ThreadFeedItem> {
        val parsedCleared = GoatBotSessionCleared.parseSessionClearedLines(rawLines, fallbackTsMs)
        val combinedIncoming = buildList(pageItems.size + parsedCleared.size + cachedMarkers.size) {
            addAll(pageItems.asReversed())
            addAll(parsedCleared)
            if (!prependOlder) addAll(cachedMarkers)
        }
        return if (prependOlder) {
            LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(existingItems, combinedIncoming)
        } else if (combinedIncoming.isNotEmpty() || existingItems.isEmpty()) {
            val onPage = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(emptyList(), combinedIncoming)
            if (newerRows.isEmpty()) onPage else LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(onPage, newerRows)
        } else {
            existingItems
        }
    }

    fun appendSessionClearedMarkerToFlow(
        runtime: LiveGoatCoreClientRuntime,
        scopedKey: String,
        marker: ThreadFeedItem,
    ) {
        val flow = runtime.threadFlows.getOrPut(scopedKey) {
            kotlinx.coroutines.flow.MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey))
        }
        val current = flow.value ?: runtime.defaultThreadSnapshot(scopedKey)
        flow.value = current.copy(
            items = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(current.items, listOf(marker)),
        )
    }

    private fun buildParams(
        sessionAdapter: RustWave2BotSessionAdapter,
        req: JSONObject,
    ): JSONObject {
        val spec = sessionAdapter.buildClientFrameJson(req.toString())
        return JSONObject(JSONObject(spec.payloadJson).getString("paramsJson"))
    }
}
