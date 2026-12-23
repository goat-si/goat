package si.goat.mobile.features.bots

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker

/** Tells the bot's computer how far a chat was read. A mark it did not take goes out again with the next load of that chat. */
internal class LiveGoatBotReadMarks(private val runtime: LiveGoatCoreClientRuntime, private val freshCid: () -> String) {
    private class Mark(val route: BotTargetRoute, val threadId: String, val seq: Long)

    private val unsent = ConcurrentHashMap<String, Mark>()

    private val early = ConcurrentHashMap.newKeySet<String>()

    /** Without [showsNewest] only a saved page showed, so the mark waits: other devices would lose messages nobody saw. */
    suspend fun read(route: BotTargetRoute, threadId: String, visitedAtMillis: Long, showsNewest: Boolean) {
        val key = HostScopedThreadId.format(route.effectiveEnvId, threadId)
        if (!showsNewest) {
            early.add(key)
            return
        }
        runtime.frames.markThreadVisitedLocally(key, visitedAtMillis)
        send(key, Mark(route, threadId, runtime.latestSeqForThread(key)))
    }

    /** After a load that brought the newest messages. A waiting mark counts only while the chat is still on the screen. */
    suspend fun retry(route: BotTargetRoute, threadId: String) {
        val key = HostScopedThreadId.format(route.effectiveEnvId, threadId)
        if (early.remove(key) && GoatBotOnScreenTracker.isOnScreen(route.effectiveEnvId.orEmpty(), threadId)) return read(route, threadId, runtime.clockMs(), showsNewest = true)
        unsent.remove(key)?.let { send(key, it) }
    }

    private suspend fun send(key: String, mark: Mark) {
        // The host refuses mark_read without seq (client_frame_providers_bots.rs MarkRead).
        val params = JSONObject().put("threadId", mark.threadId).put("seq", mark.seq).withRoute(mark.route, runtime, includeExpectedPoolOwner = false)
        val result = runtime.performCanonicalRpc(mark.route.transportEnvId, LiveGoatCoreClient.METHOD_MARK_READ, params, freshCid())
        if (result is CoreValueResult.Failure) unsent.merge(key, mark) { a, b -> if (a.seq > b.seq) a else b } else unsent.remove(key)
    }
}
