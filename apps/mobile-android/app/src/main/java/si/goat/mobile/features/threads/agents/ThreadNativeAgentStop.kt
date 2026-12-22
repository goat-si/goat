package si.goat.mobile.features.threads.agents

import android.content.res.Resources
import androidx.annotation.StringRes
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlWireCodec
import si.goat.mobile.features.threads.detail.callThreadHost

/** The `stop_agents` target of an agent the provider runs itself. It needs the driver and the run it belongs to. */
internal fun nativeStopTarget(entry: SubagentEntry): StopAgentTargetSpec.Native? {
    if (!entry.isProviderNative || !entry.childThreadId.isNullOrBlank() || !entry.status.isActive) return null
    val driver = entry.providerName?.trim()?.ifEmpty { null } ?: return null
    val runId = entry.runId?.trim()?.ifEmpty { null } ?: return null
    return StopAgentTargetSpec.Native(driver, entry.id, runId)
}

/** Why an agent keeps running: the host's own words, or a reason of ours to look up. */
internal data class NativeStopProblem(val message: String? = null, @param:StringRes val reason: Int? = null) {
    fun text(resources: Resources): String = message ?: resources.getString(reason ?: R.string.b22t_agent_stop_failed)
}

/** Asks the host to stop one provider agent of [parentThreadKey]. Returns why it keeps running, or null. */
internal suspend fun stopNativeAgent(coreClient: GoatCoreClient, parentThreadKey: String, target: StopAgentTargetSpec.Native): NativeStopProblem? {
    val params = ThreadControlWireCodec.stopAgentsParams("_", listOf(target)) ?: return NativeStopProblem(reason = R.string.b22t_agent_stop_failed)
    return when (val result = callThreadHost(coreClient, parentThreadKey, "stop_agents", params)) {
        is CoreValueResult.Failure -> NativeStopProblem(message = result.message)
        is CoreValueResult.Success -> nativeStopProblem(result.value)
    }
}

/** The host accepts the request even when nothing stops, so the reason is in each target's `status`. */
internal fun nativeStopProblem(root: JSONObject): NativeStopProblem? {
    val results: JSONArray = root.optJSONArray("stopAgents") ?: return null
    return when (results.optJSONObject(0)?.optString("status")) {
        "stopped", "stopping", "not_running", null -> null
        "unsupported" -> NativeStopProblem(reason = R.string.b22t_agent_stop_unsupported)
        else -> NativeStopProblem(reason = R.string.b22t_agent_stop_failed)
    }
}
