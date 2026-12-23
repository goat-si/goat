package si.goat.mobile.features.settings.bot

import androidx.annotation.StringRes
import java.net.URI
import java.net.URLDecoder
import java.security.MessageDigest
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.SettingsChannelPlatform

/** Why a channel operation did not succeed; [text] is shown when the computer gave no message of its own. */
internal enum class BotChannelFailure(@param:StringRes val text: Int) {
    UNREACHABLE(R.string.b21_channels_error_unreachable),
    REFUSED(R.string.b21_channels_error_refused),
    UNEXPECTED_ANSWER(R.string.b21_channels_error_unexpected),
    NO_SIGN_IN_URL(R.string.b21_channels_error_no_url),
    UNSAFE_URL(R.string.b21_channels_error_unsafe_url),
    CANNOT_OPEN(R.string.b21_channels_error_cannot_open),
    NO_PENDING_SIGN_IN(R.string.b21_channels_error_no_pending),
    EXPIRED(R.string.b21_channels_error_expired),
    DECLINED(R.string.b21_channels_error_declined),
    BAD_CALLBACK(R.string.b21_channels_error_bad_callback),
    STATE_MISMATCH(R.string.b21_channels_error_state),
    SLACK_APP_TOKEN(R.string.b21_channels_error_slack_app_token),
    SLACK_BOT_TOKEN(R.string.b21_channels_error_slack_bot_token),
    BOT_TOKEN(R.string.b21_channels_error_bot_token),
}

internal sealed interface BotChannelOutcome<out T> {
    data class Ok<T>(val value: T) : BotChannelOutcome<T>
    data class Failed(val reason: BotChannelFailure, val hostMessage: String? = null) : BotChannelOutcome<Nothing>
}

internal data class ChannelBotBinding(val scopeId: String, val botId: String, val label: String? = null)

/** One channel, group or chat the platform names for a connection (bot_channels.rs ChannelScopeOption). */
internal data class ChannelScopeOption(val id: String, val name: String)

internal data class ChannelLinkedUser(val externalUserId: String, val displayName: String?, val goatAccountId: String)

internal data class SlackToolOptIns(
    val members: Boolean = false,
    val history: Boolean = false,
    val historyChannelIds: List<String> = emptyList(),
    val search: Boolean = false,
)

/** One connection as the computer reports it (crates/goat2-contracts/src/bot_channels.rs ChannelConnectionConfig). */
internal data class BotChannelConnection(
    val connectionId: String,
    val platform: SettingsChannelPlatform,
    val byob: Boolean,
    val status: SettingsChannelStatus,
    val displayName: String?,
    val botHandle: String?,
    val externalScopeId: String?,
    val workspaceAccess: Boolean,
    val hasUserToken: Boolean,
    val bindings: List<ChannelBotBinding>,
    val toolOptIns: SlackToolOptIns?,
    val lastError: String?,
    val remoteRevokeWarning: String?,
    val linkedUsers: List<ChannelLinkedUser> = emptyList(),
    /** What people without a linked account may do, when [workspaceAccess] lets them in. */
    val workspaceMode: String? = null,
    /** The only channels it listens to, or null when it listens to every channel it is in. */
    val chosenScopeIds: List<String>? = null,
    /** The channels chosen for listening, which the computer keeps while it listens everywhere. */
    val keptScopeIds: List<String> = emptyList(),
    val files: ChannelFileSupport? = null,
    val scopeReport: SlackScopeReport? = null,
    /** Read through slack_channel from a computer without bot_channel, where sign-in and routing stay on the desktop. */
    val legacySlack: Boolean = false,
) {
    val isSettling: Boolean get() = status == SettingsChannelStatus.CONNECTING || status == SettingsChannelStatus.RECONNECTING
    val title: String? get() = displayName ?: botHandle ?: externalScopeId
}

internal data class ChannelPing(val ok: Boolean, val message: String, val latencyMs: Long?)

internal data class ChannelLinkCode(val code: String, val expiresAt: String, val deepLinkUrl: String?)

/** What a started connect waits for. Telegram finishes inside Telegram, so only OAuth has a callback to match. */
internal sealed interface ChannelConnectStarted {
    data class TelegramOpened(val botHandle: String) : ChannelConnectStarted
    data object BrowserOpened : ChannelConnectStarted
}

internal data class PendingChannelOAuth(
    val environmentId: String,
    val platform: SettingsChannelPlatform,
    val state: String,
    val expiresAtMs: Long,
) {
    override fun toString(): String = "PendingChannelOAuth(platform=$platform, state=[redacted])"
}

/**
 * Settings > Channels operations on the computer: the phone half of RN useMobileBotChannels.ts. Every method sends one
 * host request and succeeds only on an answer of the expected kind. Disconnect and Remove are desktop-only
 * (phone_policy.rs bot_channel_policy), so they are not here.
 */
internal class BotChannelOperationsClient(
    private val openUrl: (String) -> Boolean,
    private val clockMs: () -> Long,
    private val pendingStore: PendingChannelOAuthStore? = null,
    private val support: (environmentId: String) -> ChannelSupport? = { null },
    private val call: suspend (environmentId: String, method: String, params: JSONObject) -> CoreValueResult<String>,
) {
    private var pendingLoaded = false

    /** The sign-in the browser is finishing. One that outlived the app process is read back once, unless it expired. */
    @get:Synchronized
    var pendingOAuth: PendingChannelOAuth? = null
        get() {
            if (!pendingLoaded) {
                pendingLoaded = true
                field = pendingStore?.load()?.takeUnless { it.expiresAtMs in 1..clockMs() }
            }
            return field
        }
        @Synchronized private set(value) {
            pendingLoaded = true
            field = value
            pendingStore?.save(value)
        }

    /** The last return link that was answered, so reopening the page never plays it again into a newer sign-in. */
    private var answeredCallback: String? = null
    private var triedCallback: String? = null

    /** All connections, each with the people linked to it. */
    suspend fun connections(environmentId: String): BotChannelOutcome<List<BotChannelConnection>> {
        if (supportOf(environmentId) != ChannelSupport.UNIFIED) return legacyConnections(environmentId)
        val listed = send(environmentId, op("list_connections")) { answer ->
            answer.takeIf { it.kind == "connections" }?.optJSONArray("connections")?.objects()?.mapNotNull(::parseConnection)
        }
        if (listed !is BotChannelOutcome.Ok) return listed
        return BotChannelOutcome.Ok(
            listed.value.map { listedConnection ->
                val detail = connectionOp(environmentId, op("get_connection", listedConnection))
                (detail as? BotChannelOutcome.Ok)?.value ?: listedConnection
            },
        )
    }

    /** A computer that has not said yet is asked with the current command, as before. */
    fun supportOf(environmentId: String): ChannelSupport = support(environmentId) ?: ChannelSupport.UNIFIED

    private suspend fun legacyConnections(environmentId: String): BotChannelOutcome<List<BotChannelConnection>> {
        if (supportOf(environmentId) == ChannelSupport.NONE) return BotChannelOutcome.Ok(emptyList())
        return sendSlack(environmentId, op("get_settings")) { answer ->
            val config = answer.optJSONObject("config")
            if (config == null) emptyList() else listOfNotNull(parseLegacySlack(answer))
        }
    }

    private suspend fun <T : Any> sendSlack(environmentId: String, request: JSONObject, parse: (JSONObject) -> T?): BotChannelOutcome<T> =
        send(environmentId, request, method = "slack_channel", resultKey = "slackChannel", parse = parse)

    private suspend fun legacyOp(environmentId: String, name: String, connection: BotChannelConnection, fill: JSONObject.() -> Unit = {}) =
        sendSlack(environmentId, op(name).put("connectionId", connection.connectionId).apply(fill), ::parseLegacySlack)

    /** Asks the computer for a sign-in address and opens it. Nothing is connected until [completeOAuth] succeeds. */
    suspend fun connect(
        environmentId: String,
        platform: SettingsChannelPlatform,
        connectionId: String? = null,
    ): BotChannelOutcome<ChannelConnectStarted> {
        val telegram = platform == SettingsChannelPlatform.TELEGRAM
        val request = op("start_oauth").put("platform", platform.wire).put("clientSurface", "mobile")
        connectionId?.let { request.put("connectionId", it) }
        if (!telegram) request.put("callbackOrigin", CALLBACK_URI)
        val answer = send(environmentId, request) { it.takeIf { a -> a.kind == "oauth_start" }?.optJSONObject("oauthStart") }
        if (answer !is BotChannelOutcome.Ok) return answer as BotChannelOutcome.Failed
        val url = answer.value.text("authorizeUrl") ?: return BotChannelOutcome.Failed(BotChannelFailure.NO_SIGN_IN_URL)
        if (telegram) {
            if (!isTelegramUrl(url)) return BotChannelOutcome.Failed(BotChannelFailure.UNSAFE_URL)
            if (!openUrl(url)) return BotChannelOutcome.Failed(BotChannelFailure.CANNOT_OPEN)
            val handle = answer.value.text("deepLinkBotHandle")?.removePrefix("@") ?: OFFICIAL_TELEGRAM_BOT
            return BotChannelOutcome.Ok(ChannelConnectStarted.TelegramOpened(handle))
        }
        if (uri(url)?.scheme?.lowercase(Locale.US) != "https") return BotChannelOutcome.Failed(BotChannelFailure.UNSAFE_URL)
        val state = answer.value.text("state") ?: return BotChannelOutcome.Failed(BotChannelFailure.UNEXPECTED_ANSWER)
        // A link the last sign-in could not finish with never belongs to this one.
        triedCallback?.let { answeredCallback = it }
        triedCallback = null
        pendingOAuth = PendingChannelOAuth(environmentId, platform, state, answer.value.optLong("expiresAtMs", 0L))
        if (!openUrl(url)) {
            pendingOAuth = null
            return BotChannelOutcome.Failed(BotChannelFailure.CANNOT_OPEN)
        }
        return BotChannelOutcome.Ok(ChannelConnectStarted.BrowserOpened)
    }

    fun cancelOAuth() {
        pendingOAuth = null
    }

    fun isAnswered(callbackUrl: String): Boolean = callbackUrl == answeredCallback

    /**
     * Finishes the sign-in on the computer that started it, whichever computer is selected now. The computer keeps the
     * sign-in open until it saved the connection (unified_manager.rs complete_pending_oauth), so this does too: a lost
     * answer can be retried, and a link that is not this sign-in's answer cannot end it.
     */
    suspend fun completeOAuth(callbackUrl: String): BotChannelOutcome<BotChannelConnection> {
        val pending = pendingOAuth ?: return BotChannelOutcome.Failed(BotChannelFailure.NO_PENDING_SIGN_IN)
        val handoff = when (val parsed = parseChannelOAuthCallback(callbackUrl, CALLBACK_URI, pending.state)) {
            is BotChannelOutcome.Failed -> {
                answeredCallback = callbackUrl
                // Any page can open a link without the state, so only one whose state was checked may end the sign-in.
                if (parsed.reason == BotChannelFailure.DECLINED && callbackQuery(callbackUrl)["state"] == pending.state) pendingOAuth = null
                return parsed
            }
            is BotChannelOutcome.Ok -> parsed.value
        }
        if (pending.expiresAtMs in 1..clockMs()) {
            pendingOAuth = null
            return BotChannelOutcome.Failed(BotChannelFailure.EXPIRED)
        }
        val done = connectionOp(
            pending.environmentId,
            op("complete_oauth").put("platform", pending.platform.wire).put("state", pending.state).put("handoffCode", handoff),
        )
        if (done is BotChannelOutcome.Ok && pendingOAuth === pending) pendingOAuth = null
        if (done is BotChannelOutcome.Ok) answeredCallback = callbackUrl else triedCallback = callbackUrl
        return done
    }

    suspend fun configureByob(
        environmentId: String,
        platform: SettingsChannelPlatform,
        botToken: String,
        appToken: String = "",
        signingSecret: String = "",
        connectionId: String? = null,
    ): BotChannelOutcome<BotChannelConnection> {
        val bot = botToken.trim()
        val app = appToken.trim()
        val slack = platform == SettingsChannelPlatform.SLACK
        val invalid = when {
            slack && !app.startsWith("xapp-") -> BotChannelFailure.SLACK_APP_TOKEN
            slack && !bot.startsWith("xoxb-") -> BotChannelFailure.SLACK_BOT_TOKEN
            bot.isEmpty() -> BotChannelFailure.BOT_TOKEN
            else -> null
        }
        if (invalid != null) return BotChannelOutcome.Failed(invalid)
        val credentials = JSONObject().put("botToken", bot).put("clearCredentials", false)
        if (slack) {
            credentials.put("appToken", app)
            signingSecret.trim().takeIf { it.isNotEmpty() }?.let { credentials.put("signingSecret", it) }
        }
        val request = op("configure_byob").put("platform", platform.wire).put("enabled", true).put("credentials", credentials)
        connectionId?.let { request.put("connectionId", it) }
        return connectionOp(environmentId, request)
    }

    suspend fun ping(environmentId: String, connection: BotChannelConnection): BotChannelOutcome<ChannelPing> =
        sendFor(environmentId, "test_ping", connection) { answer ->
            answer.takeIf { it.kind == "ping" || connection.legacySlack }?.optJSONObject("ping")?.let {
                ChannelPing(
                    ok = it.optBoolean("ok", false),
                    message = redactChannelSecrets(it.optString("message").trim()),
                    latencyMs = if (it.has("latencyMs") && !it.isNull("latencyMs")) it.optLong("latencyMs") else null,
                )
            }
        }

    suspend fun reconnect(environmentId: String, connection: BotChannelConnection) =
        if (connection.legacySlack) legacyOp(environmentId, "reconnect", connection)
        else connectionOp(environmentId, op("reconnect", connection))

    private suspend fun <T : Any> sendFor(
        environmentId: String,
        name: String,
        connection: BotChannelConnection,
        parse: (JSONObject) -> T?,
    ): BotChannelOutcome<T> =
        if (connection.legacySlack) sendSlack(environmentId, op(name).put("connectionId", connection.connectionId), parse)
        else send(environmentId, op(name, connection), parse = parse)

    suspend fun issueLinkCode(environmentId: String, connection: BotChannelConnection): BotChannelOutcome<ChannelLinkCode> =
        sendFor(environmentId, "issue_link_code", connection) { answer ->
            answer.takeIf { it.kind == "link_code" || connection.legacySlack }?.optJSONObject("linkCode")?.let { code ->
                val value = code.text("code") ?: return@let null
                ChannelLinkCode(value, code.optString("expiresAt"), code.text("deepLinkUrl")?.takeIf(::isTelegramUrl))
            }
        }

    suspend fun unlinkUser(environmentId: String, connection: BotChannelConnection, externalUserId: String) =
        if (connection.legacySlack) legacyOp(environmentId, "unlink_user", connection) { put("slackUserId", externalUserId) }
        else connectionOp(environmentId, op("unlink_user", connection).put("externalUserId", externalUserId))

    suspend fun updateBindings(environmentId: String, connection: BotChannelConnection, bindings: List<ChannelBotBinding>) =
        connectionOp(
            environmentId,
            op("update_routing", connection).put(
                "botBindings",
                JSONArray().apply {
                    bindings.forEach { b ->
                        put(JSONObject().put("scopeId", b.scopeId).put("botId", b.botId).apply { b.label?.let { put("label", it) } })
                    }
                },
            ),
        )

    suspend fun listScopes(environmentId: String, connection: BotChannelConnection): BotChannelOutcome<List<ChannelScopeOption>> =
        send(environmentId, op("list_scopes", connection)) { answer ->
            answer.takeIf { it.kind == "scopes" }?.optJSONArray("scopes")?.objects()?.mapNotNull { scope ->
                scope.text("id")?.let { ChannelScopeOption(it, scope.text("name") ?: it) }
            }
        }

    /** A null [scopeIds] listens everywhere. The computer keeps its earlier list for the next time only some are chosen. */
    suspend fun updateListenScope(environmentId: String, connection: BotChannelConnection, scopeIds: List<String>?) =
        connectionOp(
            environmentId,
            op("update_routing", connection).put("channelScope", if (scopeIds == null) "all" else "listed")
                .apply { scopeIds?.let { put("allowedScopeIds", JSONArray(it)) } },
        )

    /** Slack agent tools. The contract has this one on slack_channel (slack.rs SetToolOptIns), not on bot_channel. */
    suspend fun setToolOptIns(
        environmentId: String,
        connection: BotChannelConnection,
        next: SlackToolOptIns,
    ): BotChannelOutcome<Unit> {
        val request = op("set_tool_opt_ins").put("connectionId", connection.connectionId).put("toolOptIns", next.toJson())
        // The computer takes the workspace and the last seen values together or not at all (manager_views.rs).
        val seen = connection.toolOptIns
        if (seen != null && connection.externalScopeId != null) {
            request.put("teamId", connection.externalScopeId).put("expectedToolOptIns", seen.toJson())
        }
        return send(environmentId, request, method = "slack_channel", resultKey = "slackChannel") { answer ->
            // This answer has no kind: the saved values in it are the confirmation.
            val saved = answer.optJSONObject("config")?.optJSONObject("toolOptIns")?.let(::parseToolOptIns)
            Unit.takeIf {
                saved != null && saved.historyChannelIds.toSet() == next.historyChannelIds.toSet() &&
                    saved.copy(historyChannelIds = next.historyChannelIds) == next
            }
        }
    }

    private suspend fun connectionOp(environmentId: String, request: JSONObject): BotChannelOutcome<BotChannelConnection> =
        send(environmentId, request) { answer ->
            answer.takeIf { it.kind == "connection" }?.optJSONObject("connection")?.let(::parseConnection)?.copy(
                linkedUsers = answer.optJSONArray("linkedUsers").objects().mapNotNull(::parseLinkedUser),
            )
        }

    private suspend fun <T : Any> send(
        environmentId: String,
        request: JSONObject,
        method: String = "bot_channel",
        resultKey: String = "botChannel",
        parse: (JSONObject) -> T?,
    ): BotChannelOutcome<T> = when (val result = call(environmentId, method, JSONObject().put("request", request))) {
        is CoreValueResult.Failure -> BotChannelOutcome.Failed(
            if (result.isUnavailable) BotChannelFailure.UNREACHABLE else BotChannelFailure.REFUSED,
            // An unreachable computer sent no words of its own, so the translated text says it.
            redactChannelSecrets(result.message.trim()).takeIf { it.isNotEmpty() && !result.isUnavailable },
        )
        is CoreValueResult.Success -> {
            val root = runCatching { JSONObject(result.value) }.getOrNull()
            val answer = root?.optJSONObject(resultKey) ?: root?.optJSONObject("value")?.optJSONObject(resultKey) ?: root
            answer?.let(parse)?.let { BotChannelOutcome.Ok(it) } ?: BotChannelOutcome.Failed(BotChannelFailure.UNEXPECTED_ANSWER)
        }
    }

    private fun op(name: String) = JSONObject().put("op", name)

    private fun op(name: String, connection: BotChannelConnection) =
        op(name).put("platform", connection.platform.wire).put("connectionId", connection.connectionId)

    companion object {
        const val OFFICIAL_TELEGRAM_BOT = "trygoat_ai_bot"

        /** This build's own scheme; the computer accepts it (unified_manager.rs normalize_deep_link_callback). */
        val CALLBACK_URI: String get() = "${BuildConfig.APP_SCHEME}://oauth/callback"
    }
}

internal val SettingsChannelPlatform.wire: String get() = name.lowercase(Locale.US)

private fun callbackQuery(raw: String): Map<String, String> =
    uri(raw)?.rawQuery.orEmpty().split('&').filter { it.isNotEmpty() }.associate {
        decode(it.substringBefore('=')) to decode(it.substringAfter('=', ""))
    }

/** The handoff code of a sign-in return (RN mobileBotChannels.ts parseBotChannelOAuthCallback). */
internal fun parseChannelOAuthCallback(raw: String, expectedUri: String, expectedState: String): BotChannelOutcome<String> {
    val url = uri(raw)
    val expected = uri(expectedUri)
    val matches = url != null && expected != null && url.scheme.equals(expected.scheme, ignoreCase = true) &&
        url.host.equals(expected.host, ignoreCase = true) && url.path == expected.path &&
        url.rawUserInfo == null && url.port == -1 && url.rawFragment == null
    if (!matches) return BotChannelOutcome.Failed(BotChannelFailure.BAD_CALLBACK)
    val query = callbackQuery(raw)
    val state = query["state"].orEmpty()
    if (state.isNotEmpty() && !constantTimeEquals(state, expectedState)) {
        return BotChannelOutcome.Failed(BotChannelFailure.STATE_MISMATCH)
    }
    // The bridge may answer with a reference to the state instead; the computer checks that one itself.
    if (state.isEmpty() && (query["state_ref"].isNullOrBlank() || expectedState.length < 16)) {
        return BotChannelOutcome.Failed(BotChannelFailure.STATE_MISMATCH)
    }
    if (!query["error"].isNullOrBlank()) return BotChannelOutcome.Failed(BotChannelFailure.DECLINED)
    val handoff = listOf("handoff", "handoff_code", "code").firstNotNullOfOrNull { query[it]?.trim()?.takeIf(String::isNotEmpty) }
    return handoff?.let { BotChannelOutcome.Ok(it) } ?: BotChannelOutcome.Failed(BotChannelFailure.BAD_CALLBACK)
}

/** Removes Slack, Discord, Telegram and handoff secrets from any text that may reach the screen. */
internal fun redactChannelSecrets(raw: String): String =
    SECRET_PATTERNS.fold(raw) { text, pattern -> pattern.replace(text, "[redacted]") }
        .let { SECRET_PAIR.replace(it) { m -> "${m.groupValues[1]}=[redacted]" } }

private val SECRET_PATTERNS = listOf(
    Regex("""\b(?:xox[a-z]|xapp)-[A-Za-z0-9-]+"""),
    Regex("""\b[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{20,}\b"""),
    Regex("""\b\d{6,12}:[A-Za-z0-9_-]{25,}"""),
    Regex("""\b[0-9a-fA-F]{32}\b"""),
)
private val SECRET_PAIR = Regex(
    """(handoff_?code|handoff|bot_?token|app_?token|signing_?secret|public_?key)=([^\s&"']+)""",
    RegexOption.IGNORE_CASE,
)

private fun isTelegramUrl(raw: String): Boolean {
    val url = uri(raw) ?: return false
    return when (url.scheme?.lowercase(Locale.US)) {
        "tg" -> true
        "https" -> url.host?.lowercase(Locale.US) in setOf("t.me", "telegram.me")
        else -> false
    }
}

private fun parseConnection(c: JSONObject): BotChannelConnection? {
    val platform = SettingsChannelPlatform.entries.firstOrNull { it.wire == c.optString("platform") } ?: return null
    return BotChannelConnection(
        connectionId = c.text("connectionId") ?: return null,
        platform = platform,
        byob = c.optString("mode", "byob") != "oauthManaged",
        status = SettingsChannelStatus.entries.firstOrNull { it.name.equals(c.optString("status"), ignoreCase = true) }
            ?: SettingsChannelStatus.DISABLED,
        displayName = c.text("displayName"),
        botHandle = c.text("botHandle"),
        externalScopeId = c.text("externalScopeId"),
        workspaceAccess = c.optString("authMode") == "workspace",
        hasUserToken = c.optBoolean("hasUserToken", false),
        bindings = c.optJSONArray("botBindings").objects().mapNotNull { b ->
            ChannelBotBinding(b.text("scopeId") ?: return@mapNotNull null, b.text("botId") ?: return@mapNotNull null, b.text("label"))
        },
        toolOptIns = c.optJSONObject("slackToolOptIns")?.let(::parseToolOptIns),
        lastError = c.text("lastError")?.let(::redactChannelSecrets),
        remoteRevokeWarning = c.text("remoteRevokeWarning")?.let(::redactChannelSecrets),
        workspaceMode = c.text("unlinkedRuntimeModeCeiling"),
        keptScopeIds = c.strings("allowedScopeIds"),
        chosenScopeIds = c.strings("allowedScopeIds").takeIf { c.optString("channelScope") == "listed" },
        files = c.optJSONObject("attachmentCapability")?.let {
            ChannelFileSupport(
                it.optBoolean("inboundDirect", false),
                it.optBoolean("outboundDirect", false),
                it.text("note")?.let(::redactChannelSecrets),
            )
        },
        scopeReport = c.optJSONObject("scopeReport")?.let(::parseScopeReport),
    )
}

/** slack.rs SlackChannelResult: the one Slack connection of a computer without the unified channel command. */
private fun parseLegacySlack(answer: JSONObject): BotChannelConnection? {
    val c = answer.optJSONObject("config") ?: return null
    return BotChannelConnection(
        connectionId = c.text("connectionId") ?: return null,
        platform = SettingsChannelPlatform.SLACK,
        byob = true,
        status = SettingsChannelStatus.entries.firstOrNull { it.name.equals(c.optString("status"), ignoreCase = true) }
            ?: SettingsChannelStatus.DISABLED,
        displayName = null,
        botHandle = null,
        externalScopeId = c.text("teamId"),
        workspaceAccess = c.optString("authMode") == "workspace",
        hasUserToken = c.optBoolean("hasUserToken", false),
        bindings = c.optJSONArray("botBindings").objects().mapNotNull { b ->
            ChannelBotBinding(b.text("channelId") ?: return@mapNotNull null, b.text("botId") ?: return@mapNotNull null)
        },
        toolOptIns = c.optJSONObject("toolOptIns")?.let(::parseToolOptIns),
        lastError = c.text("lastError")?.let(::redactChannelSecrets),
        remoteRevokeWarning = null,
        linkedUsers = answer.optJSONArray("linkedUsers").objects().mapNotNull { u ->
            ChannelLinkedUser(u.text("slackUserId") ?: return@mapNotNull null, null, u.optString("goatAccountId"))
        },
        workspaceMode = c.text("unlinkedRuntimeModeCeiling"),
        chosenScopeIds = c.strings("allowedChannelIds").takeIf { c.optString("channelScope") == "listed" },
        scopeReport = c.optJSONObject("scopeReport")?.let(::parseScopeReport),
        legacySlack = true,
    )
}

private fun parseScopeReport(report: JSONObject) = SlackScopeReport(
    checked = report.optJSONArray("granted") != null,
    missingRequired = report.strings("missingRequired"),
    missingFeature = report.strings("missingFeature"),
)

private fun parseToolOptIns(t: JSONObject): SlackToolOptIns {
    val ids = t.optJSONArray("historyChannelIds")
    return SlackToolOptIns(
        members = t.optBoolean("members", false),
        history = t.optBoolean("history", false),
        historyChannelIds = (0 until (ids?.length() ?: 0)).mapNotNull { ids?.optString(it)?.takeIf(String::isNotBlank) },
        search = t.optBoolean("search", false),
    )
}

private fun parseLinkedUser(u: JSONObject): ChannelLinkedUser? {
    val id = u.text("externalUserId") ?: return null
    return ChannelLinkedUser(id, u.text("displayName"), u.optString("goatAccountId"))
}

private fun SlackToolOptIns.toJson() = JSONObject().put("members", members).put("history", history)
    .put("historyChannelIds", JSONArray(historyChannelIds)).put("search", search)

private fun JSONObject.strings(key: String): List<String> {
    val values = optJSONArray(key) ?: return emptyList()
    return (0 until values.length()).mapNotNull { values.optString(it).trim().takeIf(String::isNotEmpty) }
}

private val JSONObject.kind: String get() = optString("kind")

private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).trim().takeIf { it.isNotEmpty() }

private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)

private fun uri(raw: String): URI? = runCatching { URI(raw.trim()) }.getOrNull()

private fun decode(raw: String): String = runCatching { URLDecoder.decode(raw, "UTF-8") }.getOrDefault("")

private fun constantTimeEquals(a: String, b: String): Boolean = MessageDigest.isEqual(a.toByteArray(), b.toByteArray())
