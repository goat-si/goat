package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy

/**
 * What has to follow a cache clear (crates/goat2-client-ffi/src/shell_store_methods/machine_cache.rs
 * `clear_machine_cache`): every computer sends all its cards again, because the cursor of one computer also covers the
 * computers behind it. Rust saves no cursor for a computer until [restarted] says that its new list is complete.
 */
internal class LiveGoatCoreClientCardRestart(
    private val knownEnvironments: () -> Collection<String>,
    /** Drops the cursor in memory and the saved "baseline:" row of one computer. */
    private val forgetCursor: (environmentId: String) -> Unit,
    /** Ends the open card subscription and starts one without a cursor. Does nothing for a computer that is offline. */
    private val resubscribe: (environmentId: String) -> Unit,
    private val currentSubscription: (environmentId: String) -> String?,
    private val restarted: (environmentId: String) -> Unit,
) {
    private val waiting: MutableSet<String> = ConcurrentHashMap.newKeySet()

    fun afterCacheClear() {
        val environments = knownEnvironments().filterTo(LinkedHashSet()) { it.isNotBlank() }
        waiting += environments
        for (environmentId in environments) {
            forgetCursor(environmentId)
            resubscribe(environmentId)
        }
    }

    /** False for the end of the list the old subscription was sending: its cursor would skip the cards that were cleared. */
    fun accepts(environmentId: String, rawJson: String): Boolean {
        if (environmentId !in waiting || UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson) != CAUGHT_UP) return true
        val frame = runCatching { JSONObject(rawJson) }.getOrNull() ?: return true
        // A computer behind this one finished; the list of this one goes on.
        if (!frame.isNull("machine")) return true
        val from = if (frame.isNull("subId")) "" else frame.optString("subId")
        val current = currentSubscription(environmentId)
        if (from.isNotEmpty() && current != null && from != current) return false
        // Before the frame is used: the cursor it carries is saved right away.
        if (waiting.remove(environmentId)) restarted(environmentId)
        return true
    }

    private companion object {
        const val CAUGHT_UP = "cards_caught_up"
    }
}
