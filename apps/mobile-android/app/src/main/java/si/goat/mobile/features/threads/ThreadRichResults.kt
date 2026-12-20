package si.goat.mobile.features.threads

import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.media.TurnArtifactTarget

/** RN turnArtifactCards.logic.ts:12-71. Decode stored envelopes before the tool output preview is shortened. */
private val artifactIdPattern = Regex("art_[A-Za-z0-9]{1,64}")
private val artifactTool = Regex("(?:^|[._:-])goat_artifact_(create|update|promote)$")

internal fun toolResult(value: Any?, depth: Int = 0): JSONObject? {
    if (depth > 4) return null
    if (value is String) return try {
        toolResult(JSONObject(value), depth + 1)
    } catch (_: JSONException) {
        null // Plain command output is not an artifact or widget.
    }
    if (value !is JSONObject || value.optBoolean("isError")) return null
    val nested = value.optJSONObject("structuredContent")
    return when {
        nested != null -> toolResult(nested, depth + 1)
        value.optString("status") == "ok" && value.has("value") -> toolResult(value.opt("value"), depth + 1)
        value.has("content") -> toolResult(value.optJSONArray("content")?.optJSONObject(0)?.opt("text"), depth + 1)
        else -> value
    }
}

internal fun JSONObject?.turnArtifact(tool: String, input: JSONObject?): TurnArtifactTarget? {
    val operation = if (tool == "goat_call" || tool.endsWith("__goat_call")) {
        input?.optString("path")?.takeIf { it.startsWith("artifact.") }?.substringAfter(".")
    } else artifactTool.find(tool)?.groupValues?.get(1)
    if (operation !in setOf("create", "update", "promote")) return null
    val artifact = this?.optJSONObject("artifact") ?: return null
    val id = artifact.optString("artifactId").takeIf(artifactIdPattern::matches) ?: return null
    val version = optJSONObject("version")?.optInt("version")?.takeIf { it > 0 }
        ?: artifact.optInt("version").takeIf { it > 0 }
        ?: artifact.optInt("latestVersion").takeIf { it > 0 }
    return TurnArtifactTarget(id, id, artifact.opt("title") as? String, version)
}

/** RN shared/toolOutput.ts:355-360 and shared/mcpApp.ts:105-130. Never use an arbitrary tool-supplied URL. */
internal fun JSONObject.matchesInlineApp(tool: String): Boolean {
    val app = optJSONObject("goatMcpApp") ?: optJSONObject("t3McpApp") ?: return false
    fun name(key: String) = (app.opt(key) as? String)?.takeIf { it.isNotBlank() && it.length <= 256 }
    val server = name("server") ?: return false
    val method = name("tool") ?: return false
    val uri = app.opt("resourceUri") as? String ?: return false
    return name("attachmentId") != null && uri.length <= 4096 && uri.startsWith("ui://") && tool == "$server.$method"
}

internal fun List<ThreadFeedItem>.artifactsByRun(): Map<String, List<TurnArtifactTarget>> {
    val runs = mutableMapOf<String, MutableMap<String, TurnArtifactTarget>>()
    for (item in this) {
        val run = item.runId ?: continue
        for (target in item.artifacts) {
            val targets = runs.getOrPut(run) { linkedMapOf() }
            val previous = targets[target.artifactId]
            if ((target.version ?: 0) >= (previous?.version ?: 0)) {
                targets[target.artifactId] = target.copy(title = target.title ?: previous?.title)
            }
        }
    }
    return runs.mapValues { it.value.values.toList() }
}
