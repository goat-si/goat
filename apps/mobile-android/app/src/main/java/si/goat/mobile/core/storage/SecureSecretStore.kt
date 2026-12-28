package si.goat.mobile.core.storage

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import si.goat.mobile.core.models.GoatCoreLog

/**
 * Abstraction for the native encrypted secret store (`goat2_native_secure_prefs`) used by
 * [LegacyExpoSecureStoreMigrator] and the future Rust `SecretStoreBridge` (`M1-A`).
 */
interface SecureSecretStore {
    /** Null only when nothing is stored. Throws when it cannot be read: a caller that took that for "nothing" would replace it. */
    fun getString(key: String): String?

    /** False when it was not stored. */
    fun putString(key: String, value: String): Boolean

    /** False when it was not removed. */
    fun remove(key: String): Boolean

    /** Throws like [getString]. */
    fun contains(key: String): Boolean
}

/**
 * Production Android implementation backed by `androidx.security.crypto.EncryptedSharedPreferences`
 * using `MasterKey.KeyScheme.AES256_GCM` in `goat2_native_secure_prefs.xml` (excluded from Auto
 * Backup and D2D transfer in `backup_rules.xml` and `data_extraction_rules.xml`).
 */
class AndroidEncryptedSecretStore private constructor(
    private val prefs: SharedPreferences,
) : SecureSecretStore {

    override fun getString(key: String): String? = prefs.getString(key, null)

    override fun putString(key: String, value: String): Boolean = write { prefs.edit().putString(key, value).commit() }

    override fun remove(key: String): Boolean = write { prefs.edit().remove(key).commit() }

    override fun contains(key: String): Boolean = prefs.contains(key)

    /** The keystore can refuse, as after a restore from another phone. Its message may quote a key, so only its kind is noted. */
    private inline fun write(action: () -> Boolean): Boolean = try {
        action()
    } catch (refused: Exception) {
        GoatCoreLog.w("The secret store refused a write: ${refused.javaClass.simpleName}")
        false
    }

    companion object {
        const val PREFS_FILE_NAME = "goat2_native_secure_prefs"

        private val openLock = Any()

        @Volatile
        private var cachedEntry: Pair<Context, AndroidEncryptedSecretStore>? = null

        @Volatile
        internal var instanceFactoryForTests: ((Context) -> AndroidEncryptedSecretStore)? = null

        /**
         * Returns the process-scoped [AndroidEncryptedSecretStore] singleton for [context]'s
         * `applicationContext`, avoiding duplicate AndroidKeyStore + Tink initialization across
         * cutover migration and `LiveGoatCoreClient` startup. Failures are never cached so retries
         * can recover cleanly.
         *
         * Throws when the keystore or the file cannot be opened. The file is never deleted for that: it holds the paired
         * computers and the keys of this phone, and the next try can succeed.
         */
        fun open(context: Context): AndroidEncryptedSecretStore {
            val appContext = context.applicationContext
            cachedEntry?.let { (ctx, instance) ->
                if (ctx === appContext) return instance
            }
            return synchronized(openLock) {
                cachedEntry?.let { (ctx, instance) ->
                    if (ctx === appContext) return@synchronized instance
                }
                val factory = instanceFactoryForTests
                val created = if (factory != null) {
                    factory(appContext)
                } else {
                    createEncryptedStore(appContext)
                }
                cachedEntry = appContext to created
                created
            }
        }

        private fun createEncryptedStore(appContext: Context): AndroidEncryptedSecretStore {
            val masterKey = MasterKey.Builder(appContext)
                .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
                .build()
            val encryptedPrefs = EncryptedSharedPreferences.create(
                appContext,
                PREFS_FILE_NAME,
                masterKey,
                EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
                EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM,
            )
            return AndroidEncryptedSecretStore(encryptedPrefs)
        }

        internal fun fromSharedPreferencesForTests(prefs: SharedPreferences): AndroidEncryptedSecretStore =
            AndroidEncryptedSecretStore(prefs)

        internal fun resetForTests() {
            synchronized(openLock) {
                cachedEntry = null
                instanceFactoryForTests = null
            }
        }
    }
}
