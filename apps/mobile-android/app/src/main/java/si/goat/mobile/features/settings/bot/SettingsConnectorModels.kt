package si.goat.mobile.features.settings.bot

import org.json.JSONObject
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorStatus

/** How a person signs in to a catalog app (crates/goat2-contracts/src/connector.rs ConnectorAuthMode). */
enum class ConnectorAuthMode(val wire: String) {
    OAUTH_DCR("oauth_dcr"),
    OAUTH_CIMD_OR_BYO("oauth_cimd_or_byo"),
    OAUTH_BYO_CLIENT_ID("oauth_byo_client_id"),
    LOCAL_STDIO("local_stdio"),
    CHANNEL("first_party_channel"),
    PHASE2("phase2_declarative"),
    UNKNOWN(""),
    ;

    companion object {
        fun of(wire: String?): ConnectorAuthMode = entries.firstOrNull { it.wire == wire?.trim()?.lowercase() } ?: UNKNOWN
    }
}

/** The only secret slots a sign-in reads (crates/goat2-host-mcp/src/oauth/flow.rs). A value saved under any other name is never used. */
internal object ConnectorSecretSlots {
    const val OAUTH_CLIENT_ID = "oauth_client_id"
    const val OAUTH_CLIENT_SECRET = "oauth_client_secret"
}

/** The Google Workspace apps of the catalog, for a computer that sends no catalog. */
private val GOOGLE_WORKSPACE_IDS = setOf("gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides")

/** True for a connector that reads Google Workspace data: by its catalog entry, or by an address on Google's own domain. */
internal fun isGoogleWorkspaceConnector(id: String, category: String? = null, url: String? = null): Boolean {
    val host = url?.let { runCatching { java.net.URI(it.trim()).host }.getOrNull() }?.lowercase().orEmpty()
    return category == "google_workspace" || id.lowercase() in GOOGLE_WORKSPACE_IDS || host == "googleapis.com" || host.endsWith(".googleapis.com")
}

/** True for the address a Google sign-in ends on: Google repeats the scopes and names itself as the issuer. */
internal fun isGoogleSignInReturn(address: String): Boolean {
    val text = runCatching { java.net.URLDecoder.decode(address, "UTF-8") }.getOrDefault(address).lowercase()
    return "googleapis.com/auth/" in text || "accounts.google.com" in text
}

/** What an approval of a held connector action covers (crates/goat2-contracts/src/connector.rs ApprovalDecisionScope). */
enum class SettingsApprovalScope(val wire: String) {
    ONCE("once"),
    ALWAYS_FOR_TARGET("standing_grant_exact"),
    ALWAYS_FOR_BOT("always_for_this_bot_read_only"),
}

/** The computer's own classification of a held action (ExternalActionClass). */
enum class SettingsActionClass(val wire: String, val label: String) {
    READ_ONLY("read_only", "Read only"),
    WRITE("write", "Write"),
    EXTERNAL_SEND("external_send", "External send"),
    HIGH_RISK("high_risk_one_shot", "High risk"),
}

/** Which bot events alert the person (goat2-contracts attention.rs GoatBotAlerts). */
enum class SettingsBotAlerts(val wire: String, val label: String) {
    NEEDS_YOU("needs_you", "Needs you"),
    NEEDS_YOU_AND_RESULTS("needs_you_and_results", "Needs you and results"),
    OFF("off", "Off"),
}

/**
 * An action a bot may repeat without asking: a standing grant ([grantId], one exact target) or one read-only tool of
 * one bot ([botId]).
 */
data class SettingsConnectorGrant(
    val connectorId: String,
    val accountId: String,
    val action: String,
    val target: String? = null,
    val grantId: String? = null,
    val botId: String? = null,
    val createdAtMs: Long? = null,
) {
    val key: String get() = grantId ?: "$botId/$connectorId/$accountId/$action"
}

/**
 * What one bot may do with each connector. A bot without any bindings is unrestricted
 * (crates/goat2-host-connectors/src/scope.rs allows_mount).
 */
internal data class BotConnectorBindings(
    val defaultAccess: SettingsConnectorAccess = SettingsConnectorAccess.READ_WRITE,
    val byConnector: Map<String, SettingsConnectorAccess> = emptyMap(),
) {
    fun accessFor(connectorId: String): SettingsConnectorAccess = byConnector[connectorId] ?: defaultAccess

    fun with(connectorId: String, access: SettingsConnectorAccess) = copy(byConnector = byConnector + (connectorId to access))

    companion object {
        /** Reads one row of /api/connectors/bots. Bindings that name no default mean Off, as they do on the computer. */
        fun parse(bot: JSONObject): BotConnectorBindings {
            val bindings = bot.optJSONObject("connectors") ?: return BotConnectorBindings()
            val listed = bindings.optJSONObject("connectors")
            return BotConnectorBindings(
                defaultAccess = connectorAccessOf(bindings.optString("defaultAccess")) ?: SettingsConnectorAccess.OFF,
                byConnector = listed?.keys()?.asSequence()?.mapNotNull { id ->
                    connectorAccessOf(listed.optJSONObject(id)?.optString("access"))?.let { id to it }
                }?.toMap().orEmpty(),
            )
        }
    }
}

internal fun connectorAccessOf(raw: String?): SettingsConnectorAccess? = when (raw?.trim()?.lowercase()) {
    "off" -> SettingsConnectorAccess.OFF
    "read", "read_only" -> SettingsConnectorAccess.READ
    "read_write", "readwrite" -> SettingsConnectorAccess.READ_WRITE
    else -> null
}

/** The state a person needs to know first, from the setup state and the health check (Web ConnectorsHubSection.tsx statusLabelKey). */
internal fun connectorStatusOf(state: String, health: String, enabled: Boolean): SettingsConnectorStatus = when {
    state == "pending_approval" -> SettingsConnectorStatus.PENDING_APPROVAL
    state == "disabled" || (!enabled && state in SET_UP_STATES) -> SettingsConnectorStatus.DISABLED
    state == "needs_reconsent" || health == "needs_reconsent" -> SettingsConnectorStatus.NEEDS_RECONSENT
    state == "failed" -> SettingsConnectorStatus.FAILED
    state == "expired" -> SettingsConnectorStatus.EXPIRED
    state in SIGN_IN_STATES || health == "needs_auth" -> SettingsConnectorStatus.NEEDS_SIGN_IN
    health == "refused" -> SettingsConnectorStatus.REFUSED
    health == "unreachable" -> SettingsConnectorStatus.UNREACHABLE
    health == "degraded" -> SettingsConnectorStatus.DEGRADED
    health == "stopped" -> SettingsConnectorStatus.STOPPED
    state == "active" -> SettingsConnectorStatus.ACTIVE
    state in SET_UP_STATES -> SettingsConnectorStatus.CONNECTED
    else -> SettingsConnectorStatus.INSTALLING
}

/** States of a connector whose setup is done. An empty one comes from an older computer that sends no state. */
private val SET_UP_STATES = setOf("connected", "active", "")
private val SIGN_IN_STATES = setOf("needs_auth", "needs_sign_in", "auth_in_progress")

internal val SettingsConnectorStatus.badgeTone: String
    get() = when (this) {
        SettingsConnectorStatus.CONNECTED, SettingsConnectorStatus.ACTIVE -> "online"
        SettingsConnectorStatus.FAILED, SettingsConnectorStatus.EXPIRED, SettingsConnectorStatus.REFUSED,
        SettingsConnectorStatus.UNREACHABLE,
        -> "danger"
        else -> "neutral"
    }
