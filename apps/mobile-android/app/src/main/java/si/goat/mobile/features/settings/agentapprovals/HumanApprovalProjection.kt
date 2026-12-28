package si.goat.mobile.features.settings.agentapprovals

import java.net.URI
import org.json.JSONArray
import org.json.JSONObject

/**
 * Pure `human_approval/1` card projection, safe origin extraction, secret redaction,
 * and BiDi control isolation mirroring `crates/goat2-client-core/src/domains/agent_approvals/human_approval.rs`.
 */
internal object HumanApprovalProjection {
    private val SECRET_LABEL_PARTS = listOf(
        "authorization", "bearer", "cookie", "token", "secret", "password", "passwd",
        "api_key", "apikey", "private_key", "credential", "jwt", "session_id", "otp",
    )
    private val SECRET_VALUE_PATTERNS = listOf(
        Regex("""(?i)\bBearer\s+[A-Za-z0-9._\-+/=]{8,}"""),
        Regex("""(?i)\b(?:password|passwd|secret|api[_-]?key|token)\s*=\s*[^\s&;,)"']+"""),
        Regex("""\bsk-[A-Za-z0-9_\-]{12,}"""),
        Regex("""\bghp_[A-Za-z0-9]{12,}"""),
        Regex("""\bgithub_pat_[A-Za-z0-9_]{20,}"""),
        Regex("""\bglpat-[A-Za-z0-9_\-]{16,}"""),
        Regex("""\bxox[baprs]-[A-Za-z0-9\-]{10,}"""),
        Regex("""\bAIza[0-9A-Za-z\-_]{20,}"""),
        Regex("""\bAKIA[0-9A-Z]{16}\b"""),
        Regex("""\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}"""),
    )
    private val URL_CANDIDATE_REGEX = Regex("""(?i)https?://(?:(?!https?://)[^\s"'<>])+""")
    private val TRAILING_URL_PUNCTUATION = setOf(')', ']', '}', ',', ';', '.')
    private val BIDI_REGEX = Regex("""[\u202A-\u202E\u2066-\u2069\u200E\u200F\u061C]""")

    fun formatLeaseTtl(seconds: Long): String {
        val clamped = seconds.coerceAtLeast(1L)
        val hours = clamped / 3600L
        val minutes = (clamped % 3600L) / 60L
        val rem = clamped % 60L
        return when {
            hours > 0L && minutes > 0L -> "${hours}h ${minutes}m"
            hours > 0L -> "${hours}h"
            minutes > 0L && rem > 0L -> "${minutes}m ${rem}s"
            minutes > 0L -> "${minutes}m"
            else -> "${clamped}s"
        }
    }

    fun extractSafeOrigin(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme != "http" && scheme != "https") return null
        val host = uri.host?.takeIf { it.isNotBlank() } ?: return null
        val defaultPort = if (scheme == "https") 443 else 80
        val port = uri.port
        return if (port > 0 && port != defaultPort) "$scheme://$host:$port" else "$scheme://$host"
    }

    fun sanitizeDisplayValue(raw: String): String {
        var cleaned = BIDI_REGEX.replace(raw.trim(), "")
        cleaned = URL_CANDIDATE_REGEX.replace(cleaned) { match ->
            val rawToken = match.value
            var end = rawToken.length
            while (end > 8 && rawToken[end - 1] in TRAILING_URL_PUNCTUATION) {
                end--
            }
            val token = rawToken.substring(0, end)
            val suffix = rawToken.substring(end)
            if ('@' in token || '?' in token) {
                val uri = runCatching { URI(token) }.getOrNull()
                val hasUserInfo = !uri?.rawUserInfo.isNullOrEmpty()
                val hasSensitiveQuery = uri?.rawQuery?.split('&')?.any { part ->
                    isSecretLabel(part.substringBefore('='))
                } == true
                if (hasUserInfo || hasSensitiveQuery) (extractSafeOrigin(token) ?: token) + suffix else rawToken
            } else {
                rawToken
            }
        }
        for (pattern in SECRET_VALUE_PATTERNS) {
            cleaned = pattern.replace(cleaned, "[redacted]")
        }
        return cleaned
    }

    fun sanitizeUnverifiedReason(raw: String?): String? {
        val stripped = raw?.let { BIDI_REGEX.replace(it, "").trim() }.orEmpty()
        if (stripped.isEmpty()) return null
        val cleaned = sanitizeDisplayValue(stripped)
        return cleaned.trim().ifEmpty { null }
    }

    fun sanitizeDisplayFields(fields: List<SignedDisplayField>): List<SignedDisplayField> =
        fields.mapNotNull { field ->
            val label = BIDI_REGEX.replace(field.label.trim(), "")
            if (label.isEmpty()) return@mapNotNull null
            val value = if (isSecretLabel(label)) "[redacted]" else sanitizeDisplayValue(field.value)
            SignedDisplayField(label, value)
        }

    fun decodeCard(data: JSONObject): HumanApprovalCardView {
        val risk = ApprovalRiskClass.parse(data.optNonBlank("riskClass"))
        return HumanApprovalCardView(
            schema = data.optString("schema", HumanApprovalCardView.HUMAN_APPROVAL_SCHEMA),
            actionSummary = data.optString("actionSummary"),
            targetHost = data.optNonBlank("targetHost"),
            scope = data.optNonBlank("scope"),
            riskClass = risk,
            riskTone = data.optNonBlank("riskTone") ?: risk?.tone,
            leaseTtlSeconds = if (data.has("leaseTtlSeconds") && !data.isNull("leaseTtlSeconds")) data.optLong("leaseTtlSeconds") else null,
            leaseTtlLabel = data.optNonBlank("leaseTtlLabel"),
            safeOrigin = data.optNonBlank("safeOrigin"),
            signedDisplayFields = parseFields(data.optJSONArray("signedDisplayFields")),
            unverifiedAgentReason = data.optNonBlank("unverifiedAgentReason"),
        )
    }

    fun projectFallback(root: JSONObject): HumanApprovalCardView? {
        val cardObj = findHumanApprovalObject(root) ?: return null
        // Strict trust boundary: read signed fields ONLY from the verified `human_approval/1` object.
        val summary = pickStr(cardObj, "actionSummary", "action_summary", "summary", "action")
        val actionSummary = summary?.let(::sanitizeDisplayValue).orEmpty()
        val targetHost = pickTargetHost(cardObj)?.let(::sanitizeDisplayValue)?.ifEmpty { null }
        val scope = pickStr(cardObj, "scope", "targetScope", "target_scope")?.let(::sanitizeDisplayValue)?.ifEmpty { null }
        val riskClass = ApprovalRiskClass.parse(pickStr(cardObj, "riskClass", "risk_class", "riskTier", "risk_tier"))
        val ttlSec = pickLeaseTtlSeconds(cardObj)
        val safeOrigin = pickSafeOrigin(cardObj)
        val rawFields = parseFields(
            cardObj.optJSONArray("signedDisplayFields")
                ?: cardObj.optJSONArray("signed_display_fields")
                ?: cardObj.optJSONArray("displayFields"),
        )
        val fields = sanitizeDisplayFields(rawFields)
        val unverified = sanitizeUnverifiedReason(pickStr(cardObj, "unverifiedAgentReason", "unverified_agent_reason", "agentReason"))
        if (actionSummary.isEmpty() && targetHost == null && scope == null && riskClass == null &&
            ttlSec == null && safeOrigin == null && fields.isEmpty() && unverified == null
        ) return null
        return HumanApprovalCardView(
            actionSummary = actionSummary,
            targetHost = targetHost,
            scope = scope,
            riskClass = riskClass,
            riskTone = riskClass?.tone,
            leaseTtlSeconds = ttlSec,
            leaseTtlLabel = ttlSec?.let(::formatLeaseTtl),
            safeOrigin = safeOrigin,
            signedDisplayFields = fields,
            unverifiedAgentReason = unverified,
        )
    }

    fun parseFields(array: JSONArray?): List<SignedDisplayField> = array.mapObjects { o ->
        val label = pickStr(o, "label", "name") ?: return@mapObjects null
        SignedDisplayField(label, o.optString("value").trim())
    }

    private fun isSecretLabel(label: String): Boolean {
        val normalized = label.trim().lowercase().replace(' ', '_').replace('-', '_').replace('.', '_')
        return normalized == "session" || SECRET_LABEL_PARTS.any { normalized.contains(it) }
    }

    private fun findHumanApprovalObject(root: JSONObject): JSONObject? {
        if (isHumanApprovalSchema(root)) return root
        for (key in listOf("humanApproval", "human_approval", "display")) {
            root.optJSONObject(key)?.takeIf(::isHumanApprovalSchema)?.let { return it }
        }
        root.optJSONObject("approval")?.let { approval ->
            if (isHumanApprovalSchema(approval)) return approval
            for (key in listOf("humanApproval", "human_approval", "display")) {
                approval.optJSONObject(key)?.takeIf(::isHumanApprovalSchema)?.let { return it }
            }
        }
        return null
    }

    private fun isHumanApprovalSchema(obj: JSONObject): Boolean =
        pickStr(obj, "schema", "displaySchema", "display_schema")
            ?.equals(HumanApprovalCardView.HUMAN_APPROVAL_SCHEMA, ignoreCase = true) == true

    private fun pickTargetHost(obj: JSONObject): String? {
        pickStr(obj, "targetHost", "target_host", "targetNode", "target_node")?.let { return it }
        val nodes = (obj.optJSONArray("targetNodes") ?: obj.optJSONArray("target_nodes")).toStrings()
        return nodes.takeIf { it.isNotEmpty() }?.joinToString(", ")
    }

    private fun pickLeaseTtlSeconds(obj: JSONObject): Long? {
        for (key in listOf("leaseTtlSeconds", "lease_ttl_seconds")) {
            if (obj.has(key) && !obj.isNull(key)) {
                val secs = obj.optLong(key, -1L)
                if (secs > 0L) return secs
            }
        }
        for (key in listOf("leaseTtlMs", "lease_ttl_ms")) {
            if (obj.has(key) && !obj.isNull(key)) {
                val ms = obj.optLong(key, -1L)
                if (ms > 0L) return (ms + 999L) / 1000L
            }
        }
        return null
    }

    /** Origin strictly accepts `http://` or `https://` `scheme://host[:port]` URLs. */
    private fun pickSafeOrigin(obj: JSONObject): String? {
        for (key in listOf("originUrl", "origin_url", "origin", "requestOrigin")) {
            val raw = obj.opt(key) ?: continue
            when (raw) {
                is String -> extractSafeOrigin(raw)?.let { return it }
                is JSONObject -> {
                    pickStr(raw, "url", "origin", "originUrl")?.let(::extractSafeOrigin)?.let { return it }
                }
            }
        }
        return null
    }

    internal fun pickStr(obj: JSONObject, vararg keys: String): String? =
        keys.firstNotNullOfOrNull { obj.optNonBlank(it) }

    internal fun JSONObject.optNonBlank(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).trim().ifEmpty { null }

    internal fun JSONArray?.toStrings(): List<String> {
        if (this == null) return emptyList()
        return buildList {
            for (i in 0 until length()) {
                optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
    }

    internal fun <T> JSONArray?.mapObjects(transform: (JSONObject) -> T?): List<T> {
        if (this == null) return emptyList()
        return buildList {
            for (i in 0 until length()) {
                optJSONObject(i)?.let(transform)?.let(::add)
            }
        }
    }
}
