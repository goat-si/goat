package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.string

/**
 * Stands in for the Connect apps rules of the Rust library on a JVM without it. An app never contains it. It answers only what ConnectAppsCore
 * reads, and CoreGoldenVectorsTest holds that to the golden cases of the core.
 */
internal object DirectConnectAppsUniFfi {
    private const val BLOCKED = "free_gemini_blocked"
    private const val CAREFUL = "personal_plan_confirm"
    private val CLOSED_REASONS = setOf("needs_provider_approval", "not_released")

    fun projectConnectAppsJson(snapshotJson: String, queryJson: String): String {
        val root = JSONObject(snapshotJson)
        if (root.string("machineId") == null) return JSONObject().put("ok", false).put("error", JSONObject().put("code", "invalid_snapshot")).toString()
        val machine = ruling(root.optJSONObject("googleAiTransfer"), CAREFUL)
        val fallback = if (machine.getString("policy") == BLOCKED) BLOCKED else CAREFUL
        fun rulings(key: String) = JSONObject().also { out -> root.optJSONObject(key)?.let { all -> all.keys().forEach { out.put(it, ruling(all.optJSONObject(it), fallback)) } } }
        val isUnreadable = !root.isNull("googleAiTransferPerBot") && root.optJSONObject("googleAiTransferPerBot") == null
        val catalog = root.optJSONArray("catalog").objects()
        val data = JSONObject().put("items", JSONArray(root.optJSONArray("connectors").objects().map { item(it, catalog) }))
            .put("googleAiTransfer", machine).put("googleAiTransferPerBot", rulings("googleAiTransferPerBot"))
            .put("googleAiTransferUnlistedBot", if (isUnreadable) ruling(null, fallback) else machine).put("googleAiTransferPerProvider", rulings("googleAiTransferPerProvider"))
        return JSONObject().put("ok", true).put("data", data).toString()
    }

    private fun JSONArray?.objects() = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)

    private fun ruling(state: JSONObject?, fallback: String): JSONObject {
        val provider = state?.string("providerId")
        val isPlanKnown = provider != null && state.string("planTier") != null
        val policy = when (val sent = state?.string("policy")) {
            BLOCKED, CAREFUL -> sent
            "commercial_or_api_confirm", "local_only" -> if (isPlanKnown) sent else fallback
            else -> if (sent?.endsWith("_blocked") == true) BLOCKED else fallback
        }
        val fingerprint = state?.string("fingerprint")
        return JSONObject().put("policy", policy).put("providerInstanceId", state?.string("providerInstanceId")).put("reason", state?.string("reason"))
            .put("fingerprint", if (fingerprint != null || isPlanKnown) JSONObject().put("hostFingerprint", fingerprint).put("providerId", provider) else null)
            .put("canAttestPaidGeminiKey", state?.string("policy") == BLOCKED && state.opt("canAttestPaidGeminiKey") == true)
            .put("paidGeminiKeyAttested", state?.opt("paidGeminiKeyAttested") == true)
    }

    private fun item(connector: JSONObject, catalog: List<JSONObject>): JSONObject {
        val id = connector.getString("id")
        val entry = catalog.firstOrNull { it.optString("id") == (connector.string("catalogPresetId") ?: id) }
        val app = openItem(connector, id, entry)
        if (entry == null || entry.isNull("unavailableReason") || app.getString("state") == "needs_reconsent") return app
        // Nobody can sign in to a closed app, so it does not ask, and why it is closed takes the place of the sign-out (project.rs closed).
        app.put("needsReauth", false)
        if (app.getString("state") == "needs_reauth" || app.optString("stateReason") == "sign_in_required") {
            app.put("state", "not_connected").put("stateReason", entry.string("unavailableReason")?.takeIf { it in CLOSED_REASONS } ?: "unknown")
        }
        return app
    }

    private fun openItem(connector: JSONObject, id: String, entry: JSONObject?): JSONObject {
        val spec = connector.optJSONObject("spec")
        val hasSignIn = if (spec?.has("oauth_supported") == true) spec.optBoolean("oauth_supported") else entry?.optBoolean("oauthSupported") == true
        val accounts = connector.optJSONArray("accounts").objects()
        val someIn = accounts.any { !it.optBoolean("needsSignIn") }
        val allOut = hasSignIn && accounts.isNotEmpty() && !someIn
        val setup = connector.optString("onboardingState")
        val health = connector.optString("health")
        val hasFailed = health in setOf("degraded", "refused", "unreachable")
        val asks = health == "needs_auth" || (setup == "needs_auth" && !(someIn && hasFailed))
        fun out(state: String, needsReauth: Boolean, reason: String? = null) =
            JSONObject().put("key", "app:$id").put("state", state).put("needsReauth", needsReauth).put("stateReason", reason)
        val signedOut = if (connector.string("consentedSurfaceHash") != null || someIn) out("needs_reauth", true, "signed_out") else out("not_connected", true, "sign_in_required")
        return when {
            setup == "pending_approval" || setup == "failed" -> out(setup, false)
            setup == "disabled" -> out("not_connected", false)
            setup == "expired" -> out("needs_reauth", true, "session_expired")
            setup == "needs_reconsent" || health == "needs_reconsent" -> if (allOut) signedOut else out("needs_reconsent", true)
            connector.optBoolean("enabled") && (setup in setOf("auth_in_progress", "verifying") || (hasSignIn && setup in setOf("draft", "installing"))) -> out("connecting", false)
            hasSignIn && (asks || allOut) -> signedOut
            else -> out(
                if (!connector.optBoolean("enabled")) "not_connected" else if (hasFailed) "failed" else if (setup == "connected" && health == "healthy") "connected" else "not_connected",
                needsReauth = hasSignIn && accounts.any { it.optBoolean("needsSignIn") },
            )
        }
    }
}
