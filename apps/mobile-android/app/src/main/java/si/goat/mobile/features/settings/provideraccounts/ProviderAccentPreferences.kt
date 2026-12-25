package si.goat.mobile.features.settings.provideraccounts

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.threads.normalizeProviderAccent

/**
 * Account colours picked on this phone. The computer has no field for them, so they stay here, per computer and account.
 * Without a [Context] they last as long as the process.
 */
internal class ProviderAccentPreferences(context: Context? = null) {
    private val appContext = context?.applicationContext
    private val store: SharedPreferences? by lazy { appContext?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE) }
    private val unsaved = ConcurrentHashMap<String, String>()

    fun get(environmentId: String, instanceId: String): String? {
        val key = key(environmentId, instanceId)
        return normalizeProviderAccent(store?.getString(key, null) ?: unsaved[key])
    }

    /** A null or malformed [accent] goes back to the automatic colour. */
    fun set(environmentId: String, instanceId: String, accent: String?) {
        val key = key(environmentId, instanceId)
        val next = normalizeProviderAccent(accent)
        val kept = store
        when {
            kept != null -> kept.edit().apply { if (next == null) remove(key) else putString(key, next) }.apply()
            next == null -> unsaved.remove(key)
            else -> unsaved[key] = next
        }
    }

    private fun key(environmentId: String, instanceId: String) = "$environmentId::$instanceId"

    private companion object {
        const val PREFS_NAME = "goat2_provider_account_colors"
    }
}
