package si.goat.mobile.core.storage

import org.json.JSONArray
import org.json.JSONObject

/**
 * Validates migrated JSON payloads for structured GOAT 2 SecureStore keys matching iOS
 * `CatalogSchemaValidator.swift` and RN `goat.connection-catalog.v1` / `goat.mobile.cloud.meta.v1`.
 *
 * Rejects malformed or structurally corrupted JSON before writing into `EncryptedSharedPreferences`,
 * while remaining backward-compatible with legacy `goat.connections` / `t3code.connections` v0 arrays
 * and minimal v1 migration fixtures.
 */
object CatalogSchemaValidator {
    const val KEY_CONNECTION_CATALOG_V1: String = "goat.connection-catalog.v1"
    const val KEY_CONNECTIONS_V0: String = "goat.connections"
    const val KEY_CLOUD_META_V1: String = "goat.mobile.cloud.meta.v1"

    sealed interface ValidationResult {
        data object Valid : ValidationResult
        data class Invalid(val reason: String) : ValidationResult
    }

    fun validate(logicalKey: String, plaintext: String): ValidationResult {
        val canonical = LegacyExpoSecureStoreMigrator.goatStorageKey(logicalKey)
        return when (canonical) {
            KEY_CONNECTION_CATALOG_V1 -> validateConnectionCatalogV1(plaintext)
            KEY_CONNECTIONS_V0 -> validateLegacyConnectionsV0(plaintext)
            KEY_CLOUD_META_V1 -> validateCloudMetaV1(plaintext)
            else -> ValidationResult.Valid
        }
    }

    private fun validateConnectionCatalogV1(plaintext: String): ValidationResult {
        val obj = runCatching { JSONObject(plaintext) }.getOrNull()
            ?: return ValidationResult.Invalid("Connection catalog v1 is not a valid JSON object.")

        val hasSchemaVersion = obj.has("schemaVersion")
        val hasVersion = obj.has("version")
        val versionNum = when {
            hasSchemaVersion -> obj.optInt("schemaVersion", -1)
            hasVersion -> obj.optInt("version", -1)
            else -> -1
        }
        if (versionNum != 1 && versionNum != 2) {
            return ValidationResult.Invalid("Connection catalog requires schemaVersion/version 1 or 2.")
        }

        // Validate structured RN ConnectionCatalogStorageDocument collections if present.
        for (arrayKey in listOf("targets", "profiles", "credentials", "remoteDpopTokens", "connections")) {
            if (obj.has(arrayKey) && !obj.isNull(arrayKey)) {
                val raw = obj.opt(arrayKey)
                if (raw !is JSONArray && raw !is JSONObject) {
                    return ValidationResult.Invalid("Catalog field '$arrayKey' has invalid JSON type.")
                }
            }
        }
        return ValidationResult.Valid
    }

    private fun validateLegacyConnectionsV0(plaintext: String): ValidationResult {
        val trimmed = plaintext.trim()
        if (trimmed.startsWith("[")) {
            val arr = runCatching { JSONArray(trimmed) }.getOrNull()
                ?: return ValidationResult.Invalid("Legacy connections v0 array is malformed JSON.")
            for (i in 0 until arr.length()) {
                val elem = arr.opt(i)
                when (elem) {
                    is String -> if (elem.isBlank()) {
                        return ValidationResult.Invalid("Legacy connections v0 contains blank host entry.")
                    }
                    is JSONObject -> {
                        val hasId = elem.optString("environmentId", "").isNotBlank() ||
                            elem.optString("id", "").isNotBlank() ||
                            elem.optString("url", "").isNotBlank()
                        if (!hasId) {
                            return ValidationResult.Invalid("Legacy connections v0 object is missing id/environmentId/url.")
                        }
                    }
                    else -> return ValidationResult.Invalid("Legacy connections v0 contains unsupported element type.")
                }
            }
            return ValidationResult.Valid
        }
        val obj = runCatching { JSONObject(trimmed) }.getOrNull()
            ?: return ValidationResult.Invalid("Legacy connections v0 must be a JSON array or object.")
        return if (obj.length() >= 0) ValidationResult.Valid else ValidationResult.Invalid("Invalid connections v0 object.")
    }

    private fun validateCloudMetaV1(plaintext: String): ValidationResult {
        val obj = runCatching { JSONObject(plaintext) }.getOrNull()
            ?: return ValidationResult.Invalid("Cloud metadata v1 is not a valid JSON object.")
        val v = obj.optInt("v", -1)
        val slot = obj.optInt("slot", -1)
        val parts = obj.optInt("parts", -1)
        if (v != 1 && v != 2) {
            return ValidationResult.Invalid("Cloud metadata requires v=1 or v=2.")
        }
        if (slot !in 0..1) {
            return ValidationResult.Invalid("Cloud metadata slot must be 0 or 1.")
        }
        if (parts !in 1..32) {
            return ValidationResult.Invalid("Cloud metadata parts must be in 1..32.")
        }
        return ValidationResult.Valid
    }
}
