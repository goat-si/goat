package si.goat.mobile.features.settings.machines.cloudagents

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCloudAgentsUniFfi

/**
 * The cloud agents rules of the shared core (crates/goat2-client-core/src/domains/cloud_agents). Badges, the steps a session offers, the
 * requests and what a refusal means all come from there.
 */
internal class CloudAgentsRules(
    val isAvailable: (hostStatusJson: String) -> Boolean,
    private val project: (answerJson: String, overviewJson: String) -> String,
    private val request: (stepJson: String) -> String,
    /** What a failed step means: refused, repeatable, unknown or lost. The last value is the outcome of an earlier try with the same request id. */
    val stepOutcome: (action: String, code: String?, held: String?) -> String,
    /** Whether a good refresh settles a step, by the time from its last send to the start of the refresh. */
    val refreshSettles: (outcome: String, waitedMs: Long) -> Boolean,
    /** The cents of a typed limit. Null when it is not an amount above the current one. */
    val limitCents: (typed: String, currentCents: Int?) -> Int?,
) {
    /** Null when the core refused the answer. */
    fun projection(answerJson: String, overviewJson: String): CloudAgentsProjection? =
        data(project(answerJson, overviewJson))?.let(CloudAgentsProjection::of)

    /** The request of a cloud_agent command. Null when the core refused the step. */
    fun requestFor(step: CloudAgentStep): JSONObject? = data(request(step.json.toString()))

    private fun data(envelope: String): JSONObject? =
        runCatching { JSONObject(envelope) }.getOrNull()?.takeIf { it.opt("ok") == true }?.optJSONObject("data")

    companion object {
        val core = CloudAgentsRules(
            isAvailable = DirectCloudAgentsUniFfi::isAvailable,
            project = DirectCloudAgentsUniFfi::project,
            request = DirectCloudAgentsUniFfi::request,
            stepOutcome = DirectCloudAgentsUniFfi::stepOutcome,
            refreshSettles = DirectCloudAgentsUniFfi::refreshSettles,
            limitCents = DirectCloudAgentsUniFfi::limitCents,
        )
    }
}

/** One thing the page does, in the words of the core. */
internal sealed interface CloudAgentStep {
    val json: JSONObject

    data object Overview : CloudAgentStep {
        override val json get() = JSONObject().put("kind", "overview")
    }

    data class List(val cursor: String?) : CloudAgentStep {
        override val json get() = JSONObject().put("kind", "list").apply { cursor?.let { put("cursor", it) } }
    }

    data class Open(val id: String) : CloudAgentStep {
        override val json get() = JSONObject().put("kind", "open").put("id", id).put("refresh", true)
    }

    /** [isAgreed] is set after the person confirmed a step that can start a machine. */
    data class Act(val id: String, val action: String, val isAgreed: Boolean, val maxCostCents: Int?) : CloudAgentStep {
        override val json
            get() = JSONObject().put("kind", "act").put("id", id).put("action", action).put("allowWake", isAgreed)
                .apply { maxCostCents?.let { put("maxCostCents", it) } }
    }
}

internal data class CloudAgentsProjection(
    val sessions: List<CloudAgentSession>,
    val nextCursor: String?,
    val needsYou: Int,
    val working: Int,
) {
    companion object {
        fun of(data: JSONObject): CloudAgentsProjection? = runCatching {
            CloudAgentsProjection(
                sessions = data.getJSONArray("sessions").objects().map(CloudAgentSession::of),
                nextCursor = data.text("nextCursor"),
                needsYou = data.getInt("needsYou"),
                working = data.getInt("working"),
            )
        }.getOrNull()
    }
}

internal data class CloudAgentAction(val action: String, val available: Boolean, val confirm: String?)

internal data class CloudAgentSession(
    val id: String,
    val accountName: String?,
    val title: String?,
    val repository: String?,
    val branch: String?,
    val message: String?,
    val badge: String,
    val tone: String,
    val notice: String?,
    val url: String?,
    val pullRequestUrl: String?,
    val spentCents: Int?,
    val maxCostCents: Int?,
    val actions: List<CloudAgentAction>,
) {
    val offered: List<CloudAgentAction> get() = actions.filter { it.available }

    companion object {
        fun of(json: JSONObject): CloudAgentSession {
            val badge = json.getJSONObject("badge")
            return CloudAgentSession(
                id = json.getString("id"),
                accountName = json.text("accountName"),
                title = json.text("title"),
                repository = json.text("repository"),
                branch = json.text("branch"),
                message = json.text("message"),
                badge = badge.getString("key"),
                tone = badge.getString("tone"),
                notice = json.text("notice"),
                url = json.text("url"),
                pullRequestUrl = json.text("pullRequestUrl"),
                spentCents = json.number("spentCents"),
                maxCostCents = json.number("maxCostCents"),
                actions = json.getJSONArray("actions").objects().map {
                    CloudAgentAction(it.getString("action"), it.getBoolean("available"), it.text("confirm"))
                },
            )
        }
    }
}

private fun JSONArray.objects(): List<JSONObject> = List(length(), ::getJSONObject)
private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)
private fun JSONObject.number(key: String): Int? = if (isNull(key)) null else getInt(key)
