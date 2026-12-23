package si.goat.mobile.features.bots

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.devtools.CoreValueResult

/** Tells the bot's computer how far a chat was read. A mark it did not take goes out again with the next load of that chat. */
internal class LiveGoatBotReadMarks(private val runtime: LiveGoatCoreClientRuntime, private val freshCid: () -> String) {
    private class Mark(val route: BotTargetRoute, val threadId: String, val seq: Long)

    private val unsent = ConcurrentHashMap<String, Mark>()

    suspend fun read(route: BotTargetRoute, threadId: String, visitedAtMillis: Long) {
        val key = HostScopedThreadId.format(route.effectiveEnvId, threadId)
        runtime.frames.markThreadVisitedLocally(key, visitedAtMillis)
        send(key, Mark(route, threadId, runtime.latestSeqForThread(key)))
    }

    suspend fun retry(route: BotTargetRoute, threadId: String) {
        val key = HostScopedThreadId.format(route.effectiveEnvId, threadId)
        unsent.remove(key)?.let { send(key, it) }
    }

    private suspend fun send(key: String, mark: Mark) {
        // The host refuses mark_read without seq (client_frame_providers_bots.rs MarkRead).
        val params = JSONObject().put("threadId", mark.threadId).put("seq", mark.seq).withRoute(mark.route, runtime, includeExpectedPoolOwner = false)
        val result = runtime.performCanonicalRpc(mark.route.transportEnvId, LiveGoatCoreClient.METHOD_MARK_READ, params, freshCid())
        if (result is CoreValueResult.Failure) unsent.merge(key, mark) { a, b -> if (a.seq > b.seq) a else b } else unsent.remove(key)
    }
}
