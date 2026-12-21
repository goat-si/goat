package si.goat.mobile.cutover

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteException
import android.util.Base64
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.PrivateKey
import java.security.SecureRandom
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import si.goat.mobile.core.storage.CatalogMetadataReadException
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.MigrationFailureReason
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.core.storage.SecureSecretStore

/**
 * Fixture-DB cutover tests for R7-05 (`#6443` OPT-20-B moved RN's `goat.catalog.metadata.v2`
 * from `goat-hot-shell.db` `hot_shell_kv` into `conversations.sqlite` `kv_entries` BLOB).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CutoverR705CatalogMetadataTest {

    private fun makeTempDir(): File {
        val context = ApplicationProvider.getApplicationContext<Context>()
        return File(context.cacheDir, "goat-r705-${UUID.randomUUID()}").apply { mkdirs() }
    }

    private fun envelopeJson(credentialIds: List<String>, dpopEnvIds: List<String> = emptyList()): String {
        val inner = """{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}"""
        val creds = credentialIds.joinToString(",") { "\"$it\"" }
        val dpops = dpopEnvIds.joinToString(",") { "\"$it\"" }
        return """{"schemaVersion":2,"metadataDocumentRaw":"$inner","credentialIds":[$creds],"remoteDpopEnvironmentIds":[$dpops],"lastSeenByEnvironmentId":{}}"""
    }

    private fun createLegacyHotShellDb(file: File, rows: List<Triple<String, String, Long>>) {
        SQLiteDatabase.openOrCreateDatabase(file, null).use { db ->
            db.execSQL(
                """
                CREATE TABLE hot_shell_kv (
                    key TEXT PRIMARY KEY NOT NULL,
                    value TEXT NOT NULL,
                    updated_at INTEGER NOT NULL
                ) WITHOUT ROWID
                """.trimIndent(),
            )
            for ((k, v, ts) in rows) {
                val cv = ContentValues().apply {
                    put("key", k)
                    put("value", v)
                    put("updated_at", ts)
                }
                db.insertOrThrow("hot_shell_kv", null, cv)
            }
        }
    }

    private fun createPost6443ConversationsDb(
        file: File,
        includeKvTable: Boolean = true,
        rows: List<Triple<String, String, Long>> = emptyList(),
    ) {
        SQLiteDatabase.openOrCreateDatabase(file, null).use { db ->
            db.enableWriteAheadLogging()
            if (!includeKvTable) {
                db.execSQL("CREATE TABLE conversation_meta (id TEXT PRIMARY KEY NOT NULL)")
                return
            }
            db.execSQL(
                """
                CREATE TABLE kv_entries (
                    key TEXT PRIMARY KEY NOT NULL,
                    value BLOB NOT NULL,
                    version INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER
                ) WITHOUT ROWID
                """.trimIndent(),
            )
            for ((k, v, ts) in rows) {
                val cv = ContentValues().apply {
                    put("key", k)
                    put("value", v.toByteArray(StandardCharsets.UTF_8))
                    put("version", 2L)
                    put("updated_at_ms", ts)
                    putNull("expires_at_ms")
                }
                db.insertOrThrow("kv_entries", null, cv)
            }
        }
    }

    private fun createSiblingShellStoreDb(file: File, namespace: String, key: String, value: String, updatedAtMs: Long) {
        SQLiteDatabase.openOrCreateDatabase(file, null).use { db ->
            db.execSQL(
                """
                CREATE TABLE kv_entries (
                    namespace TEXT NOT NULL,
                    key TEXT NOT NULL,
                    value TEXT NOT NULL,
                    durable INTEGER NOT NULL DEFAULT 1,
                    expires_at_ms INTEGER,
                    updated_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (namespace, key)
                ) WITHOUT ROWID
                """.trimIndent(),
            )
            val cv = ContentValues().apply {
                put("namespace", namespace)
                put("key", key)
                put("value", value)
                put("durable", 1)
                putNull("expires_at_ms")
                put("updated_at_ms", updatedAtMs)
            }
            db.insertOrThrow("kv_entries", null, cv)
        }
    }

    private fun encryptAesGcm(key: SecretKey, plaintext: String): String {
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
            put("keystoreAlias", LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS)
        }.toString()
    }

    private fun testKeyStore(aesKey: SecretKey): KeyStoreLookup = object : KeyStoreLookup {
        override fun getSecretKey(alias: String): SecretKey? =
            if (alias == LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS) aesKey else null

        override fun getPrivateKey(alias: String): PrivateKey? = null
    }

    private class InMemorySecretStore : SecureSecretStore {
        val map = LinkedHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    @Test
    fun post6443ConversationsSqliteBlobMigratesShardedSecretsWithoutLegacyHotShellDb() {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            val envJson = envelopeJson(credentialIds = listOf("conn:post6443"), dpopEnvIds = listOf("env/post6443"))
            createPost6443ConversationsDb(
                convFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, envJson, 1_750_000_000_000L),
                    Triple(SQLiteCatalogMetadataProvider.RUST_MIGRATION_SENTINEL_KEY, """{"v":1}""", 1_750_000_000_000L),
                ),
            )

            val context = ApplicationProvider.getApplicationContext<Context>()
            val prefs = context.getSharedPreferences("r705_post_${UUID.randomUUID()}", Context.MODE_PRIVATE)
            val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
            val credKey = SQLiteCatalogMetadataProvider.shardedCredentialKey("conn:post6443")
            val dpopKey = SQLiteCatalogMetadataProvider.shardedDpopKey("env/post6443")
            prefs.edit()
                .putString("key_v1-$credKey", encryptAesGcm(aesKey, """{"token":"fresh-6443"}"""))
                .putString("key_v1-$dpopKey", encryptAesGcm(aesKey, """{"dpop":"fresh-6443"}"""))
                .putString("key_v1-${SQLiteCatalogMetadataProvider.LEGACY_CONNECTION_CATALOG_KEY}", encryptAesGcm(aesKey, """{"stale":true}"""))
                .commit()

            val target = InMemorySecretStore()
            val migrator = LegacyExpoSecureStoreMigrator(
                legacyPrefs = prefs,
                targetStore = target,
                keyStore = testKeyStore(aesKey),
                localCatalogMetadataProvider = SQLiteCatalogMetadataProvider(
                    conversationsDbFile = convFile,
                    legacyHotShellDbFile = File(dir, "missing-goat-hot-shell.db"),
                ),
            )

            val report = migrator.migrateIfNeeded()
            assertTrue("Expected clean migration from post-#6443 conversations.sqlite, got $report", report.isCleanSuccess)
            assertEquals("""{"token":"fresh-6443"}""", target.getString(credKey))
            assertEquals("""{"dpop":"fresh-6443"}""", target.getString(dpopKey))
            assertEquals(envJson, target.getString(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY))
            assertNull("Stale monolith must not be copied when authoritative v2 envelope exists", target.getString(SQLiteCatalogMetadataProvider.LEGACY_CONNECTION_CATALOG_KEY))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun post6443ConversationsSqliteSupersedesStaleLegacyHotShellAndDeletedMachine() {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            val legacyFile = File(dir, "goat-hot-shell.db")
            createLegacyHotShellDb(
                legacyFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, envelopeJson(listOf("conn-deleted")), 1_700_000_000_000L),
                    Triple(SQLiteCatalogMetadataProvider.LEGACY_DB_MIGRATED_MARKER_KEY, "1", 1_750_000_000_000L),
                ),
            )
            val activeJson = envelopeJson(listOf("conn-active"))
            createPost6443ConversationsDb(
                convFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, activeJson, 1_760_000_000_000L),
                    Triple(SQLiteCatalogMetadataProvider.RUST_MIGRATION_SENTINEL_KEY, """{"v":1}""", 1_750_000_000_000L),
                ),
            )

            val context = ApplicationProvider.getApplicationContext<Context>()
            val prefs = context.getSharedPreferences("r705_upgrade_${UUID.randomUUID()}", Context.MODE_PRIVATE)
            val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
            val activeKey = SQLiteCatalogMetadataProvider.shardedCredentialKey("conn-active")
            val deletedKey = SQLiteCatalogMetadataProvider.shardedCredentialKey("conn-deleted")
            prefs.edit()
                .putString("key_v1-$activeKey", encryptAesGcm(aesKey, """{"token":"active"}"""))
                .putString("key_v1-$deletedKey", encryptAesGcm(aesKey, """{"token":"deleted-lingering"}"""))
                .commit()

            val target = InMemorySecretStore()
            val migrator = LegacyExpoSecureStoreMigrator(
                legacyPrefs = prefs,
                targetStore = target,
                keyStore = testKeyStore(aesKey),
                localCatalogMetadataProvider = SQLiteCatalogMetadataProvider(
                    conversationsDbFile = convFile,
                    legacyHotShellDbFile = legacyFile,
                ),
            )

            val report = migrator.migrateIfNeeded()
            assertTrue("Expected clean migration preferring conversations.sqlite, got $report", report.isCleanSuccess)
            assertEquals("""{"token":"active"}""", target.getString(activeKey))
            assertNull("Deleted machine credential must not be resurrected", target.getString(deletedKey))
            assertEquals(activeJson, target.getString(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun pre6443FallbackReadsLegacyHotShellWhenPre6443ConversationsDbLacksKvTable() {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            val legacyFile = File(dir, "goat-hot-shell.db")
            createPost6443ConversationsDb(convFile, includeKvTable = false)
            val legacyJson = envelopeJson(listOf("conn-legacy"))
            createLegacyHotShellDb(
                legacyFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, legacyJson, 1_700_000_000_000L),
                ),
            )

            val context = ApplicationProvider.getApplicationContext<Context>()
            val prefs = context.getSharedPreferences("r705_pre_${UUID.randomUUID()}", Context.MODE_PRIVATE)
            val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
            val legacyKey = SQLiteCatalogMetadataProvider.shardedCredentialKey("conn-legacy")
            prefs.edit()
                .putString("key_v1-$legacyKey", encryptAesGcm(aesKey, """{"token":"legacy"}"""))
                .commit()

            val target = InMemorySecretStore()
            val migrator = LegacyExpoSecureStoreMigrator(
                legacyPrefs = prefs,
                targetStore = target,
                keyStore = testKeyStore(aesKey),
                localCatalogMetadataProvider = SQLiteCatalogMetadataProvider(
                    conversationsDbFile = convFile,
                    legacyHotShellDbFile = legacyFile,
                ),
            )

            val report = migrator.migrateIfNeeded()
            assertTrue("Expected pre-#6443 fallback migration to succeed, got $report", report.isCleanSuccess)
            assertEquals("""{"token":"legacy"}""", target.getString(legacyKey))
            assertEquals(legacyJson, target.getString(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun post6443SentinelPreventsResurrectingStaleLegacyHotShellAndShellStoreTimestampWins() {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            val legacyFile = File(dir, "goat-hot-shell.db")
            createPost6443ConversationsDb(
                convFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.RUST_MIGRATION_SENTINEL_KEY, """{"v":1}""", 1_750_000_000_000L),
                ),
            )
            createLegacyHotShellDb(
                legacyFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, envelopeJson(listOf("stale")), 1_700_000_000_000L),
                ),
            )

            val clearedProvider = SQLiteCatalogMetadataProvider(
                conversationsDbFile = convFile,
                legacyHotShellDbFile = legacyFile,
            )
            assertNull(
                "Sentinel in conversations.sqlite must prevent resurrecting stale goat-hot-shell.db",
                clearedProvider.readCatalogMetadataEnvelopeJson(),
            )

            val shellFile = File(dir, "shell-store.sqlite")
            val shellJson = envelopeJson(listOf("conn-shell"))
            createSiblingShellStoreDb(shellFile, "catalog", SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, shellJson, 1_760_000_000_000L)
            val shellProvider = SQLiteCatalogMetadataProvider(
                conversationsDbFile = convFile,
                shellStoreDbFile = shellFile,
            )
            assertEquals(shellJson, shellProvider.readCatalogMetadataEnvelopeJson())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun missingRequiredShardedSecretOrCorruptDbFailsClosedAndApplicationPropagates() = runTest {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            createPost6443ConversationsDb(
                convFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, envelopeJson(listOf("conn-missing")), 1_750_000_000_000L),
                ),
            )
            val context = ApplicationProvider.getApplicationContext<Context>()
            val emptyPrefs = context.getSharedPreferences("r705_empty_${UUID.randomUUID()}", Context.MODE_PRIVATE)
            val target = InMemorySecretStore()
            val migrator = LegacyExpoSecureStoreMigrator(
                legacyPrefs = emptyPrefs,
                targetStore = target,
                localCatalogMetadataProvider = SQLiteCatalogMetadataProvider(conversationsDbFile = convFile),
            )
            val report = migrator.migrateIfNeeded()
            assertFalse("Missing required sharded secret must fail closed", report.isCleanSuccess)
            assertFalse(report.markedComplete)
            assertTrue(report.failures.any { it.reason == MigrationFailureReason.KEY_NOT_FOUND })

            val corruptFile = File(dir, "corrupt-conversations.sqlite")
            corruptFile.writeText("not-a-sqlite-database")
            val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
            app.awaitCutoverMigration()
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { InMemorySecretStore() },
                localCatalogMetadataProvider = SQLiteCatalogMetadataProvider(conversationsDbFile = corruptFile),
            )
            val state = app.awaitCutoverMigration()
            assertNotNull(state)
            assertTrue("Corrupt conversations.sqlite must publish Failed state, got $state", state is CutoverMigrationState.Failed)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun cleanlyClosedWalConversationsDbWithoutSidecarsReadsMetadata() {
        val dir = makeTempDir()
        try {
            val convFile = File(dir, "conversations.sqlite")
            val expectedJson = envelopeJson(listOf("conn:env-wal-closed"))
            createPost6443ConversationsDb(
                convFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, expectedJson, 1_760_000_000_000L),
                    Triple(SQLiteCatalogMetadataProvider.RUST_MIGRATION_SENTINEL_KEY, """{"v":1}""", 1_760_000_000_001L),
                ),
            )
            File(convFile.path + "-wal").delete()
            File(convFile.path + "-shm").delete()

            val provider = SQLiteCatalogMetadataProvider(conversationsDbFile = convFile)
            assertEquals(expectedJson, provider.readCatalogMetadataEnvelopeJson())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun openReadOnlyVerifiesQueryOnlyFallsBackToReadOnlyAndFailsClosed() {
        val dir = makeTempDir()
        try {
            val legacyFile = File(dir, "goat-hot-shell.db")
            val expectedJson = envelopeJson(listOf("conn:query-only"))
            createLegacyHotShellDb(
                legacyFile,
                rows = listOf(
                    Triple(SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY, expectedJson, 1_760_000_000_000L),
                ),
            )

            // 1. Default path confirms PRAGMA query_only == 1 and forbids writes on the RW handle.
            val defaultProvider = SQLiteCatalogMetadataProvider(legacyHotShellDbFile = legacyFile)
            defaultProvider.openReadOnly(legacyFile, SQLiteCatalogMetadataProvider.LEGACY_HOT_SHELL_DB_NAME).use { db ->
                val queryOnly = db.rawQuery("PRAGMA query_only", null).use { cursor ->
                    cursor.moveToFirst() && cursor.getInt(0) == 1
                }
                assertTrue("Expected PRAGMA query_only == 1 on default RW handle", queryOnly)
                assertThrows(SQLiteException::class.java) {
                    db.execSQL("DELETE FROM hot_shell_kv")
                }
            }

            // 2. When PRAGMA query_only does not take effect (reads back 0), close RW handle and fall back to OPEN_READONLY.
            val openedHandles = mutableListOf<Pair<Int, SQLiteDatabase>>()
            val fallbackProvider = SQLiteCatalogMetadataProvider(
                legacyHotShellDbFile = legacyFile,
                queryOnlyPragmaSql = "PRAGMA query_only = OFF",
                openDatabase = { path, flags ->
                    SQLiteDatabase.openDatabase(path, null, flags).also { openedHandles += flags to it }
                },
            )
            fallbackProvider.openReadOnly(legacyFile, SQLiteCatalogMetadataProvider.LEGACY_HOT_SHELL_DB_NAME).use { db ->
                assertEquals(2, openedHandles.size)
                assertEquals(0, openedHandles[0].first and SQLiteDatabase.OPEN_READONLY)
                assertFalse("RW handle must be closed after PRAGMA query_only verification failure", openedHandles[0].second.isOpen)
                assertTrue((openedHandles[1].first and SQLiteDatabase.OPEN_READONLY) != 0)
                assertTrue("Fallback handle must be read-only", db.isReadOnly)
                assertThrows(SQLiteException::class.java) {
                    db.execSQL("DELETE FROM hot_shell_kv")
                }
            }
            openedHandles.clear()
            assertEquals(expectedJson, fallbackProvider.readCatalogMetadataEnvelopeJson())
            assertEquals(2, openedHandles.size)
            assertFalse(openedHandles[0].second.isOpen)
            assertFalse(openedHandles[1].second.isOpen)

            // 3. When PRAGMA query_only verification fails AND the read-only fallback open also fails, fail closed.
            var rwHandle: SQLiteDatabase? = null
            val failClosedProvider = SQLiteCatalogMetadataProvider(
                legacyHotShellDbFile = legacyFile,
                queryOnlyPragmaSql = "PRAGMA query_only = OFF",
                openDatabase = { path, flags ->
                    if ((flags and SQLiteDatabase.OPEN_READONLY) != 0) {
                        throw SQLiteException("simulated read-only open failure")
                    }
                    SQLiteDatabase.openDatabase(path, null, flags).also { rwHandle = it }
                },
            )
            assertThrows(CatalogMetadataReadException::class.java) {
                failClosedProvider.readCatalogMetadataEnvelopeJson()
            }
            assertNotNull(rwHandle)
            assertFalse("RW handle must be closed before read-only fallback error propagates", rwHandle!!.isOpen)
        } finally {
            dir.deleteRecursively()
        }
    }
}
