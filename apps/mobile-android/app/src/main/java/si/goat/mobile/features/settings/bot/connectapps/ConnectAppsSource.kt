package si.goat.mobile.features.settings.bot.connectapps

import android.content.Context
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.bot.ConnectorSecretSlots
import si.goat.mobile.features.settings.connectorLoginBody
import si.goat.mobile.features.settings.currentBotProviderImpl
import si.goat.mobile.features.settings.isRelayedImpl
import si.goat.mobile.features.settings.openConnectorSignInImpl
import si.goat.mobile.features.settings.refreshConnectorsImpl

/** What a computer answered when asked for its apps. */
internal sealed interface ConnectAppsLoad {
    data class Ready(val input: ConnectAppsInput) : ConnectAppsLoad
    data object Offline : ConnectAppsLoad
    /** Reached only through another computer, which would answer with its own apps. */
    data object Relayed : ConnectAppsLoad
    data class Failed(val detail: String? = null) : ConnectAppsLoad
}

internal sealed interface ConnectAppsResult {
    data object Done : ConnectAppsResult
    data object Offline : ConnectAppsResult
    /** The service has no client to sign in with, so the person has to enter one. */
    data object NeedsClient : ConnectAppsResult
    /** The person has not agreed yet, so nothing was sent. */
    data object NeedsConsent : ConnectAppsResult
    /** The computer does not send Google data to the AI in use. */
    data class Blocked(val reason: AiBlockReason) : ConnectAppsResult
    /** The yes does not fit: the provider, account or plan is not the one that was on screen, or the computer has none on record. */
    data object Stale : ConnectAppsResult
    /** The person said no on the provider's page. */
    data object Cancelled : ConnectAppsResult
    data object NoBrowser : ConnectAppsResult
    data class Refused(val detail: String?) : ConnectAppsResult
}

/** The connector calls of one computer. Every call names its computer, so nothing follows the machine another page shows. */
internal interface ConnectAppsSource {
    suspend fun load(machineId: String): ConnectAppsLoad
    suspend fun install(machineId: String, presetId: String): ConnectAppsResult

    /**
     * Done means that the browser is open. How the sign-in ends comes back through the app link. [accountId] signs one of several
     * accounts in again. [stillWanted] is asked last: nothing opens for someone who went elsewhere meanwhile.
     */
    suspend fun signIn(machineId: String, connectorId: String, accountId: String?, stillWanted: () -> Boolean): ConnectAppsResult
    suspend fun signOut(machineId: String, connectorId: String, accountId: String? = null): ConnectAppsResult
    suspend fun setEnabled(machineId: String, connectorId: String, enabled: Boolean): ConnectAppsResult
    suspend fun reconsent(machineId: String, connectorId: String, surfaceHash: String): ConnectAppsResult
    suspend fun decide(machineId: String, approval: SettingsConnectorApproval, approve: Boolean): ConnectAppsResult
    suspend fun saveClient(machineId: String, connectorId: String, clientId: String, clientSecret: String?): ConnectAppsResult
    suspend fun finishSignIn(machineId: String, address: String): ConnectAppsResult

    /** The AI that answers for the main bot on this computer, as far as the phone knows. */
    fun aiRecipient(machineId: String): AiRecipient

    /** Tells the computer about the yes, or takes it back. A computer that keeps none refuses the yes, and there taking it back is Done. */
    suspend fun recordConsent(machineId: String, connectorId: String, fingerprint: String, consented: Boolean): ConnectAppsResult

    /** The person's word that the Gemini key in use is a paid one. */
    suspend fun attestPaidKey(machineId: String, providerInstanceId: String, fingerprint: String): ConnectAppsResult

    /** The fingerprint the person last agreed to for an app. */
    fun agreedFingerprint(machineId: String, appId: String): String?

    /** Null forgets it. */
    fun rememberAgreed(machineId: String, appId: String, fingerprint: String?)
}

/** Calls over the phone's own connection to the computer. [service] is asked every time because the client can be attached later. */
internal class LiveConnectAppsSource(private val service: () -> LiveSettingsSuiteService?) : ConnectAppsSource {
    override suspend fun load(machineId: String): ConnectAppsLoad {
        val live = service() ?: return ConnectAppsLoad.Offline
        if (live.isRelayedImpl(machineId)) return ConnectAppsLoad.Relayed
        if (!live.runtime.isConnected(machineId)) return ConnectAppsLoad.Offline
        return live.refreshConnectorsImpl(machineId)
    }

    override suspend fun install(machineId: String, presetId: String) =
        post(machineId, "/api/connectors/install", JSONObject().put("presetId", presetId))

    override suspend fun signIn(machineId: String, connectorId: String, accountId: String?, stillWanted: () -> Boolean): ConnectAppsResult =
        post(machineId, "/api/connectors/oauth/login", connectorLoginBody(connectorId).apply { if (accountId != null) put("accountId", accountId) }) { live, raw ->
            if (!stillWanted()) ConnectAppsResult.Done else when (live.openConnectorSignInImpl(connectorId, raw)) {
                true -> ConnectAppsResult.Done
                false -> ConnectAppsResult.NoBrowser
                null -> ConnectAppsResult.Refused(null)
            }
        }

    override suspend fun signOut(machineId: String, connectorId: String, accountId: String?) =
        post(machineId, "/api/connectors/oauth/revoke", JSONObject().put("server", connectorId).apply { if (accountId != null) put("accountId", accountId) })

    override suspend fun setEnabled(machineId: String, connectorId: String, enabled: Boolean) =
        post(machineId, "/api/connectors/update", JSONObject().put("connectorId", connectorId).put("enabled", enabled))

    /** Names the exact set of abilities the person saw, so a newer one is refused instead of accepted unseen. */
    override suspend fun reconsent(machineId: String, connectorId: String, surfaceHash: String) =
        post(machineId, "/api/connectors/update", JSONObject().put("connectorId", connectorId).put("reconsent", true).put("expectedSurfaceHash", surfaceHash))

    override suspend fun decide(machineId: String, approval: SettingsConnectorApproval, approve: Boolean) = post(
        machineId, "/api/connectors/approvals/approve",
        JSONObject().put("approvalId", approval.id).put("approvalHash", approval.approvalHash).put("approve", approve),
    )

    /** The two slots the sign-in reads (goat2-host-mcp flow.rs). The secret goes first, so an ID is never used without the secret typed with it. */
    override suspend fun saveClient(machineId: String, connectorId: String, clientId: String, clientSecret: String?): ConnectAppsResult {
        suspend fun save(slot: String, value: String) =
            post(machineId, "/api/connectors/vault-secret", JSONObject().put("connectorId", connectorId).put("slotName", slot).put("value", value))
        clientSecret?.let { it.trim().ifEmpty { " " } }?.let { secret ->
            save(ConnectorSecretSlots.OAUTH_CLIENT_SECRET, secret).let { if (it != ConnectAppsResult.Done) return it }
        }
        return save(ConnectorSecretSlots.OAUTH_CLIENT_ID, clientId.trim())
    }

    override suspend fun finishSignIn(machineId: String, address: String) =
        post(machineId, "/api/connectors/oauth/complete", JSONObject().put("callbackUrl", address.trim()))

    override fun aiRecipient(machineId: String): AiRecipient {
        val live = service() ?: return AiRecipient()
        val bot = live.resolvedMainBotId(machineId)
        val instance = live.currentBotProviderImpl(machineId, bot).ifBlank { return AiRecipient(botId = bot) }
        val provider = live.runtime.frames.usageAndCatalog.providerAccountsStore.entries(machineId)?.firstOrNull { it.instanceId == instance }
        return aiRecipientOf(provider).copy(botId = bot, providerInstanceId = instance)
    }

    override suspend fun recordConsent(machineId: String, connectorId: String, fingerprint: String, consented: Boolean): ConnectAppsResult = post(
        machineId, "/api/connectors/google-ai-transfer/consent",
        JSONObject().put("connectorId", connectorId).put("fingerprint", fingerprint).put("consented", consented),
        // Without the route a yes is kept nowhere, so nothing may follow it. Taking one back then has nothing to do.
        missingIsDone = !consented,
    )

    override suspend fun attestPaidKey(machineId: String, providerInstanceId: String, fingerprint: String): ConnectAppsResult = post(
        machineId, "/api/connectors/google-ai-transfer/paid-gemini-key",
        JSONObject().put("providerInstanceId", providerInstanceId).put("fingerprint", fingerprint).put("attested", true),
    )

    private fun agreements() = service()?.contextProvider?.invoke()?.getSharedPreferences(AGREEMENTS, Context.MODE_PRIVATE)

    override fun agreedFingerprint(machineId: String, appId: String): String? = agreements()?.getString("$machineId/$appId", null)

    override fun rememberAgreed(machineId: String, appId: String, fingerprint: String?) {
        agreements()?.edit()?.apply { if (fingerprint == null) remove("$machineId/$appId") else putString("$machineId/$appId", fingerprint) }?.apply()
    }

    private suspend fun post(
        machineId: String, path: String, body: JSONObject, missingIsDone: Boolean = false,
        onAnswer: (LiveSettingsSuiteService, String) -> ConnectAppsResult = { _, _ -> ConnectAppsResult.Done },
    ): ConnectAppsResult {
        val live = service()
        if (live == null || live.isRelayedImpl(machineId) || !live.runtime.isConnected(machineId)) return ConnectAppsResult.Offline
        val (status, raw) = live.performHostHttp(machineId, "POST", path, body) ?: return ConnectAppsResult.Offline
        if (status in 200..299) return onAnswer(live, raw)
        if (missingIsDone && status in setOf(404, 405, 501)) return ConnectAppsResult.Done
        val answer = runCatching { JSONObject(raw) }.getOrNull()
        val codes = listOf(answer?.optString("error"), answer?.optString("code"))
        return when {
            "google_ai_transfer_blocked" in codes -> ConnectAppsResult.Blocked(AiBlockReason.of(answer?.optString("reason")))
            "google_ai_transfer_fingerprint_stale" in codes || "google_ai_transfer_consent_required" in codes -> ConnectAppsResult.Stale
            "access_denied" in codes -> ConnectAppsResult.Cancelled
            status == 503 -> ConnectAppsResult.Offline
            codes.any { it in NEEDS_CLIENT_CODES } -> ConnectAppsResult.NeedsClient
            else -> ConnectAppsResult.Refused(LiveSettingsSuiteParsers.extractHttpError(raw, "").ifBlank { null })
        }
    }

    companion object {
        private const val AGREEMENTS = "connect_apps_google_data"

        /** goat2-contracts mcp_oauth.rs McpOAuthErrorCode: the service registers nobody, or refused to register this computer. */
        private val NEEDS_CLIENT_CODES = setOf("registration_unavailable", "dcr_forbidden")

        /** The live service behind [client], or none for a preview client, which can then never reach a paired computer. */
        fun of(client: GoatCoreClient) = LiveConnectAppsSource {
            client.settingsSuite as? LiveSettingsSuiteService ?: AttachedLiveSettings.behind(client.settingsSuite)
        }
    }
}
