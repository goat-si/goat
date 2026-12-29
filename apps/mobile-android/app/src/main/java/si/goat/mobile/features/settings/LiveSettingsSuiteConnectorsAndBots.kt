package si.goat.mobile.features.settings

import android.content.Intent
import android.net.Uri
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.GoatCoreClientWrapper
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.parseBotModelSelectionJson
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.prs.EarlierPullRequestRouting
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.bot.BotChannelOutcome
import si.goat.mobile.features.settings.bot.BotConnectorBindings
import si.goat.mobile.features.settings.bot.BotProfileDraft
import si.goat.mobile.features.settings.bot.CONNECTOR_MOBILE_SCHEMES
import si.goat.mobile.features.settings.bot.ChannelSupport
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.settings.bot.FAST_REPLIES_UNKNOWN
import si.goat.mobile.features.settings.bot.SettingsApprovalScope
import si.goat.mobile.features.settings.bot.SettingsBotAlerts
import si.goat.mobile.features.settings.bot.addBackupModelCall
import si.goat.mobile.features.settings.bot.botHasPatch
import si.goat.mobile.features.settings.bot.channelsHomeComputer
import si.goat.mobile.features.settings.bot.connectorAccessOf
import si.goat.mobile.features.settings.bot.isGoogleWorkspaceConnector
import si.goat.mobile.features.settings.bot.keepBackupModels
import si.goat.mobile.features.settings.bot.removeBackupModelCall
import si.goat.mobile.features.settings.bot.syncLiveBotSettings
import si.goat.mobile.features.settings.pages.ComputerThemeChoice
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.bot.ConnectorDetailsStore
import si.goat.mobile.features.settings.bot.ConnectorDetails
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsLoad

/**
 * The live service of the client the app shows now. Preview and demo clients resolve to null, so a settings screen
 * drawn for them can never send anything to a paired computer.
 */
internal object AttachedLiveSettings {
    @Volatile private var client: WeakReference<GoatCoreClient>? = null
    @Volatile private var live: WeakReference<LiveSettingsSuiteService>? = null
    private val _registrations = MutableStateFlow(0L)
    val registrations: StateFlow<Long> = _registrations.asStateFlow()

    private fun unwrapLive(root: GoatCoreClient?): LiveSettingsSuiteService? {
        var current = root
        var depth = 0
        while (current is GoatCoreClientWrapper && depth < 8) {
            current = current.wrappedCoreClient
            depth += 1
        }
        return current?.settingsSuite as? LiveSettingsSuiteService
    }

    val service: LiveSettingsSuiteService?
        get() = when (val attached = client?.get()) {
            null -> null
            is GoatCoreClientWrapper -> unwrapLive(attached)
            else -> attached.settingsSuite as? LiveSettingsSuiteService
        }

    /** The live service that [wrapper], the attached client's own settings service, stands in front of. */
    fun behind(wrapper: SettingsSuiteService): LiveSettingsSuiteService? {
        val attached = client?.get()
        if (attached !is GoatCoreClientWrapper) return null
        return if (attached.settingsSuite === wrapper) unwrapLive(attached) else null
    }

    val roster: GoatBotRosterClient? get() = if (service == null) null else client?.get() as? GoatBotRosterClient

    fun register(service: LiveSettingsSuiteService) {
        live = WeakReference(service)
        _registrations.update { it + 1L }
    }
    fun onClientAttached(attached: GoatCoreClient) {
        client = WeakReference(attached)
        _registrations.update { it + 1L }
    }
    fun notifyResolved() { _registrations.update { it + 1L } }
}

/** Keeps "Use computer theme" across launches: the Rust preference store starts empty every time. */
internal fun LiveSettingsSuiteService.saveComputerThemeChoiceImpl(follow: Boolean) {
    localPrefsStore.putToggle(SettingsControlIds.APPEARANCE_SYNC_COMPUTER, follow)
    preferencesStore.applyPatchJson(JSONObject().put("syncHostTheme", follow).toString())
    ComputerThemeChoice.set(follow)
}

internal fun LiveSettingsSuiteService.restoreComputerThemeChoiceImpl() {
    val saved = localPrefsStore.snapshot().first[SettingsControlIds.APPEARANCE_SYNC_COMPUTER] ?: return
    if (preferencesStore.snapshot().syncHostTheme != saved) {
        preferencesStore.applyPatchJson(JSONObject().put("syncHostTheme", saved).toString())
    }
}

internal fun LiveSettingsSuiteService.openBrowserUrl(url: String): Boolean =
    browserUrlLauncher?.let { runCatching { it(url) }.getOrDefault(false) } ?: contextProvider()?.let { ctx ->
        runCatching {
            ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        }.getOrDefault(false)
    } ?: false

/** Reads the channel list from the bot's own computer, whichever computer the page shows. */
internal suspend fun LiveSettingsSuiteService.refreshChannelsImpl() {
    val home = channelsHomeComputer()?.takeIf { it.direct } ?: return
    // Any other computer is asked, and one without the command just refuses it.
    if (channels.supportOf(home.environmentId) == ChannelSupport.SLACK_ONLY) return
    val request = JSONObject().put("request", JSONObject().put("op", "list_connections"))
    val answer = performScopedRpc(home.environmentId, "bot_channel", request) as? CoreValueResult.Success ?: return
    LiveSettingsSuiteParsers.parseChannelsResponse(answer.value)?.let { cachedChannelsByEnv[home.environmentId] = it }
}

/** Starts a channel sign-in. The reloaded snapshot shows a connection only once the computer reports one. */
internal suspend fun LiveSettingsSuiteService.connectChannelImpl(platformName: String): M4CResult<SettingsSuiteSnapshot> {
    val target = channelsHomeComputer()?.takeIf { it.direct }?.environmentId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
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

/** The computer whose bot and alert settings the GOAT Bot page shows and changes. */
internal fun LiveSettingsSuiteService.botPageEnvironmentImpl(targetEnvId: String?): String? {
    val hosts = runtime.workspaceFlow.value.hosts
    val home = chosenHomeEnvId ?: targetEnvId ?: hosts.firstOrNull { it.isOnline || runtime.isConnected(it.id) }?.id ?: hosts.firstOrNull()?.id
    home?.let(::syncLiveBotSettings)
    return home
}

/** True for a change made to the bots that the GOAT Bot page shows, so it belongs to [botPageEnvironmentImpl]. */
internal val SettingsMutation.isAboutBotPageBots: Boolean
    get() = when (this) {
        is SettingsMutation.SelectBotModel, is SettingsMutation.AddBackupModel, is SettingsMutation.RemoveBackupModel, is SettingsMutation.UpdateBotProfile -> true
        is SettingsMutation.Choose -> id == SettingsControlIds.GOAT_BOT_MODEL_PICKER
        is SettingsMutation.Toggle -> id.startsWith(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX)
        is SettingsMutation.Act -> BOT_PAGE_ACTIONS.any(id::startsWith)
        is SettingsMutation.RunConfirmed ->
            confirmation is SettingsConfirmation.AllowBackupModel || confirmation is SettingsConfirmation.ArchiveBot || confirmation is SettingsConfirmation.ResetBotMemory
        else -> false
    }

private val BOT_PAGE_ACTIONS = listOf(
    SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX, SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX,
    SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX, SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX,
)

internal suspend fun LiveSettingsSuiteService.applyPullRequestRoutingImpl(environmentId: String, index: Int): M4CResult<SettingsSuiteSnapshot> {
    val routing = PullRequestRouting.entries.getOrNull(index) ?: return loadSnapshot()
    return runtime.pullRequestRouting.set(environmentId, routing).toM4cFailureOrNull() ?: M4CResult.Success(buildSnapshotImpl())
}

/** The routing choices that Settings kept until Beta .33 and no pull request call read. */
internal fun LiveSettingsSuiteService.earlierPullRequestRoutingImpl() = object : EarlierPullRequestRouting {
    override fun choice(environmentId: String): PullRequestRouting? =
        localPrefsStore.snapshot().second[PR_ROUTING_CONTROL_PREFIX + environmentId]?.let(PullRequestRouting.entries::getOrNull)

    override fun forget(environmentId: String) = localPrefsStore.removeChoice(PR_ROUTING_CONTROL_PREFIX + environmentId)
}

/**
 * The fast reply settings the computer reports for a bot; empty when it has none. Null when this phone cannot know them:
 * a computer that relays its Hub's bots leaves them out (phone_roster.rs trimmed_profile).
 */
internal fun LiveSettingsSuiteService.fastRoutingImpl(envId: String?, botId: String): JSONObject? {
    if (envId == null || !runtime.isDirectlyConnected(envId)) return null
    val profile = runtime.frames.botRoster.machines.value[envId]?.profiles?.get(botId) ?: return null
    // A confirmed change counts until the computer sends the bot again.
    confirmedFastRoutingByKey[botCacheKey(envId, botId)]?.let { (seen, config) -> if (seen === profile) return config }
    return profile.fastRouting ?: JSONObject()
}

/** Turns fast replies on or off. The computer replaces the whole setting, so everything else in it is sent back as it was. */
internal suspend fun LiveSettingsSuiteService.applyFastRepliesImpl(envId: String?, enabled: Boolean): M4CResult<SettingsSuiteSnapshot> {
    val home = botPageEnvironmentImpl(envId)
    val botId = resolvedMainBotId(home)
    val current = fastRoutingImpl(home, botId)
    if (home == null || current == null) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed(FAST_REPLIES_UNKNOWN))
    }
    val next = JSONObject(current.toString()).put("enabled", enabled)
    return rpcOrFail(home, "update_bot", JSONObject().put("botId", botId).put("fastRouting", next)) {
        runtime.frames.botRoster.machines.value[home]?.profiles?.get(botId)?.let { confirmedFastRoutingByKey[botCacheKey(home, botId)] = it to next }
        loadSnapshot()
    }
}

/** Replaces the main bot's cache settings as a whole, so [policy] carries the parts the person did not touch. */
internal suspend fun LiveSettingsSuiteService.saveCachePolicyImpl(envId: String, policy: JSONObject): M4CResult<Unit> =
    translated(envId, rpcOrFail(envId, "update_bot", JSONObject().put("botId", resolvedMainBotId(envId)).put("cachePolicy", policy)) { M4CResult.Success(Unit) })

internal fun LiveSettingsSuiteService.botAlertsImpl(envId: String?): SettingsBotAlerts? {
    val settings = envId?.let { runtime.frames.hostSettingsFor(it) }
    if (envId != null) confirmedBotAlertsByEnv[envId]?.let { (seen, choice) -> if (seen === settings) return choice }
    return SettingsBotAlerts.entries.firstOrNull { it.wire == settings?.optString("goatBotAlerts") }
}

internal suspend fun LiveSettingsSuiteService.applyBotAlertsImpl(envId: String?, index: Int): M4CResult<SettingsSuiteSnapshot> {
    val home = botPageEnvironmentImpl(envId) ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val choice = SettingsBotAlerts.entries.getOrNull(index) ?: return loadSnapshot()
    return rpcOrFail(home, "update_settings", JSONObject().put("goatBotAlerts", choice.wire)) {
        // The choice counts until the computer sends its settings again.
        confirmedBotAlertsByEnv[home] = runtime.frames.hostSettingsFor(home) to choice
        loadSnapshot()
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
            profile.instructions?.let { cachedBotInstructionsByKey[botCacheKey(envId, profile.entry.id)] = it }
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
    botObj.optJSONArray("approvedFallbacks")?.let { keepBackupModels(key, it) }
    if (botObj.has("excludeSharedMemory")) {
        cachedBotExcludeSharedMemoryByKey[key] = botObj.optBoolean("excludeSharedMemory", false)
    }
    if (botObj.has("instructions")) {
        cachedBotInstructionsByKey[key] = if (botObj.isNull("instructions")) "" else botObj.optString("instructions", "")
    }
    botObj.optNullableString("sessionThreadId")?.let { cachedBotSessionThreadByKey[key] = it }
}

internal fun LiveSettingsSuiteService.text(id: Int, fallback: String): String = contextProvider()?.getString(id) ?: fallback

/** The client's own words for an unreachable computer are English only, so the translated text replaces them. */
private fun <T> LiveSettingsSuiteService.translated(envId: String, result: M4CResult<T>): M4CResult<T> =
    if (result is M4CResult.Failure && result.error is M4CServiceError.Offline && !runtime.isConnected(envId)) {
        M4CResult.Failure(M4CServiceError.Offline(text(R.string.b21_channels_error_unreachable, "Couldn't reach the computer. Try again.")))
    } else result

/** The main bot as the live roster has it. Anything the computer has not sent stays null, so the editor cannot replace it. */
internal fun LiveSettingsSuiteService.mainBotDraftImpl(envId: String, prefs: SettingsGoatBotPrefs): BotProfileDraft {
    val botId = resolvedMainBotId(envId)
    val profile = runtime.frames.botRoster.machines.value[envId]?.profiles?.get(botId)
    val entry = profile?.entry
    // The list a computer relays for its Hub leaves these out (phone_roster.rs trimmed_profile), so there absence is no answer.
    val full = profile?.takeIf { runtime.isDirectlyConnected(envId) }
    return BotProfileDraft(
        name = prefs.mainBotName, purpose = prefs.mainBotPurpose, instructions = full?.instructions, faceKnown = entry != null,
        avatar = entry?.avatar?.ifBlank { null } ?: "goat", color = entry?.avatarColor,
        imageUrl = entry?.avatarImageUrl, imageCrop = entry?.avatarCrop,
        runtimeMode = full?.runtimeMode, finalConfirm = full?.finalConfirm, tools = full?.tools,
        workMachineId = full?.defaultWorkMachineId,
    )
}

/** Saves the changed profile fields and succeeds only when the bot that comes back has them. */
internal suspend fun LiveSettingsSuiteService.saveMainBotImpl(envId: String, patch: JSONObject): M4CResult<Unit> {
    val params = JSONObject(patch.toString()).put("botId", resolvedMainBotId(envId))
    val result = rpcOrFail(envId, "update_bot", params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull()
        val bot = root?.optJSONObject("bot") ?: root?.optJSONObject("value")?.optJSONObject("bot")
        bot?.let { ingestBotObjectImpl(envId, it) }
        if (bot != null && botHasPatch(bot, patch)) M4CResult.Success(Unit)
        else M4CResult.Failure(M4CServiceError.ValidationFailed(text(R.string.b21_bot_not_confirmed, "The computer did not confirm every change.")))
    }
    return translated(envId, result)
}

internal suspend fun LiveSettingsSuiteService.saveHostSettingImpl(envId: String, key: String, value: Any): M4CResult<Unit> =
    translated(envId, rpcOrFail(envId, "update_settings", JSONObject().put(key, value)) { M4CResult.Success(Unit) })

/** Saves the default machine, then reads the settings back: an older computer accepts the request and ignores it. */
internal suspend fun LiveSettingsSuiteService.saveDefaultMachineImpl(envId: String, value: String): M4CResult<Unit> {
    val sent = saveHostSettingImpl(envId, DEFAULT_MACHINE_KEY, value)
    if (sent !is M4CResult.Success) return sent
    val subId = runtime.subscribeOnHostWithId("ws:settings:default-machine:$envId:${freshCid()}", envId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_SETTINGS, null)
    try {
        repeat(SETTINGS_CONFIRM_POLLS) {
            if (runtime.frames.hostSettingsFor(envId)?.optString(DEFAULT_MACHINE_KEY) == value) return M4CResult.Success(Unit)
            delay(SETTINGS_CONFIRM_STEP_MS)
        }
    } finally {
        if (!subId.isNullOrBlank()) runtime.unsubscribeOnHost(envId, subId)
    }
    return M4CResult.Failure(M4CServiceError.ValidationFailed(text(R.string.b21_machine_not_saved, "The computer did not save the setting.")))
}

internal const val DEFAULT_MACHINE_KEY = "defaultExecutionMachine"
private const val SETTINGS_CONFIRM_POLLS = 50
private const val SETTINGS_CONFIRM_STEP_MS = 100L

/** One `proactive_action`. Only the computer this phone is connected to directly answers it. */
internal suspend fun LiveSettingsSuiteService.proactiveActionImpl(envId: String, action: JSONObject): M4CResult<JSONObject> {
    if (!runtime.isDirectlyConnected(envId)) {
        return M4CResult.Failure(M4CServiceError.Offline(text(R.string.b21_proactive_direct_only, "Connect to this computer directly first.")))
    }
    // A briefing may take longer than other requests (RN proactiveClient.ts runProactiveAction).
    val timeoutMs = if (action.optString("action") == "run_now") 30_000L else 15_000L
    return when (val result = runtime.performCanonicalRpc(envId, "proactive_action", JSONObject().put("action", action), freshCid(), timeoutMs)) {
        is CoreValueResult.Failure -> translated(envId, result.toM4c())
        is CoreValueResult.Success -> {
            val root = runCatching { JSONObject(result.value) }.getOrNull()
            val answer = root?.optJSONObject("proactive") ?: root?.optJSONObject("value")?.optJSONObject("proactive")
            if (answer != null) M4CResult.Success(answer)
            else M4CResult.Failure(M4CServiceError.ValidationFailed(text(R.string.b21_channels_error_unexpected, "The computer sent an unexpected answer.")))
        }
    }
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

internal fun LiveSettingsSuiteService.buildAddBackupModelCallImpl(
    envId: String?,
    id: String,
    model: String,
    provider: String,
    explicitFromProvider: String? = null,
): LiveSettingsSuiteService.PlannedHostRpc = addBackupModelCall(envId, model.ifBlank { id.substringAfter(':') }, provider, explicitFromProvider)

internal fun LiveSettingsSuiteService.buildRemoveBackupModelCallImpl(envId: String?, idOrModel: String): LiveSettingsSuiteService.PlannedHostRpc =
    removeBackupModelCall(envId, idOrModel)

/**
 * True for a computer this phone reaches through another one. The connector routes name no machine, so a request for it
 * would read and change the connectors of the computer in between.
 */
internal fun LiveSettingsSuiteService.isRelayedImpl(envId: String): Boolean = runtime.resolveTransportAndMachine(envId).second != null

/** Reads the connectors of one computer for the Settings pages, and returns the same answer for Connect apps. */
internal suspend fun LiveSettingsSuiteService.refreshConnectorsImpl(envId: String): ConnectAppsLoad {
    if (isRelayedImpl(envId)) {
        cachedConnectorsByEnv.remove(envId)
        cachedApprovalsByEnv.remove(envId)
        cachedConnectorGrantsByEnv.remove(envId)
        cachedConnectorsLoadFailedByEnv[envId] = true
        ConnectorDetailsStore.of(this).remove(envId)
        return ConnectAppsLoad.Relayed
    }
    val snapPair = performHostHttp(envId, "GET", "/api/connectors/snapshot")
    if (snapPair != null && snapPair.first in 200..299) {
        runCatching { JSONObject(snapPair.second) }.getOrNull()?.let { root ->
            fetchBotConnectorBindingsImpl(envId)?.let { cachedBotConnectorBindingsByEnv[envId] = it }
            val bindings = connectorBindingsImpl(envId, connectorBotIdImpl(envId))
            val parsed = LiveSettingsSuiteParsers.parseConnectorsSnapshot(root, bindings, googleDisconnectPurgeConfirmationUIImplemented)
            cachedConnectorsByEnv[envId] = parsed.connectors
            cachedApprovalsByEnv[envId] = parsed.approvals
            cachedConnectorGrantsByEnv[envId] = parsed.grants
            cachedConnectorsLoadFailedByEnv[envId] = false
            ConnectorDetailsStore.of(this).put(envId, ConnectorDetails.parse(root).copy(googleConnectionsOpen = parsed.apps.googleConnectionsOpen))
            val hashMap = cachedConnectorSurfaceHashByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }
            hashMap.clear()
            hashMap.putAll(parsed.surfaceHashes)
            return ConnectAppsLoad.Ready(parsed.apps)
        }
    }
    val unread = if (snapPair == null || snapPair.first == 503) ConnectAppsLoad.Offline
    else ConnectAppsLoad.Failed(LiveSettingsSuiteParsers.extractHttpError(snapPair.second, "").ifBlank { null })
    cachedConnectorsLoadFailedByEnv[envId] = true
    // The settings know nothing about health, so they never replace a list the computer sent before.
    if (cachedConnectorsByEnv[envId] != null && cachedConnectorSurfaceHashByEnv[envId] != null) return unread
    val mcpObj = runtime.frames.hostSettingsFor(envId)?.optJSONObject("mcpServers") ?: return unread
    val list = buildList {
        val keys = mcpObj.keys()
        while (keys.hasNext()) {
            val name = keys.next()
            val entry = mcpObj.optJSONObject(name) ?: continue
            val enabled = entry.optBoolean("enabled", true)
            val isGoogle = isGoogleWorkspaceConnector(name, url = entry.optNullableString("url"))
            add(
                SettingsConnector(
                    id = name,
                    name = entry.optString("displayName").ifBlank { name },
                    status = if (enabled) SettingsConnectorStatus.UNKNOWN else SettingsConnectorStatus.DISABLED,
                    access = connectorAccessOf(entry.optString("access")) ?: SettingsConnectorAccess.OFF,
                    accessKnown = connectorAccessOf(entry.optString("access")) != null,
                    enabled = enabled,
                    googleWorkspace = isGoogle,
                    // Without the connectors answer nothing says that Google apps are released.
                    unavailable = isGoogle,
                ),
            )
        }
    }
    if (list.isNotEmpty()) cachedConnectorsByEnv[envId] = list
    return unread
}

/** The bot whose access the Connectors page shows. */
internal fun LiveSettingsSuiteService.connectorBotIdImpl(envId: String): String = selectedConnectorBotIdByEnv[envId] ?: resolvedMainBotId(envId)

private fun LiveSettingsSuiteService.connectorBindingsImpl(envId: String, botId: String): BotConnectorBindings? =
    cachedBotConnectorBindingsByEnv[envId]?.get(botId)

/** Null when the computer did not answer, so bindings read before stay. */
private suspend fun LiveSettingsSuiteService.fetchBotConnectorBindingsImpl(envId: String): Map<String, BotConnectorBindings>? {
    val answer = performHostHttp(envId, "GET", "/api/connectors/bots")?.takeIf { it.first in 200..299 } ?: return null
    val bots = runCatching { JSONObject(answer.second) }.getOrNull()?.optJSONArray("bots") ?: return null
    return bots.mapObjects { bot -> bot.optNullableString("botId")?.let { it to BotConnectorBindings.parse(bot) } }.toMap()
}

/** Shows what another bot may do. Every connector is worked out again, so no level stays from the previous bot. */
internal fun LiveSettingsSuiteService.selectConnectorBotImpl(envId: String, botId: String) {
    selectedConnectorBotIdByEnv[envId] = botId
    val bindings = connectorBindingsImpl(envId, botId)
    cachedConnectorsByEnv.computeIfPresent(envId) { _, connectors ->
        connectors.map { it.copy(access = bindings?.accessFor(it.id) ?: SettingsConnectorAccess.OFF, accessKnown = bindings != null) }
    }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorApprovalImpl(
    envId: String?,
    approvalId: String,
    approve: Boolean,
    scope: SettingsApprovalScope = SettingsApprovalScope.ONCE,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    var existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
    if (existing == null || existing.approvalHash.isBlank()) {
        refreshConnectorsImpl(target)
        existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
    }
    if (approve && existing?.canApprove == false) return googleShutFailure()
    if (scope != SettingsApprovalScope.ONCE && scope !in existing?.allowedScopes.orEmpty()) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed("This approval does not offer that choice. Refresh and try again."))
    }
    val body = JSONObject().put("approvalId", approvalId).put("approvalHash", existing?.approvalHash.orEmpty()).put("approve", approve)
    if (scope != SettingsApprovalScope.ONCE) body.put("scope", scope.wire)
    return postConnectorHttp(
        target,
        "/api/connectors/approvals/approve",
        body,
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
        cachedBotConnectorBindingsByEnv.computeIfPresent(target) { _, byBot ->
            byBot[botId]?.let { byBot + (botId to it.with(connectorId, access)) } ?: byBot
        }
        if (connectorBotIdImpl(target) == botId) {
            cachedConnectorsByEnv.computeIfPresent(target) { _, all ->
                all.map { if (it.id == connectorId) it.copy(access = access, accessKnown = true) else it }
            }
        }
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
    if (nextEnabled && existing?.isGoogleShut == true) return googleShutFailure()
    return postConnectorHttp(
        target,
        "/api/connectors/update",
        JSONObject().put("connectorId", connectorId).put("enabled", nextEnabled),
        "Could not update connector state.",
    ) {
        cachedConnectorsByEnv[target] = cachedConnectorsByEnv[target].orEmpty().map { c ->
            // Turning it on says nothing about its health, which only the reload below knows.
            if (c.id == connectorId) c.copy(enabled = nextEnabled, status = if (nextEnabled) c.status else SettingsConnectorStatus.DISABLED) else c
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
    if (existing?.isGoogleShut == true) return googleShutFailure()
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

/** Why nothing was sent for a Google app while its release gate is shut (ConnectAppsInput.googleConnectionsOpen). */
internal fun LiveSettingsSuiteService.googleShutMessage(): String =
    text(R.string.connect_apps_state_unavailable, "GOAT can't connect this app yet. It appears here once it is ready.")

internal fun LiveSettingsSuiteService.mustSignOutOnComputer(envId: String, connectorId: String): Boolean =
    cachedConnectorsByEnv[envId].orEmpty().any { it.id == connectorId && it.signOutOnComputer }

internal fun LiveSettingsSuiteService.signOutOnComputerMessage(): String =
    text(R.string.connect_apps_disconnect_on_computer, "Disconnecting this app also deletes its data on the computer. Do that in GOAT on the computer.")

private fun LiveSettingsSuiteService.googleShutFailure() = M4CResult.Failure(M4CServiceError.ValidationFailed(googleShutMessage()))

/** The computer sends the browser back to this app only when the app's own scheme is one it knows. */
internal fun connectorLoginBody(connectorId: String): JSONObject {
    val scheme = BuildConfig.APP_SCHEME.trim().takeIf { it in CONNECTOR_MOBILE_SCHEMES }
    return JSONObject().put("server", connectorId).put("returnToMobileApp", scheme != null).apply {
        if (scheme != null) put("mobileScheme", scheme)
    }
}

/** Opens the sign-in page the computer answered with. False without a browser, null when the answer names no safe page. */
internal fun LiveSettingsSuiteService.openConnectorSignInImpl(connectorId: String, raw: String): Boolean? {
    val authUrl = runCatching { JSONObject(raw) }.getOrNull()?.optNullableString("authorizationUrl")?.takeIf { it.startsWith("https://") } ?: return null
    cachedConnectorOAuthUrlById[connectorId] = authUrl
    ConnectorOAuthReturns.expect(authUrl)
    return openBrowserUrl(authUrl)
}

internal suspend fun LiveSettingsSuiteService.applyConnectorOAuthLoginImpl(
    envId: String?,
    connectorId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    // Google data needs the person's clear yes first, which only Connect apps asks for. This way in never opens Google's page.
    if (cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }?.googleWorkspace ?: isGoogleWorkspaceConnector(connectorId)) {
        return M4CResult.Failure(M4CServiceError.ValidationFailed(text(R.string.connect_apps_google_elsewhere, "Sign in to this app from Connect apps.")))
    }
    return postConnectorHttp(
        target,
        "/api/connectors/oauth/login",
        connectorLoginBody(connectorId),
        fallbackForStatus = { status ->
            if (status == 412) "Configure GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI on your computer or complete OAuth on GOAT Desktop and use the manual callback fallback."
            else "Could not start connector OAuth sign-in."
        },
    ) { raw ->
        when (openConnectorSignInImpl(connectorId, raw)) {
            null -> M4CResult.Failure(M4CServiceError.ValidationFailed("Host did not return a valid OAuth sign-in URL."))
            false -> M4CResult.Failure(
                M4CServiceError.ValidationFailed("Could not open a browser for connector sign-in. Complete OAuth on GOAT Desktop or use the manual callback fallback."),
            )
            true -> loadSnapshot()
        }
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
    val hasShutGoogleApp = cachedConnectorsByEnv[target].orEmpty().any { it.googleWorkspace } &&
        ConnectorDetailsStore.of(this).all.value[target]?.googleConnectionsOpen != true
    if (hasShutGoogleApp && !ConnectorOAuthReturns.isOwn(trimmedState)) return googleShutFailure()
    return postConnectorHttp(
        target,
        "/api/connectors/oauth/complete",
        JSONObject().put("state", trimmedState).put("code", trimmedCode),
        "Could not complete connector OAuth callback.",
    ) { loadSnapshot() }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorSignOutImpl(envId: String?, connectorId: String): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    if (mustSignOutOnComputer(target, connectorId)) return M4CResult.Failure(M4CServiceError.ValidationFailed(signOutOnComputerMessage()))
    return postConnectorHttp(
        target, "/api/connectors/oauth/revoke", JSONObject().put("server", connectorId), "Could not sign out of this connector.",
    ) { loadSnapshot() }
}

internal suspend fun LiveSettingsSuiteService.applyConnectorGrantRevokeImpl(envId: String?, grantKey: String): M4CResult<SettingsSuiteSnapshot> {
    val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    val grant = cachedConnectorGrantsByEnv[target].orEmpty().firstOrNull { it.key == grantKey }
        ?: return M4CResult.Failure(M4CServiceError.NotFound("Connector grant"))
    val (path, body) = if (grant.grantId != null) {
        "/api/connectors/standing-grants/revoke" to JSONObject().put("grantId", grant.grantId)
    } else {
        "/api/connectors/bot-readonly-allows/revoke" to JSONObject().put("botId", grant.botId).put("connectorId", grant.connectorId)
            .put("accountId", grant.accountId).put("toolName", grant.action)
    }
    return postConnectorHttp(target, path, body, "Could not revoke this grant.") {
        refreshConnectorsImpl(target)
        loadSnapshot()
    }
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

/** One change to a connector's details, then the connectors as the computer has them now. */
internal suspend fun LiveSettingsSuiteService.changeConnectorImpl(envId: String, path: String, body: JSONObject): M4CResult<SettingsSuiteSnapshot> =
    postConnectorHttp(envId, path, body, text(R.string.b25_conn_refused, "The host refused this change.")) {
        refreshConnectorsImpl(envId)
        loadSnapshot()
    }

/** The instructions the computer has for a connector right now. Null when it cannot be read. */
internal suspend fun LiveSettingsSuiteService.storedConnectorInstructionsImpl(envId: String, connectorId: String): String? {
    val (status, body) = performHostHttp(envId, "GET", "/api/connectors/snapshot") ?: return null
    if (status !in 200..299) return null
    val root = runCatching { JSONObject(body) }.getOrNull() ?: return null
    return ConnectorDetails.parse(root).instructions[connectorId]
}

private suspend fun LiveSettingsSuiteService.postConnectorHttp(
    envId: String,
    path: String,
    body: JSONObject,
    defaultError: String = "Connector request failed.",
    fallbackForStatus: (Int) -> String = { defaultError },
    onSuccess: suspend (String) -> M4CResult<SettingsSuiteSnapshot>,
): M4CResult<SettingsSuiteSnapshot> {
    if (isRelayedImpl(envId)) return M4CResult.Failure(M4CServiceError.Offline("Connect to this computer directly first."))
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
