package si.goat.mobile.navigation

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import java.net.URLDecoder
import java.net.URLEncoder

/**
 * The id this phone knows a machine by. A push names its machine by the Pen identity that signed it, and a host by its
 * own id; the phone's routes use the id from pairing. Null while no known machine has this id.
 */
internal fun GoatCoreClient.pairedMachineId(id: String): String? {
    val frames = unwrapLiveCoreClient()?.runtime?.frames ?: return id
    return frames.localNodeIdToEnvironmentIdSnapshot()[id] ?: frames.fleetState.relayHubForMachine(id)?.nodeId
}

/** The path parts of a link that are followed by a machine. */
private val MACHINE_PATHS = setOf("threads", "artifacts", "pull-requests")

private val MACHINE_KEYS = setOf(
    "environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id", "rosterEnvironmentId", "originEnvironmentId", "machine",
)

private val THREAD_KEYS = setOf("threadId", "thread_id", "taskId", "task_id")

/** Push data with its machine named as this phone knows it. Data that already does is returned untouched. */
internal fun Map<String, String>.withPairedMachine(client: GoatCoreClient?): Map<String, String> {
    if (client == null) return this
    val flat = GoatDeepLink.flattenNotificationPayload(this)
    val known = flat.mapValues { (key, value) ->
        when {
            key in MACHINE_KEYS -> client.pairedMachineId(value) ?: value
            key in THREAD_KEYS && "::" in value ->
                value.substringBefore("::").let { client.pairedMachineId(it) ?: it } + "::" + value.substringAfter("::")
            else -> value
        }
    }
    // The nested containers still hold the old id, and all they hold is in [known].
    return if (known == flat) this else known - setOf("data", "goat")
}

/** [url] with every machine it names, in its path or its query, passed through [machineOf]; null leaves one as it is. */
internal fun urlWithMachines(url: String, machineOf: (String) -> String?): String {
    fun renamed(encoded: String): String {
        val id = runCatching { URLDecoder.decode(encoded, "UTF-8") }.getOrNull() ?: return encoded
        val known = machineOf(id) ?: return encoded
        return if (known == id) encoded else URLEncoder.encode(known, "UTF-8").replace("+", "%20")
    }
    val fragment = url.indexOf('#').let { if (it < 0) "" else url.substring(it) }
    val address = url.removeSuffix(fragment)
    val query = address.substringAfter('?', "")
    val parts = address.substringBefore('?').split('/')
    val path = parts.mapIndexed { index, part -> if (part.isNotEmpty() && parts.getOrNull(index - 1) in MACHINE_PATHS) renamed(part) else part }.joinToString("/")
    if (query.isEmpty()) return path + fragment
    return path + "?" + query.split('&').joinToString("&") { pair ->
        val key = pair.substringBefore('=')
        if (key in MACHINE_KEYS && '=' in pair) key + "=" + renamed(pair.substringAfter('=')) else pair
    } + fragment
}

/** The route a link opens, when it opens a single one. */
internal fun GoatDeepLink.singleRoute(): GoatRoute? = when (this) {
    is GoatDeepLink.Detail -> route
    is GoatDeepLink.Route -> decisionTarget?.let(::DecisionTargetRoute) ?: route
    else -> null
}
