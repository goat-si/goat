package si.goat.mobile.features.settings.machines.cloudagents

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCloudAgentsUniFfi
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * The rules of a cloud start in the shared core (crates/goat2-client-core/src/domains/cloud_agents/choice.rs and start.rs): the models and
 * efforts of an account, what became of a choice, and the requests. Nothing of it is written again here.
 */
internal class CloudStartRules(
    private val form: (overviewJson: String, inputJson: String) -> String,
    private val request: (overviewJson: String, stepJson: String) -> String,
    private val check: (answerJson: String) -> String,
    /** new, repeat or ask, by the outcome of an earlier start. */
    val retry: (held: String?, isSame: Boolean) -> String,
) {
    /** The choices after a change, as the accounts are in the overview. Null when the core refused the input. */
    fun form(overviewJson: String, choice: CloudStartChoice, change: CloudStartChange? = null): CloudStartForm? {
        val input = JSONObject().put("choice", choice.json)
        change?.let { input.put("change", it.json) }
        return data(form(overviewJson, input.toString()))?.let { runCatching { CloudStartForm.of(it) }.getOrNull() }
    }

    fun request(overviewJson: String, step: CloudStartStep): CloudStartRequest {
        val answer = request(overviewJson, step.json.toString())
        data(answer)?.let { return CloudStartRequest.Built(it) }
        val error = runCatching { JSONObject(answer) }.getOrNull()?.optJSONObject("error")
        return CloudStartRequest.Refused(error?.text("code") ?: "invalid_request")
    }

    fun check(answerJson: String): CloudRepositoryCheck? =
        data(check.invoke(answerJson))?.let { runCatching { CloudRepositoryCheck.of(it) }.getOrNull() }

    private fun data(envelope: String): JSONObject? =
        runCatching { JSONObject(envelope) }.getOrNull()?.takeIf { it.opt("ok") == true }?.optJSONObject("data")

    companion object {
        val core = CloudStartRules(
            form = DirectCloudAgentsUniFfi::startForm,
            request = DirectCloudAgentsUniFfi::startRequest,
            check = DirectCloudAgentsUniFfi::projectPreflight,
            retry = DirectCloudAgentsUniFfi::startRetry,
        )
    }
}

internal sealed interface CloudStartRequest {
    data class Built(val json: JSONObject) : CloudStartRequest

    /** The core's code of why nothing may be sent. */
    data class Refused(val code: String) : CloudStartRequest
}

internal data class CloudAccountRef(val providerId: String, val providerInstanceId: String)

internal data class CloudStartModelChoice(val id: String, val label: String)

/** What the person chose. It goes back to the core as it came. */
internal data class CloudStartChoice(
    val account: CloudAccountRef? = null,
    /** Null is the provider's default. */
    val model: CloudStartModelChoice? = null,
    /** Null is the model's default. */
    val effort: String? = null,
) {
    val json: JSONObject
        get() = JSONObject().apply {
            account?.let { put("account", JSONObject().put("providerId", it.providerId).put("providerInstanceId", it.providerInstanceId)) }
            model?.let { put("model", JSONObject().put("id", it.id).put("label", it.label)) }
            effort?.let { put("effort", it) }
        }

    companion object {
        fun of(json: JSONObject) = CloudStartChoice(
            account = json.optJSONObject("account")?.let { CloudAccountRef(it.getString("providerId"), it.getString("providerInstanceId")) },
            model = json.optJSONObject("model")?.let(::model),
            effort = json.text("effort"),
        )
    }
}

internal sealed interface CloudStartChange {
    val json: JSONObject

    data class Account(val account: CloudAccountRef) : CloudStartChange {
        override val json
            get() = JSONObject().put("kind", "account").put("providerId", account.providerId).put("providerInstanceId", account.providerInstanceId)
    }

    data class Model(val id: String?) : CloudStartChange {
        override val json get() = JSONObject().put("kind", "model").apply { id?.let { put("id", it) } }
    }

    data class Effort(val value: String?) : CloudStartChange {
        override val json get() = JSONObject().put("kind", "effort").apply { value?.let { put("value", it) } }
    }
}

internal data class CloudStartAccount(
    val ref: CloudAccountRef,
    val provider: String,
    val driver: String,
    val name: String,
    val standing: String,
    val available: Boolean,
)

internal data class CloudStartEffort(val value: String, val label: String)

internal data class CloudStartForm(
    val choice: CloudStartChoice,
    val accounts: List<CloudStartAccount>,
    val account: CloudStartAccount?,
    val models: List<CloudStartModelChoice>,
    val efforts: List<CloudStartEffort>,
    /** choose, needs_model or none. */
    val effortState: String,
    /** Why nothing can start with this choice. Null when it can. */
    val problem: String?,
    /** The name of the model or effort that is gone. */
    val unavailable: String?,
) {
    companion object {
        fun of(json: JSONObject) = CloudStartForm(
            choice = CloudStartChoice.of(json.getJSONObject("choice")),
            accounts = json.getJSONArray("accounts").objects().map(::account),
            account = json.optJSONObject("account")?.let(::account),
            models = json.getJSONArray("models").objects().map(::model),
            efforts = json.getJSONArray("efforts").objects().map { CloudStartEffort(it.getString("value"), it.getString("label")) },
            effortState = json.getString("effortState"),
            problem = json.text("problem"),
            unavailable = json.text("unavailable"),
        )
    }
}

/** The repository a session works in. Without a branch it is the default one. */
internal data class CloudStartPlace(val repository: String, val branch: String? = null) {
    val json: JSONObject get() = JSONObject().put("repository", repository).apply { branch?.let { put("branch", it) } }
}

/** A project of the machine that has a repository. */
internal data class CloudStartProject(val id: String, val title: String, val repository: String)

/** [state] is ready, blocked or unverified. */
internal data class CloudRepositoryCheck(val state: String, val repos: List<Repository>) {
    data class Repository(val state: String, val access: String, val actionUrl: String?)

    /** The repository that decides. */
    val deciding: Repository? get() = repos.firstOrNull { it.state == state } ?: repos.firstOrNull()

    companion object {
        fun of(json: JSONObject) = CloudRepositoryCheck(
            state = json.getString("state"),
            repos = json.getJSONArray("repos").objects().map { Repository(it.getString("state"), it.getString("access"), it.text("actionUrl")) },
        )
    }
}

internal sealed interface CloudStartStep {
    val json: JSONObject

    data class Check(val choice: CloudStartChoice, val place: CloudStartPlace, val refresh: Boolean) : CloudStartStep {
        override val json
            get() = JSONObject().put("kind", "check").put("choice", choice.json).put("place", place.json).put("refresh", refresh)
    }

    data class Start(
        val choice: CloudStartChoice,
        val message: String,
        val place: CloudStartPlace?,
        val check: CloudStartChecked?,
        val isAgreed: Boolean,
    ) : CloudStartStep {
        override val json
            get() = JSONObject().put("kind", "start").put("choice", choice.json).put("message", message).put("isAgreed", isAgreed).apply {
                place?.let { put("place", it.json) }
                check?.let { put("check", it.json) }
            }
    }
}

/** What a check said, with what was asked. The core counts it for no other account, repository or branch. */
internal data class CloudStartChecked(val account: CloudAccountRef, val place: CloudStartPlace, val state: String) {
    val json: JSONObject
        get() = JSONObject().put("account", CloudStartChoice(account).json.getJSONObject("account")).put("place", place.json).put("state", state)
}

/** What the machine said to one cloud_agent request. */
internal sealed interface CloudAgentsAnswer {
    data class Done(val json: String) : CloudAgentsAnswer
    data class Failed(val problem: CloudAgentsProblem, val code: String? = null) : CloudAgentsAnswer
}

internal suspend fun CloudAgentsSend.ask(request: JSONObject, requestId: String): CloudAgentsAnswer =
    when (val result = this("cloud_agent", JSONObject().put("request", request), requestId)) {
        is CoreValueResult.Failure -> CloudAgentsAnswer.Failed(CloudAgentsProblem.Refused(result.message), result.errorCode)
        is CoreValueResult.Success -> runCatching { JSONObject(result.value) }.getOrNull()?.optJSONObject("cloudAgent")
            ?.let { CloudAgentsAnswer.Done(it.toString()) } ?: CloudAgentsAnswer.Failed(CloudAgentsProblem.Unreadable)
    }

private fun model(json: JSONObject) = CloudStartModelChoice(json.getString("id"), json.getString("label"))

private fun account(json: JSONObject) = CloudStartAccount(
    ref = CloudAccountRef(json.getString("providerId"), json.getString("providerInstanceId")),
    provider = json.getString("provider"),
    driver = json.getString("driver"),
    name = json.getString("name"),
    standing = json.getString("standing"),
    available = json.getBoolean("available"),
)

private fun JSONArray.objects(): List<JSONObject> = List(length(), ::getJSONObject)
private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)
