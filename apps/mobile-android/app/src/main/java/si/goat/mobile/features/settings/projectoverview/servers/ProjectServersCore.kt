package si.goat.mobile.features.settings.projectoverview.servers

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectProjectServersUniFfi
import si.goat.mobile.features.settings.projectoverview.ProjectEditAccess

/**
 * The project server rules of the shared core (crates/goat2-client-core/src/domains/project_servers). What a server looks like, what a person
 * can do with it, the commands and what a refusal means all come from there.
 */
internal class ProjectServersRules(
    val isAvailable: (hostStatusJson: String) -> Boolean,
    private val request: (stepJson: String) -> String,
    private val project: (replyJson: String, canOperate: Boolean, canWriteSettings: Boolean) -> String,
    private val logs: (replyJson: String) -> String,
    /** What a failed step means: not_allowed, gone, refused or unsure. */
    val failure: (code: String?) -> String,
) {
    /** Null when the core refused the step. */
    fun command(step: ProjectServerStep): ProjectServerCommand? =
        read(request(step.json.toString())) { ProjectServerCommand(it.getString("method"), it.getJSONObject("params")) }

    /** Null when the core refused the answer. */
    fun page(replyJson: String, access: ProjectEditAccess): ProjectServersPage? =
        read(project(replyJson, access.canOperate, access.canWriteSettings), ProjectServersPage::of)

    fun output(replyJson: String): ProjectServerOutput? =
        read(logs(replyJson)) { ProjectServerOutput(it.getString("text"), it.getBoolean("isCut")) }

    private fun <T> read(envelope: String, make: (JSONObject) -> T): T? = runCatching {
        JSONObject(envelope).takeIf { it.opt("ok") == true }?.let { make(it.getJSONObject("data")) }
    }.getOrNull()

    companion object {
        val core = ProjectServersRules(
            isAvailable = DirectProjectServersUniFfi::isAvailable,
            request = DirectProjectServersUniFfi::request,
            project = DirectProjectServersUniFfi::project,
            logs = DirectProjectServersUniFfi::logs,
            failure = DirectProjectServersUniFfi::failure,
        )
    }
}

internal data class ProjectServerCommand(val method: String, val params: JSONObject)

/** One thing the page does, in the words of the core. */
internal sealed interface ProjectServerStep {
    val json: JSONObject

    data class List(val projectId: String) : ProjectServerStep {
        override val json get() = JSONObject().put("kind", "list").put("projectId", projectId)
    }

    data class Logs(val serverId: String) : ProjectServerStep {
        override val json get() = JSONObject().put("kind", "logs").put("serverId", serverId)
    }

    data class Act(val serverId: String, val action: String) : ProjectServerStep {
        override val json get() = JSONObject().put("kind", "act").put("serverId", serverId).put("action", action)
    }

    data class Keep(val serverId: String, val keepRunning: Boolean) : ProjectServerStep {
        override val json get() = JSONObject().put("kind", "keep").put("serverId", serverId).put("keepRunning", keepRunning)
    }

    data class StopAll(val projectId: String) : ProjectServerStep {
        override val json get() = JSONObject().put("kind", "stop_all").put("projectId", projectId)
    }
}

internal data class ProjectServersPage(
    val servers: List<ProjectServerItem>,
    val active: Int,
    val canStopAll: Boolean,
    val readOnly: Boolean,
) {
    companion object {
        fun of(data: JSONObject) = ProjectServersPage(
            servers = data.getJSONArray("servers").objects().map(ProjectServerItem::of),
            active = data.getInt("active"),
            canStopAll = data.getBoolean("canStopAll"),
            readOnly = data.getBoolean("readOnly"),
        )
    }
}

internal data class ProjectServerAction(val action: String, val available: Boolean, val confirm: String?)

internal data class ProjectServerItem(
    val id: String,
    val name: String,
    /** An address on the computer itself. It is copied and never opened here. */
    val url: String?,
    val address: String?,
    val status: String,
    val tone: String,
    val reason: String?,
    val exitCode: Int?,
    val memoryMib: Int?,
    val command: String,
    val cwd: String,
    val keepRunning: Boolean,
    val canKeep: Boolean,
    val actions: List<ProjectServerAction>,
) {
    fun action(name: String): ProjectServerAction? = actions.firstOrNull { it.action == name }

    companion object {
        fun of(json: JSONObject) = ProjectServerItem(
            id = json.getString("id"),
            name = json.getString("name"),
            url = json.text("url"),
            address = json.text("address"),
            status = json.getString("status"),
            tone = json.getString("tone"),
            reason = json.text("reason"),
            exitCode = json.number("exitCode"),
            memoryMib = json.number("memoryMib"),
            command = json.getString("command"),
            cwd = json.getString("cwd"),
            keepRunning = json.getBoolean("keepRunning"),
            canKeep = json.getBoolean("canKeep"),
            actions = json.getJSONArray("actions").objects().map {
                ProjectServerAction(it.getString("action"), it.getBoolean("available"), it.text("confirm"))
            },
        )
    }
}

internal data class ProjectServerOutput(val text: String, val isCut: Boolean)

private fun JSONArray.objects(): List<JSONObject> = List(length(), ::getJSONObject)
private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)
private fun JSONObject.number(key: String): Int? = if (isNull(key)) null else getInt(key)
