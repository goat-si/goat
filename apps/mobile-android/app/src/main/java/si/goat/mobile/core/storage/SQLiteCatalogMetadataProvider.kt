package si.goat.mobile.core.storage

import android.content.Context
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteException
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import java.io.File
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction

/**
 * Reads the authoritative local connection catalog metadata envelope (`goat.catalog.metadata.v2`)
 * written by RN's `catalog-store.ts` so cutover validates sharded secrets and respects
 * authoritative removals without resurrecting stale legacy monolith blobs.
 */
interface LocalCatalogMetadataProvider {
    @Throws(CatalogMetadataReadException::class)
    fun readCatalogMetadataEnvelopeJson(): String?
}

class CatalogMetadataReadException(message: String, cause: Throwable? = null) :
    RuntimeException(message, cause)

data class ValidatedCatalogMetadataEnvelope(
    val rawJson: String,
    val credentialIds: List<String>,
    val remoteDpopEnvironmentIds: List<String>,
)

/**
 * Production catalog metadata & Rust `RS-1` legacy-import provider mirroring iOS
 * `SQLiteHotShellCatalogMetadataProvider` 1:1.
 *
 * When a Rust `CacheShellHandle` (`rustShellCacheHandle`) is provided, delegates legacy
 * `conversations.sqlite` + `goat-hot-shell.db` + `goat-client.db` import directly to Rust
 * `CacheShellHandle::legacy_import_run` (`FfiLegacyImportSources.conversations_db_path`) and reads
 * `catalog / goat.catalog.metadata.v2` via Rust `kv_get` (zero manual Kotlin SQLite opens).
 *
 * When no Rust handle is open yet (pre-cutover cold-start secret discovery or JVM tests without
 * `.so`), falls back to a minimal read-only SQLite query honoring `#6443` precedence and sentinels.
 */
class SQLiteCatalogMetadataProvider(
    private val conversationsDbFile: File? = null,
    private val shellStoreDbFile: File? = null,
    private val legacyHotShellDbFile: File? = null,
    private val rustShellCacheHandle: Any? = null,
    private val ffiPackage: String = UniFFINativeClientBridge.PKG,
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) : LocalCatalogMetadataProvider {

    /**
     * Source paths forwarded into Rust `FfiLegacyImportSources` (`RS-1`).
     */
    data class LegacyImportDescriptor(
        val hotShellDbPath: String? = null,
        val clientDbPath: String? = null,
        val conversationsDbPath: String? = null,
        val threadOutboxDir: String? = null,
    )

    fun legacyImportDescriptor(conversationsDbPathOverride: String? = null): LegacyImportDescriptor {
        // Pass resolved paths straight through without `isFile`/`isDirectory` pre-filtering so
        // Rust's `inspect_legacy_db_path`/`inspect_legacy_outbox_dir` treats `NotFound` as `None`
        // while failing closed on broken symlinks or wrong-type entries.
        val resolvedConv = conversationsDbPathOverride ?: conversationsDbFile?.absolutePath
        val resolvedHotShell = legacyHotShellDbFile?.absolutePath
        val sqliteDir = legacyHotShellDbFile?.parentFile
        val resolvedClient = sqliteDir?.let { File(it, LEGACY_CLIENT_DB_NAME).absolutePath }
        val resolvedOutboxDir = sqliteDir?.parentFile?.let { File(it, LEGACY_THREAD_OUTBOX_DIR).absolutePath }
        return LegacyImportDescriptor(
            hotShellDbPath = resolvedHotShell,
            clientDbPath = resolvedClient,
            conversationsDbPath = resolvedConv,
            threadOutboxDir = resolvedOutboxDir,
        )
    }

    override fun readCatalogMetadataEnvelopeJson(): String? {
        val now = nowMs()
        rustShellCacheHandle?.let { shellHandle ->
            return readViaRustLegacyImport(shellHandle, now)
        }
        return readPreCutoverFallback(now)
    }

    private fun readViaRustLegacyImport(shellHandle: Any, now: Long): String? {
        val descriptor = legacyImportDescriptor()
        val imported = try {
            runLegacyImportOnShellCache(
                shellCacheHandle = shellHandle,
                descriptor = descriptor,
                nowMs = now,
                ffiPackage = ffiPackage,
            )
        } catch (err: Throwable) {
            throw CatalogMetadataReadException("Rust legacy_import_run failed.", err)
        }
        if (!imported) {
            throw CatalogMetadataReadException("Rust legacy_import_run did not reach a completed phase.")
        }
        return try {
            val generation = UniFFIReflectionSupport.toLongOrNull(
                UniFFIReflectionSupport.invokeInstance(shellHandle, "generation"),
            ) ?: 0L
            val readClass = UniFFIReflectionSupport.enumConstant(
                UniFFINativeClientBridge.resolveFfiClassName(ffiPackage, "CacheReadClass"),
                "REQUIRED",
            )
            val entry = UniFFIReflectionSupport.invokeInstance(
                shellHandle,
                "kvGet",
                generation,
                readClass,
                SHELL_STORE_CATALOG_NAMESPACE,
                CATALOG_METADATA_KEY,
                now,
            )
            entry?.let { UniFFIReflectionSupport.readNullableString(it, "value") }
                ?.takeIf { it.trim().isNotEmpty() }
        } catch (err: Throwable) {
            throw CatalogMetadataReadException("Rust shellCache.kvGet failed.", err)
        }
    }

    private fun readPreCutoverFallback(now: Long): String? {
        var convValue: String? = null
        var convUpdatedAt = Long.MIN_VALUE
        var convSentinel = false
        queryReadOnly(conversationsDbFile, CONVERSATIONS_DB_NAME) { db ->
            queryRow(
                db = db,
                sql = "SELECT value, updated_at_ms FROM kv_entries WHERE key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(CATALOG_METADATA_KEY, now.toString()),
                tableLabel = "conversations.sqlite kv_entries",
            ) { cursor ->
                convValue = readUtf8Column(cursor, 0, "conversations.sqlite kv_entries")
                if (convValue != null) convUpdatedAt = cursor.getLong(1)
            }
            convSentinel = queryRow(
                db = db,
                sql = "SELECT 1 FROM kv_entries WHERE key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(RUST_MIGRATION_SENTINEL_KEY, now.toString()),
                tableLabel = "conversations.sqlite kv_entries",
            ) { true } ?: false
        }

        var shellValue: String? = null
        var shellUpdatedAt = Long.MIN_VALUE
        queryReadOnly(shellStoreDbFile, SHELL_STORE_DB_NAME) { db ->
            queryRow(
                db = db,
                sql = "SELECT value, updated_at_ms FROM kv_entries WHERE namespace = ? AND key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(SHELL_STORE_CATALOG_NAMESPACE, CATALOG_METADATA_KEY, now.toString()),
                tableLabel = "shell-store.sqlite kv_entries",
            ) { cursor ->
                shellValue = readUtf8Column(cursor, 0, "shell-store.sqlite kv_entries")
                if (shellValue != null) shellUpdatedAt = cursor.getLong(1)
            }
        }

        val rustEntry = when {
            convValue != null && shellValue != null -> if (shellUpdatedAt > convUpdatedAt) shellValue else convValue
            convValue != null -> convValue
            shellValue != null -> shellValue
            else -> null
        }
        if (rustEntry != null) return rustEntry
        if (convSentinel) return null

        return queryReadOnly(legacyHotShellDbFile, LEGACY_HOT_SHELL_DB_NAME) { db ->
            val marker = queryRow(
                db = db,
                sql = "SELECT value FROM hot_shell_kv WHERE key = ? LIMIT 1",
                args = arrayOf(LEGACY_DB_MIGRATED_MARKER_KEY),
                tableLabel = "hot_shell_kv",
            ) { readUtf8Column(it, 0, "hot_shell_kv") }
            if (!marker.isNullOrEmpty()) return@queryReadOnly null
            queryRow(
                db = db,
                sql = "SELECT value FROM hot_shell_kv WHERE key = ? LIMIT 1",
                args = arrayOf(CATALOG_METADATA_KEY),
                tableLabel = "hot_shell_kv",
            ) { readUtf8Column(it, 0, "hot_shell_kv") }
        }
    }

    private inline fun <T> queryReadOnly(file: File?, label: String, block: (SQLiteDatabase) -> T): T? {
        if (file == null || !file.exists() || !file.isFile) return null
        return openReadOnly(file, label).use(block)
    }

    private fun openReadOnly(file: File, label: String): SQLiteDatabase {
        try {
            val db = SQLiteDatabase.openDatabase(
                file.path,
                null,
                SQLiteDatabase.OPEN_READWRITE or SQLiteDatabase.NO_LOCALIZED_COLLATORS,
            )
            try {
                db.rawQuery("PRAGMA busy_timeout = 1000", null).use { it.moveToFirst() }
                db.rawQuery("PRAGMA query_only = ON", null).use { it.moveToFirst() }
                val queryOnlyConfirmed = db.rawQuery("PRAGMA query_only", null).use { cursor ->
                    cursor.moveToFirst() && cursor.getInt(0) == 1
                }
                if (!queryOnlyConfirmed) throw SQLiteException("PRAGMA query_only = ON did not take effect")
                return db
            } catch (err: SQLiteException) {
                runCatching { db.close() }
                throw err
            }
        } catch (_: SQLiteException) {
            // Fall through to OPEN_READONLY (preserves read-only directory support).
        }
        return try {
            SQLiteDatabase.openDatabase(
                file.path,
                null,
                SQLiteDatabase.OPEN_READONLY or SQLiteDatabase.NO_LOCALIZED_COLLATORS,
            )
        } catch (err: SQLiteException) {
            throw CatalogMetadataReadException("Could not open $label read-only.", err)
        }
    }

    private inline fun <T> queryRow(
        db: SQLiteDatabase,
        sql: String,
        args: Array<String>,
        tableLabel: String,
        reader: (Cursor) -> T,
    ): T? = try {
        db.rawQuery(sql, args).use { cursor ->
            if (!cursor.moveToFirst()) null else reader(cursor)
        }
    } catch (err: SQLiteException) {
        if (isMissingSchemaError(err)) null
        else throw CatalogMetadataReadException("Could not query $tableLabel.", err)
    }

    private fun readUtf8Column(cursor: Cursor, columnIndex: Int, tableLabel: String): String? {
        return when (cursor.getType(columnIndex)) {
            Cursor.FIELD_TYPE_NULL -> null
            Cursor.FIELD_TYPE_BLOB -> {
                val bytes = cursor.getBlob(columnIndex) ?: return null
                if (bytes.isEmpty()) return null
                val decoded = try {
                    Charsets.UTF_8.newDecoder()
                        .onMalformedInput(CodingErrorAction.REPORT)
                        .onUnmappableCharacter(CodingErrorAction.REPORT)
                        .decode(ByteBuffer.wrap(bytes))
                        .toString()
                } catch (err: CharacterCodingException) {
                    throw CatalogMetadataReadException("Invalid UTF-8 BLOB in $tableLabel.", err)
                }
                decoded.takeIf { it.trim().isNotEmpty() }
            }
            Cursor.FIELD_TYPE_STRING -> {
                val value = cursor.getString(columnIndex) ?: return null
                value.takeIf { it.trim().isNotEmpty() }
            }
            else -> throw CatalogMetadataReadException(
                "Unexpected SQLite column type ${cursor.getType(columnIndex)} in $tableLabel.",
            )
        }
    }

    private fun isMissingSchemaError(err: SQLiteException): Boolean {
        val msg = err.message.orEmpty()
        return msg.contains("no such table", ignoreCase = true) ||
            msg.contains("no such column", ignoreCase = true)
    }

    companion object {
        const val CONVERSATION_CACHE_DIR = "goat-conversation-cache"
        const val CONVERSATIONS_DB_NAME = "conversations.sqlite"
        const val SHELL_STORE_DB_NAME = "shell-store.sqlite"
        const val LEGACY_HOT_SHELL_DIR = "SQLite"
        const val LEGACY_HOT_SHELL_DB_NAME = "goat-hot-shell.db"
        const val LEGACY_CLIENT_DB_NAME = "goat-client.db"
        const val LEGACY_THREAD_OUTBOX_DIR = "thread-outbox"
        const val CATALOG_METADATA_KEY = "goat.catalog.metadata.v2"
        const val SHELL_STORE_CATALOG_NAMESPACE = "catalog"
        const val RUST_MIGRATION_SENTINEL_KEY = "goat2:legacy-hot-shell-migrated:v1"
        const val LEGACY_DB_MIGRATED_MARKER_KEY = "goat2:legacy-migrated-to-rust:v1"
        const val LEGACY_CONNECTION_CATALOG_KEY = "goat.connection-catalog.v1"
        const val SHARDED_CREDENTIAL_KEY_PREFIX = "goat.secret.cred."
        const val SHARDED_DPOP_KEY_PREFIX = "goat.secret.dpop."

        /**
         * Builds UniFFI `FfiLegacyImportSources` passing `conversationsDbPath` (`RS-1`).
         */
        fun buildFfiLegacyImportSources(
            descriptor: LegacyImportDescriptor,
            appGroupEntries: List<Any> = emptyList(),
            ffiPackage: String = UniFFINativeClientBridge.PKG,
        ): Any = UniFFIReflectionSupport.constructRecord(
            UniFFIReflectionSupport.requireClass(
                UniFFINativeClientBridge.resolveFfiClassName(ffiPackage, "FfiLegacyImportSources"),
            ),
            descriptor.hotShellDbPath,
            descriptor.clientDbPath,
            descriptor.conversationsDbPath,
            descriptor.threadOutboxDir,
            appGroupEntries,
        )

        /**
         * Executes Rust's idempotent `CacheShellHandle::legacy_import_run` with `conversationsDbPath`
         * when `legacy_import_status` has not yet reached `COMPLETE` or `IMPORTED_PENDING_CLEANUP`.
         */
        fun runLegacyImportOnShellCache(
            shellCacheHandle: Any,
            descriptor: LegacyImportDescriptor,
            nowMs: Long = System.currentTimeMillis(),
            ffiPackage: String = UniFFINativeClientBridge.PKG,
        ): Boolean {
            val readClass = UniFFIReflectionSupport.enumConstant(
                UniFFINativeClientBridge.resolveFfiClassName(ffiPackage, "CacheReadClass"),
                "REQUIRED",
            )
            val statusGen = UniFFIReflectionSupport.toLongOrNull(
                UniFFIReflectionSupport.invokeInstance(shellCacheHandle, "generation"),
            ) ?: 0L
            val status = UniFFIReflectionSupport.invokeInstance(
                shellCacheHandle,
                "legacyImportStatus",
                statusGen,
                readClass,
                nowMs,
            )
            if (isCompletedMigrationPhase(status)) return true

            val ffiSources = buildFfiLegacyImportSources(
                descriptor = descriptor,
                ffiPackage = ffiPackage,
            )
            val runGen = UniFFIReflectionSupport.toLongOrNull(
                UniFFIReflectionSupport.invokeInstance(shellCacheHandle, "generation"),
            ) ?: 0L
            val report = UniFFIReflectionSupport.invokeInstance(
                shellCacheHandle,
                "legacyImportRun",
                runGen,
                ffiSources,
                nowMs,
            )
            return isCompletedMigrationPhase(report)
        }

        private fun isCompletedMigrationPhase(report: Any?): Boolean {
            val phaseName = report?.let { UniFFIReflectionSupport.readProperty(it, "phase") }
                ?.toString()
                ?.uppercase()
            return phaseName == "COMPLETE" || phaseName == "IMPORTED_PENDING_CLEANUP"
        }

        fun forContext(
            context: Context,
            rustShellCacheHandle: Any? = null,
        ): SQLiteCatalogMetadataProvider {
            val appCtx = context.applicationContext
            val cacheDir = File(appCtx.noBackupFilesDir, CONVERSATION_CACHE_DIR)
            val legacyDir = File(appCtx.filesDir, LEGACY_HOT_SHELL_DIR)
            return SQLiteCatalogMetadataProvider(
                conversationsDbFile = File(cacheDir, CONVERSATIONS_DB_NAME),
                shellStoreDbFile = File(cacheDir, SHELL_STORE_DB_NAME),
                legacyHotShellDbFile = File(legacyDir, LEGACY_HOT_SHELL_DB_NAME),
                rustShellCacheHandle = rustShellCacheHandle,
            )
        }

        /** Mirrors RN `catalog-store.ts:58-71` and iOS `LegacyExpoSecureStoreKeys.swift` 1:1. */
        fun encodeSecureKeySegment(raw: String): String {
            val sb = StringBuilder(raw.length)
            var index = 0
            while (index < raw.length) {
                val cp = raw.codePointAt(index)
                val charCount = Character.charCount(cp)
                val isSafe = (cp in 'A'.code..'Z'.code) ||
                    (cp in 'a'.code..'z'.code) ||
                    (cp in '0'.code..'9'.code) ||
                    cp == '.'.code || cp == '_'.code || cp == '-'.code
                if (isSafe) {
                    sb.appendCodePoint(cp)
                } else {
                    sb.append('_').append(cp.toString(16)).append('_')
                }
                index += charCount
            }
            return sb.toString()
        }

        fun shardedCredentialKey(connectionId: String): String =
            "$SHARDED_CREDENTIAL_KEY_PREFIX${encodeSecureKeySegment(connectionId)}"

        fun shardedDpopKey(environmentId: String): String =
            "$SHARDED_DPOP_KEY_PREFIX${encodeSecureKeySegment(environmentId)}"

        fun parseAndValidateV2Envelope(rawJson: String): ValidatedCatalogMetadataEnvelope {
            val obj = try {
                JSONObject(rawJson)
            } catch (err: JSONException) {
                throw CatalogMetadataReadException("Catalog metadata envelope is not valid JSON.", err)
            }
            if (obj.optInt("schemaVersion", -1) != 2) {
                throw CatalogMetadataReadException("Catalog metadata envelope schemaVersion must be 2.")
            }
            val metadataDocRaw = obj.optString("metadataDocumentRaw", "")
            if (metadataDocRaw.isBlank()) {
                throw CatalogMetadataReadException("Catalog metadata envelope missing metadataDocumentRaw.")
            }
            val innerDoc = try {
                JSONObject(metadataDocRaw)
            } catch (err: JSONException) {
                throw CatalogMetadataReadException("Catalog metadataDocumentRaw is not valid JSON.", err)
            }
            if (innerDoc.optInt("schemaVersion", -1) != 1) {
                throw CatalogMetadataReadException("Inner connection catalog schemaVersion must be 1.")
            }
            if (obj.optJSONObject("lastSeenByEnvironmentId") == null) {
                throw CatalogMetadataReadException("Catalog metadata envelope missing lastSeenByEnvironmentId object.")
            }
            val credIds = readRequiredStringArray(obj, "credentialIds")
            val dpopEnvIds = readRequiredStringArray(obj, "remoteDpopEnvironmentIds")
            return ValidatedCatalogMetadataEnvelope(
                rawJson = rawJson,
                credentialIds = credIds,
                remoteDpopEnvironmentIds = dpopEnvIds,
            )
        }

        private fun readRequiredStringArray(obj: JSONObject, key: String): List<String> {
            val arr = obj.optJSONArray(key)
                ?: throw CatalogMetadataReadException("Catalog metadata envelope missing $key array.")
            val result = ArrayList<String>(arr.length())
            for (i in 0 until arr.length()) {
                val raw = arr.opt(i)
                if (raw !is String) {
                    throw CatalogMetadataReadException("Catalog metadata envelope $key[$i] is not a string.")
                }
                result.add(raw)
            }
            return result
        }
    }
}
