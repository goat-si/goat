package si.goat.mobile.features.settings.pages

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.settings.SettingsDefaultPermissions
import si.goat.mobile.features.settings.SettingsDefaultWorkspace
import si.goat.mobile.features.settings.SettingsResponseStreaming
import si.goat.mobile.features.settings.SettingsServerControls
import java.util.Locale

/**
 * Writable Server Controls, Computer Use, Strict Input Guards (read-only), and Built-in/Global
 * Skills models & wire codec (`S5-04` PR #6859/#6753 + `P1` Skills parity).
 */
enum class ServerWorktreeSubmodules(val wire: String?, val label: String, val description: String) {
    INHERIT(null, "Inherit", "Use the repository's goat.json, or initialize recursively."),
    RECURSIVE("recursive", "Recursive", "Initialize nested submodules too."),
    TOP_LEVEL("top-level", "Top level only", "Skip submodules declared inside other submodules."),
    NONE("none", "Skip", "Leave submodules empty for a setup script."),
    ;

    companion object {
        fun fromWire(raw: String?): ServerWorktreeSubmodules =
            entries.firstOrNull { it.wire != null && it.wire.equals(raw?.trim(), ignoreCase = true) } ?: INHERIT
    }
}

enum class ServerAgentToolListing(val wire: String, val label: String, val description: String) {
    CORE("core", "Core (default)", "Two GOAT tools that look up and run the rest."),
    FULL("full", "All tools", "Every tool up front. Can make each agent's first prompt much larger."),
    CORE_EVAL("core_eval", "Core + goat_eval", "Core, plus goat_eval to run several GOAT calls as one program. Opt-in while measured."),
    ;

    companion object {
        fun fromWire(raw: String?): ServerAgentToolListing =
            entries.firstOrNull { it.wire.equals(raw?.trim(), ignoreCase = true) } ?: CORE
    }
}

enum class SettingsSkillsScopeFilter(val label: String) {
    ALL("All"),
    BUILT_IN("Built-in"),
    GLOBAL("Global"),
}

data class SettingsSkillRecord(
    val name: String,
    val displayName: String = name,
    val description: String = "",
    val path: String? = null,
    val scope: String = "global",
    val enabled: Boolean = true,
) {
    val isBuiltIn: Boolean
        get() = isBuiltInScope(scope)

    companion object {
        fun isBuiltInScope(raw: String?): Boolean {
            val normalized = raw?.trim()?.lowercase(Locale.US).orEmpty()
            return normalized == "builtin" || normalized == "built_in" || normalized == "built-in"
        }
    }
}

data class SettingsSkillsSnapshot(
    val environmentId: String,
    val globalSkillsDir: String = "",
    val skills: List<SettingsSkillRecord> = emptyList(),
)

data class ServerControlsComputerUseReadiness(
    val summary: String,
    val steps: List<String> = emptyList(),
    val emergencyStopped: Boolean = false,
)

/**
 * Writable patch for canonical GOAT 2 `update_settings` RPCs.
 * Security invariant (`PR #6859/#6753`): `cuaStrictInputGuards` is intentionally ABSENT from this
 * patch type and NEVER encoded for write from mobile; it is strictly read-only on mobile.
 */
data class ServerControlsPatch(
    val defaultWorkspace: SettingsDefaultWorkspace? = null,
    val worktreeSubmodules: ServerWorktreeSubmodules? = null,
    val defaultPermissions: SettingsDefaultPermissions? = null,
    val automaticallyPull: Boolean? = null,
    val removeAgentCredits: Boolean? = null,
    val newWorktreesStartFromOrigin: Boolean? = null,
    val finalConfirm: Boolean? = null,
    val responseStreaming: SettingsResponseStreaming? = null,
    val enableAgentBrowserAccess: Boolean? = null,
    val blockedBrowserHosts: List<String>? = null,
    val enableCua: Boolean? = null,
    val disabledBuiltInSkills: List<String>? = null,
    val disabledGlobalSkills: List<String>? = null,
    val agentToolListing: ServerAgentToolListing? = null,
    val keepAwake: Boolean? = null,
    val automaticServerUpdates: Boolean? = null,
    val shareUsageData: Boolean? = null,
) {
    fun isEmpty(): Boolean =
        defaultWorkspace == null &&
            worktreeSubmodules == null &&
            defaultPermissions == null &&
            automaticallyPull == null &&
            removeAgentCredits == null &&
            newWorktreesStartFromOrigin == null &&
            finalConfirm == null &&
            responseStreaming == null &&
            enableAgentBrowserAccess == null &&
            blockedBrowserHosts == null &&
            enableCua == null &&
            disabledBuiltInSkills == null &&
            disabledGlobalSkills == null &&
            agentToolListing == null &&
            keepAwake == null &&
            automaticServerUpdates == null &&
            shareUsageData == null
}

object ServerControlsWireCodec {
    const val STRICT_INPUT_GUARDS_LABEL = "Strict input guards"
    const val STRICT_INPUT_GUARDS_DESCRIPTION =
        "Off by default. Turn on to stop agents from pasting into apps and to check chat sends, clicks outside the window and table-cell edits first. Changed on the host desktop app."
    const val STRICT_INPUT_GUARDS_READ_ONLY_ERROR =
        "Strict input guards can only be changed on the host desktop app."

    val CANONICAL_BUILT_IN_SKILLS: List<Pair<String, String>> = listOf(
        "goat-discipline" to "Development discipline skill",
        "goat-docs" to "GOAT Docs skill",
    )

    val COMPUTER_USE_BUILT_IN_SKILLS: List<Pair<String, String>> = listOf(
        "computer-use" to "Computer Use skill",
        "screen-code" to "Screen Code skill",
    )

    fun strictInputGuardsDisplayValue(value: Boolean?): String = when (value) {
        true -> "On"
        false -> "Off"
        null -> "Unknown"
    }

    /**
     * Encodes only canonical GOAT 2 `update_settings` wire keys writable from Settings Server
     * Controls (`client_frame_host_settings.rs`). NEVER emits `cuaStrictInputGuards`,
     * `keepAwakeWhileAgentsWork`, or `automaticServerUpdates` (desktop-only / `LocalUiOnly`).
     */
    fun encodeGoat2Patch(patch: ServerControlsPatch): JSONObject = JSONObject().apply {
        patch.newWorktreesStartFromOrigin?.let { put("newWorktreesStartFromOrigin", it) }
        patch.finalConfirm?.let { put("finalConfirm", it) }
        patch.enableAgentBrowserAccess?.let { put("enableAgentBrowserAccess", it) }
        patch.blockedBrowserHosts?.let { hosts ->
            put("blockedBrowserHosts", JSONArray(hosts.map { it.trim() }.filter { it.isNotEmpty() }.distinct()))
        }
        patch.enableCua?.let { put("computerUseEnabled", it) }
        patch.disabledBuiltInSkills?.let { skills ->
            put("disabledBuiltInSkills", JSONArray(skills.map { it.trim() }.filter { it.isNotEmpty() }.distinct()))
        }
        patch.disabledGlobalSkills?.let { skills ->
            put("disabledGlobalSkills", JSONArray(skills.map { it.trim() }.filter { it.isNotEmpty() }.distinct()))
        }
        patch.agentToolListing?.let { put("agentToolListing", it.wire) }
    }

    fun applyPatch(current: SettingsServerControls, patch: ServerControlsPatch): SettingsServerControls =
        current.copy(
            defaultWorkspace = patch.defaultWorkspace ?: current.defaultWorkspace,
            worktreeSubmodules = patch.worktreeSubmodules ?: current.worktreeSubmodules,
            defaultPermissions = patch.defaultPermissions ?: current.defaultPermissions,
            automaticallyPull = patch.automaticallyPull ?: current.automaticallyPull,
            removeAgentCredits = patch.removeAgentCredits ?: current.removeAgentCredits,
            newWorktreesStartFromOrigin = patch.newWorktreesStartFromOrigin ?: current.newWorktreesStartFromOrigin,
            finalConfirm = patch.finalConfirm ?: current.finalConfirm,
            responseStreaming = patch.responseStreaming ?: current.responseStreaming,
            enableAgentBrowserAccess = patch.enableAgentBrowserAccess ?: current.enableAgentBrowserAccess,
            blockedBrowserHosts = patch.blockedBrowserHosts ?: current.blockedBrowserHosts,
            enableCua = patch.enableCua ?: current.enableCua,
            disabledBuiltInSkills = patch.disabledBuiltInSkills ?: current.disabledBuiltInSkills,
            disabledGlobalSkills = patch.disabledGlobalSkills ?: current.disabledGlobalSkills,
            agentToolListing = patch.agentToolListing ?: current.agentToolListing,
            keepAwake = patch.keepAwake ?: current.keepAwake,
            automaticServerUpdates = patch.automaticServerUpdates ?: current.automaticServerUpdates,
            shareUsageData = patch.shareUsageData ?: current.shareUsageData,
        )

    fun decodeFromHostSettings(
        obj: JSONObject?,
        fallback: SettingsServerControls = SettingsServerControls(),
    ): SettingsServerControls {
        if (obj == null) return fallback
        val enableCua = when {
            obj.has("computerUseEnabled") && !obj.isNull("computerUseEnabled") -> obj.optBoolean("computerUseEnabled")
            obj.has("enableCua") && !obj.isNull("enableCua") -> obj.optBoolean("enableCua")
            else -> fallback.enableCua
        }
        val strictGuards = when {
            !obj.has("cuaStrictInputGuards") -> fallback.cuaStrictInputGuards
            obj.isNull("cuaStrictInputGuards") -> null
            obj.opt("cuaStrictInputGuards") is Boolean -> obj.optBoolean("cuaStrictInputGuards")
            else -> null
        }
        val workspace = if (obj.has("defaultThreadEnvMode") && !obj.isNull("defaultThreadEnvMode")) {
            when (obj.optString("defaultThreadEnvMode").trim().lowercase(Locale.US)) {
                "local" -> SettingsDefaultWorkspace.LOCAL
                "worktree" -> SettingsDefaultWorkspace.NEW_WORKTREE
                else -> SettingsDefaultWorkspace.INHERIT
            }
        } else {
            fallback.defaultWorkspace
        }
        val permissions = if (obj.has("defaultRuntimeMode") && !obj.isNull("defaultRuntimeMode")) {
            when (obj.optString("defaultRuntimeMode").trim().lowercase(Locale.US)) {
                "supervised" -> SettingsDefaultPermissions.SUPERVISED
                "auto-accept-edits" -> SettingsDefaultPermissions.AUTO_ACCEPT_EDITS
                "approval-required", "auto" -> SettingsDefaultPermissions.AUTO
                else -> SettingsDefaultPermissions.FULL_ACCESS
            }
        } else {
            fallback.defaultPermissions
        }
        val streaming = if (obj.has("responseStreamingMode") && !obj.isNull("responseStreamingMode")) {
            when (obj.optString("responseStreamingMode").trim().lowercase(Locale.US)) {
                "paragraph" -> SettingsResponseStreaming.FINISHED_PARAGRAPHS
                else -> SettingsResponseStreaming.AFTER_THE_TURN
            }
        } else {
            fallback.responseStreaming
        }
        return fallback.copy(
            defaultWorkspace = workspace,
            worktreeSubmodules = if (obj.has("worktreeSubmodules")) {
                ServerWorktreeSubmodules.fromWire(if (obj.isNull("worktreeSubmodules")) null else obj.optString("worktreeSubmodules"))
            } else fallback.worktreeSubmodules,
            defaultPermissions = permissions,
            automaticallyPull = if (obj.has("defaultAutoPull")) obj.optBoolean("defaultAutoPull", fallback.automaticallyPull) else fallback.automaticallyPull,
            removeAgentCredits = if (obj.has("removeAgentCreditsOnMerge")) obj.optBoolean("removeAgentCreditsOnMerge", fallback.removeAgentCredits) else fallback.removeAgentCredits,
            newWorktreesStartFromOrigin = if (obj.has("newWorktreesStartFromOrigin")) obj.optBoolean("newWorktreesStartFromOrigin", fallback.newWorktreesStartFromOrigin) else fallback.newWorktreesStartFromOrigin,
            finalConfirm = if (obj.has("finalConfirm")) obj.optBoolean("finalConfirm", fallback.finalConfirm) else fallback.finalConfirm,
            responseStreaming = streaming,
            enableAgentBrowserAccess = if (obj.has("enableAgentBrowserAccess")) obj.optBoolean("enableAgentBrowserAccess", fallback.enableAgentBrowserAccess) else fallback.enableAgentBrowserAccess,
            blockedBrowserHosts = obj.optJSONArray("blockedBrowserHosts")?.let(::stringList) ?: fallback.blockedBrowserHosts,
            enableCua = enableCua,
            cuaStrictInputGuards = strictGuards,
            browserCaptureRedaction = if (obj.has("browserCaptureRedaction")) obj.optString("browserCaptureRedaction") else fallback.browserCaptureRedaction,
            cuaAllowedApps = obj.optJSONArray("cuaAllowedApps")?.let(::stringList) ?: fallback.cuaAllowedApps,
            disabledBuiltInSkills = obj.optJSONArray("disabledBuiltInSkills")?.let(::stringList) ?: fallback.disabledBuiltInSkills,
            disabledGlobalSkills = obj.optJSONArray("disabledGlobalSkills")?.let(::stringList) ?: fallback.disabledGlobalSkills,
            agentToolListing = if (obj.has("agentToolListing")) ServerAgentToolListing.fromWire(obj.optString("agentToolListing")) else fallback.agentToolListing,
            keepAwake = if (obj.has("keepAwakeWhileAgentsWork")) obj.optBoolean("keepAwakeWhileAgentsWork", fallback.keepAwake) else fallback.keepAwake,
            automaticServerUpdates = if (obj.has("automaticServerUpdates")) obj.optBoolean("automaticServerUpdates", fallback.automaticServerUpdates) else fallback.automaticServerUpdates,
        )
    }

    fun parseComputerUseReadiness(raw: String, fallbackEmergencyStopped: Boolean = false): Pair<Boolean?, ServerControlsComputerUseReadiness> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val p = root.optJSONObject("computerUsePermissions") ?: root.optJSONObject("permissions") ?: root
        val enabled = when {
            p.has("enabled") && !p.isNull("enabled") -> p.optBoolean("enabled")
            p.has("computerUseEnabled") && !p.isNull("computerUseEnabled") -> p.optBoolean("computerUseEnabled")
            else -> null
        }
        val state = if (p.isNull("state")) "" else p.optString("state").trim().lowercase(Locale.US)
        val screenRecording = if (p.isNull("screenRecording")) null else p.optString("screenRecording").trim().ifEmpty { null }
        val accessibility = if (p.isNull("accessibility")) null else p.optString("accessibility").trim().ifEmpty { null }
        val nextStep = if (p.isNull("nextStep")) null else p.optString("nextStep").trim().ifEmpty { null }
        val steps = buildList {
            nextStep?.let(::add)
            if (screenRecording != null && !screenRecording.equals("granted", ignoreCase = true)) {
                add("Screen Recording: $screenRecording")
            }
            if (accessibility != null && !accessibility.equals("granted", ignoreCase = true)) {
                add("Accessibility: $accessibility")
            }
        }
        val summary = when {
            enabled == false -> "Computer Use is turned off on this computer."
            state == "driver_unavailable" -> "Computer Use driver is unavailable on this computer."
            state == "helper_unreachable" -> "Computer Use helper is unreachable on this computer."
            state == "identity_unverified" -> "Computer Use helper signing identity could not be verified."
            state == "permission_missing" || steps.isNotEmpty() -> "Computer Use needs permissions on this computer."
            else -> "Computer Use is ready on this computer."
        }
        val emergencyStopped = when {
            p.has("emergencyStopped") && !p.isNull("emergencyStopped") -> p.optBoolean("emergencyStopped")
            p.has("stopped") && !p.isNull("stopped") -> p.optBoolean("stopped")
            else -> fallbackEmergencyStopped
        }
        return enabled to ServerControlsComputerUseReadiness(
            summary = summary,
            steps = steps,
            emergencyStopped = emergencyStopped,
        )
    }

    fun parseSkillsInventory(environmentId: String, raw: String): SettingsSkillsSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("globalSkills") ?: root
        val dir = if (payload.isNull("globalSkillsDir")) "" else payload.optString("globalSkillsDir").trim()
        val arr = payload.optJSONArray("skills")
        val skills = if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optString("name").trim()
                if (name.isEmpty()) continue
                val scopeRaw = if (obj.isNull("scope")) {
                    if (obj.optBoolean("builtIn", false)) "builtin" else "global"
                } else {
                    obj.optString("scope").trim().ifEmpty { "global" }
                }
                val displayName = obj.optString("displayName").trim().ifEmpty { name }
                val desc = if (obj.isNull("description")) "" else obj.optString("description").trim()
                val path = if (obj.isNull("path")) null else obj.optString("path").trim().ifEmpty { null }
                val enabled = if (obj.has("enabled") && !obj.isNull("enabled")) obj.optBoolean("enabled", true) else true
                add(
                    SettingsSkillRecord(
                        name = name,
                        displayName = displayName,
                        description = desc,
                        path = path,
                        scope = scopeRaw,
                        enabled = enabled,
                    ),
                )
            }
        }
        return SettingsSkillsSnapshot(environmentId = environmentId, globalSkillsDir = dir, skills = skills)
    }

    private fun stringList(arr: JSONArray): List<String> = buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val s = arr.optString(i).trim()
            if (s.isNotEmpty()) add(s)
        }
    }
}
