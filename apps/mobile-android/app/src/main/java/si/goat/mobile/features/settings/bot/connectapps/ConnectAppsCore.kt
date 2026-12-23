package si.goat.mobile.features.settings.bot.connectapps

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectConnectAppsUniFfi
import si.goat.mobile.core.models.GoatCoreLog

/**
 * What the shared core reads from a connectors snapshot: which apps ask for a sign-in (signedOutAccountRule in goat2-client-core
 * tests/fixtures/connect_apps_projection.json) and which AI may get Google data. Without an answer no app asks and every Google app stays shut.
 */
internal class ConnectAppsCore private constructor(private val data: JSONObject?, private val hasRuling: Boolean) {
    private val items: Map<String, JSONObject> =
        data?.getJSONArray("items")?.let { all -> List(all.length(), all::getJSONObject) }.orEmpty().associateBy { it.getString("key") }

    /** An account is signed out. The app may still work with another one. */
    fun needsReauth(connectorId: String): Boolean = items["app:$connectorId"]?.getBoolean("needsReauth") == true

    /** Nobody is signed in any more. An app without an account has never been signed in, unless its session ended. */
    fun isSignedOut(connectorId: String, hasAccounts: Boolean): Boolean = items["app:$connectorId"]?.let {
        it.getString("state") == "needs_reauth" || (hasAccounts && it.optString("stateReason") == "sign_in_required")
    } == true

    /** The computer's check failed. After a first sign-in the setup state does not say so. */
    fun hasFailed(connectorId: String): Boolean = items["app:$connectorId"]?.getString("state") == "failed"

    /** Null when the computer is too old to rule. */
    val aiTransfer: HostAiTransfer? get() = ruling("googleAiTransfer")

    /** For a bot that is not in [aiTransferPerBot]. Stricter than [aiTransfer] when the rules of the bots cannot be read. */
    val aiTransferUnlistedBot: HostAiTransfer? get() = ruling("googleAiTransferUnlistedBot")
    val aiTransferPerBot: Map<String, HostAiTransfer> get() = rulings("googleAiTransferPerBot")
    val aiTransferPerProvider: Map<String, HostAiTransfer> get() = rulings("googleAiTransferPerProvider")

    private fun ruling(key: String) = if (hasRuling) data?.optJSONObject(key)?.let(HostAiTransfer::parse) else null

    private fun rulings(key: String): Map<String, HostAiTransfer> =
        data?.optJSONObject(key)?.let { all -> all.keys().asSequence().associateWith { HostAiTransfer.parse(all.getJSONObject(it)) } }.orEmpty()

    companion object {
        fun of(snapshot: JSONObject): ConnectAppsCore {
            val answer = JSONObject(DirectConnectAppsUniFfi.projectConnectAppsJson(snapshot.toString(), ""))
            if (!answer.getBoolean("ok")) GoatCoreLog.w("Connect apps snapshot was refused: ${answer.optJSONObject("error")?.optString("code")}")
            return ConnectAppsCore(answer.optJSONObject("data"), hasRuling = snapshot.optJSONObject("googleAiTransfer") != null)
        }
    }
}
