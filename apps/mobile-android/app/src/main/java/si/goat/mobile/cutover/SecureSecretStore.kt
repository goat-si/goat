package si.goat.mobile.cutover

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey

/**
 * Abstraction for the native encrypted secret store (`goat2_native_secure_prefs`) used by
 * [LegacyExpoSecureStoreMigrator] and the future Rust `SecretStoreBridge` (`M1-A`).
 */
interface SecureSecretStore {
    fun getString(key: String): String?

    fun putString(key: String, value: String): Boolean

    fun remove(key: String): Boolean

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

    override fun putString(key: String, value: String): Boolean =
        prefs.edit().putString(key, value).commit()

    override fun remove(key: String): Boolean =
        prefs.edit().remove(key).commit()

    override fun contains(key: String): Boolean = prefs.contains(key)

    companion object {
        const val PREFS_FILE_NAME = "goat2_native_secure_prefs"

        fun open(context: Context): AndroidEncryptedSecretStore {
            val appContext = context.applicationContext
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
    }
}
