package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject

/** 1:1 mirror of `wire_redact_diagnostics_text` and `wire_redact_diagnostics_json`. */
interface RustDiagnosticsRedactorBinding {
    fun redactDiagnosticsText(text: String): String
    fun redactDiagnosticsJson(rawJson: String): String
}

/**
 * Fail-closed fallback matching `packages/secret-redaction/rules.json` + `goat2-client-wire::redaction`
 * when standalone `:app` builds run without compiled native `.so` bindings.
 */
internal object FallbackDiagnosticsRedactor : RustDiagnosticsRedactorBinding {
    private const val MAX_DIAGNOSTICS_BYTES = 256 * 1024
    private const val MARKER = RustWave2SettingsAdapter.REDACTION_MARKER

    // Exact `secretName` pattern from `packages/secret-redaction/rules.json` + `private[-_]?key`.
    private val SECRET_NAME_REGEX = Regex(
        """(?i)token|secret|passw|session|cookie|credential|authoriz|^auth$|api[-_]?key|private[-_]?key|csrf|xsrf|otp|cvc|cvv""",
    )
    private val PEM_BLOCK_REGEX = Regex("""-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----""")
    private val AUTH_HEADER_REGEX = Regex("""(?i)\b((?:Proxy-)?Authorization\s*:\s*)(?:(?:Bearer|Basic|Token)\s+)?\S+""")
    private val COOKIE_HEADER_REGEX = Regex("""(?im)^((?:Set-)?Cookie\s*:\s*)[^\r\n]+""")
    private val KEY_HEADER_REGEX = Regex("""(?i)\b((?:X-API-Key|X-Auth-Token)\s*:\s*)\S+""")
    private val BARE_AUTH_SCHEME_REGEX = Regex("""(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{6,}""")
    private val URL_USERINFO_REGEX = Regex("""(://)[^/\s:@]+:[^/\s@]+@""")
    private val JWT_REGEX = Regex("""\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b""")
    private val PROVIDER_KEY_REGEX = Regex(
        """\b(?:sk-[A-Za-z0-9_-]{8,}|github_pat_[A-Za-z0-9_]{20,}|gh[pousr]_[A-Za-z0-9]{12,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16})\b""",
    )
    private val QUERY_SECRET_REGEX = Regex(
        """(?i)([?&](?:access_token|refresh_token|id_token|token|api_key|apikey|secret|password|passwd|auth|session_id|csrf|xsrf|otp)=)[^&\s#]+""",
    )
    private val FREE_TEXT_KV_REGEX = Regex(
        """(?i)(\b(?:access[_-]?token|refresh[_-]?token|id[_-]?token|api[_-]?key|private[_-]?key|client[_-]?secret|session[_-]?id|token|secret|password|passwd|credential|csrf|xsrf|otp)\s*[:=]\s*["']?)[^\s"',;&}\]]+""",
    )
    private val HEX_RUN_REGEX = Regex("""\b[0-9a-fA-F]{32,}\b""")

    override fun redactDiagnosticsText(text: String): String {
        var out = truncateUtf8(text, MAX_DIAGNOSTICS_BYTES)
        out = PEM_BLOCK_REGEX.replace(out, MARKER)
        out = AUTH_HEADER_REGEX.replace(out) { "${it.groupValues[1]}$MARKER" }
        out = COOKIE_HEADER_REGEX.replace(out) { "${it.groupValues[1]}$MARKER" }
        out = KEY_HEADER_REGEX.replace(out) { "${it.groupValues[1]}$MARKER" }
        out = BARE_AUTH_SCHEME_REGEX.replace(out, MARKER)
        out = URL_USERINFO_REGEX.replace(out) { "${it.groupValues[1]}$MARKER@" }
        out = JWT_REGEX.replace(out, MARKER)
        out = PROVIDER_KEY_REGEX.replace(out, MARKER)
        out = QUERY_SECRET_REGEX.replace(out) { "${it.groupValues[1]}$MARKER" }
        out = FREE_TEXT_KV_REGEX.replace(out) { "${it.groupValues[1]}$MARKER" }
        return HEX_RUN_REGEX.replace(out, MARKER)
    }

    override fun redactDiagnosticsJson(rawJson: String): String {
        val bounded = truncateUtf8(rawJson, MAX_DIAGNOSTICS_BYTES)
        runCatching { JSONObject(bounded) }.getOrNull()?.let { return scrubObject(it).toString() }
        runCatching { JSONArray(bounded) }.getOrNull()?.let { return scrubArray(it).toString() }
        return redactDiagnosticsText(bounded)
    }

    private fun scrubObject(obj: JSONObject): JSONObject = JSONObject().apply {
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val value = obj.get(key)
            val cleanKey = redactDiagnosticsText(key)
            val scrubbedVal = if (SECRET_NAME_REGEX.containsMatchIn(key) && value != JSONObject.NULL) {
                MARKER
            } else {
                scrubValue(value)
            }
            insertApart(this, cleanKey, scrubbedVal)
        }
    }

    private fun scrubArray(arr: JSONArray): JSONArray = JSONArray().apply {
        for (i in 0 until arr.length()) put(scrubValue(arr.get(i)))
    }

    private fun scrubValue(value: Any?): Any = when (value) {
        null, JSONObject.NULL -> JSONObject.NULL
        is JSONObject -> scrubObject(value)
        is JSONArray -> scrubArray(value)
        is String -> if (value == MARKER) value else redactDiagnosticsText(value)
        else -> value
    }

    private fun insertApart(target: JSONObject, key: String, value: Any) {
        if (!target.has(key)) { target.put(key, value); return }
        var suffix = 2
        while (target.has("$key#$suffix")) suffix++
        target.put("$key#$suffix", value)
    }

    private fun truncateUtf8(raw: String, maxBytes: Int): String {
        val bytes = raw.toByteArray(Charsets.UTF_8)
        if (bytes.size <= maxBytes) return raw
        var len = maxBytes
        while (len > 0 && (bytes[len].toInt() and 0xC0) == 0x80) len--
        return String(bytes, 0, len, Charsets.UTF_8)
    }
}
