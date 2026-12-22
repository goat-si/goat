package si.goat.mobile.features.settings

import android.content.Intent
import android.net.Uri
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.bots.parseBotModelSelectionJson
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.settings.bot.BotChannelOutcome
import si.goat.mobile.features.settings.pages.SettingsMutation
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap

/**
 * The live service of the client the app shows now. Preview and demo clients resolve to null, so a settings screen
 * drawn for them can never send anything to a paired computer.
 */
internal object AttachedLiveSettings {
    @Volatile private var client: WeakReference<GoatCoreClient>? = null
    @Volatile private var live: WeakReference<LiveSettingsSuiteService>? = null

    val service: LiveSettingsSuiteService?
        get() = when (val attached = client?.get()) {
            null -> null
            is CutoverGatedGoatCoreClient, is HotShellOverlayGoatCoreClient -> live?.get()
            else -> attached.settingsSuite as? LiveSettingsSuiteService
        }

    fun register(service: LiveSettingsSuiteService) { live = WeakReference(service) }
    fun onClientAttached(attached: GoatCoreClient) { client = WeakReference(attached) }
}

internal fun LiveSettingsSuiteService.openBrowserUrl(url: String): Boolean =
    browserUrlLauncher?.let { runCatching { it(url) }.getOrDefault(false) } ?: contextProvider()?.let { ctx ->
        runCatching {
            ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        }.getOrDefault(false)
    } ?: false

/** Starts a channel sign-in. The reloaded snapshot shows a connection only once the computer reports one. */
internal suspend fun LiveSettingsSuiteService.connectChannelImpl(envId: String?, platformName: String): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val platform = SettingsChannelPlatform.entries.firstOrNull { it.name.equals(platformName, ignoreCase = true) }
        ?: return M4CResult.Failure(M4CServiceError.NotFound("Channel platform"))
    return when (val started = channels.connect(target, platform)) {
        is BotChannelOutcome.Ok -> loadSnapshot()
        is BotChannelOutcome.Failed -> M4CResult.Failure(
            M4CServiceError.ValidationFailed(started.hostMessage ?: contextProvider()?.getString(started.reason.text) ?: started.reason.name),
        )
    }
}

internal fun LiveSettingsSuiteService.buildUpdateBotProfileCallImpl(
    envId: String?,
    mutation: SettingsMutation.UpdateBotProfile,
): LiveSettingsSuiteService.PlannedHostRpc {
    val botId = resolvedMainBotId(envId)
    val instructions = mutation.instructions?.take(LiveSettingsSuiteService.MAX_BOT_INSTRUCTIONS_CHARS)
    val params = JSONObject().put("botId", botId).put("name", mutation.name).put("purpose", mutation.purpose)
    instructions?.let { params.put("instructions", it) }
    return LiveSettingsSuiteService.PlannedHostRpc("update_bot", params) {
        if (instructions != null) cachedBotInstructionsByKey[botCacheKey(envId, botId)] = instructions
    }
}

internal fun LiveSettingsSuiteService.isRemotePoolHubListBotsAllowed(
    transportEnvId: String?,
    machineRef: JSONObject?,
): Boolean {
    val transport = transportEnvId?.takeIf { it.isNotBlank() } ?: return false
    val targetNodeId = machineRef?.optString("nodeId")?.trim()?.takeIf { it.isNotEmpty() } ?: return false
    if (targetNodeId == transport) return false
    val status = runtime.frames.fleetState.hostStatus(transport) ?: return false
    val owner = status.poolOwner ?: return false
    if (!owner.isReady || owner.nodeId != targetNodeId) return false
    val main = status.poolMain
    if (main != null) {
        if (main.nodeId != targetNodeId) return false
        if (owner.roster.isNotEmpty() && main.botId !in owner.roster.values && !owner.roster.containsKey(main.botId)) {
            return false
        }
    }
    return true
}

internal suspend fun LiveSettingsSuiteService.hydrateBotsFromHostImpl(envId: String) {
    // phone_policy.rs:178 marks ListBots as LocalUiOnly; phone.rs:964 + phone_roster.rs:413
    // admit ONLY remote Ready Pool Hub ListBots { machine: Some(hub) }. Never dispatch
    // list_bots locally or to non-Hub remote peers.
    val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
    if (!isRemotePoolHubListBotsAllowed(transportEnv, machineRef)) {
        runtime.frames.botRoster.machines.value[envId]?.profiles?.values?.forEach { profile ->
            profile.session.takeIf { it.isNotBlank() }?.let { cachedBotSessionThreadByKey[botCacheKey(envId, profile.entry.id)] = it }
        }
        if (machineRef == null) hydratedBotEnvs.add(envId)
        return
    }
    val botsRes = performScopedRpc(envId, "list_bots", JSONObject())
    if (botsRes is CoreValueResult.Success) {
        val arr = runCatching { JSONObject(botsRes.value) }.getOrNull()?.optJSONArray("bots") ?: return
        arr.mapObjects { botObj -> ingestBotObjectImpl(envId, botObj); Unit }
        hydratedBotEnvs.add(envId)
    }
}

internal fun LiveSettingsSuiteService.ingestBotObjectImpl(envId: String?, botObj: JSONObject) {
    val botId = botObj.optNonBlank("botId", "id").ifBlank { return }
    val key = botCacheKey(envId, botId)
    if (botObj.has("approvedFallbacks")) {
        cachedFallbacksByBot[key] = LiveSettingsSuiteParsers.parseBotFallbackEntries(botObj.optJSONArray("approvedFallbacks"))
    }
    botObj.optJSONObject("fastRouting")?.let { cachedBotFastRoutingByKey[key] = !it.optBoolean("enabled", false) }
    if (botObj.has("excludeSharedMemory")) {
        cachedBotExcludeSharedMemoryByKey[key] = botObj.optBoolean("excludeSharedMemory", false)
    }
    if (botObj.has("instructions")) {
        cachedBotInstructionsByKey[key] = if (botObj.isNull("instructions")) "" else botObj.optString("instructions", "")
    }
    botObj.optNullableString("sessionThreadId")?.let { cachedBotSessionThreadByKey[key] = it }
}

internal suspend fun LiveSettingsSuiteService.applyResetBotSessionImpl(
    envId: String?,
    botId: String,
): M4CResult<SettingsSuiteSnapshot> {
    var sessionThreadId = resolveBotSessionThreadIdImpl(envId, botId)
    if (sessionThreadId.isNullOrBlank() && envId != null) {
        hydrateBotsFromHostImpl(envId)
        sessionThreadId = resolveBotSessionThreadIdImpl(envId, botId)
    }
    if (sessionThreadId.isNullOrBlank()) return M4CResult.Failure(M4CServiceError.NotFound("Bot session thread"))
    val rawTid = HostScopedThreadId.parse(sessionThreadId, envId ?: "").threadId
    return rpcOrFail(envId, "clear_session", JSONObject().put("threadId", rawTid)) { loadSnapshot() }
}

internal fun LiveSettingsSuiteService.resolveBotSessionThreadIdImpl(envId: String?, botId: String): String? {
    if (!envId.isNullOrBlank()) {
        runtime.frames.botRoster.machines.value[envId]?.profiles?.get(botId)?.session?.takeIf { it.isNotBlank() }?.let { return it }
        cachedBotSessionThreadByKey[botCacheKey(envId, botId)]?.takeIf { it.isNotBlank() }?.let { return it }
    }
    val bots = runtime.workspaceFlow.value.bots
    return bots.firstOrNull { it.id == botId && (envId == null || it.rosterEnvironmentId == envId) }?.sessionThreadId?.takeIf { it.isNotBlank() }
        ?: bots.firstOrNull { it.id == botId }?.sessionThreadId?.takeIf { it.isNotBlank() }
}

internal fun LiveSettingsSuiteService.currentBotProviderImpl(envId: String?, botId: String): String {
    val profile = envId?.let { runtime.frames.botRoster.machines.value[it]?.profiles?.get(botId) }
    parseBotModelSelectionJson(profile?.modelJson)?.instanceId?.takeIf { it.isNotBlank() }?.let { return it }
    return runtime.workspaceFlow.value.bots.firstOrNull { it.id == botId }?.defaultProviderInstanceId.orEmpty()
}

internal suspend fun LiveSettingsSuiteService.buildAddBackupModelCallImpl(
    envId: String?,
    id: String,
    model: String,
    provider: String,
    explicitFromProvider: String? = null,
): LiveSettingsSuiteService.PlannedHostRpc {
    if (envId != null && envId !in hydratedBotEnvs && runtime.isConnected(envId)) hydrateBotsFromHostImpl(envId)
    val botId = resolvedMainBotId(envId)
    val cacheKey = botCacheKey(envId, botId)
    val fromProvider = explicitFromProvider?.takeIf { it.isNotBlank() } ?: currentBotProviderImpl(envId, botId)
    val deduped = cachedFallbacksByBot[cacheKey].orEmpty().filterNot {
        it.id == id || (it.provider.equals(provider, ignoreCase = true) && it.model == model)
    }
    val entry = BotFallbackEntry(
        id = id.ifBlank { "$provider:$model" },
        model = model,
        provider = provider,
        fromProvider = fromProvider.takeIf { it.isNotBlank() && !it.equals(provider, ignoreCase = true) },
        consentedAt = si.goat.mobile.core.rpc.LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs()),
    )
    val updated = deduped + entry
    return LiveSettingsSuiteService.PlannedHostRpc(
        method = "update_bot",
        params = JSONObject().put("botId", botId).put("approvedFallbacks", LiveSettingsSuiteParsers.encodeApprovedFallbacks(updated, runtime.clockMs())),
        onSuccess = { raw -> commitFallbacksAfterUpdateImpl(envId, cacheKey, updated, raw) },
    )
}

internal suspend fun LiveSettingsSuiteService.buildRemoveBackupModelCallImpl(
    envId: String?,
    idOrModel: String,
): LiveSettingsSuiteService.PlannedHostRpc {
    if (envId != null && envId !in hydratedBotEnvs && runtime.isConnected(envId)) hydrateBotsFromHostImpl(envId)
    val botId = resolvedMainBotId(envId)
    val cacheKey = botCacheKey(envId, botId)
    val remaining = cachedFallbacksByBot[cacheKey].orEmpty().filterNot { it.id == idOrModel || it.model == idOrModel }
    return LiveSettingsSuiteService.PlannedHostRpc(
        method = "update_bot",
        params = JSONObject().put("botId", botId).put("approvedFallbacks", LiveSettingsSuiteParsers.encodeApprovedFallbacks(remaining, runtime.clockMs())),
        onSuccess = { raw -> commitFallbacksAfterUpdateImpl(envId, cacheKey, remaining, raw) },
    )
}

private fun LiveSettingsSuiteService.commitFallbacksAfterUpdateImpl(
    envId: String?,
    cacheKey: String,
    fallbackExpected: List<BotFallbackEntry>,
    rawResponse: String,
) {
    val botObj = runCatching { JSONObject(rawResponse) }.getOrNull()?.optJSONObject("bot")
    if (botObj != null && botObj.has("approvedFallbacks")) ingestBotObjectImpl(envId, botObj)
    else cachedFallbacksByBot[cacheKey] = fallbackExpected
}

internal suspend fun LiveSettingsSuiteService.refreshConnectorsImpl(envId: String) {
    val snapPair = performHostHttp(envId, "GET", "/api/connectors/snapshot")
    if (snapPair != null && snapPair.first in 200..299) {
        runCatching { JSONObject(snapPair.second) }.getOrNull()?.let { root ->
            val allBotAccess = fetchAllBotConnectorAccessImpl(envId)
            if (allBotAccess.isNotEmpty()) cachedBotConnectorAccessByEnv[envId] = allBotAccess
            val activeBotId = selectedConnectorBotIdByEnv[envId] ?: resolvedMainBotId(envId)
            val botAccessMap = cachedBotConnectorAccessByEnv[envId]?.get(activeBotId)
                ?: cachedBotConnectorAccessByEnv[envId]?.get(resolvedMainBotId(envId))
                ?: emptyMap()
            val (connectors, approvals, surfaceHashes) = LiveSettingsSuiteParsers.parseConnectorsSnapshot(root, botAccessMap)
            cachedConnectorsByEnv[envId] = connectors
            cachedApprovalsByEnv[envId] = approvals
            val hashMap = cachedConnectorSurfaceHashByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }
            hashMap.clear()
            hashMap.putAll(surfaceHashes)
            return
        }
    }
    val mcpObj = runtime.frames.hostSettingsFor(envId)?.optJSONObject("mcpServers") ?: return
    val list = buildList {
        val keys = mcpObj.keys()
        while (keys.hasNext()) {
            val name = keys.next()
            val entry = mcpObj.optJSONObject(name) ?: continue
            val enabled = entry.optBoolean("enabled", true)
            add(
                SettingsConnector(
                    id = name,
                    name = entry.optString("displayName").ifBlank { name },
                    status = if (enabled) SettingsConnectorStatus.CONNECTED else SettingsConnectorStatus.DISABLED,
                    access = LiveSettingsSuiteParsers.parseConnectorAccess(entry.optString("access"), enabled),
                    enabled = enabled,
                ),
            )
        }
    }
    if (list.isNotEmpty()) cachedConnectorsByEnv[envId] = list
}

private suspend fun LiveSettingsSuiteService.fetchAllBotConnectorAccessImpl(
    envId: String,
): Map<String, Map<String, SettingsConnectorAccess>> {
    val botsPair = performHostHttp(envId, "GET", "/api/connectors/bots")?.takeIf { it.first in 200..299 } ?: return emptyMap()
    val root = runCatching { JSONObject(botsPair.second) }.getOrNull() ?: return emptyMap()
    val perBot = LinkedHashMap<String, Map<String, SettingsConnectorAccess>>()
    root.optJSONArray("bots").mapObjects { b ->
        val id = b.optString("botId").ifBlank { return@mapObjects null }
        val grants = b.optJSONObject("connectors")?.optJSONObject("connectors") ?: return@mapObjects null
        val map = LinkedHashMap<String, SettingsConnectorAccess>()
        val keys = grants.keys()
        while (keys.hasNext()) {
            val connId = keys.next()
            val rawAccess = grants.optJSONObject(connId)?.optString("access").orEmpty()
            if (rawAccess.isNotBlank()) map[connId] = LiveSettingsSuiteParsers.parseConnectorAccess(rawAccess, rawAccess != "off")
        }
        perBot[id] = map
    }
    return perBot
}

internal suspend fun LiveSettingsSuiteService.applyConnectorApprovalImpl(
    envId: String?,
    approvalId: String,
    approve: Boolean,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    var existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
    if (existing == null || existing.approvalHash.isBlank()) {
        refreshConnectorsImpl(target)
        existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
    }
    return postConnectorHttp(
        target,
        "/api/connectors/approvals/approve",
        JSONObject().put("approvalId", approvalId).put("approvalHash", existing?.approvalHash.orEmpty()).put("approve", approve),
        "Could not submit connector approval.",
    ) {
        cachedApprovalsByEnv[target] = cachedApprovalsByEnv[target].orEmpty().filterNot { it.id == approvalId }
        loadSnapshot()
    }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorAccessImpl(
    envId: String?,
    connectorId: String,
    access: SettingsConnectorAccess,
    explicitBotId: String? = null,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val wireAccess = when (access) {
        SettingsConnectorAccess.OFF -> "off"
        SettingsConnectorAccess.READ -> "read_only"
        SettingsConnectorAccess.READ_WRITE -> "read_write"
    }
    val botId = explicitBotId?.takeIf { it.isNotBlank() } ?: selectedConnectorBotIdByEnv[target] ?: resolvedMainBotId(target)
    if (!explicitBotId.isNullOrBlank()) selectedConnectorBotIdByEnv[target] = explicitBotId
    return postConnectorHttp(
        target,
        "/api/connectors/bot-scope",
        JSONObject().put("botId", botId).put("connectorId", connectorId).put("access", wireAccess),
        "Could not update connector access on this host.",
    ) {
        val existingByBot = LinkedHashMap(cachedBotConnectorAccessByEnv[target].orEmpty())
        existingByBot[botId] = LinkedHashMap(existingByBot[botId].orEmpty()).apply { put(connectorId, access) }
        cachedBotConnectorAccessByEnv[target] = existingByBot
        cachedConnectorsByEnv[target] = cachedConnectorsByEnv[target].orEmpty().map { if (it.id == connectorId) it.copy(access = access) else it }
        loadSnapshot()
    }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorToggleImpl(
    envId: String?,
    connectorId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        ?: run { refreshConnectorsImpl(target); cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId } }
    val nextEnabled = !(existing?.enabled ?: true)
    return postConnectorHttp(
        target,
        "/api/connectors/update",
        JSONObject().put("connectorId", connectorId).put("enabled", nextEnabled),
        "Could not update connector state.",
    ) {
        cachedConnectorsByEnv[target] = cachedConnectorsByEnv[target].orEmpty().map { c ->
            if (c.id == connectorId) c.copy(enabled = nextEnabled, status = if (nextEnabled) SettingsConnectorStatus.CONNECTED else SettingsConnectorStatus.DISABLED) else c
        }
        loadSnapshot()
    }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorReconsentOrOAuthImpl(
    envId: String?,
    connectorId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        ?: run { refreshConnectorsImpl(target); cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId } }
    if (existing != null && existing.status != SettingsConnectorStatus.NEEDS_RECONSENT && existing.oauthSupported) {
        return applyConnectorOAuthLoginImpl(target, connectorId)
    }
    var surfaceHash = cachedConnectorSurfaceHashByEnv[target]?.get(connectorId).orEmpty()
    if (surfaceHash.isBlank()) {
        refreshConnectorsImpl(target)
        surfaceHash = cachedConnectorSurfaceHashByEnv[target]?.get(connectorId).orEmpty()
    }
    if (surfaceHash.isBlank()) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed("Connector surface hash is unavailable; refresh connectors and try again."))
    }
    return postConnectorHttp(
        target,
        "/api/connectors/update",
        JSONObject().put("connectorId", connectorId).put("reconsent", true).put("expectedSurfaceHash", surfaceHash),
        "Could not re-consent connector.",
    ) { loadSnapshot() }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorOAuthLoginImpl(
    envId: String?,
    connectorId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val scheme = BuildConfig.APP_SCHEME.trim().takeIf { it in CONNECTOR_MOBILE_SCHEMES }
    val body = JSONObject().put("server", connectorId).put("returnToMobileApp", scheme != null).apply {
        if (scheme != null) put("mobileScheme", scheme)
    }
    return postConnectorHttp(
        target,
        "/api/connectors/oauth/login",
        body,
        fallbackForStatus = { status ->
            if (status == 412) "Configure GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI on your computer or complete OAuth on GOAT Desktop and use the manual callback fallback."
            else "Could not start connector OAuth sign-in."
        },
    ) { raw ->
        val authUrl = runCatching { JSONObject(raw) }.getOrNull()?.optNullableString("authorizationUrl")?.takeIf { it.startsWith("https://") }
            ?: return@postConnectorHttp M4CResult.Failure(M4CServiceError.ValidationFailed("Host did not return a valid OAuth sign-in URL."))
        cachedConnectorOAuthUrlById[connectorId] = authUrl
        if (!openBrowserUrl(authUrl)) {
            M4CResult.Failure(
                M4CServiceError.ValidationFailed("Could not open a browser for connector sign-in. Complete OAuth on GOAT Desktop or use the manual callback fallback."),
            )
        } else loadSnapshot()
    }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorOAuthCompleteImpl(
    envId: String?,
    state: String,
    code: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val trimmedState = state.trim()
    val trimmedCode = code.trim()
    if (trimmedState.isEmpty() || trimmedCode.isEmpty()) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed("OAuth state and authorization code are required."))
    }
    return postConnectorHttp(
        target,
        "/api/connectors/oauth/complete",
        JSONObject().put("state", trimmedState).put("code", trimmedCode),
        "Could not complete connector OAuth callback.",
    ) { loadSnapshot() }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorVaultSecretImpl(
    envId: String?,
    connectorId: String,
    slotName: String,
    value: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val trimmedSlot = slotName.trim()
    if (trimmedSlot.isEmpty() || value.isEmpty()) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed("Secret slot name and value are required."))
    }
    return postConnectorHttp(
        target,
        "/api/connectors/vault-secret",
        JSONObject().put("connectorId", connectorId).put("slotName", trimmedSlot).put("value", value),
        "Could not save connector secret to host vault.",
    ) { loadSnapshot() }
}

private suspend fun LiveSettingsSuiteService.postConnectorHttp(
    envId: String,
    path: String,
    body: JSONObject,
    defaultError: String = "Connector request failed.",
    fallbackForStatus: (Int) -> String = { defaultError },
    onSuccess: suspend (String) -> M4CResult<SettingsSuiteSnapshot>,
): M4CResult<SettingsSuiteSnapshot> {
    val httpRes = performHostHttp(envId, "POST", path, body)
        ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
    if (httpRes.first !in 200..299) {
        return M4CResult.Failure(
            if (httpRes.first == 503) M4CResult.Failure(M4CServiceError.Offline(LiveSettingsSuiteParsers.extractHttpError(httpRes.second, "Could not reach connector host."))).error
            else M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(httpRes.second, fallbackForStatus(httpRes.first))),
        )
    }
    return onSuccess(httpRes.second)
}

private val CONNECTOR_MOBILE_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev")
