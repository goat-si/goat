package si.goat.mobile.cutover

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.util.Base64
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.ConnectionRouteKind
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.PrivateKey
import java.security.SecureRandom
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import si.goat.mobile.core.storage.CutoverMachineHydrator
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.LocalCatalogMetadataProvider
import si.goat.mobile.core.storage.MigrationFailure
import si.goat.mobile.core.storage.MigrationFailureReason
import si.goat.mobile.core.storage.MigrationReport
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.core.storage.SecureSecretStore

/**
 * Class C4 regression suite for Android cutover machine hydration & pre-cutover gating
 * (mirroring iOS `#6745` + `#6766` + `#6745` notes #1–#3).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CutoverMachineHydrationTest {

    private companion object {
        const val NODE_A = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
        const val NODE_B = "bbbbbbbbbbbbbbbbbbbbbbbbbe"
        const val PUB_A = "pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        const val PUB_B = "pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
        const val PRIV_A = "privKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        const val PRIV_B = "privKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
        const val SERVER_PUB_A = "serverNoisePubA0000000000000000000000000000"
        const val SERVER_PUB_B = "serverNoisePubB0000000000000000000000000000"
        const val KEY_REF_A = "goat.pen.key.$PUB_A"
        const val KEY_REF_B = "goat.pen.key.$PUB_B"
        const val RELAY = "wss://158-180-76-7.sslip.io"
    }

    private class SpySecretStore(
        var failNextPut: Boolean = false,
    ) : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        var readCount: Int = 0
            private set
        var writeCount: Int = 0
            private set
        var containsCount: Int = 0
            private set

        fun seed(key: String, value: String) {
            map[key] = value
        }

        override fun getString(key: String): String? {
            readCount += 1
            return map[key]
        }

        override fun putString(key: String, value: String): Boolean {
            writeCount += 1
            if (failNextPut) {
                failNextPut = false
                return false
            }
            map[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            map.remove(key)
            return true
        }

        override fun contains(key: String): Boolean {
            containsCount += 1
            return map.containsKey(key)
        }
    }

    private class SpyCatalogProvider(
        private val envelopeJson: String? = null,
        private val failure: Throwable? = null,
    ) : LocalCatalogMetadataProvider {
        var readCount: Int = 0
            private set

        override fun readCatalogMetadataEnvelopeJson(): String? {
            readCount += 1
            failure?.let { throw it }
            return envelopeJson
        }
    }

    private fun makeTempDir(): File {
        val context = ApplicationProvider.getApplicationContext<Context>()
        return File(context.cacheDir, "goat-android-cutover-${UUID.randomUUID()}").apply { mkdirs() }
    }

    private fun rnRealFixtureCatalogV2Envelope(): String {
        val innerDoc = """{"schemaVersion":1,"hub":{"environmentId":"env-mbp-hub"},"targets":[{"_tag":"Goat2PenConnectionTarget","environmentId":"env-mac-studio","label":"Mac Studio","connectionId":"pen:$NODE_A","nodeId":"$NODE_A","noisePub":"$SERVER_PUB_A","relays":["$RELAY"],"direct":["100.64.1.11:47021","100.64.1.10:47021"],"phoneKeyRef":"$KEY_REF_A"},{"_tag":"Goat2PenConnectionTarget","environmentId":"env-mbp-hub","label":"Demo Mac","connectionId":"pen:$NODE_B","nodeId":"$NODE_B","noisePub":"$SERVER_PUB_B","relays":["$RELAY"],"phoneKeyRef":"$KEY_REF_B"}],"profiles":[],"credentials":[],"remoteDpopTokens":[],"disabledEnvironmentIds":[],"hubProxyTargets":[],"hubProxyProfiles":[]}"""
        return JSONObject().apply {
            put("schemaVersion", 2)
            put("metadataDocumentRaw", innerDoc)
            put("credentialIds", org.json.JSONArray())
            put("remoteDpopEnvironmentIds", org.json.JSONArray())
            put("lastSeenByEnvironmentId", JSONObject())
        }.toString()
    }

    private fun rnRealFixtureSecrets(): Map<String, String> = linkedMapOf(
        KEY_REF_A to PRIV_A,
        KEY_REF_B to PRIV_B,
        CutoverMachineHydrator.PEN_PAIRINGS_INDEX to """["$NODE_A","$NODE_B"]""",
        CutoverMachineHydrator.penPairingKey(NODE_A) to """{"current":{"key":{"publicKey":"$PUB_A","privateKeyRef":"$KEY_REF_A"},"server":{"nodeId":"$NODE_A","noisePub":"$SERVER_PUB_A","relays":["$RELAY"],"direct":["100.64.1.10:47021"]},"deviceId":"dev-phone-a","pairedAt":1766100000000}}""",
        CutoverMachineHydrator.penPairingKey(NODE_B) to """{"current":{"key":{"publicKey":"$PUB_B","privateKeyRef":"$KEY_REF_B"},"server":{"nodeId":"$NODE_B","noisePub":"$SERVER_PUB_B","relays":["$RELAY"]},"deviceId":"dev-phone-b","pairedAt":1766100005000}}""",
        CutoverMachineHydrator.PEN_MACHINES_INDEX to """["$NODE_A","$NODE_B"]""",
        CutoverMachineHydrator.penMachineKey(NODE_A) to """{"nodeId":"$NODE_A","noisePub":"$SERVER_PUB_A","relays":["$RELAY"],"direct":["100.64.1.10:47021"],"manualDirect":["100.64.1.11:47021"],"phoneKeyRef":"$KEY_REF_A","pairedAt":1766100000000,"deviceId":"dev-phone-a","environmentId":"env-mac-studio","label":"Mac Studio"}""",
        CutoverMachineHydrator.penMachineKey(NODE_B) to """{"nodeId":"$NODE_B","noisePub":"$SERVER_PUB_B","relays":["$RELAY"],"phoneKeyRef":"$KEY_REF_B","pairedAt":1766100005000,"deviceId":"dev-phone-b","environmentId":"env-mbp-hub","label":"Demo Mac"}""",
    )

    private fun encryptExpoAesEnvelope(plaintext: String, aesKey: SecretKey): String {
        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, aesKey, GCMParameterSpec(128, iv))
        val ct = cipher.doFinal(plaintext.toByteArray(StandardCharsets.UTF_8))
        return JSONObject().apply {
            put("scheme", "aes")
            put("ct", Base64.encodeToString(ct, Base64.NO_WRAP))
            put("iv", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("tlen", 128)
            put("usesKeystoreSuffix", true)
        }.toString()
    }

    private fun createPost6443ConversationsWalDb(file: File, envelopeJson: String) {
        SQLiteDatabase.openOrCreateDatabase(file, null).use { db ->
            db.enableWriteAheadLogging()
            db.execSQL(
                """
                CREATE TABLE kv_entries (
                    key TEXT PRIMARY KEY NOT NULL,
                    value BLOB NOT NULL,
                    version INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER
                )
                """.trimIndent(),
            )
            db.insertOrThrow(
                "kv_entries",
                null,
                ContentValues().apply {
                    put("key", SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY)
                    put("value", envelopeJson.toByteArray(StandardCharsets.UTF_8))
                    put("version", 1L)
                    put("updated_at_ms", 1797682462956L)
                },
            )
            db.insertOrThrow(
                "kv_entries",
                null,
                ContentValues().apply {
                    put("key", SQLiteCatalogMetadataProvider.RUST_MIGRATION_SENTINEL_KEY)
                    put("value", """{"v":1,"migratedAtMs":1766100100000,"importedCount":1,"skippedCount":0}""".toByteArray(StandardCharsets.UTF_8))
                    put("version", 2L)
                    put("updated_at_ms", 1766100100000L)
                },
            )
        }
    }

    private fun cleanCompletedState(): CutoverMigrationState.Completed = CutoverMigrationState.Completed(
        MigrationReport(
            alreadyMigrated = false,
            markedComplete = true,
            migratedKeys = listOf(CutoverMachineHydrator.PEN_MACHINES_INDEX),
            skippedExistingKeys = emptyList(),
            failures = emptyList(),
        ),
    )

    @Test
    fun endToEndRealRnCutoverHydratesPairedMachinesActiveHubAndPerMachineNoiseKeys() = runTest {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        app.awaitCutoverMigration()

        val tempDir = makeTempDir()
        val convDb = File(tempDir, SQLiteCatalogMetadataProvider.CONVERSATIONS_DB_NAME)
        val envelopeJson = rnRealFixtureCatalogV2Envelope()
        createPost6443ConversationsWalDb(convDb, envelopeJson)

        val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val lookup = object : KeyStoreLookup {
            override fun getSecretKey(alias: String): SecretKey? =
                if (alias == LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS) aesKey else null

            override fun getPrivateKey(alias: String): PrivateKey? = null
        }
        val legacyPrefs = app.getSharedPreferences(LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME, Context.MODE_PRIVATE)
        legacyPrefs.edit().clear().commit()
        val editor = legacyPrefs.edit()
        for ((logicalKey, value) in rnRealFixtureSecrets()) {
            editor.putString("key_v1-$logicalKey", encryptExpoAesEnvelope(value, aesKey))
        }
        assertTrue(editor.commit())

        try {
            val nativeSecrets = SpySecretStore()
            val catalogProvider = SQLiteCatalogMetadataProvider(conversationsDbFile = convDb)
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { nativeSecrets },
                keyStoreLookup = lookup,
                localCatalogMetadataProvider = catalogProvider,
            )
            val settled = app.awaitCutoverMigration()
            assertTrue("Expected Completed, got $settled", settled is CutoverMigrationState.Completed)
            assertTrue(app.isCutoverAllowedSync)

            val hydration = app.cutoverHydrationResult.value
            assertNotNull(hydration)
            assertEquals("catalog_v2", hydration!!.source)
            assertTrue(hydration.didPersist)
            assertEquals(0, hydration.skippedIncompleteCount)
            assertEquals("env-mbp-hub", hydration.activeMachineId)
            assertEquals(listOf("env-mac-studio", "env-mbp-hub"), hydration.machines.map { it.environmentId })

            // Verify durable native store & per-machine Noise private key resolution (same phone, 0 re-pairings).
            val pairedStore = CutoverPairedMachineStore(nativeSecrets)
            val persisted = pairedStore.loadPairedMachines()
            assertEquals(2, persisted.size)
            assertEquals("env-mbp-hub", pairedStore.loadActiveMachineId())

            val studio = persisted.first { it.environmentId == "env-mac-studio" }
            assertEquals(ConnectionRouteKind.TAILSCALE, studio.routeKind)
            assertEquals(listOf("100.64.1.11:47021", "100.64.1.10:47021"), studio.direct)
            assertEquals("dev-phone-a", studio.deviceId)
            assertEquals(KEY_REF_A, studio.phoneKeyRef)
            assertEquals(PRIV_A, pairedStore.resolvePhoneNoiseKeyB64(studio))

            val demoMac = persisted.first { it.environmentId == "env-mbp-hub" }
            assertEquals(ConnectionRouteKind.PEN_RELAY, demoMac.routeKind)
            assertEquals(KEY_REF_B, demoMac.phoneKeyRef)
            assertEquals(PRIV_B, pairedStore.resolvePhoneNoiseKeyB64(demoMac))

            // Legacy SecureStore entries remain untouched for rollback safety (check 2b).
            assertEquals(rnRealFixtureSecrets().size, legacyPrefs.all.size)

            // Relaunch idempotency (check 4): hydration skips with 0 writes.
            val writesBeforeRelaunch = nativeSecrets.writeCount
            val relaunch = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = settled,
                store = pairedStore,
                localCatalogMetadataProvider = catalogProvider,
            )
            assertEquals("already_initialized", relaunch.source)
            assertFalse(relaunch.didPersist)
            assertEquals(2, relaunch.machines.size)
            assertEquals(writesBeforeRelaunch, nativeSecrets.writeCount)

            // Explicit native removal (check 4b): removing all machines writes "[]" and stays removed on relaunch.
            assertTrue(pairedStore.savePairedMachines(emptyList()))
            val writesAfterRemove = nativeSecrets.writeCount
            val afterRemovalRelaunch = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = settled,
                store = pairedStore,
                localCatalogMetadataProvider = catalogProvider,
            )
            assertEquals("already_initialized", afterRemovalRelaunch.source)
            assertFalse(afterRemovalRelaunch.didPersist)
            assertTrue(afterRemovalRelaunch.machines.isEmpty())
            assertEquals(writesAfterRemove, nativeSecrets.writeCount)
        } finally {
            legacyPrefs.edit().clear().commit()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun hydrateRefusesAllNonCompletedStatesWithZeroStoreOrSqliteAccess() = runTest {
        val secretStore = SpySecretStore()
        for ((k, v) in rnRealFixtureSecrets()) {
            secretStore.seed(k, v)
        }
        val pairedStore = CutoverPairedMachineStore(secretStore)
        val catalogSpy = SpyCatalogProvider(envelopeJson = rnRealFixtureCatalogV2Envelope())

        val incompleteReport = MigrationReport(
            alreadyMigrated = false,
            markedComplete = false,
            migratedKeys = emptyList(),
            skippedExistingKeys = emptyList(),
            failures = listOf(
                MigrationFailure("key_v1-x", "x", MigrationFailureReason.KEY_NOT_FOUND, "missing"),
            ),
        )
        val blockedStates = listOf(
            CutoverMigrationState.Pending,
            CutoverMigrationState.Running,
            CutoverMigrationState.Incomplete(incompleteReport),
            CutoverMigrationState.Failed("KeyStoreException"),
        )
        for (state in blockedStates) {
            assertFalse("State $state must not allow client startup", state.allowsClientStartup)
            val result = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = state,
                store = pairedStore,
                localCatalogMetadataProvider = catalogSpy,
            )
            assertEquals("cutover_not_completed", result.source)
            assertFalse(result.didPersist)
            assertTrue(result.machines.isEmpty())
        }
        assertEquals(0, secretStore.readCount)
        assertEquals(0, secretStore.writeCount)
        assertEquals(0, secretStore.containsCount)
        assertEquals(0, catalogSpy.readCount)

        // Application-level Incomplete cutover leaves cutoverHydrationResult null and fails closed.
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        app.awaitCutoverMigration()
        val legacyPrefs = app.getSharedPreferences(LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME, Context.MODE_PRIVATE)
        legacyPrefs.edit().clear().putString("key_v1-goat.broken", "not-json").commit()
        try {
            val targetSpy = SpySecretStore()
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { targetSpy },
                localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = null),
            )
            val settled = app.awaitCutoverMigration()
            assertTrue(settled is CutoverMigrationState.Incomplete)
            assertFalse(app.isCutoverAllowedSync)
            assertNull(app.cutoverHydrationResult.value)
            val refused = app.hydrateMigratedMachinesPostCutover(
                secretStore = targetSpy,
                localCatalogMetadataProvider = catalogSpy,
            )
            assertEquals("cutover_not_completed", refused.source)
            assertEquals(0, catalogSpy.readCount)
        } finally {
            legacyPrefs.edit().clear().commit()
        }
    }

    @Test
    fun failClosedRejectsMissingKeyPendingOnlyPairingRefusedAtAndCorruptCatalogV2() {
        // 1. Corrupt catalog_v2 fails closed without falling back to stale catalog_v1 or goat.pen.machines.
        run {
            val store = SpySecretStore()
            rnRealFixtureSecrets().forEach { (k, v) -> store.seed(k, v) }
            val result = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = cleanCompletedState(),
                store = CutoverPairedMachineStore(store),
                localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = """{"schemaVersion":99}"""),
            )
            assertEquals("catalog_v2_invalid", result.source)
            assertTrue(result.machines.isEmpty())
            assertFalse(result.didPersist)
            assertEquals(0, store.writeCount)
        }

        // 2. Missing private key for node A + valid node B -> skips A (skippedIncompleteCount=1), hydrates B.
        run {
            val store = SpySecretStore()
            rnRealFixtureSecrets().filterKeys { it != KEY_REF_A }.forEach { (k, v) -> store.seed(k, v) }
            val logs = mutableListOf<String>()
            val result = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = cleanCompletedState(),
                store = CutoverPairedMachineStore(store),
                localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = rnRealFixtureCatalogV2Envelope()),
                onLog = { logs.add(it) },
            )
            assertEquals("catalog_v2", result.source)
            assertTrue(result.didPersist)
            assertEquals(1, result.skippedIncompleteCount)
            assertEquals(listOf("env-mbp-hub"), result.machines.map { it.environmentId })
            // Zero secret material in logs.
            val joinedLogs = logs.joinToString("\n")
            assertFalse(joinedLogs.contains(PRIV_B))
            assertFalse(joinedLogs.contains(SERVER_PUB_B))
            assertFalse(joinedLogs.contains(NODE_B))
        }

        // 3. Pending-only pairing record (half-paired) rejected; refusedAt (P17A-02) rejected.
        run {
            val store = SpySecretStore()
            rnRealFixtureSecrets().forEach { (k, v) -> store.seed(k, v) }
            store.seed(
                CutoverMachineHydrator.penPairingKey(NODE_A),
                """{"pending":{"key":{"publicKey":"$PUB_A","privateKeyRef":"$KEY_REF_A"}}}""",
            )
            store.seed(
                CutoverMachineHydrator.penMachineKey(NODE_B),
                """{"nodeId":"$NODE_B","noisePub":"$SERVER_PUB_B","relays":["$RELAY"],"phoneKeyRef":"$KEY_REF_B","refusedAt":1766100999000,"environmentId":"env-mbp-hub","label":"Demo Mac"}""",
            )
            val result = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState = cleanCompletedState(),
                store = CutoverPairedMachineStore(store),
                localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = rnRealFixtureCatalogV2Envelope()),
            )
            assertTrue(result.machines.isEmpty())
            assertEquals(2, result.skippedIncompleteCount)
            assertFalse(result.didPersist)
            assertEquals(0, store.writeCount)
        }
    }

    @Test
    fun writeFailureReportsNotPersistedAndPhoneKeyRefRejectsArbitraryStoreKeys() {
        // #6745 note #1: failed putString reports didPersist=false and logs persisted=false.
        val store = SpySecretStore(failNextPut = true)
        rnRealFixtureSecrets().forEach { (k, v) -> store.seed(k, v) }
        val logs = mutableListOf<String>()
        val result = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState = cleanCompletedState(),
            store = CutoverPairedMachineStore(store),
            localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = rnRealFixtureCatalogV2Envelope()),
            onLog = { logs.add(it) },
        )
        assertFalse(result.didPersist)
        assertEquals(2, result.machines.size)
        assertTrue(logs.any { it.contains("persisted=false") })

        // #6745 note #3: arbitrary keys in SecureSecretStore cannot be read as Pen Noise keys.
        val guardedSecrets = SpySecretStore().apply {
            seed("goat.cloud.dpop-proof-key", "super-secret-dpop")
            seed("goat.secret.cred.conn1", "super-secret-token")
            seed(CutoverMachineHydrator.CLOUD_NOISE_KEY_V1, "cloud-noise-priv")
            seed(KEY_REF_A, PRIV_A)
        }
        val pairedStore = CutoverPairedMachineStore(guardedSecrets)
        assertNull(pairedStore.loadPhoneNoiseKeyB64("goat.cloud.dpop-proof-key"))
        assertNull(pairedStore.loadPhoneNoiseKeyB64("goat.secret.cred.conn1"))
        assertNull(pairedStore.loadPhoneNoiseKeyB64("goat.pen.key."))
        assertNull(pairedStore.loadPhoneNoiseKeyB64("goat.pen.key.bad key"))
        assertEquals("cloud-noise-priv", pairedStore.loadPhoneNoiseKeyB64(CutoverMachineHydrator.CLOUD_NOISE_KEY_V1))
        assertEquals(PRIV_A, pairedStore.loadPhoneNoiseKeyB64(KEY_REF_A))

        // Invalid phoneKeyRef stored in JSON is stripped on loadPairedMachines.
        guardedSecrets.seed(
            CutoverPairedMachineStore.KEY_PAIRED_HOSTS,
            """[{"environmentId":"env-1","label":"Host","nodeId":"$NODE_A","remoteNoisePubB64":"$SERVER_PUB_A","deviceId":"d1","relays":["$RELAY"],"direct":[],"phoneKeyRef":"goat.secret.cred.conn1"}]""",
        )
        val loaded = pairedStore.loadPairedMachines()
        assertEquals(1, loaded.size)
        assertNull(loaded[0].phoneKeyRef)
    }

    @Test
    fun fallsBackToPenMachinesIndexAndSupportsCloudApprovedNoiseKey() {
        val store = SpySecretStore().apply {
            seed(CutoverMachineHydrator.CLOUD_NOISE_KEY_V1, "cloud-noise-key-b64")
            seed(CutoverMachineHydrator.PEN_MACHINES_INDEX, """["$NODE_A"]""")
            seed(
                CutoverMachineHydrator.penMachineKey(NODE_A),
                """{"nodeId":"$NODE_A","noisePub":"$SERVER_PUB_A","relays":["$RELAY"],"phoneKeyRef":"${CutoverMachineHydrator.CLOUD_NOISE_KEY_V1}","environmentId":"env-cloud","label":"Cloud Mac","deviceId":"dev-cloud"}""",
            )
        }
        val pairedStore = CutoverPairedMachineStore(store)
        val result = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState = cleanCompletedState(),
            store = pairedStore,
            localCatalogMetadataProvider = SpyCatalogProvider(envelopeJson = null),
        )
        assertEquals("pen_machines_index", result.source)
        assertTrue(result.didPersist)
        assertEquals(1, result.machines.size)
        assertEquals("env-cloud", result.activeMachineId)
        assertEquals(CutoverMachineHydrator.CLOUD_NOISE_KEY_V1, result.machines[0].phoneKeyRef)
        assertEquals("cloud-noise-key-b64", pairedStore.resolvePhoneNoiseKeyB64(result.machines[0]))
    }
}
