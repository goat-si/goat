package si.goat.mobile.cutover

import android.content.Context
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteException
import org.json.JSONException
import org.json.JSONObject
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
 * Production read-only SQLite reader mirroring iOS `SQLiteHotShellCatalogMetadataProvider` 1:1.
 *
 * Authoritative precedence order across RN builds:
 * 1. Post-`#6443` RN unified Rust store: `noBackupFilesDir/goat-conversation-cache/conversations.sqlite`,
 *    table `kv_entries` (`key = 'goat.catalog.metadata.v2'`, `value` stored as UTF-8 `BLOB`).
 * 2. Sibling Rust shell store (post-`legacy_import`): `noBackupFilesDir/goat-conversation-cache/shell-store.sqlite`,
 *    table `kv_entries` (`namespace = 'catalog'`, `key = 'goat.catalog.metadata.v2'`, `value` as `TEXT`).
 * 3. Pre-`#6443` legacy `expo-sqlite` store: `filesDir/SQLite/goat-hot-shell.db`,
 *    table `hot_shell_kv` (`key = 'goat.catalog.metadata.v2'`, `value` as `TEXT`),
 *    consulted ONLY when neither Rust DB has the key AND no `#6443` migration sentinel marks legacy DB superseded.
 *
 * Every database handle is opened strictly read-only (`OPEN_READONLY | NO_LOCALIZED_COLLATORS`)
 * and closed immediately in `use {}` (zero persistent handles across lifecycle suspension).
 */
class SQLiteCatalogMetadataProvider(
    private val conversationsDbFile: File? = null,
    private val shellStoreDbFile: File? = null,
    private val legacyHotShellDbFile: File? = null,
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) : LocalCatalogMetadataProvider {

    private data class TimestampedEntry(
        val value: String,
        val updatedAtMs: Long,
    )

    private data class ConversationsReadResult(
        val entry: TimestampedEntry?,
        val migrationSentinelPresent: Boolean,
    )

    override fun readCatalogMetadataEnvelopeJson(): String? {
        val now = nowMs()
        val conv = readConversationsKvEntry(now)
        val shell = readShellStoreKvEntry(now)

        val rustEntry = when {
            conv.entry != null && shell != null ->
                if (shell.updatedAtMs > conv.entry.updatedAtMs) shell else conv.entry
            conv.entry != null -> conv.entry
            shell != null -> shell
            else -> null
        }
        if (rustEntry != null) {
            return rustEntry.value
        }

        if (conv.migrationSentinelPresent) {
            return null
        }

        return readLegacyHotShellEntry()
    }

    private fun readConversationsKvEntry(now: Long): ConversationsReadResult {
        val file = conversationsDbFile ?: return ConversationsReadResult(null, false)
        if (!file.exists() || !file.isFile) return ConversationsReadResult(null, false)

        return openReadOnly(file, CONVERSATIONS_DB_NAME).use { db ->
            val entry = queryTimestampedEntry(
                db = db,
                sql = "SELECT value, updated_at_ms FROM kv_entries WHERE key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(CATALOG_METADATA_KEY, now.toString()),
                tableLabel = "conversations.sqlite kv_entries",
            )
            val sentinelPresent = queryRowExists(
                db = db,
                sql = "SELECT 1 FROM kv_entries WHERE key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(RUST_MIGRATION_SENTINEL_KEY, now.toString()),
                tableLabel = "conversations.sqlite kv_entries",
            )
            ConversationsReadResult(entry = entry, migrationSentinelPresent = sentinelPresent)
        }
    }

    private fun readShellStoreKvEntry(now: Long): TimestampedEntry? {
        val file = shellStoreDbFile ?: return null
        if (!file.exists() || !file.isFile) return null

        return openReadOnly(file, SHELL_STORE_DB_NAME).use { db ->
            queryTimestampedEntry(
                db = db,
                sql = "SELECT value, updated_at_ms FROM kv_entries WHERE namespace = ? AND key = ? AND (expires_at_ms IS NULL OR expires_at_ms > ?) LIMIT 1",
                args = arrayOf(SHELL_STORE_CATALOG_NAMESPACE, CATALOG_METADATA_KEY, now.toString()),
                tableLabel = "shell-store.sqlite kv_entries",
            )
        }
    }

    private fun readLegacyHotShellEntry(): String? {
        val file = legacyHotShellDbFile ?: return null
        if (!file.exists() || !file.isFile) return null

        return openReadOnly(file, LEGACY_HOT_SHELL_DB_NAME).use { db ->
            val marker = querySingleValue(
                db = db,
                sql = "SELECT value FROM hot_shell_kv WHERE key = ? LIMIT 1",
                args = arrayOf(LEGACY_DB_MIGRATED_MARKER_KEY),
                tableLabel = "hot_shell_kv",
            )
            if (!marker.isNullOrEmpty()) {
                return@use null
            }
            querySingleValue(
                db = db,
                sql = "SELECT value FROM hot_shell_kv WHERE key = ? LIMIT 1",
                args = arrayOf(CATALOG_METADATA_KEY),
                tableLabel = "hot_shell_kv",
            )
        }
    }

    private fun openReadOnly(file: File, label: String): SQLiteDatabase {
        // Open existing WAL-mode DBs with OPEN_READWRITE (no CREATE) + `PRAGMA query_only = ON` so
        // cleanly closed WAL DBs without `-wal`/`-shm` sidecars initialize cleanly without writes;
        // fall back to OPEN_READONLY when the directory or file is read-only.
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
                if (!queryOnlyConfirmed) {
                    throw SQLiteException("PRAGMA query_only = ON did not take effect")
                }
                return db
            } catch (err: SQLiteException) {
                runCatching { db.close() }
                throw err
            }
        } catch (_: SQLiteException) {
            // Fall through to OPEN_READONLY below (preserves read-only directory support).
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

    private fun queryTimestampedEntry(
        db: SQLiteDatabase,
        sql: String,
        args: Array<String>,
        tableLabel: String,
    ): TimestampedEntry? = try {
        db.rawQuery(sql, args).use { cursor ->
            if (!cursor.moveToFirst()) return null
            val value = readUtf8Column(cursor, 0, tableLabel) ?: return null
            TimestampedEntry(value = value, updatedAtMs = cursor.getLong(1))
        }
    } catch (err: SQLiteException) {
        if (isMissingSchemaError(err)) null
        else throw CatalogMetadataReadException("Could not query $tableLabel.", err)
    }

    private fun querySingleValue(
        db: SQLiteDatabase,
        sql: String,
        args: Array<String>,
        tableLabel: String,
    ): String? = try {
        db.rawQuery(sql, args).use { cursor ->
            if (!cursor.moveToFirst()) return null
            readUtf8Column(cursor, 0, tableLabel)
        }
    } catch (err: SQLiteException) {
        if (isMissingSchemaError(err)) null
        else throw CatalogMetadataReadException("Could not query $tableLabel.", err)
    }

    private fun queryRowExists(
        db: SQLiteDatabase,
        sql: String,
        args: Array<String>,
        tableLabel: String,
    ): Boolean = try {
        db.rawQuery(sql, args).use { cursor -> cursor.moveToFirst() }
    } catch (err: SQLiteException) {
        if (isMissingSchemaError(err)) false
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
        const val CATALOG_METADATA_KEY = "goat.catalog.metadata.v2"
        const val SHELL_STORE_CATALOG_NAMESPACE = "catalog"
        const val RUST_MIGRATION_SENTINEL_KEY = "goat2:legacy-hot-shell-migrated:v1"
        const val LEGACY_DB_MIGRATED_MARKER_KEY = "goat2:legacy-migrated-to-rust:v1"
        const val LEGACY_CONNECTION_CATALOG_KEY = "goat.connection-catalog.v1"
        const val SHARDED_CREDENTIAL_KEY_PREFIX = "goat.secret.cred."
        const val SHARDED_DPOP_KEY_PREFIX = "goat.secret.dpop."

        fun forContext(context: Context): SQLiteCatalogMetadataProvider {
            val appCtx = context.applicationContext
            val cacheDir = File(appCtx.noBackupFilesDir, CONVERSATION_CACHE_DIR)
            val legacyDir = File(appCtx.filesDir, LEGACY_HOT_SHELL_DIR)
            return SQLiteCatalogMetadataProvider(
                conversationsDbFile = File(cacheDir, CONVERSATIONS_DB_NAME),
                shellStoreDbFile = File(cacheDir, SHELL_STORE_DB_NAME),
                legacyHotShellDbFile = File(legacyDir, LEGACY_HOT_SHELL_DB_NAME),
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
