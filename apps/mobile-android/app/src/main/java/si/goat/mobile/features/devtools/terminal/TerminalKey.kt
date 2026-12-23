package si.goat.mobile.features.devtools.terminal

import java.net.URLDecoder
import java.net.URLEncoder
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.LiveTerminalFrameState

/**
 * One terminal of one computer. Every host numbers its own terminals t1, t2, ..., so the number alone names a terminal on
 * each of them. [environmentId] is the computer the shell runs on, also when another computer relays it: it stays the same
 * when the phone switches between the relay and a direct connection.
 */
internal data class TerminalKey(val environmentId: String, val terminalId: String) {
    /** The session id a client takes for exactly this terminal. Only [terminalId] ever goes to a host. */
    val address: String get() = PREFIX + escape(environmentId) + SEPARATOR + escape(terminalId)

    /** Names this terminal's subscription. Two computers behind one relay share a connection, so it names both parts. */
    val scopeId: String get() = "terminal:" + address.removePrefix(PREFIX)

    companion object {
        private const val PREFIX = "goat2-term::"
        private const val SEPARATOR = "::"

        /** Null for a host's own id, which does not say which computer is meant. */
        fun parse(address: String): TerminalKey? {
            if (!address.startsWith(PREFIX)) return null
            val parts = address.removePrefix(PREFIX).split(SEPARATOR)
            if (parts.size != 2 || parts[1].isEmpty()) return null
            return TerminalKey(URLDecoder.decode(parts[0], "UTF-8"), URLDecoder.decode(parts[1], "UTF-8"))
        }

        fun rawId(sessionId: String): String = parse(sessionId)?.terminalId ?: sessionId

        private fun escape(value: String) = URLEncoder.encode(value, "UTF-8").replace(":", "%3A")
    }
}

/**
 * Which computer's terminal a frame is about. A host answers on the connection of the subscription and names only the
 * subscription, so the terminals of a relayed computer look like the relaying computer's own.
 */
internal class TerminalSubscriptionRoutes {
    private class Route(val transportEnvironmentId: String, var subId: String?)

    private val lock = Any()
    private val followed = LinkedHashMap<TerminalKey, Route>()

    /** Also ended subscriptions: their last frames can still arrive. */
    private val keyBySubscription = object : LinkedHashMap<Pair<String, String>, TerminalKey>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Pair<String, String>, TerminalKey>) = size > MAX_KNOWN
    }

    /** The id a subscription has now. A new connection sends the subscription again under a new id. */
    @Volatile
    var currentSubscriptionId: (transportEnvironmentId: String, scopeId: String) -> String? = { _, _ -> null }

    /** The id this app uses for the machine a frame names. */
    @Volatile
    var computerOfNode: (nodeId: String) -> String = { it }

    /** Call before the subscription is sent, because its first frame can be faster than the answer. */
    fun follow(key: TerminalKey, transportEnvironmentId: String) = synchronized(lock) {
        followed[key] = Route(transportEnvironmentId, subId = null)
    }

    fun bind(key: TerminalKey, subId: String) = synchronized(lock) {
        val route = followed[key] ?: return@synchronized
        route.subId = subId
        keyBySubscription[route.transportEnvironmentId to subId] = key
    }

    /** Does nothing when another screen has subscribed to the terminal since. */
    fun release(key: TerminalKey, subId: String?) = synchronized(lock) {
        val route = followed[key]?.takeIf { it.subId == subId } ?: return@synchronized
        followed.remove(key)
        // A new connection can have given the subscription a new id that no frame has used yet. Its frames may still come.
        if (subId != null) {
            currentSubscriptionId(route.transportEnvironmentId, key.scopeId)?.let { keyBySubscription[route.transportEnvironmentId to it] = key }
        }
    }

    /** Whether [subId] is the subscription this phone follows [key] with now. */
    fun follows(key: TerminalKey, transportEnvironmentId: String, subId: String): Boolean = synchronized(lock) {
        val route = followed[key]?.takeIf { it.transportEnvironmentId == transportEnvironmentId } ?: return false
        route.subId == subId || currentSubscriptionId(transportEnvironmentId, key.scopeId) == subId
    }

    fun transportOf(key: TerminalKey): String? = synchronized(lock) { followed[key]?.transportEnvironmentId }

    /** Null when the frame could belong to more than one computer. It is dropped then: a wrong screen is worse. */
    fun ownerOf(transportEnvironmentId: String, terminalId: String, frame: JSONObject): TerminalKey? = synchronized(lock) {
        val subId = frame.optString("subId").ifBlank { null }
        subId?.let { keyBySubscription[transportEnvironmentId to it] }?.takeIf { it.terminalId == terminalId }?.let { return it }
        frame.optJSONObject("machine")?.optString("nodeId")?.ifBlank { null }?.let { return TerminalKey(computerOfNode(it), terminalId) }
        val candidates = followed.filter { (key, route) -> key.terminalId == terminalId && route.transportEnvironmentId == transportEnvironmentId }.keys
        val direct = TerminalKey(transportEnvironmentId, terminalId)
        val owner = when {
            candidates.isEmpty() -> direct
            candidates.size == 1 -> candidates.first()
            subId == null -> direct.takeIf { it in candidates }
            // The first frame can be faster than the answer that names the subscription. Then it is the one still waiting.
            else -> candidates.firstOrNull { currentSubscriptionId(transportEnvironmentId, it.scopeId) == subId }
                ?: candidates.singleOrNull { followed.getValue(it).subId == null }
        }
        if (owner != null && subId != null && owner in candidates) keyBySubscription[transportEnvironmentId to subId] = owner
        owner
    }

    private companion object {
        const val MAX_KNOWN = 256
    }
}

/** The live terminals behind this client, or null for the demo and for test clients. */
internal fun GoatCoreClient.liveTerminalFrames(): LiveTerminalFrameState? = unwrapLiveCoreClient()?.runtime?.frames?.terminalState

/** What to call a terminal in a request to this client, so that the request reaches [environmentId] and no other computer. */
internal fun GoatCoreClient.terminalAddress(environmentId: String?, sessionId: String): String = when {
    environmentId.isNullOrBlank() || TerminalKey.parse(sessionId) != null -> sessionId
    this is TerminalEmulationClient || unwrapLiveCoreClient() != null -> TerminalKey(environmentId, sessionId).address
    else -> sessionId
}
