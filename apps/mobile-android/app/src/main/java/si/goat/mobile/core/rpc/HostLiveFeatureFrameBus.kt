package si.goat.mobile.core.rpc

import java.util.concurrent.CopyOnWriteArraySet
import org.json.JSONObject

/**
 * Lock-free live HostFrame forwarding bus connecting [LiveGoatCoreClientFrames] to mounted feature
 * controllers (`ThreadGroupsAndAttentionController`, `HostStorageCleanupController`) with explicit
 * subscribe/unsubscribe lifecycles and zero reflection.
 */
internal object HostLiveFeatureFrameBus {
    private val listeners = CopyOnWriteArraySet<(String, JSONObject) -> Unit>()

    fun register(listener: (environmentId: String, frame: JSONObject) -> Unit): () -> Unit {
        listeners.add(listener)
        return { listeners.remove(listener) }
    }

    fun dispatch(environmentId: String, frame: JSONObject) {
        for (listener in listeners) {
            runCatching { listener(environmentId, frame) }
        }
    }

    internal fun clearForTesting() {
        listeners.clear()
    }
}
