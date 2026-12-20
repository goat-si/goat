package si.goat.mobile.cutover

import android.content.Context
import android.util.Base64
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.charset.StandardCharsets
import java.security.PrivateKey
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.MigrationFailureReason
import si.goat.mobile.core.storage.SecureSecretStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LegacyExpoSecureStoreCutoverSecurityTest {

    private lateinit var context: Context
    private lateinit var targetStore: MapSecretStore
    private lateinit var keyStore: MapKeyStoreLookup

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        context.getSharedPreferences(LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
        targetStore = MapSecretStore()
        keyStore = MapKeyStoreLookup()
    }

    @Test
    fun legacyStorageKeyAndGoatStorageKeyMirrorCrossOsT3Aliases() {
        assertEquals("t3code.connections", LegacyExpoSecureStoreMigrator.legacyStorageKey("goat.connections"))
        assertEquals("t3code:prefs", LegacyExpoSecureStoreMigrator.legacyStorageKey("goat:prefs"))
        assertEquals(
            "t3:chatgpt-sharing-welcome:v1",
            LegacyExpoSecureStoreMigrator.legacyStorageKey("goat:chatgpt-sharing-welcome:v1"),
        )
        assertEquals(
            "t3.backgroundActivity.clientId",
            LegacyExpoSecureStoreMigrator.legacyStorageKey("goat.backgroundActivity.clientId"),
        )
        assertNull(LegacyExpoSecureStoreMigrator.legacyStorageKey("other.key"))

        assertEquals("goat.connections", LegacyExpoSecureStoreMigrator.goatStorageKey("t3code.connections"))
        assertEquals("goat:prefs", LegacyExpoSecureStoreMigrator.goatStorageKey("t3code:prefs"))
        assertEquals(
            "goat:chatgpt-sharing-welcome:v1",
            LegacyExpoSecureStoreMigrator.goatStorageKey("t3:chatgpt-sharing-welcome:v1"),
        )
        assertEquals(
            "goat.backgroundActivity.clientId",
            LegacyExpoSecureStoreMigrator.goatStorageKey("t3.backgroundActivity.clientId"),
        )
    }

    @Test
    fun adoptsLegacyT3CodeAliasUnderCanonicalGoatKeyWhenCanonicalAbsent() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey
        putLegacy("key_v1-t3code.connections", encryptAes("[\"legacy-host\"]", aesKey, requireAuth = false))

        val report = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore).migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals(listOf("goat.connections"), report.migratedKeys)
        assertEquals("[\"legacy-host\"]", targetStore.getString("goat.connections"))
        assertNull(targetStore.getString("t3code.connections"))
    }

    @Test
    fun tombstoneOnCanonicalGoatKeyFiltersOutAndNeverResurrectsLegacyT3CodeValue() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey

        putLegacy("key_v1-t3code.connections", encryptAes("[\"deleted-host\"]", aesKey, requireAuth = false))
        putLegacy(
            "key_v1-goat.connections",
            encryptAes(LegacyExpoSecureStoreMigrator.REMOVED_STORAGE_VALUE, aesKey, requireAuth = false),
        )

        val report = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore).migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertTrue(report.migratedKeys.isEmpty())
        assertEquals(listOf("goat.connections"), report.skippedExistingKeys)
        assertNull(targetStore.getString("goat.connections"))
        assertNull(targetStore.getString("t3code.connections"))
    }

    @Test
    fun requireAuthenticationTrueFailsClosedEvenWhenAuthenticatedKeyExistsInKeystore() {
        val authKey = generateAes256Key()
        val authAlias =
            "${LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION}:${LegacyExpoSecureStoreMigrator.DEFAULT_KEYCHAIN_SERVICE}:${LegacyExpoSecureStoreMigrator.KEYSTORE_AUTHENTICATED_SUFFIX}"
        keyStore.secretKeys[authAlias] = authKey

        putLegacy(
            "key_v1-goat.approval.biometric",
            encryptAes("sensitive-biometric-key", authKey, requireAuth = true, alias = authAlias),
        )

        val report = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore).migrateIfNeeded()

        assertFalse(report.isCleanSuccess)
        assertFalse(report.markedComplete)
        assertNull(targetStore.getString("goat.approval.biometric"))
        assertEquals(1, report.failures.size)
        assertEquals(MigrationFailureReason.AUTHENTICATION_REQUIRED, report.failures.first().reason)
    }

    private fun putLegacy(rawKey: String, value: String) {
        context.getSharedPreferences(LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(rawKey, value)
            .commit()
    }

    private fun generateAes256Key(): SecretKey =
        KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

    private fun encryptAes(
        plaintext: String,
        key: SecretKey,
        requireAuth: Boolean,
        alias: String = LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS,
    ): String {
        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key, GCMParameterSpec(128, iv))
        val ct = cipher.doFinal(plaintext.toByteArray(StandardCharsets.UTF_8))
        return JSONObject().apply {
            put("scheme", "aes")
            put("ct", Base64.encodeToString(ct, Base64.NO_WRAP))
            put("iv", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("tlen", 128)
            put("usesKeystoreSuffix", true)
            put("keystoreAlias", alias)
            put("requireAuthentication", requireAuth)
        }.toString()
    }

    private class MapSecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun getString(key: String): String? = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String): Boolean {
            data.remove(key)
            return true
        }
        override fun contains(key: String): Boolean = data.containsKey(key)
    }

    private class MapKeyStoreLookup : KeyStoreLookup {
        val secretKeys = LinkedHashMap<String, SecretKey>()
        override fun getSecretKey(alias: String): SecretKey? = secretKeys[alias]
        override fun getPrivateKey(alias: String): PrivateKey? = null
    }
}
