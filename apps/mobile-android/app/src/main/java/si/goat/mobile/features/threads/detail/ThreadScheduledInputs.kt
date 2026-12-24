package si.goat.mobile.features.threads.detail

import org.json.JSONObject

/** Inputs a schedule, a webhook, an app event or a team routine step sent (goat2-host-ports scheduled_tasks/mod.rs). */
internal object ThreadScheduledInputs {
    private val FIRING_PREFIXES = listOf("fire_", "whdel-", "appev-", "team:")

    fun isScheduled(input: JSONObject): Boolean {
        val from = input.optJSONObject("from")?.optString("kind").orEmpty()
        val requestId = if (input.isNull("clientRequestId")) "" else input.optString("clientRequestId", "")
        return from == "system" && FIRING_PREFIXES.any(requestId::startsWith)
    }
}
