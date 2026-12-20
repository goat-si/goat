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
import java.security.KeyPairGenerator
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
class LegacyExpoSecureStoreMigratorTest {

    private lateinit var context: Context
    private lateinit var targetStore: InMemorySecretStore
    private lateinit var keyStore: FakeKeyStoreLookup

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        context.getSharedPreferences(LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
        targetStore = InMemorySecretStore()
        keyStore = FakeKeyStoreLookup()
    }

    @Test
    fun migratesSuffixedAesGcmEntryWithExactExpoFormat() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey

        val envelope = encryptAesEnvelope(
            plaintext = """["node-alpha","node-beta"]""",
            key = aesKey,
            usesKeystoreSuffix = true,
            keystoreAlias = LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS,
            requireAuthentication = false,
        )
        putLegacyEntry("key_v1-goat.pen.machines", envelope)

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertFalse(report.alreadyMigrated)
        assertTrue(report.markedComplete)
        assertEquals(listOf("goat.pen.machines"), report.migratedKeys)
        assertEquals("""["node-alpha","node-beta"]""", targetStore.getString("goat.pen.machines"))
        assertEquals(
            LegacyExpoSecureStoreMigrator.MARKER_DONE_VALUE,
            targetStore.getString(LegacyExpoSecureStoreMigrator.MIGRATION_MARKER_KEY),
        )
        // Legacy SharedPreferences stays intact for pre-mutation rollback safety.
        val legacyPrefs = context.getSharedPreferences(
            LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
            Context.MODE_PRIVATE,
        )
        assertTrue(legacyPrefs.contains("key_v1-goat.pen.machines"))
    }

    @Test
    fun migratesLegacyUnsuffixedAliasAndPreservesHyphenatedUnprefixedKeys() {
        val legacyKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.LEGACY_UNSUFFIXED_AES_ALIAS] = legacyKey

        // Explicit usesKeystoreSuffix=false on prefixed key
        putLegacyEntry(
            "key_v1-goat.secret.phone-identity.v1",
            encryptAesEnvelope(
                plaintext = "phone-id-secret-value",
                key = legacyKey,
                usesKeystoreSuffix = false,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )
        // Legacy unprefixed key containing hyphens with omitted usesKeystoreSuffix (probes suffixed -> unsuffixed)
        putLegacyEntry(
            "goat.connection-catalog.v1",
            encryptAesEnvelope(
                plaintext = """{"version":1}""",
                key = legacyKey,
                usesKeystoreSuffix = null,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals(
            listOf("goat.connection-catalog.v1", "goat.secret.phone-identity.v1"),
            report.migratedKeys,
        )
        assertEquals("phone-id-secret-value", targetStore.getString("goat.secret.phone-identity.v1"))
        assertEquals("""{"version":1}""", targetStore.getString("goat.connection-catalog.v1"))
    }

    @Test
    fun fallsBackToUnsuffixedKeyWhenBothAliasesExistAndEntryWasEncryptedWithLegacyAlias() {
        val newerSuffixedKey = generateAes256Key()
        val olderUnsuffixedKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = newerSuffixedKey
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.LEGACY_UNSUFFIXED_AES_ALIAS] = olderUnsuffixedKey

        // Entry encrypted with older unsuffixed key without usesKeystoreSuffix flag:
        // suffixed attempt throws AEADBadTagException, migrator probes unsuffixed alias next and succeeds.
        putLegacyEntry(
            "key_v1-goat.offline-outbox.dek.env-prod",
            encryptAesEnvelope(
                plaintext = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                key = olderUnsuffixedKey,
                usesKeystoreSuffix = null,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            targetStore.getString("goat.offline-outbox.dek.env-prod"),
        )
    }

    @Test
    fun migratesCustomKeychainServiceFromKeystoreAlias() {
        val customAlias = "AES/GCM/NoPadding:custom_svc:keystoreUnauthenticated"
        val customKey = generateAes256Key()
        keyStore.secretKeys[customAlias] = customKey

        putLegacyEntry(
            "custom_svc-goat.secret.home-token.v1",
            encryptAesEnvelope(
                plaintext = "tok_live_custom",
                key = customKey,
                usesKeystoreSuffix = true,
                keystoreAlias = customAlias,
                requireAuthentication = false,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals("tok_live_custom", targetStore.getString("goat.secret.home-token.v1"))
    }

    @Test
    fun migratesLegacyHybridRsaAesEnvelope() {
        val rsaKeyPair = KeyPairGenerator.getInstance("RSA").apply { initialize(2048) }.generateKeyPair()
        val rsaAlias = "${LegacyExpoSecureStoreMigrator.RSA_ALIAS_PREFIX}:key_v1:keystoreUnauthenticated"
        keyStore.privateKeys[rsaAlias] = rsaKeyPair.private

        val ephemAesKey = generateAes256Key()
        val rsaCipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.RSA_TRANSFORMATION)
        rsaCipher.init(Cipher.ENCRYPT_MODE, rsaKeyPair.public)
        val wrappedKey = rsaCipher.doFinal(ephemAesKey.encoded)

        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val aesCipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        aesCipher.init(Cipher.ENCRYPT_MODE, ephemAesKey, GCMParameterSpec(128, iv))
        val ciphertext = aesCipher.doFinal("hybrid-secret-payload".toByteArray(StandardCharsets.UTF_8))

        val envelope = JSONObject().apply {
            put("scheme", "hybrid")
            // Authentic expo-secure-store@58.0.2 HybridAESEncryptor.kt field name: "esk".
            put("esk", Base64.encodeToString(wrappedKey, Base64.NO_WRAP))
            put("ct", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
            put("iv", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("tlen", 128)
            put("usesKeystoreSuffix", true)
        }.toString()

        putLegacyEntry("key_v1-goat.mobile.cloud.roomKey.v1", envelope)

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals("hybrid-secret-payload", targetStore.getString("goat.mobile.cloud.roomKey.v1"))
    }

    @Test
    fun prefersCurrentPrefixedKeyOverStaleLegacyUnprefixedDuplicate() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey

        // Legacy unprefixed entry sorts lexicographically before "key_v1-..." but is stale.
        putLegacyEntry(
            "goat.pen.machines",
            encryptAesEnvelope(
                plaintext = """["stale-node"]""",
                key = aesKey,
                usesKeystoreSuffix = false,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )
        putLegacyEntry(
            "key_v1-goat.pen.machines",
            encryptAesEnvelope(
                plaintext = """["current-node"]""",
                key = aesKey,
                usesKeystoreSuffix = true,
                keystoreAlias = LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS,
                requireAuthentication = false,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertTrue(report.isCleanSuccess)
        assertEquals(listOf("goat.pen.machines"), report.migratedKeys)
        assertEquals("""["current-node"]""", targetStore.getString("goat.pen.machines"))
    }

    @Test
    fun doesNotDowngradeToStaleUnprefixedDuplicateWhenCurrentPrefixedKeyIsCorrupt() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey

        putLegacyEntry(
            "goat.pen.machines",
            encryptAesEnvelope(
                plaintext = """["stale-revoked-node"]""",
                key = aesKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )
        val corruptCurrent = JSONObject(
            encryptAesEnvelope(
                plaintext = """["current-node"]""",
                key = aesKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        ).apply {
            val rawCt = Base64.decode(getString("ct"), Base64.DEFAULT)
            rawCt[0] = (rawCt[0].toInt() xor 0xFF).toByte()
            put("ct", Base64.encodeToString(rawCt, Base64.NO_WRAP))
        }.toString()
        putLegacyEntry("key_v1-goat.pen.machines", corruptCurrent)

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertFalse(report.markedComplete)
        assertNull(targetStore.getString("goat.pen.machines"))
        assertEquals(1, report.failures.size)
        assertEquals("key_v1-goat.pen.machines", report.failures.first().rawPrefKey)
        assertEquals(MigrationFailureReason.DECRYPTION_FAILED, report.failures.first().reason)
    }

    @Test
    fun requireAuthenticationTrueDoesNotFallbackToUnauthenticatedKeystoreAlias() {
        val unauthKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = unauthKey

        putLegacyEntry(
            "key_v1-goat.auth.protected",
            encryptAesEnvelope(
                plaintext = "biometric-secret",
                key = unauthKey,
                usesKeystoreSuffix = true,
                // Even if envelope explicitly points at :keystoreUnauthenticated, requireAuthentication=true rejects it.
                keystoreAlias = LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS,
                requireAuthentication = true,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertFalse(report.markedComplete)
        assertNull(targetStore.getString("goat.auth.protected"))
        assertEquals(MigrationFailureReason.AUTHENTICATION_REQUIRED, report.failures.first().reason)
    }

    @Test
    fun handlesBadCiphertextMalformedJsonAndMissingKeyWithoutCrashingOrMarkingComplete() {
        val validKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = validKey

        // 1. Valid entry that must still migrate cleanly
        putLegacyEntry(
            "key_v1-goat.pen.pairings",
            encryptAesEnvelope(
                plaintext = """["pair-1"]""",
                key = validKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )

        // 2. Tampered ciphertext -> AEADBadTagException
        val tamperedJson = JSONObject(
            encryptAesEnvelope(
                plaintext = "tampered",
                key = validKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        ).apply {
            val rawCt = Base64.decode(getString("ct"), Base64.DEFAULT)
            rawCt[0] = (rawCt[0].toInt() xor 0xFF).toByte()
            put("ct", Base64.encodeToString(rawCt, Base64.NO_WRAP))
        }.toString()
        putLegacyEntry("key_v1-goat.bad.ciphertext", tamperedJson)

        // 3. Corrupt JSON envelope containing sensitive token-like text that must never leak into detail
        putLegacyEntry("key_v1-goat.corrupt.json", "{secret_value_should_not_leak")

        // 4. Invalid GCM tag length
        putLegacyEntry(
            "key_v1-goat.bad.tlen",
            JSONObject().apply {
                put("scheme", "aes")
                put("ct", Base64.encodeToString(byteArrayOf(1, 2, 3), Base64.NO_WRAP))
                put("iv", Base64.encodeToString(ByteArray(12), Base64.NO_WRAP))
                put("tlen", 64)
            }.toString(),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertFalse(report.markedComplete)
        assertFalse(report.isCleanSuccess)
        assertNull(targetStore.getString(LegacyExpoSecureStoreMigrator.MIGRATION_MARKER_KEY))
        assertEquals(listOf("goat.pen.pairings"), report.migratedKeys)
        assertEquals("""["pair-1"]""", targetStore.getString("goat.pen.pairings"))

        val failuresByKey = report.failures.associateBy { it.logicalKey }
        assertEquals(
            MigrationFailureReason.DECRYPTION_FAILED,
            failuresByKey["goat.bad.ciphertext"]?.reason,
        )
        assertEquals(
            MigrationFailureReason.MALFORMED_ENVELOPE,
            failuresByKey["goat.corrupt.json"]?.reason,
        )
        assertFalse(
            failuresByKey["goat.corrupt.json"]?.detail.orEmpty().contains("secret_value_should_not_leak"),
        )
        assertEquals(
            MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
            failuresByKey["goat.bad.tlen"]?.reason,
        )
    }

    @Test
    fun reportsKeyNotFoundWhenKeystoreHasNoMatchingAlias() {
        val ephemeralKey = generateAes256Key()
        // Intentionally NOT inserted into keyStore
        putLegacyEntry(
            "key_v1-goat.cloud.dpop-proof-key",
            encryptAesEnvelope(
                plaintext = "dpop-jwk",
                key = ephemeralKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertFalse(report.markedComplete)
        assertEquals(1, report.failures.size)
        assertEquals(MigrationFailureReason.KEY_NOT_FOUND, report.failures.first().reason)
    }

    @Test
    fun migrationIsIdempotentAndDoesNotOverwriteExistingNativeSecrets() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey

        putLegacyEntry(
            "key_v1-goat.secret.home-token.v1",
            encryptAesEnvelope(
                plaintext = "old-token",
                key = aesKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )
        // Simulate a key already rotated in native store before forced re-run
        targetStore.putString("goat.secret.home-token.v1", "rotated-native-token")

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val firstRun = migrator.migrateIfNeeded()
        assertTrue(firstRun.isCleanSuccess)
        assertEquals(listOf("goat.secret.home-token.v1"), firstRun.skippedExistingKeys)
        assertEquals("rotated-native-token", targetStore.getString("goat.secret.home-token.v1"))

        val secondRun = migrator.migrateIfNeeded()
        assertTrue(secondRun.alreadyMigrated)
        assertTrue(secondRun.migratedKeys.isEmpty())
        assertTrue(secondRun.failures.isEmpty())
    }

    @Test
    fun targetPersistenceFailurePreventsMarkingMigrationComplete() {
        val aesKey = generateAes256Key()
        keyStore.secretKeys[LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS] = aesKey
        putLegacyEntry(
            "key_v1-goat.pen.machines",
            encryptAesEnvelope(
                plaintext = """["m1"]""",
                key = aesKey,
                usesKeystoreSuffix = true,
                keystoreAlias = null,
                requireAuthentication = false,
            ),
        )
        targetStore.failWrites = true

        val migrator = LegacyExpoSecureStoreMigrator.create(context, targetStore, keyStore)
        val report = migrator.migrateIfNeeded()

        assertFalse(report.markedComplete)
        assertEquals(1, report.failures.size)
        assertEquals(MigrationFailureReason.PERSISTENCE_FAILED, report.failures.first().reason)
    }

    private fun putLegacyEntry(rawKey: String, value: String) {
        val prefs = context.getSharedPreferences(
            LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
            Context.MODE_PRIVATE,
        )
        prefs.edit().putString(rawKey, value).commit()
    }

    private fun generateAes256Key(): SecretKey =
        KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

    private fun encryptAesEnvelope(
        plaintext: String,
        key: SecretKey,
        usesKeystoreSuffix: Boolean?,
        keystoreAlias: String?,
        requireAuthentication: Boolean,
    ): String {
        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key, GCMParameterSpec(128, iv))
        val ciphertext = cipher.doFinal(plaintext.toByteArray(StandardCharsets.UTF_8))

        return JSONObject().apply {
            put("scheme", "aes")
            put("ct", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
            put("iv", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("tlen", 128)
            put("requireAuthentication", requireAuthentication)
            if (usesKeystoreSuffix != null) {
                put("usesKeystoreSuffix", usesKeystoreSuffix)
            }
            if (keystoreAlias != null) {
                put("keystoreAlias", keystoreAlias)
            }
        }.toString()
    }

    private class FakeKeyStoreLookup : KeyStoreLookup {
        val secretKeys = mutableMapOf<String, SecretKey>()
        val privateKeys = mutableMapOf<String, PrivateKey>()

        override fun getSecretKey(alias: String): SecretKey? = secretKeys[alias]

        override fun getPrivateKey(alias: String): PrivateKey? = privateKeys[alias]
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        var failWrites: Boolean = false

        override fun getString(key: String): String? = map[key]

        override fun putString(key: String, value: String): Boolean {
            if (failWrites) return false
            map[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            map.remove(key)
            return true
        }

        override fun contains(key: String): Boolean = map.containsKey(key)
    }
}
