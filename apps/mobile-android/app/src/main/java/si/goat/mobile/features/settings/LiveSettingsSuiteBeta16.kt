package si.goat.mobile.features.settings

import org.json.JSONObject
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.pages.LiveVoiceByokCodec
import si.goat.mobile.features.settings.pages.LiveVoiceByokConfigSnapshot
import si.goat.mobile.features.settings.pages.LiveVoiceByokPaths
import si.goat.mobile.features.settings.pages.LiveVoiceByokProvider
import si.goat.mobile.features.settings.pages.LiveVoiceKeySource
import si.goat.mobile.features.settings.pages.LiveVoiceSettings
import si.goat.mobile.features.settings.pages.LiveVoiceVoiceOption
import si.goat.mobile.features.settings.pages.ServerAgentToolListing
import si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness
import si.goat.mobile.features.settings.pages.ServerControlsPatch
import si.goat.mobile.features.settings.pages.ServerControlsWireCodec
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsSkillRecord
import si.goat.mobile.features.settings.pages.SettingsSkillsSnapshot

/**
 * Beta 16 Live Pen HTTP & canonical RPC implementations for [LiveSettingsSuiteService]
 * (`S5-01` Live Voice BYOK, `S5-04` Writable Server Controls + CUA + Read-Only Strict Input Guards,
 * `P1` Built-in & Global Skills), isolated in its own file to stay well under the 800-line ratchet.
 */
internal suspend fun LiveSettingsSuiteService.performBeta16PenHttp(
    environmentId: String,
    method: String,
    path: String,
    body: JSONObject? = null,
): CoreValueResult<Pair<Int, String>> {
    val upper = method.uppercase()
    invokeAccountHttpOverride(environmentId, upper, path, body)?.let { return it }
    val (transportEnv, _) = runtime.resolveTransportAndMachine(environmentId)
    val resolvedEnv = transportEnv ?: environmentId
    // Resolve active Noise-encrypted Pen HTTP client (supports GET/POST/PUT/DELETE without reflection).
    val penHttp = LivePenHttp.resolveMediaProxyClient(resolvedEnv) as? LivePenHttp
    if (penHttp != null) {
        return try {
            val pair = when (upper) {
                "GET" -> penHttp.get(resolvedEnv, path)
                "DELETE" -> penHttp.send("DELETE", resolvedEnv, path, "application/json", ByteArray(0))
                else -> penHttp.send(
                    upper,
                    resolvedEnv,
                    path,
                    "application/json",
                    (body?.toString() ?: "{}").toByteArray(Charsets.UTF_8),
                )
            }
            CoreValueResult.Success(pair)
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message?.trim().orEmpty().ifEmpty { "Live Voice transport failed." }, isUnavailable = true)
        }
    }
    // Fail closed for PUT/DELETE when direct Pen HTTP is unavailable — never degrade to POST.
    if (upper != "GET" && upper != "POST") {
        return CoreValueResult.Failure("Direct Pen HTTP connection required for Live Voice writes.", isUnavailable = true)
    }
    val fallback = performHostHttp(environmentId, upper, path, body)
        ?: return CoreValueResult.Failure("Paired host connection required.", isUnavailable = true)
    return CoreValueResult.Success(fallback)
}

internal suspend fun LiveSettingsSuiteService.fetchLiveVoiceByokProvidersImpl(
    environmentId: String,
): M4CResult<LiveVoiceByokConfigSnapshot> {
    val resp = when (val res = performBeta16PenHttp(environmentId, "GET", LiveVoiceByokPaths.PROVIDERS)) {
        is CoreValueResult.Failure -> return res.toM4c()
        is CoreValueResult.Success -> res.value
    }
    if (resp.first !in 200..299) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(
                LiveSettingsSuiteParsers.extractHttpError(resp.second, "Could not load Live Voice providers (${resp.first})."),
            ),
        )
    }
    val parsed = LiveVoiceByokCodec.parseSnapshot(resp.second)
        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Invalid Live Voice provider response."))
    return M4CResult.Success(parsed)
}

internal suspend fun LiveSettingsSuiteService.saveLiveVoiceByokProviderKeyImpl(
    environmentId: String,
    provider: LiveVoiceByokProvider,
    apiKey: String,
): M4CResult<LiveVoiceByokConfigSnapshot> {
    val trimmed = apiKey.trim()
    if (trimmed.isEmpty()) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed("Enter an API key before saving."))
    }
    val body = JSONObject().put("apiKey", trimmed)
    val resp = when (val res = performBeta16PenHttp(environmentId, "PUT", LiveVoiceByokPaths.providerKey(provider), body)) {
        is CoreValueResult.Failure -> return res.toM4c()
        is CoreValueResult.Success -> res.value
    }
    if (resp.first !in 200..299) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(
                LiveSettingsSuiteParsers.extractHttpError(resp.second, "Could not save key (${resp.first})."),
            ),
        )
    }
    val parsed = LiveVoiceByokCodec.parseSnapshot(resp.second)
        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Invalid Live Voice provider response."))
    return M4CResult.Success(parsed)
}

internal suspend fun LiveSettingsSuiteService.removeLiveVoiceByokProviderKeyImpl(
    environmentId: String,
    provider: LiveVoiceByokProvider,
): M4CResult<LiveVoiceByokConfigSnapshot> {
    val resp = when (val res = performBeta16PenHttp(environmentId, "DELETE", LiveVoiceByokPaths.providerKey(provider))) {
        is CoreValueResult.Failure -> return res.toM4c()
        is CoreValueResult.Success -> res.value
    }
    if (resp.first !in 200..299) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(
                LiveSettingsSuiteParsers.extractHttpError(resp.second, "Could not remove key (${resp.first})."),
            ),
        )
    }
    val parsed = LiveVoiceByokCodec.parseSnapshot(resp.second)
        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Invalid Live Voice provider response."))
    return M4CResult.Success(parsed)
}

internal suspend fun LiveSettingsSuiteService.updateLiveVoiceByokSettingsImpl(
    environmentId: String,
    settings: LiveVoiceSettings,
): M4CResult<LiveVoiceByokConfigSnapshot> {
    val body = LiveVoiceByokCodec.encodeSettings(settings)
    val resp = when (val res = performBeta16PenHttp(environmentId, "PUT", LiveVoiceByokPaths.SETTINGS, body)) {
        is CoreValueResult.Failure -> return res.toM4c()
        is CoreValueResult.Success -> res.value
    }
    if (resp.first !in 200..299) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(
                LiveSettingsSuiteParsers.extractHttpError(resp.second, "Could not save Live Voice settings (${resp.first})."),
            ),
        )
    }
    val parsed = LiveVoiceByokCodec.parseSnapshot(resp.second)
        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Invalid Live Voice provider response."))
    return M4CResult.Success(parsed)
}

internal suspend fun LiveSettingsSuiteService.fetchLiveVoiceByokProviderVoicesImpl(
    environmentId: String,
    provider: LiveVoiceByokProvider,
): M4CResult<List<LiveVoiceVoiceOption>> {
    val resp = when (val res = performBeta16PenHttp(environmentId, "GET", LiveVoiceByokPaths.providerVoices(provider))) {
        is CoreValueResult.Failure -> return res.toM4c()
        is CoreValueResult.Success -> res.value
    }
    if (resp.first !in 200..299) {
        return M4CResult.Success(emptyList())
    }
    return M4CResult.Success(LiveVoiceByokCodec.parseVoices(resp.second))
}

internal suspend fun LiveSettingsSuiteService.loadServerControlsImpl(
    environmentId: String,
): M4CResult<SettingsServerControls> {
    if (!runtime.isConnected(environmentId)) {
        return M4CResult.Failure(M4CServiceError.Offline("Host is not connected."))
    }
    val hostSettings = runtime.frames.hostSettingsFor(environmentId)
    var controls = ServerControlsWireCodec.decodeFromHostSettings(
        hostSettings,
        fallback = confirmedServerControlsByEnv[environmentId] ?: SettingsServerControls(),
    )
    // Hydrate Computer Use enabled flag + readiness once from canonical `computer_use_permissions`.
    (performScopedRpc(environmentId, "computer_use_permissions", JSONObject()) as? CoreValueResult.Success)?.let { res ->
        val (cuaEnabled, readiness) = ServerControlsWireCodec.parseComputerUseReadiness(res.value)
        cachedReadinessByEnv[environmentId] = readiness
        if (cuaEnabled != null) {
            controls = controls.copy(enableCua = cuaEnabled)
        }
    }
    // Hydrate disabled built-in and global skills once from canonical `rescan_global_skills`.
    (loadGlobalAndBuiltInSkillsImpl(environmentId) as? M4CResult.Success)?.let { res ->
        cachedSkillsByEnv[environmentId] = res.value
        val disabledBuiltIn = res.value.skills.filter { it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
        val disabledGlobal = res.value.skills.filter { !it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
        controls = controls.copy(
            disabledBuiltInSkills = disabledBuiltIn,
            disabledGlobalSkills = disabledGlobal,
        )
    }
    confirmedServerControlsByEnv[environmentId] = controls
    return M4CResult.Success(controls)
}

internal suspend fun LiveSettingsSuiteService.loadComputerUseReadinessImpl(
    environmentId: String,
): M4CResult<ServerControlsComputerUseReadiness> {
    cachedReadinessByEnv.remove(environmentId)?.let { return M4CResult.Success(it) }
    return when (val res = performScopedRpc(environmentId, "computer_use_permissions", JSONObject())) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> {
            val (_, readiness) = ServerControlsWireCodec.parseComputerUseReadiness(res.value)
            M4CResult.Success(readiness)
        }
    }
}

internal suspend fun LiveSettingsSuiteService.updateServerControlsImpl(
    environmentId: String,
    patch: ServerControlsPatch,
): M4CResult<SettingsServerControls> {
    val payload = ServerControlsWireCodec.encodeGoat2Patch(patch)
    if (payload.length() == 0) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed("This host setting is only supported on GOAT desktop or web."),
        )
    }
    return rpcOrFail(environmentId, "update_settings", payload) { raw ->
        val base = confirmedServerControlsByEnv[environmentId]
            ?: ServerControlsWireCodec.decodeFromHostSettings(runtime.frames.hostSettingsFor(environmentId))
        var next = ServerControlsWireCodec.applyPatch(base, patch)
        runCatching { JSONObject(raw) }.getOrNull()?.let { root ->
            val settingsObj = root.optJSONObject("settings") ?: root
            next = ServerControlsWireCodec.decodeFromHostSettings(settingsObj, fallback = next)
        }
        confirmedServerControlsByEnv[environmentId] = next
        M4CResult.Success(next)
    }
}

internal suspend fun LiveSettingsSuiteService.loadGlobalAndBuiltInSkillsImpl(
    environmentId: String,
): M4CResult<SettingsSkillsSnapshot> {
    val params = JSONObject().put("includeBuiltIn", true)
    return when (val res = performScopedRpc(environmentId, "rescan_global_skills", params)) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> {
            val parsed = ServerControlsWireCodec.parseSkillsInventory(environmentId, res.value)
            cachedSkillsByEnv[environmentId] = parsed
            M4CResult.Success(parsed)
        }
    }
}

internal fun LiveSettingsSuiteService.planBeta16ServerToggle(
    envId: String?,
    id: String,
    value: Boolean,
): LiveSettingsSuiteService.PlannedHostRpc? {
    val current = envId?.let { confirmedServerControlsByEnv[it] }
        ?: ServerControlsWireCodec.decodeFromHostSettings(envId?.let { runtime.frames.hostSettingsFor(it) })
    val patch = when {
        id == SettingsControlIds.SERVER_CUA_ENABLE -> ServerControlsPatch(enableCua = value)
        id == SettingsControlIds.SERVER_FINAL_CONFIRM -> ServerControlsPatch(finalConfirm = value)
        id == SettingsControlIds.SERVER_BROWSER_ACCESS -> ServerControlsPatch(enableAgentBrowserAccess = value)
        id == SettingsControlIds.SERVER_START_FROM_ORIGIN -> ServerControlsPatch(newWorktreesStartFromOrigin = value)
        id.startsWith(SettingsControlIds.SERVER_BUILTIN_SKILL_PREFIX) -> {
            val skillName = id.removePrefix(SettingsControlIds.SERVER_BUILTIN_SKILL_PREFIX).trim()
            if (skillName.isEmpty()) return null
            val nextDisabled = current.disabledBuiltInSkills.toMutableSet().apply {
                if (value) remove(skillName) else add(skillName)
            }.sorted()
            ServerControlsPatch(disabledBuiltInSkills = nextDisabled)
        }
        else -> return null
    }
    val payload = ServerControlsWireCodec.encodeGoat2Patch(patch)
    if (payload.length() == 0) return null
    return LiveSettingsSuiteService.PlannedHostRpc("update_settings", payload) {
        if (!envId.isNullOrBlank()) {
            confirmedServerControlsByEnv[envId] = ServerControlsWireCodec.applyPatch(current, patch)
        }
    }
}

internal fun LiveSettingsSuiteService.planBeta16ServerChoose(
    envId: String?,
    id: String,
    index: Int,
): LiveSettingsSuiteService.PlannedHostRpc? {
    if (id != SettingsControlIds.SERVER_TOOL_LISTING) return null
    val listing = ServerAgentToolListing.entries.getOrNull(index) ?: return null
    val current = envId?.let { confirmedServerControlsByEnv[it] }
        ?: ServerControlsWireCodec.decodeFromHostSettings(envId?.let { runtime.frames.hostSettingsFor(it) })
    val patch = ServerControlsPatch(agentToolListing = listing)
    val payload = ServerControlsWireCodec.encodeGoat2Patch(patch)
    return LiveSettingsSuiteService.PlannedHostRpc("update_settings", payload) {
        if (!envId.isNullOrBlank()) {
            confirmedServerControlsByEnv[envId] = ServerControlsWireCodec.applyPatch(current, patch)
        }
    }
}

/** In-memory preview backing for [PreviewSettingsSuiteService] Beta 16 methods. */
internal class PreviewSettingsBeta16Store {
    private val byokByEnv = LinkedHashMap<String, LiveVoiceByokConfigSnapshot>()
    private val serverByEnv = LinkedHashMap<String, SettingsServerControls>()
    private val skillsByEnv = LinkedHashMap<String, List<SettingsSkillRecord>>()

    fun fetchByok(envId: String): LiveVoiceByokConfigSnapshot =
        byokByEnv.getOrPut(envId) { LiveVoiceByokCodec.previewDefaultSnapshot() }

    fun saveByokKey(envId: String, provider: LiveVoiceByokProvider, apiKey: String): M4CResult<LiveVoiceByokConfigSnapshot> {
        if (apiKey.trim().isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Enter an API key before saving."))
        }
        val current = fetchByok(envId)
        val updated = current.copy(
            providers = current.providers.map { entry ->
                if (entry.provider == provider) {
                    entry.copy(hasStoredKey = true, keySource = LiveVoiceKeySource.VAULT, ready = true)
                } else entry
            },
        )
        byokByEnv[envId] = updated
        return M4CResult.Success(updated)
    }

    fun removeByokKey(envId: String, provider: LiveVoiceByokProvider): M4CResult<LiveVoiceByokConfigSnapshot> {
        val current = fetchByok(envId)
        val updated = current.copy(
            providers = current.providers.map { entry ->
                if (entry.provider == provider) {
                    entry.copy(hasStoredKey = false, keySource = LiveVoiceKeySource.NONE, ready = false)
                } else entry
            },
        )
        byokByEnv[envId] = updated
        return M4CResult.Success(updated)
    }

    fun updateByokSettings(envId: String, settings: LiveVoiceSettings): M4CResult<LiveVoiceByokConfigSnapshot> {
        val updated = fetchByok(envId).copy(settings = settings)
        byokByEnv[envId] = updated
        return M4CResult.Success(updated)
    }

    fun fetchVoices(envId: String, provider: LiveVoiceByokProvider): List<LiveVoiceVoiceOption> =
        fetchByok(envId).providers.firstOrNull { it.provider == provider }?.voices.orEmpty()

    fun loadServerControls(envId: String, fallback: SettingsServerControls): SettingsServerControls =
        serverByEnv.getOrPut(envId) { fallback }

    fun updateServerControls(
        envId: String,
        fallback: SettingsServerControls,
        patch: ServerControlsPatch,
    ): SettingsServerControls {
        val next = ServerControlsWireCodec.applyPatch(loadServerControls(envId, fallback), patch)
        serverByEnv[envId] = next
        val currentSkills = loadSkills(envId).skills
        skillsByEnv[envId] = currentSkills.map { skill ->
            val disabled = if (skill.isBuiltIn) skill.name in next.disabledBuiltInSkills else skill.name in next.disabledGlobalSkills
            skill.copy(enabled = !disabled)
        }
        return next
    }

    fun loadSkills(envId: String): SettingsSkillsSnapshot {
        val list = skillsByEnv.getOrPut(envId) {
            listOf(
                SettingsSkillRecord(
                    name = "goat-discipline",
                    displayName = "Development discipline skill",
                    description = "Built-in code-change guidance loaded when a turn names \$goat-discipline.",
                    scope = "builtin",
                    enabled = true,
                ),
                SettingsSkillRecord(
                    name = "goat-docs",
                    displayName = "GOAT Docs skill",
                    description = "Built-in GOAT user guide answers loaded when a turn names \$goat-docs.",
                    scope = "builtin",
                    enabled = true,
                ),
                SettingsSkillRecord(
                    name = "computer-use",
                    displayName = "Computer Use skill",
                    description = "Teaches agents to work one window at a time and hand private steps to you.",
                    scope = "builtin",
                    enabled = true,
                ),
                SettingsSkillRecord(
                    name = "screen-code",
                    displayName = "Screen Code skill",
                    description = "Teaches agents to run bounded screen cells on attached targets.",
                    scope = "builtin",
                    enabled = true,
                ),
                SettingsSkillRecord(
                    name = "team-deploy",
                    displayName = "Team Deploy",
                    description = "Global skill for staging and production deployment checklists.",
                    path = "~/.goat/skills/team-deploy/SKILL.md",
                    scope = "global",
                    enabled = true,
                ),
            )
        }
        return SettingsSkillsSnapshot(environmentId = envId, globalSkillsDir = "~/.goat/skills", skills = list)
    }
}
