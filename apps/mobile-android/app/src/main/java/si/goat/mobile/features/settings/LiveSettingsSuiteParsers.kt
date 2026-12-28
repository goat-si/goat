package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.settings.bot.ConnectorAccount
import si.goat.mobile.features.settings.bot.ConnectorAuthMode
import si.goat.mobile.features.settings.bot.isGoogleWorkspaceConnector
import si.goat.mobile.features.settings.bot.connectapps.AppChannel
import si.goat.mobile.features.settings.bot.connectapps.CatalogApp
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppTopic
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsCore
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsInput
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsLocal
import si.goat.mobile.features.settings.bot.connectapps.ConnectAppsProjection
import si.goat.mobile.features.settings.bot.connectapps.GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED
import si.goat.mobile.features.settings.bot.connectapps.InstalledApp
import si.goat.mobile.features.settings.bot.SettingsChannelStatus
import si.goat.mobile.features.settings.bot.BotConnectorBindings
import si.goat.mobile.features.settings.bot.SettingsActionClass
import si.goat.mobile.features.settings.bot.SettingsApprovalScope
import si.goat.mobile.features.settings.bot.SettingsConnectorApprovalKind
import si.goat.mobile.features.settings.bot.SettingsConnectorGrant
import si.goat.mobile.features.settings.bot.connectorAccessOf
import si.goat.mobile.features.settings.bot.connectorStatusOf
import si.goat.mobile.features.settings.pages.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settings.pages.SettingsVoiceModel
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskReadOnlyTrigger
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRunStatus
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskThreadMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterOp
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterValue
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig
import java.util.Locale
import java.util.UUID

internal data class BotFallbackEntry(
    val id: String,
    val model: String,
    val provider: String,
    val fromProvider: String? = null,
    val consentedAt: String? = null,
)

internal inline fun <T> JSONArray?.mapObjects(transform: (JSONObject) -> T?): List<T> {
    if (this == null || length() == 0) return emptyList()
    return buildList(length()) {
        for (i in 0 until length()) {
            val obj = optJSONObject(i) ?: continue
            transform(obj)?.let(::add)
        }
    }
}

internal fun JSONArray?.toNonBlankStrings(): List<String> {
    if (this == null || length() == 0) return emptyList()
    return buildList(length()) {
        for (i in 0 until length()) optString(i).takeIf { it.isNotBlank() }?.let(::add)
    }
}

internal fun JSONObject.optNonBlank(vararg keys: String): String =
    keys.firstNotNullOfOrNull { k -> optString(k).takeIf { it.isNotBlank() } }.orEmpty()

/** The texts of a list. Anything else in it is left out. */
internal fun JSONObject.optTextList(key: String): List<String> = optJSONArray(key)?.let { list ->
    (0 until list.length()).mapNotNull { (list.opt(it) as? String)?.trim()?.ifEmpty { null } }
}.orEmpty()

internal fun JSONObject.optNullableString(key: String): String? =
    if (isNull(key)) null else optString(key).trim().ifBlank { null }

internal object LiveSettingsSuiteParsers {
    /** Null for the triggers this app can show in full. */
    fun readOnlyTrigger(task: JSONObject): ScheduledTaskReadOnlyTrigger? {
        val schedule = task.optJSONObject("schedule")
        return when (schedule?.optString("type")?.lowercase(Locale.US)) {
            "interval", "fixed_time", "webhook" -> null
            "app_event" -> ScheduledTaskReadOnlyTrigger.AppEvent(schedule.optString("provider"))
            else -> ScheduledTaskReadOnlyTrigger.Unknown
        }
    }

    fun isAbsoluteWorkspacePath(path: String): Boolean =
        path.startsWith("/") || (path.length >= 3 && path[0].isLetter() && path[1] == ':' && (path[2] == '\\' || path[2] == '/'))

    fun normalizeNotificationPolicy(raw: String?): String? = when (raw?.trim()) {
        "all_runs", "failed_runs_only", "important_updates" -> raw.trim()
        else -> null
    }

    fun encodeSchedule(schedule: ScheduledTaskSchedule): JSONObject = when (schedule) {
        is ScheduledTaskSchedule.FixedTime -> JSONObject().apply {
            put("type", "fixed_time")
            put("timeOfDay", schedule.timeOfDay)
            schedule.weekdays?.takeIf { it.isNotEmpty() }?.let { put("weekdays", JSONArray(it)) }
        }
        is ScheduledTaskSchedule.Interval -> JSONObject()
            .put("type", "interval")
            .put("everyMs", schedule.everyMs.coerceAtLeast(60_000L))
        is ScheduledTaskSchedule.Webhook -> JSONObject().apply {
            put("type", "webhook")
            schedule.signature?.let { sig ->
                val header = sig.header.trim()
                if (header.isNotEmpty()) {
                    put(
                        "signature",
                        JSONObject().put("header", header).apply {
                            sig.encoding.trim().takeIf { it.isNotEmpty() }?.let { put("encoding", it) }
                            sig.prefix.takeIf { it.isNotEmpty() }?.let { put("prefix", it) }
                        },
                    )
                }
            }
            schedule.maxDeliveryAgeMinutes?.let { put("maxDeliveryAgeMinutes", it) }
            val replay = schedule.replayKey?.trim()?.takeIf { it.isNotEmpty() }
            val coalesce = schedule.coalesceKey?.trim()?.takeIf { it.isNotEmpty() }
            val window = schedule.coalesceWindowSeconds
            if (replay != null || coalesce != null || window != null) {
                put(
                    "dedupe",
                    JSONObject().apply {
                        replay?.let { put("replayKey", it) }
                        coalesce?.let { put("coalesceKey", it) }
                        window?.let { put("coalesceWindowSeconds", it) }
                    },
                )
            }
            schedule.filters?.let { filters ->
                put(
                    "filters",
                    JSONArray().apply {
                        for (filter in filters) {
                            put(
                                JSONObject().put("path", filter.path).put("op", filter.op.id).apply {
                                    when (filter) {
                                        is WebhookFilterValue.Exists -> Unit
                                        is WebhookFilterValue.Text -> put("value", filter.value)
                                        is WebhookFilterValue.InList -> put("value", JSONArray(filter.values))
                                    }
                                },
                            )
                        }
                    },
                )
            }
        }
    }

    fun parseSchedule(obj: JSONObject?, fallback: ScheduledTaskSchedule?): ScheduledTaskSchedule {
        // Never a time for something that has none: such a task is read-only (see [readOnlyTrigger]).
        if (obj == null) return fallback ?: ScheduledTaskSchedule.Webhook()
        return when (obj.optString("type").lowercase(Locale.US)) {
            "interval" -> ScheduledTaskSchedule.Interval(obj.optLong("everyMs", 3_600_000L).coerceAtLeast(60_000L))
            "fixed_time" -> {
                val daysArr = obj.optJSONArray("weekdays")
                val weekdays = if (daysArr != null && daysArr.length() > 0) {
                    List(daysArr.length()) { daysArr.optInt(it) }
                } else null
                ScheduledTaskSchedule.FixedTime(obj.optString("timeOfDay").ifBlank { "09:00" }, weekdays)
            }
            "webhook" -> {
                val sig = obj.optJSONObject("signature")?.let {
                    WebhookSignatureConfig(it.optString("header"), it.optString("encoding").ifBlank { "hex" }, it.optString("prefix"))
                }
                val dedupe = obj.optJSONObject("dedupe")
                val filters = obj.optJSONArray("filters").mapObjects { f ->
                    val path = f.optString("path").ifBlank { return@mapObjects null }
                    when (f.optString("op")) {
                        "exists" -> WebhookFilterValue.Exists(path)
                        "in" -> WebhookFilterValue.InList(path, (f.optJSONArray("value") ?: f.optJSONArray("values")).toNonBlankStrings())
                        "not_equals", "notEquals" -> WebhookFilterValue.Text(path, WebhookFilterOp.NOT_EQUALS, f.optString("value"))
                        "starts_with", "startsWith" -> WebhookFilterValue.Text(path, WebhookFilterOp.STARTS_WITH, f.optString("value"))
                        else -> WebhookFilterValue.Text(path, WebhookFilterOp.EQUALS, f.optString("value"))
                    }
                }.ifEmpty { null }
                ScheduledTaskSchedule.Webhook(
                    signature = sig,
                    maxDeliveryAgeMinutes = if (obj.has("maxDeliveryAgeMinutes") && !obj.isNull("maxDeliveryAgeMinutes")) obj.optInt("maxDeliveryAgeMinutes") else null,
                    replayKey = dedupe?.optNullableString("replayKey"),
                    coalesceKey = dedupe?.optNullableString("coalesceKey"),
                    coalesceWindowSeconds = dedupe?.takeIf { it.has("coalesceWindowSeconds") && !it.isNull("coalesceWindowSeconds") }?.optInt("coalesceWindowSeconds"),
                    filters = filters,
                )
            }
            else -> fallback ?: ScheduledTaskSchedule.Webhook()
        }
    }

    fun parseScheduledTaskRecord(
        environmentId: String,
        obj: JSONObject,
        fallback: ScheduledTaskUpsertRequest? = null,
    ): ScheduledTaskRecord = ScheduledTaskRecord(
        id = obj.optNonBlank("scheduledTaskId", "id").ifBlank { fallback?.id ?: "task-${UUID.randomUUID()}" },
        environmentId = environmentId,
        title = obj.optString("title").ifBlank { fallback?.title.orEmpty() },
        prompt = obj.optString("prompt").ifBlank { fallback?.prompt.orEmpty() },
        enabled = obj.optBoolean("enabled", fallback?.enabled ?: true),
        schedule = parseSchedule(obj.optJSONObject("schedule"), fallback?.schedule),
        projectId = obj.optString("projectId").ifBlank { fallback?.projectId.orEmpty() },
        threadId = obj.optNullableString("boundThreadId") ?: fallback?.threadId,
        threadMode = threadModeOf(obj) ?: fallback?.threadMode ?: ScheduledTaskThreadMode.NEW_THREAD,
        webhookUrl = obj.optNullableString("webhookUrl"),
        // A newer policy keeps its own name, so the editor can say that it stays saved.
        notificationPolicy = obj.optNullableString("notificationPolicy") ?: fallback?.notificationPolicy ?: "all_runs",
        lastRunStatus = ScheduledTaskRunStatus.fromWire(obj.optNullableString("lastRunStatus")),
        lastRunAt = obj.optNullableString("lastRunAt"),
        lastRunError = obj.optNullableString("lastRunError") ?: obj.optJSONObject("lastRun")?.optNullableString("error"),
        nextRunAt = obj.optNullableString("nextRunAt"),
        lastRunThreadId = obj.optJSONObject("lastRun")?.optNullableString("threadId"),
        // An answer to a save can leave the schedule out. The one that was sent is known.
        readOnlyTrigger = readOnlyTrigger(obj).takeIf { fallback == null || obj.has("schedule") },
    )

    /** Where the runs go, or null when the answer does not say. A GOAT 2 host sends the bound thread and freshSession. */
    private fun threadModeOf(obj: JSONObject): ScheduledTaskThreadMode? {
        obj.optNullableString("threadMode")?.let { wire -> ScheduledTaskThreadMode.entries.firstOrNull { it.id == wire }?.let { return it } }
        if (!obj.has("boundThreadId") && !obj.has("freshSession")) return null
        return when {
            obj.optBoolean("freshSession", false) -> ScheduledTaskThreadMode.FRESH_SESSION
            obj.optNullableString("boundThreadId") != null -> ScheduledTaskThreadMode.CONTINUE
            else -> ScheduledTaskThreadMode.NEW_THREAD
        }
    }

    fun parseBotFallbackEntries(arr: JSONArray?): List<BotFallbackEntry> = arr.mapObjects { obj ->
        val sel = obj.optJSONObject("selection") ?: return@mapObjects null
        val provider = sel.optString("instanceId").ifBlank { return@mapObjects null }
        val model = sel.optString("model").ifBlank { return@mapObjects null }
        val consent = obj.optJSONObject("consent")
        BotFallbackEntry(
            id = "$provider:$model",
            model = model,
            provider = provider,
            fromProvider = consent?.optNullableString("fromProvider"),
            consentedAt = consent?.optNullableString("consentedAt"),
        )
    }

    fun encodeApprovedFallbacks(entries: List<BotFallbackEntry>, nowMs: Long): JSONArray = JSONArray().apply {
        for (fb in entries) {
            val selection = JSONObject().put("instanceId", fb.provider).put("model", fb.model)
            val obj = JSONObject().put("selection", selection)
            if (!fb.fromProvider.isNullOrBlank()) {
                obj.put(
                    "consent",
                    JSONObject()
                        .put("fromProvider", fb.fromProvider)
                        .put("selection", JSONObject().put("instanceId", fb.provider).put("model", fb.model))
                        .put("consentedAt", fb.consentedAt ?: LiveGoatCoreClientProjections.formatRfc3339Utc(nowMs))
                        .put("scope", "bot_fallback"),
                )
            }
            put(obj)
        }
    }

    fun parseAccountStatus(root: JSONObject, hostLabel: String, runningThreadsCount: Int): SettingsAccountState {
        val rawStatus = root.optString("status").lowercase(Locale.US)
        val deletionPending = root.optBoolean("deletionPending", false) || rawStatus == "deleting"
        val acct = if (!deletionPending) root.optJSONObject("account") else null
        val early = root.optJSONObject("earlyAccess")
        val plan = when (early?.optString("tier").orEmpty().lowercase(Locale.US)) {
            "ultra" -> SettingsAccountPlan.ULTRA
            "pro" -> SettingsAccountPlan.PRO
            "waitlist" -> SettingsAccountPlan.WAITLIST
            else -> SettingsAccountPlan.FREE
        }
        val signedIn = !deletionPending && (root.optBoolean("authenticated", acct != null) || rawStatus == "signed_in")
        val statusError = if (rawStatus == "error") {
            root.optNonBlank("error", "message").ifBlank { "Could not load account status." }
        } else null
        return SettingsAccountState(
            signedIn = signedIn,
            displayName = acct?.optNonBlank("displayName", "email").orEmpty().ifBlank { "GOAT" },
            email = acct?.optString("email").orEmpty(),
            accountId = acct?.optString("accountId").orEmpty(),
            providerLabel = acct?.optString("provider").orEmpty().ifBlank { "Google" },
            plan = plan,
            meshBound = root.optBoolean("meshBound", false),
            machineName = hostLabel,
            deletionPending = deletionPending,
            activeRunsCount = root.optInt("activeRunsCount", runningThreadsCount),
            statusLoaded = rawStatus != "error",
            statusError = statusError,
            pendingDeletionEmail = root.optNullableString("pendingDeletionEmail"),
            pendingDeletionAccountId = root.optNullableString("pendingDeletionAccountId"),
            deletionHold = root.optBoolean("deletionHold", false),
            hasEarlyAccess = early?.optBoolean("relayAllowed", true) ?: true,
        )
    }

    fun parseWebSessions(root: JSONObject): List<SettingsWebSession> = root.optJSONArray("sessions").mapObjects { s ->
        val sid = s.optString("sessionId").ifBlank { return@mapObjects null }
        val connected = s.optBoolean("connected", true)
        SettingsWebSession(
            sessionId = sid,
            origin = s.optString("origin").ifBlank { "Web" },
            browserLabel = s.optNullableString("browserLabel"),
            ipRegion = s.optNullableString("ipRegion"),
            connected = connected,
            remainingLabel = if (connected) "Active" else "Idle",
        )
    }

    fun parseDeletionSteps(arr: JSONArray?): List<SettingsDeletionStep> = arr.mapObjects { obj ->
        SettingsDeletionStep(obj.optString("step"), obj.optString("status"), obj.optNullableString("detail"))
    }

    fun parseChannelsResponse(raw: String): List<SettingsChannel>? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val arr = (root.optJSONObject("botChannel") ?: root).optJSONArray("connections") ?: return null
        return arr.mapObjects { c ->
            val platform = when (c.optString("platform").lowercase(Locale.US)) {
                "slack" -> SettingsChannelPlatform.SLACK
                "discord" -> SettingsChannelPlatform.DISCORD
                "telegram" -> SettingsChannelPlatform.TELEGRAM
                else -> return@mapObjects null
            }
            val status = when (c.optString("status").lowercase(Locale.US)) {
                "connected" -> SettingsChannelStatus.CONNECTED
                "connecting" -> SettingsChannelStatus.CONNECTING
                "reconnecting" -> SettingsChannelStatus.RECONNECTING
                "error" -> SettingsChannelStatus.ERROR
                else -> SettingsChannelStatus.DISABLED
            }
            SettingsChannel(
                platform = platform,
                connected = status == SettingsChannelStatus.CONNECTED,
                workspaceLabel = c.optNonBlank("displayName", "workspaceName", "botHandle", "label"),
                connectionId = c.optNonBlank("connectionId", "id").ifBlank { platform.name.lowercase(Locale.US) },
                status = status,
                lastError = c.optNullableString("lastError"),
            )
        }
    }

    data class ConnectorsSnapshot(
        val connectors: List<SettingsConnector>,
        val approvals: List<SettingsConnectorApproval>,
        val grants: List<SettingsConnectorGrant>,
        val surfaceHashes: Map<String, String>,
        /** The same answer as Connect apps reads it: with the apps that are not installed. */
        val apps: ConnectAppsInput = ConnectAppsInput(),
    )

    /** [bindings] are those of the bot the page shows, or null when the computer did not send them. */
    fun parseConnectorsSnapshot(
        root: JSONObject,
        bindings: BotConnectorBindings?,
        googlePurgeSheet: Boolean = GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED,
    ): ConnectorsSnapshot {
        val surfaceHashes = LinkedHashMap<String, String>()
        // The same rules as Connect apps, so both pages say the same about an app.
        val apps = parseConnectApps(root, emptyList()).copy(googleDisconnectPurgeConfirmationUIImplemented = googlePurgeSheet)
        val rules = ConnectAppsProjection.project(apps, ConnectAppsLocal()).apps.filter { it.connectorId != null }.associateBy { it.connectorId }
        val connectors = root.optJSONArray("connectors").mapObjects { c ->
            val id = c.optNonBlank("id", "name").ifBlank { return@mapObjects null }
            val enabled = c.optBoolean("enabled", true)
            val setupState = c.optNonBlank("onboardingState", "status").lowercase(Locale.US)
            c.optNullableString("surfaceHash")?.let { surfaceHashes[id] = it }
            val spec = c.optJSONObject("spec")
            val oauthSupported = spec?.optBoolean("oauth_supported", false) == true ||
                spec?.optBoolean("oauthSupported", false) == true || c.optBoolean("oauthSupported", false)
            val access = connectorAccessOf(c.optNullableString("access")) ?: bindings?.accessFor(id)
            SettingsConnector(
                id = id,
                name = c.optNonBlank("displayName", "name").ifBlank { id },
                status = connectorStatusOf(setupState, c.optString("health").lowercase(Locale.US), enabled),
                access = access ?: SettingsConnectorAccess.OFF,
                enabled = enabled,
                healthDetail = c.optNullableString("healthDetail"),
                oauthSupported = oauthSupported,
                signedIn = setupState == "connected",
                accessKnown = access != null,
                googleWorkspace = rules[id]?.sharesGoogleData ?: isGoogleWorkspaceConnector(id),
                unavailable = rules[id]?.unavailable == true,
                signOutOnComputer = rules[id]?.disconnectOnComputer == true,
            )
        }
        val approvals = (root.optJSONArray("pendingApprovals") ?: root.optJSONArray("approvals")).mapObjects { a ->
            val id = a.optNonBlank("approvalId", "id").ifBlank { return@mapObjects null }
            val connectorId = a.optString("connectorId")
            // A kind this version does not know is shown as an action, never as an install or an email.
            val kind = when (a.optString("kind").lowercase(Locale.US)) {
                "draft_to_send" -> SettingsConnectorApprovalKind.DRAFT_TO_SEND
                "install_preview", "install", "" -> SettingsConnectorApprovalKind.INSTALL
                else -> SettingsConnectorApprovalKind.EXTERNAL_ACTION
            }
            val origin = a.optJSONObject("origin")
            val offered = a.optJSONArray("allowedScopes").toNonBlankStrings()
            val isGoogle = isGoogleWorkspaceConnector(connectorId, url = a.optNullableString("serverUrl")) || rules[connectorId]?.sharesGoogleData == true ||
                apps.catalog.any { it.id == connectorId && it.googleWorkspace }
            SettingsConnectorApproval(
                id = id,
                name = a.optNonBlank("displayName", "toolName", "name").ifBlank { connectorId.ifBlank { id } },
                kind = kind,
                approvalHash = a.optString("approvalHash"),
                connectorId = connectorId,
                originBotName = origin?.optNullableString("botName"),
                originRole = origin?.optNullableString("role"),
                originThreadId = origin?.optNullableString("threadId"),
                fromLabel = a.optString("fromLabel"),
                to = a.optJSONArray("to").toNonBlankStrings(),
                cc = a.optJSONArray("cc").toNonBlankStrings(),
                bcc = a.optJSONArray("bcc").toNonBlankStrings(),
                attachmentNames = a.optJSONArray("attachmentNames").toNonBlankStrings(),
                subject = a.optString("subject"),
                bodyPreview = a.optNonBlank("bodyPreview", "argumentsPreview"),
                serverUrl = a.optNullableString("serverUrl"),
                command = a.optNullableString("command"),
                allowedDomains = a.optJSONArray("allowedDomains").toNonBlankStrings(),
                scopes = a.optJSONArray("scopes").toNonBlankStrings(),
                readToolCount = a.optJSONArray("readTools")?.length() ?: 0,
                writeToolCount = a.optJSONArray("writeTools")?.length() ?: 0,
                externalSendToolCount = a.optJSONArray("externalSendTools")?.length() ?: 0,
                accountId = a.optString("accountId"),
                target = a.optNullableString("recipientOrTarget"),
                actionClass = SettingsActionClass.entries.firstOrNull { it.wire == a.optString("actionClass") },
                heldReason = a.optString("reason"),
                allowedScopes = SettingsApprovalScope.entries.filter { it.wire in offered }.toSet(),
                expiresAtMs = a.optLong("expiresAtMs", 0L).takeIf { it > 0L },
                canApprove = kind != SettingsConnectorApprovalKind.INSTALL || !isGoogle || apps.googleConnectionsOpen,
            )
        }
        return ConnectorsSnapshot(connectors, approvals, parseConnectorGrants(root), surfaceHashes, apps.copy(approvals = approvals))
    }

    /** GitHub is signed in to under Source Control, so it is no app to connect. An older computer still lists it. */
    private fun isSourceControl(platform: String?) = platform == "github"

    /** The catalog next to what is installed. Fields an older computer leaves out stay null or false, so nothing is promised for it. */
    fun parseConnectApps(root: JSONObject, approvals: List<SettingsConnectorApproval>, core: ConnectAppsCore = ConnectAppsCore.of(root)) = ConnectAppsInput(
        catalog = root.optJSONArray("catalog").mapObjects { c ->
            val id = c.optNonBlank("id").ifBlank { return@mapObjects null }
            val channelPlatform = c.optNullableString("channelPlatform")?.lowercase(Locale.US)
            if (isSourceControl(channelPlatform)) return@mapObjects null
            CatalogApp(
                id = id,
                name = c.optNonBlank("displayName", "name").ifBlank { id },
                description = c.optNullableString("description").orEmpty(),
                authMode = ConnectorAuthMode.of(c.optNullableString("authMode")),
                ready = (c.optNullableString("availability") ?: "ready") == "ready",
                macOnly = c.optBoolean("macosOnly", false),
                channelPlatform = channelPlatform,
                topic = ConnectAppTopic.of(c.optNullableString("topic")),
                featured = if (c.has("featured") && !c.isNull("featured")) c.optBoolean("featured") else null,
                managedClient = c.optBoolean("managedOauthClient", false),
                googleWorkspace = isGoogleWorkspaceConnector(id, c.optNullableString("category"), c.optNullableString("defaultUrl")),
                unavailable = c.optNullableString("unavailableReason") != null,
            )
        },
        installed = root.optJSONArray("connectors").mapObjects { c ->
            val id = c.optNonBlank("id", "name").ifBlank { return@mapObjects null }
            val spec = c.optJSONObject("spec")
            val presetId = c.optNullableString("catalogPresetId")
            val accounts = c.optJSONArray("accounts").mapObjects(ConnectorAccount::parse)
            InstalledApp(
                id = id,
                presetId = presetId,
                name = c.optNonBlank("displayName", "name").ifBlank { id },
                enabled = c.optBoolean("enabled", true),
                setupState = c.optNonBlank("onboardingState", "status").lowercase(Locale.US),
                health = c.optNullableString("health").orEmpty().lowercase(Locale.US),
                healthDetail = c.optNullableString("healthDetail"),
                oauth = spec?.optBoolean("oauth_supported", false) == true || spec?.optBoolean("oauthSupported", false) == true,
                googleWorkspace = isGoogleWorkspaceConnector(presetId ?: id, url = spec?.optNullableString("url")),
                surfaceHash = c.optNullableString("surfaceHash").orEmpty(),
                accounts = accounts,
                needsReauth = core.needsReauth(id),
                failed = core.hasFailed(id),
                signedOut = core.isSignedOut(id, hasAccounts = accounts.isNotEmpty()),
            )
        },
        channels = root.optJSONArray("channels").mapObjects { c ->
            val platform = c.optNullableString("platform")?.lowercase(Locale.US) ?: return@mapObjects null
            if (isSourceControl(platform)) return@mapObjects null
            AppChannel(platform, c.optNonBlank("displayName").ifBlank { platform }, c.optBoolean("connected", false))
        },
        approvals = approvals,
        recommendedIds = root.optJSONArray("recommendedIds")?.toNonBlankStrings(),
        phoneCanInstallCatalog = root.optBoolean("phoneCanInstallCatalog", false),
        reviewTools = root.optJSONObject("reviewTools").mapValues { all, id -> all.optJSONArray(id)?.toNonBlankStrings() },
        ownClientIds = root.optJSONArray("ownClientIds").toNonBlankStrings().toSet(),
        aiTransfer = core.aiTransfer,
        aiTransferPerProvider = core.aiTransferPerProvider,
        aiTransferPerBot = core.aiTransferPerBot,
        aiTransferUnlistedBot = core.aiTransferUnlistedBot,
        // Only a real true counts. optBoolean would also take the word "true".
        googleDisconnectPurgeSupported = root.opt("googleDisconnectPurgeSupported") == true,
    )

    private fun <T : Any> JSONObject?.mapValues(value: (JSONObject, String) -> T?): Map<String, T> =
        this?.keys()?.asSequence()?.mapNotNull { key -> value(this, key)?.let { key to it } }?.toMap().orEmpty()

    private fun parseConnectorGrants(root: JSONObject): List<SettingsConnectorGrant> {
        val standing = root.optJSONArray("standingGrants").mapObjects { g ->
            SettingsConnectorGrant(
                connectorId = g.optString("connectorId"), accountId = g.optString("accountId"), action = g.optString("action"),
                target = g.optNullableString("recipientOrTarget"), grantId = g.optNullableString("grantId") ?: return@mapObjects null,
            )
        }
        val perBot = root.optJSONArray("botReadOnlyAllows").mapObjects { g ->
            SettingsConnectorGrant(
                connectorId = g.optString("connectorId"), accountId = g.optString("accountId"), action = g.optString("toolName"),
                botId = g.optNullableString("botId") ?: return@mapObjects null,
            )
        }
        return standing + perBot
    }

    fun parseVoiceCatalog(environmentId: String, raw: String): SettingsVoiceEnvironmentState {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return SettingsVoiceEnvironmentState(environmentId = environmentId)
        val selectedId = root.optNullableString("selectedModelId")
        val models = root.optJSONArray("models").mapObjects { m ->
            val id = m.optString("id").ifBlank { return@mapObjects null }
            SettingsVoiceModel(
                id = id,
                name = m.optString("name").ifBlank { id },
                description = m.optString("description"),
                sizeBytes = m.optLong("sizeBytes", m.optLong("size", 0L)),
                installed = m.optBoolean("installed", false),
                selected = m.optBoolean("selected", id == selectedId),
                linkedFrom = m.optNullableString("linkedFrom"),
            )
        }
        return SettingsVoiceEnvironmentState(
            environmentId = environmentId,
            models = models,
            supportsModelLinking = root.optBoolean("supportsModelLinking", false),
            canManage = true,
            canReadFiles = true,
        )
    }

    fun extractHttpError(raw: String, fallback: String): String {
        val obj = runCatching { JSONObject(raw) }.getOrNull()
        fun clean(key: String): String? = obj?.optNullableString(key)?.takeUnless {
            it.startsWith("Device request failed (HTTP ", ignoreCase = true) ||
                it.contains("does not expose device previews", ignoreCase = true)
        }
        return clean("message") ?: clean("error") ?: fallback
    }

    fun parseWebhookDeliveries(raw: String): List<WebhookDeliveryRecord> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("webhookDeliveries")
            ?: root.optJSONArray("deliveries")
            ?: root.optJSONObject("webhookDeliveries")?.optJSONArray("deliveries")
        return arr.mapObjects { d ->
            val id = d.optNonBlank("id", "deliveryId").ifBlank { return@mapObjects null }
            WebhookDeliveryRecord(
                deliveryId = id,
                status = d.optNonBlank("outcome", "status").ifBlank { "unknown" },
                receivedAt = d.optNullableString("receivedAt"),
                error = d.optNullableString("error"),
                payloadPreview = d.optNullableString("body") ?: d.optNullableString("payloadPreview"),
            )
        }
    }

    fun parseAppEventCatalog(raw: String): List<AppEventCatalogEntry> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("appEventCatalog") ?: root.optJSONArray("events") ?: root.optJSONArray("catalog")
        return arr.mapObjects { e ->
            val id = e.optNonBlank("connectionId", "id", "eventId").ifBlank { return@mapObjects null }
            AppEventCatalogEntry(
                id = id,
                label = e.optNonBlank("label", "name").ifBlank { id },
                description = e.optNullableString("unavailableReason") ?: e.optNullableString("description") ?: e.optNullableString("provider"),
            )
        }
    }

    fun parseAppEventAttempts(raw: String): List<AppEventAttemptRecord> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("appEventAttempts") ?: root.optJSONArray("attempts")
        return arr.mapObjects { parseAppEventAttempt(it) }
    }

    fun parseAppEventAttempt(root: JSONObject): AppEventAttemptRecord {
        val obj = root.optJSONObject("appEventAttempt") ?: root
        val outcome = obj.optNullableString("outcome") ?: obj.optNullableString("status")
        val matched = if (outcome != null) {
            outcome.equals("started", ignoreCase = true) || outcome.equals("joined", ignoreCase = true)
        } else obj.optBoolean("matched", false)
        return AppEventAttemptRecord(
            attemptId = obj.optNonBlank("id", "attemptId").ifBlank { "attempt" },
            matched = matched,
            status = outcome,
            createdAt = obj.optNullableString("receivedAt") ?: obj.optNullableString("createdAt"),
        )
    }

    fun parseComputerUseApps(threadId: String, raw: String): ComputerUseAppsResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("computerUseApps") ?: root
        val apps = payload.optJSONArray("apps").mapObjects { a ->
            val name = a.optNonBlank("app", "name").ifBlank { return@mapObjects null }
            ComputerUseAppRecord(name, a.optNullableString("bundleId"))
        }
        return ComputerUseAppsResult(payload.optString("threadId").ifBlank { threadId }, apps)
    }

    fun parseComputerUsePermissions(raw: String): ComputerUsePermissionsResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val p = root.optJSONObject("computerUsePermissions") ?: root.optJSONObject("permissions") ?: root
        return ComputerUsePermissionsResult(
            platform = p.optString("platform").ifBlank { "unknown" },
            state = p.optString("state").ifBlank { "unknown" },
            accessibility = p.optNullableString("accessibility"),
            screenRecording = p.optNullableString("screenRecording"),
            nextStep = p.optNullableString("nextStep"),
            checkedAt = if (p.has("checkedAt") && !p.isNull("checkedAt")) p.optLong("checkedAt") else null,
        )
    }

    fun parseComputerUseControlState(raw: String, defaultStopped: Boolean): ComputerUseControlStateResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val obj = root.optJSONObject("computerUseState") ?: root
        return ComputerUseControlStateResult(
            emergencyStopped = obj.optBoolean("emergencyStopped", defaultStopped),
            reason = obj.optNullableString("reason"),
            stoppedAt = if (obj.has("stoppedAt") && !obj.isNull("stoppedAt")) obj.optLong("stoppedAt") else null,
        )
    }

    fun parseGlobalSkills(raw: String): GlobalSkillsInventoryResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("globalSkills") ?: root
        return GlobalSkillsInventoryResult(payload.optJSONArray("skills").mapObjects(::parseGlobalSkill))
    }

    fun parseGlobalSkill(skill: JSONObject): GlobalSkillEntry? {
        val name = skill.optNullableString("name")?.trim()?.ifEmpty { null } ?: return null
        val scope = skill.optNullableString("scope")?.trim()
        return GlobalSkillEntry(
            name = name,
            description = skill.optNullableString("description"),
            path = skill.optNullableString("path"),
            builtIn = scope.equals("builtin", ignoreCase = true) || skill.optBoolean("builtIn", false),
            enabled = skill.optBoolean("enabled", true),
            userInvocable = skill.optBoolean("userInvocable", true),
            displayName = skill.optNullableString("displayName"),
            slug = skill.optNullableString("slug"),
            scope = scope,
            source = skill.optNullableString("source"),
            harnessId = skill.optNullableString("harnessId"),
            alsoIn = skill.optTextList("alsoIn"),
            alsoInHarnesses = skill.optTextList("alsoInHarnesses"),
            pluginName = skill.optNullableString("pluginName"),
            aliases = skill.optTextList("aliases"),
        )
    }

    fun parseBotNotesWrite(raw: String): BotNotesWriteResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val obj = root.optJSONObject("notes") ?: root
        return BotNotesWriteResult(
            revision = obj.optNullableString("revision"),
            noteCount = obj.optJSONArray("notes")?.length() ?: obj.optInt("noteCount", 0),
            truncated = obj.optBoolean("truncated", false),
        )
    }

    fun parseAppearanceResult(raw: String): AppearanceSettingsResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("appearance") ?: root
        return AppearanceSettingsResult(
            theme = payload.optNullableString("themeId") ?: payload.optNullableString("theme"),
            colorScheme = payload.optNullableString("themeMode") ?: payload.optNullableString("colorScheme"),
            raw = payload,
        )
    }
}
