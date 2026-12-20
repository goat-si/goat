package si.goat.mobile.core.storage

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONException
import org.json.JSONObject
import java.io.File

enum class MigrationFailureReason {
    NON_STRING_ENTRY,
    MALFORMED_ENVELOPE,
    UNSUPPORTED_SCHEME,
    INVALID_CRYPTO_PARAMETERS,
    AUTHENTICATION_REQUIRED,
    KEY_NOT_FOUND,
    DECRYPTION_FAILED,
    SCHEMA_VALIDATION_FAILED,
    PERSISTENCE_FAILED,
}

data class MigrationFailure(
    val rawPrefKey: String,
    val logicalKey: String,
    val reason: MigrationFailureReason,
    /** Sanitized diagnostic reason (never contains raw ciphertext, JSON fragments, or secrets). */
    val detail: String,
)

enum class CutoverSentinelState(val wireValue: String) {
    NONE(""),
    NO_LEGACY_DATA("no_legacy_data"),
    COMPLETED("completed"),
}

data class MigrationReport(
    val alreadyMigrated: Boolean,
    val markedComplete: Boolean,
    val migratedKeys: List<String>,
    val skippedExistingKeys: List<String>,
    val failures: List<MigrationFailure>,
) {
    val isCleanSuccess: Boolean
        get() = alreadyMigrated || (markedComplete && failures.isEmpty())
}

/**
 * Migrates legacy `expo-secure-store` (~58.0.2 / expo@45be03f) entries from
 * `SharedPreferences("SecureStore", MODE_PRIVATE)` into [SecureSecretStore] without re-pairing.
 *
 * Handles:
 * - Key names `"<service>-<logicalKey>"` (default service `"key_v1"`) and legacy unprefixed
 *   `"<logicalKey>"` (preserving hyphens inside GOAT keys such as `goat.connection-catalog.v1`).
 * - Precedence matching `expo-secure-store` `SecureStoreModule.kt`: when both a current prefixed
 *   entry (`key_v1-<key>`) and a legacy unprefixed entry (`<key>`) exist, the current prefixed
 *   entry wins (never shadowed by older unprefixed data, and never silently downgraded to stale
 *   data if the current prefixed entry fails decryption).
 * - AES-GCM and RSA-hybrid (`esk`) decryption delegated to [LegacyExpoSecureStoreDecryptor].
 * - Idempotent completion tracking via [MIGRATION_MARKER_KEY]; legacy `SecureStore` entries are
 *   intentionally left intact for pre-mutation rollback safety (Section 1.3 & 1.4).
 */
class LegacyExpoSecureStoreMigrator(
    private val legacyPrefs: SharedPreferences,
    private val targetStore: SecureSecretStore,
    keyStore: KeyStoreLookup = AndroidKeyStoreLookup(),
    private val localCatalogMetadataProvider: LocalCatalogMetadataProvider? = null,
) {
    private val decryptor = LegacyExpoSecureStoreDecryptor(keyStore)

    fun migrateIfNeeded(
        force: Boolean = false,
        overwriteExisting: Boolean = false,
    ): MigrationReport {
        if (!force && targetStore.getString(MIGRATION_MARKER_KEY) == MARKER_DONE_VALUE) {
            return MigrationReport(
                alreadyMigrated = true,
                markedComplete = true,
                migratedKeys = emptyList(),
                skippedExistingKeys = emptyList(),
                failures = emptyList(),
            )
        }

        val authoritativeEnvelope = try {
            localCatalogMetadataProvider?.readCatalogMetadataEnvelopeJson()
                ?.let(SQLiteCatalogMetadataProvider::parseAndValidateV2Envelope)
        } catch (err: CatalogMetadataReadException) {
            return MigrationReport(
                alreadyMigrated = false,
                markedComplete = false,
                migratedKeys = emptyList(),
                skippedExistingKeys = emptyList(),
                failures = listOf(
                    MigrationFailure(
                        rawPrefKey = SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY,
                        logicalKey = SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY,
                        reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                        detail = err.message ?: "Failed to read or validate local catalog metadata envelope.",
                    ),
                ),
            )
        }

        val entries = legacyPrefs.all
        if (entries.isEmpty() && authoritativeEnvelope == null) {
            val marked = targetStore.putString(MIGRATION_MARKER_KEY, MARKER_DONE_VALUE)
            return MigrationReport(
                alreadyMigrated = false,
                markedComplete = marked,
                migratedKeys = emptyList(),
                skippedExistingKeys = emptyList(),
                failures = if (marked) {
                    emptyList()
                } else {
                    listOf(
                        MigrationFailure(
                            rawPrefKey = MIGRATION_MARKER_KEY,
                            logicalKey = MIGRATION_MARKER_KEY,
                            reason = MigrationFailureReason.PERSISTENCE_FAILED,
                            detail = "Failed to persist migration completion marker.",
                        ),
                    )
                },
            )
        }

        val authoritativeShardedKeys = authoritativeEnvelope?.let { env ->
            buildSet {
                env.credentialIds.filter { it.isNotEmpty() }
                    .forEach { add(SQLiteCatalogMetadataProvider.shardedCredentialKey(it)) }
                env.remoteDpopEnvironmentIds.filter { it.isNotEmpty() }
                    .forEach { add(SQLiteCatalogMetadataProvider.shardedDpopKey(it)) }
            }
        }

        val grouped = groupByLogicalKey(entries)
        val migrated = mutableListOf<String>()
        val skipped = mutableListOf<String>()
        val failures = mutableListOf<MigrationFailure>()

        for (logicalKey in grouped.keys.sorted()) {
            if (authoritativeShardedKeys != null && isSupersededByAuthoritativeCatalog(logicalKey, authoritativeShardedKeys)) {
                skipped.add(logicalKey)
                continue
            }

            val primary = grouped.getValue(logicalKey).first()

            if (!overwriteExisting && targetStore.contains(logicalKey)) {
                skipped.add(logicalKey)
                continue
            }

            when (primary) {
                is RawCandidate.Invalid -> failures.add(primary.failure)
                is RawCandidate.Valid -> {
                    // Fail closed: biometric/device-credential-gated entries MUST NOT be downgraded
                    // by copying them into unauthenticated EncryptedSharedPreferences.
                    if (primary.envelope.requireAuthentication) {
                        failures.add(
                            MigrationFailure(
                                rawPrefKey = primary.rawPrefKey,
                                logicalKey = logicalKey,
                                reason = MigrationFailureReason.AUTHENTICATION_REQUIRED,
                                detail = "Authenticated entry cannot be copied into unauthenticated EncryptedSharedPreferences.",
                            ),
                        )
                        continue
                    }

                    when (val decrypted = decryptor.decrypt(primary.rawPrefKey, primary.envelope)) {
                        is SecureStoreDecryptionResult.Ok -> {
                            // Respect RN/iOS removal tombstone: never write tombstone string or
                            // resurrect a retained legacy t3code.* value shadowed by it.
                            if (decrypted.plaintext == REMOVED_STORAGE_VALUE) {
                                skipped.add(logicalKey)
                                continue
                            }
                            when (val schema = CatalogSchemaValidator.validate(logicalKey, decrypted.plaintext)) {
                                is CatalogSchemaValidator.ValidationResult.Invalid -> {
                                    failures.add(
                                        MigrationFailure(
                                            rawPrefKey = primary.rawPrefKey,
                                            logicalKey = logicalKey,
                                            reason = MigrationFailureReason.SCHEMA_VALIDATION_FAILED,
                                            detail = schema.reason,
                                        ),
                                    )
                                    continue
                                }
                                CatalogSchemaValidator.ValidationResult.Valid -> Unit
                            }
                            if (targetStore.putString(logicalKey, decrypted.plaintext)) {
                                migrated.add(logicalKey)
                            } else {
                                failures.add(
                                    MigrationFailure(
                                        rawPrefKey = primary.rawPrefKey,
                                        logicalKey = logicalKey,
                                        reason = MigrationFailureReason.PERSISTENCE_FAILED,
                                        detail = "Target SecureSecretStore rejected write.",
                                    ),
                                )
                            }
                        }

                        is SecureStoreDecryptionResult.Error -> failures.add(decrypted.failure)
                    }
                }
            }
        }

        if (authoritativeEnvelope != null && authoritativeShardedKeys != null) {
            for (requiredKey in authoritativeShardedKeys.sorted()) {
                if (!targetStore.contains(requiredKey) && failures.none { it.logicalKey == requiredKey }) {
                    failures.add(
                        MigrationFailure(
                            rawPrefKey = requiredKey,
                            logicalKey = requiredKey,
                            reason = MigrationFailureReason.KEY_NOT_FOUND,
                            detail = "Required sharded catalog secret missing from SecureStore.",
                        ),
                    )
                }
            }
            if (failures.isEmpty()) {
                val metaKey = SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY
                if (!overwriteExisting && targetStore.contains(metaKey)) {
                    skipped.add(metaKey)
                } else if (targetStore.putString(metaKey, authoritativeEnvelope.rawJson)) {
                    migrated.add(metaKey)
                } else {
                    failures.add(
                        MigrationFailure(
                            rawPrefKey = metaKey,
                            logicalKey = metaKey,
                            reason = MigrationFailureReason.PERSISTENCE_FAILED,
                            detail = "Target SecureSecretStore rejected catalog metadata write.",
                        ),
                    )
                }
            }
        }

        val markedComplete = if (failures.isEmpty()) {
            targetStore.putString(MIGRATION_MARKER_KEY, MARKER_DONE_VALUE)
        } else {
            false
        }

        if (failures.isEmpty() && !markedComplete) {
            failures.add(
                MigrationFailure(
                    rawPrefKey = MIGRATION_MARKER_KEY,
                    logicalKey = MIGRATION_MARKER_KEY,
                    reason = MigrationFailureReason.PERSISTENCE_FAILED,
                    detail = "Failed to persist migration completion marker.",
                ),
            )
        }

        return MigrationReport(
            alreadyMigrated = false,
            markedComplete = markedComplete,
            migratedKeys = migrated,
            skippedExistingKeys = skipped,
            failures = failures,
        )
    }

    private sealed interface RawCandidate {
        val rawPrefKey: String
        val logicalKey: String
        val priority: Int

        data class Valid(
            override val rawPrefKey: String,
            override val logicalKey: String,
            override val priority: Int,
            val envelope: ParsedSecureStoreEnvelope,
        ) : RawCandidate

        data class Invalid(
            override val rawPrefKey: String,
            override val logicalKey: String,
            override val priority: Int,
            val failure: MigrationFailure,
        ) : RawCandidate
    }

    private fun groupByLogicalKey(entries: Map<String, *>): Map<String, List<RawCandidate>> {
        val byLogicalKey = LinkedHashMap<String, MutableList<RawCandidate>>()
        for ((rawKey, rawValue) in entries) {
            val candidate = parseCandidate(rawKey, rawValue)
            byLogicalKey.getOrPut(candidate.logicalKey) { mutableListOf() }.add(candidate)
        }
        // Canonical goat.* entries strictly outrank legacy t3code.* aliases; within each tier,
        // default prefixed (`key_v1-...`) outranks custom service prefixed and legacy unprefixed.
        byLogicalKey.values.forEach { list ->
            list.sortWith(compareBy<RawCandidate> { it.priority }.thenBy { it.rawPrefKey })
        }
        return byLogicalKey
    }

    private fun parseCandidate(rawKey: String, rawValue: Any?): RawCandidate {
        val defaultResolution = resolveServiceAndLogicalKey(rawKey, keystoreAlias = null)
        val defaultPriority = priorityFor(defaultResolution)

        if (rawValue !is String) {
            return RawCandidate.Invalid(
                rawPrefKey = rawKey,
                logicalKey = defaultResolution.logicalKey,
                priority = defaultPriority,
                failure = MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = defaultResolution.logicalKey,
                    reason = MigrationFailureReason.NON_STRING_ENTRY,
                    detail = "Expected JSON string envelope in SecureStore.",
                ),
            )
        }

        val json = try {
            JSONObject(rawValue)
        } catch (_: JSONException) {
            return RawCandidate.Invalid(
                rawPrefKey = rawKey,
                logicalKey = defaultResolution.logicalKey,
                priority = defaultPriority,
                failure = MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = defaultResolution.logicalKey,
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Malformed JSON envelope (JSONException).",
                ),
            )
        }

        val scheme = json.optString("scheme", "").trim().lowercase()
        val ct = json.optString("ct", "")
        val iv = json.optString("iv", "")
        val tlen = json.optInt("tlen", DEFAULT_GCM_TAG_BITS)
        val keystoreAlias = json.optString("keystoreAlias", "").trim().ifEmpty { null }
        val usesKeystoreSuffix = if (json.has("usesKeystoreSuffix") && !json.isNull("usesKeystoreSuffix")) {
            json.optBoolean("usesKeystoreSuffix")
        } else {
            null
        }
        val requireAuthentication = json.optBoolean("requireAuthentication", false)
        // expo-secure-store HybridAESEncryptor.kt writes the RSA-wrapped AES key under "esk".
        val encryptedKey = json.optString("esk", "").ifEmpty {
            json.optString("ek", "").ifEmpty {
                json.optString("key", "")
            }
        }.ifEmpty { null }

        val resolution = resolveServiceAndLogicalKey(rawKey, keystoreAlias)
        val priority = priorityFor(resolution)

        if (scheme.isEmpty() || ct.isEmpty() || iv.isEmpty()) {
            return RawCandidate.Invalid(
                rawPrefKey = rawKey,
                logicalKey = resolution.logicalKey,
                priority = priority,
                failure = MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = resolution.logicalKey,
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Envelope missing required scheme/ct/iv fields.",
                ),
            )
        }

        if (tlen !in VALID_GCM_TAG_BITS) {
            return RawCandidate.Invalid(
                rawPrefKey = rawKey,
                logicalKey = resolution.logicalKey,
                priority = priority,
                failure = MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = resolution.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid GCM tag length.",
                ),
            )
        }

        return RawCandidate.Valid(
            rawPrefKey = rawKey,
            logicalKey = resolution.logicalKey,
            priority = priority,
            envelope = ParsedSecureStoreEnvelope(
                logicalKey = resolution.logicalKey,
                service = resolution.service,
                scheme = scheme,
                ciphertextB64 = ct,
                ivB64 = iv,
                tagLengthBits = tlen,
                usesKeystoreSuffix = usesKeystoreSuffix,
                keystoreAlias = keystoreAlias,
                requireAuthentication = requireAuthentication,
                encryptedSymmetricKeyB64 = encryptedKey,
            ),
        )
    }

    private fun isSupersededByAuthoritativeCatalog(
        logicalKey: String,
        authoritativeShardedKeys: Set<String>,
    ): Boolean {
        if (logicalKey == SQLiteCatalogMetadataProvider.LEGACY_CONNECTION_CATALOG_KEY) return true
        val isSharded = logicalKey.startsWith(SQLiteCatalogMetadataProvider.SHARDED_CREDENTIAL_KEY_PREFIX) ||
            logicalKey.startsWith(SQLiteCatalogMetadataProvider.SHARDED_DPOP_KEY_PREFIX)
        return isSharded && logicalKey !in authoritativeShardedKeys
    }

    private fun priorityFor(resolution: KeyResolution): Int {
        val prefixRank = when {
            resolution.isDefaultServicePrefix -> 0
            resolution.isPrefixed -> 1
            else -> 2
        }
        val legacyAliasPenalty = if (resolution.isLegacyT3Alias) 10 else 0
        return legacyAliasPenalty + prefixRank
    }

    companion object {
        const val LEGACY_PREFS_NAME = "SecureStore"
        const val CUTOVER_SENTINEL_FILE_NAME = "goat2_cutover_sentinel_v1"
        const val DEFAULT_KEYCHAIN_SERVICE = "key_v1"
        const val MIGRATION_MARKER_KEY = "migrated_from_expo_secure_store_v1"
        const val MARKER_DONE_VALUE = "true"
        const val REMOVED_STORAGE_VALUE = "__goat_storage_removed_v1__"

        private fun sentinelFile(context: Context): File =
            File(context.applicationContext.noBackupFilesDir, CUTOVER_SENTINEL_FILE_NAME)

        /**
         * Reads the device-local persistent cutover sentinel stored under `noBackupFilesDir`
         * (automatically excluded from Android Auto Backup and D2D transfer) so subsequent cold
         * starts skip legacy `SecureStore.xml`, SQLite catalog checks, and redundant Keystore/Tink
         * migration work once cutover has cleanly settled.
         */
        fun readCutoverSentinel(context: Context): CutoverSentinelState {
            val raw = runCatching {
                val file = sentinelFile(context)
                if (file.isFile) file.readText(Charsets.UTF_8).trim() else null
            }.getOrNull()
            return when (raw) {
                CutoverSentinelState.NO_LEGACY_DATA.wireValue -> CutoverSentinelState.NO_LEGACY_DATA
                CutoverSentinelState.COMPLETED.wireValue -> CutoverSentinelState.COMPLETED
                else -> CutoverSentinelState.NONE
            }
        }

        /**
         * Durably persists [state] to `noBackupFilesDir/goat2_cutover_sentinel_v1` (intended for
         * IO thread use). Never records non-terminal or failed states; passing
         * [CutoverSentinelState.NONE] clears the sentinel.
         */
        fun writeCutoverSentinel(context: Context, state: CutoverSentinelState): Boolean {
            if (state == CutoverSentinelState.NONE) return clearCutoverSentinel(context)
            return runCatching {
                val target = sentinelFile(context)
                target.parentFile?.mkdirs()
                val tmp = File(target.parentFile, "$CUTOVER_SENTINEL_FILE_NAME.tmp")
                tmp.writeText(state.wireValue, Charsets.UTF_8)
                if (!tmp.renameTo(target)) {
                    target.writeText(state.wireValue, Charsets.UTF_8)
                    tmp.delete()
                }
                true
            }.getOrDefault(false)
        }

        fun clearCutoverSentinel(context: Context): Boolean = runCatching {
            val target = sentinelFile(context)
            !target.exists() || target.delete()
        }.getOrDefault(false)

        /** Mirrors `@goat2/contracts/legacyT3Names` `legacyStorageKey` for cross-OS cutover parity. */
        fun legacyStorageKey(key: String): String? = when {
            key == "goat:chatgpt-sharing-welcome:v1" -> "t3:chatgpt-sharing-welcome:v1"
            key == "goat.backgroundActivity.clientId" -> "t3.backgroundActivity.clientId"
            key.startsWith("goat:") -> "t3code:${key.removePrefix("goat:")}"
            key.startsWith("goat.") -> "t3code.${key.removePrefix("goat.")}"
            else -> null
        }

        /** Canonicalizes legacy `t3code.*` / `t3.*` storage keys into their current `goat.*` name. */
        fun goatStorageKey(key: String): String = when {
            key == "t3:chatgpt-sharing-welcome:v1" -> "goat:chatgpt-sharing-welcome:v1"
            key == "t3.backgroundActivity.clientId" -> "goat.backgroundActivity.clientId"
            key.startsWith("t3code:") -> "goat:${key.removePrefix("t3code:")}"
            key.startsWith("t3code.") -> "goat.${key.removePrefix("t3code.")}"
            else -> key
        }

        const val SCHEME_AES = "aes"
        const val SCHEME_HYBRID = "hybrid"

        const val AES_GCM_TRANSFORMATION = "AES/GCM/NoPadding"
        const val RSA_TRANSFORMATION = "RSA/ECB/PKCS1Padding"
        const val RSA_ALIAS_PREFIX = "RSA/None/PKCS1Padding"
        const val KEYSTORE_UNAUTHENTICATED_SUFFIX = "keystoreUnauthenticated"
        const val KEYSTORE_AUTHENTICATED_SUFFIX = "keystoreAuthenticated"

        const val DEFAULT_SUFFIXED_AES_ALIAS =
            "$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE:$KEYSTORE_UNAUTHENTICATED_SUFFIX"
        const val LEGACY_UNSUFFIXED_AES_ALIAS =
            "$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE"

        private const val DEFAULT_GCM_TAG_BITS = 128
        private val VALID_GCM_TAG_BITS = setOf(96, 104, 112, 120, 128)

        fun create(
            context: Context,
            targetStore: SecureSecretStore,
            keyStore: KeyStoreLookup = AndroidKeyStoreLookup(),
            localCatalogMetadataProvider: LocalCatalogMetadataProvider? =
                SQLiteCatalogMetadataProvider.forContext(context),
        ): LegacyExpoSecureStoreMigrator {
            val legacyPrefs = context.applicationContext.getSharedPreferences(
                LEGACY_PREFS_NAME,
                Context.MODE_PRIVATE,
            )
            return LegacyExpoSecureStoreMigrator(
                legacyPrefs = legacyPrefs,
                targetStore = targetStore,
                keyStore = keyStore,
                localCatalogMetadataProvider = localCatalogMetadataProvider,
            )
        }

        private fun resolveServiceAndLogicalKey(
            rawKey: String,
            keystoreAlias: String?,
        ): KeyResolution {
            val defaultPrefix = "$DEFAULT_KEYCHAIN_SERVICE-"
            if (rawKey.startsWith(defaultPrefix) && rawKey.length > defaultPrefix.length) {
                val stripped = rawKey.removePrefix(defaultPrefix)
                val canonical = goatStorageKey(stripped)
                return KeyResolution(
                    service = DEFAULT_KEYCHAIN_SERVICE,
                    logicalKey = canonical,
                    isPrefixed = true,
                    isDefaultServicePrefix = true,
                    isLegacyT3Alias = canonical != stripped,
                )
            }

            val aliasService = extractServiceFromAlias(keystoreAlias)
            if (aliasService != null) {
                val customPrefix = "$aliasService-"
                if (rawKey.startsWith(customPrefix) && rawKey.length > customPrefix.length) {
                    val stripped = rawKey.removePrefix(customPrefix)
                    val canonical = goatStorageKey(stripped)
                    return KeyResolution(
                        service = aliasService,
                        logicalKey = canonical,
                        isPrefixed = true,
                        isDefaultServicePrefix = aliasService == DEFAULT_KEYCHAIN_SERVICE,
                        isLegacyT3Alias = canonical != stripped,
                    )
                }
                val canonical = goatStorageKey(rawKey)
                return KeyResolution(
                    service = aliasService,
                    logicalKey = canonical,
                    isPrefixed = false,
                    isDefaultServicePrefix = false,
                    isLegacyT3Alias = canonical != rawKey,
                )
            }

            val canonical = goatStorageKey(rawKey)
            return KeyResolution(
                service = DEFAULT_KEYCHAIN_SERVICE,
                logicalKey = canonical,
                isPrefixed = false,
                isDefaultServicePrefix = false,
                isLegacyT3Alias = canonical != rawKey,
            )
        }

        private fun extractServiceFromAlias(keystoreAlias: String?): String? {
            val raw = keystoreAlias?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val parts = raw.split(':')
            return when {
                parts.size >= 2 && parts[1].isNotBlank() -> parts[1]
                !raw.contains(':') -> raw
                else -> null
            }
        }
    }
}
