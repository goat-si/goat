package si.goat.mobile.features.settings.bot

import android.content.Context
import java.net.URI
import java.net.URLDecoder
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings

internal enum class ConnectorOAuthOutcome(val wire: String, val notice: String) {
    OK("ok", "Sign-in finished."),
    CANCELLED("cancelled", "Sign-in was cancelled."),
    ERROR("error", "Sign-in did not finish. Try again, or complete it with the manual callback below."),
}

internal data class ConnectorOAuthReturn(val state: String, val outcome: ConnectorOAuthOutcome)

/** The URL schemes the computer may send a finished connector sign-in to (goat2-contracts connector.rs CONNECTOR_MOBILE_SCHEMES). */
internal val CONNECTOR_MOBILE_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev")

private fun connectorCallbackUri(url: String): URI? = runCatching { URI(url) }.getOrNull()?.takeIf {
    it.scheme?.lowercase() in CONNECTOR_MOBILE_SCHEMES && it.host?.lowercase() == "oauth" && it.path == "/connector-callback"
}

/** The parameters of an authorization or callback URL, in order. */
private fun queryOf(uri: URI): List<Pair<String, String>> = uri.rawQuery.orEmpty().split('&').filter { it.isNotEmpty() }.map { part ->
    URLDecoder.decode(part.substringBefore('='), "UTF-8") to URLDecoder.decode(part.substringAfter('=', ""), "UTF-8")
}

/** Null for anything but the one shape the computer sends: a state and a result, never a code or a token (mcp_oauth_http.rs). */
internal fun parseConnectorOAuthReturn(url: String): ConnectorOAuthReturn? {
    val uri = connectorCallbackUri(url) ?: return null
    if (uri.rawUserInfo != null || uri.port != -1 || uri.rawFragment != null) return null
    val query = runCatching { queryOf(uri) }.getOrNull() ?: return null
    if (query.any { it.first !in setOf("state", "result") }) return null
    val state = query.filter { it.first == "state" }.singleOrNull()?.second?.takeIf { it.isNotBlank() } ?: return null
    val results = query.filter { it.first == "result" }.map { it.second.lowercase() }
    if (results.size > 1) return null
    val wire = results.firstOrNull() ?: ConnectorOAuthOutcome.OK.wire
    return ConnectorOAuthOutcome.entries.firstOrNull { it.wire == wire }?.let { ConnectorOAuthReturn(state, it) }
}

/**
 * True for a pasted address that may finish a Google sign-in. Google names itself. An address with a code that names no other issuer is
 * Google's as far as this phone can tell when [hasGoogleApp] and the sign-in was not started here, because only the computer knows its app.
 */
internal fun mayFinishGoogleSignIn(address: String, hasGoogleApp: Boolean): Boolean {
    if (isGoogleSignInReturn(address)) return true
    if (!hasGoogleApp) return false
    val query = runCatching { queryOf(URI(address.trim())).toMap() }.getOrNull() ?: return true
    if (query["code"].isNullOrBlank() || !query["iss"].isNullOrBlank()) return false
    return !ConnectorOAuthReturns.isOwn(query["state"].orEmpty())
}

/** Matches the browser's return to the sign-in this phone started. The Connectors page reads [result] and shows it once. */
internal object ConnectorOAuthReturns {
    private val started = ConcurrentHashMap.newKeySet<String>()
    /** Every state of this run of the app. [started] forgets one when the browser returns, and a pasted address can still follow. */
    private val own = ConcurrentHashMap.newKeySet<String>()
    private const val FILE = "goat2_connector_sign_ins"
    /** As long as the computer waits for a sign-in (goat2-host-mcp flow.rs LOGIN_TTL_MS). */
    private const val SIGN_IN_LASTS_MS = 10 * 60_000L
    private val latest = MutableStateFlow<ConnectorOAuthReturn?>(null)
    val result: StateFlow<ConnectorOAuthReturn?> = latest.asStateFlow()

    /** Remembers the state of a sign-in that is about to open in the browser. */
    fun expect(authorizationUrl: String) {
        val uri = runCatching { URI(authorizationUrl) }.getOrNull() ?: return
        runCatching { queryOf(uri) }.getOrNull()?.filter { it.first == "state" }?.singleOrNull()?.second?.takeIf { it.isNotBlank() }?.let {
            started.add(it)
            own.add(it)
            saveOwn(it)
        }
    }

    /** True when this phone opened the sign-in that [state] belongs to, also when Android closed the app while the browser was open. */
    fun isOwn(state: String): Boolean {
        val asked = state.trim().ifEmpty { return false }
        return asked in own || (saved()?.getLong(digest(asked), 0L) ?: 0L) > System.currentTimeMillis()
    }

    /** Private to the app. It holds digests with the time they end, never a state, a code or a token. */
    private fun saved() = LiveSettingsSuiteRuntimeBindings.appContext?.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    private fun saveOwn(state: String) {
        val file = saved() ?: return
        val now = System.currentTimeMillis()
        val ended = file.all.filterValues { (it as? Long ?: 0L) <= now }.keys
        file.edit().apply { ended.forEach(::remove) }.putLong(digest(state), now + SIGN_IN_LASTS_MS).apply()
    }

    private fun digest(state: String) =
        MessageDigest.getInstance("SHA-256").digest(state.toByteArray()).joinToString("") { "%02x".format(Locale.ROOT, it) }

    /** True when [url] is a connector callback, which no other part of the app handles. A state this phone did not start is ignored. */
    fun offer(url: String): Boolean {
        if (connectorCallbackUri(url) == null) return false
        parseConnectorOAuthReturn(url)?.takeIf { started.remove(it.state) }?.let { latest.value = it }
        return true
    }

    fun consume(shown: ConnectorOAuthReturn) {
        latest.compareAndSet(shown, null)
    }

    /** [restart] keeps what is on disk, as when Android closes the app. */
    fun resetForTests(restart: Boolean = false) {
        if (!restart) saved()?.edit()?.clear()?.apply()
        started.clear()
        own.clear()
        latest.value = null
    }
}
