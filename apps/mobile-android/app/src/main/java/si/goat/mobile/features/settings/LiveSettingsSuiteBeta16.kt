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
import si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness
import si.goat.mobile.features.settings.pages.ServerControlsPatch
import si.goat.mobile.features.settings.pages.ServerControlsWireCodec
import si.goat.mobile.features.settings.pages.SettingsSkillRecord
import si.goat.mobile.features.settings.pages.SettingsSkillsSnapshot
import java.util.concurrent.ConcurrentHashMap

/**
 * Beta 16 Live Pen HTTP & canonical RPC implementations for [LiveSettingsSuiteService]
 * (`S5-01` Live Voice BYOK, `S5-04` Writable Server Controls + CUA + Read-Only Strict Input Guards,
 * `P1` Built-in & Global Skills), isolated in its own file to stay well under the 800-line ratchet.
 */
internal object LiveSettingsSuiteBeta16Cache {
    val confirmedControlsByEnv = ConcurrentHashMap<String, SettingsServerControls>()
}

internal suspend fun LiveSettingsSuiteService.performBeta16PenHttp(
    environmentId: String,
    method: String,
    path: String,
    body: JSONObject? = null,
): Pair<Int, String>? {
    val (transportEnv, _) = runtime.resolveTransportAndMachine(environmentId)
    val resolvedEnv = transportEnv ?: environmentId
    // Resolve active Noise-encrypted Pen HTTP client (supports GET/POST/PUT/DELETE without reflection).
    val penHttp = LivePenHttp.resolveMediaProxyClient(resolvedEnv) as? LivePenHttp
    if (penHttp != null) {
        return runCatching {
            when (method.uppercase()) {
                "GET" -> penHttp.get(resolvedEnv, path)
                "DELETE" -> penHttp.send("DELETE", resolvedEnv, path, "application/json", ByteArray(0))
                else -> penHttp.send(
                    method.uppercase(),
                    resolvedEnv,
                    path,
                    "application/json",
                    (body?.toString() ?: "{}").toByteArray(Charsets.UTF_8),
                )
            }
        }.getOrNull()
    }
    return performHostHttp(environmentId, method, path, body)
}

internal suspend fun LiveSettingsSuiteService.fetchLiveVoiceByokProvidersImpl(
    environmentId: String,
): M4CResult<LiveVoiceByokConfigSnapshot> {
    val resp = performBeta16PenHttp(environmentId, "GET", LiveVoiceByokPaths.PROVIDERS)
        ?: return M4CResult.Failure(M4CServiceError.Offline("Paired host connection required."))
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
    val resp = performBeta16PenHttp(environmentId, "PUT", LiveVoiceByokPaths.providerKey(provider), body)
        ?: return M4CResult.Failure(M4CServiceError.Offline("Paired host connection required."))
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
    val resp = performBeta16PenHttp(environmentId, "DELETE", LiveVoiceByokPaths.providerKey(provider))
        ?: return M4CResult.Failure(M4CServiceError.Offline("Paired host connection required."))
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
    val resp = performBeta16PenHttp(environmentId, "PUT", LiveVoiceByokPaths.SETTINGS, body)
        ?: return M4CResult.Failure(M4CServiceError.Offline("Paired host connection required."))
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
    val resp = performBeta16PenHttp(environmentId, "GET", LiveVoiceByokPaths.providerVoices(provider))
        ?: return M4CResult.Failure(M4CServiceError.Offline("Paired host connection required."))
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
        fallback = LiveSettingsSuiteBeta16Cache.confirmedControlsByEnv[environmentId] ?: SettingsServerControls(),
    )
    // Hydrate Computer Use enabled flag from canonical `computer_use_permissions`.
    (performScopedRpc(environmentId, "computer_use_permissions", JSONObject()) as? CoreValueResult.Success)?.let { res ->
        val (cuaEnabled, _) = ServerControlsWireCodec.parseComputerUseReadiness(res.value)
        if (cuaEnabled != null) {
            controls = controls.copy(enableCua = cuaEnabled)
        }
    }
    // Hydrate disabled built-in and global skills from canonical `rescan_global_skills`.
    (loadGlobalAndBuiltInSkillsImpl(environmentId) as? M4CResult.Success)?.let { res ->
        val disabledBuiltIn = res.value.skills.filter { it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
        val disabledGlobal = res.value.skills.filter { !it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
        controls = controls.copy(
            disabledBuiltInSkills = disabledBuiltIn,
            disabledGlobalSkills = disabledGlobal,
        )
    }
    LiveSettingsSuiteBeta16Cache.confirmedControlsByEnv[environmentId] = controls
    return M4CResult.Success(controls)
}

internal suspend fun LiveSettingsSuiteService.loadComputerUseReadinessImpl(
    environmentId: String,
): M4CResult<ServerControlsComputerUseReadiness> =
    when (val res = performScopedRpc(environmentId, "computer_use_permissions", JSONObject())) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> {
            val (_, readiness) = ServerControlsWireCodec.parseComputerUseReadiness(res.value)
            M4CResult.Success(readiness)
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
        val base = LiveSettingsSuiteBeta16Cache.confirmedControlsByEnv[environmentId]
            ?: ServerControlsWireCodec.decodeFromHostSettings(runtime.frames.hostSettingsFor(environmentId))
        var next = ServerControlsWireCodec.applyPatch(base, patch)
        runCatching { JSONObject(raw) }.getOrNull()?.let { root ->
            val settingsObj = root.optJSONObject("settings") ?: root
            next = ServerControlsWireCodec.decodeFromHostSettings(settingsObj, fallback = next)
        }
        LiveSettingsSuiteBeta16Cache.confirmedControlsByEnv[environmentId] = next
        M4CResult.Success(next)
    }
}

internal suspend fun LiveSettingsSuiteService.loadGlobalAndBuiltInSkillsImpl(
    environmentId: String,
): M4CResult<SettingsSkillsSnapshot> {
    val params = JSONObject().put("includeBuiltIn", true)
    return when (val res = performScopedRpc(environmentId, "rescan_global_skills", params)) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> M4CResult.Success(
            ServerControlsWireCodec.parseSkillsInventory(environmentId, res.value),
        )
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
        // Keep preview skills in sync with disabled skill lists.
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
