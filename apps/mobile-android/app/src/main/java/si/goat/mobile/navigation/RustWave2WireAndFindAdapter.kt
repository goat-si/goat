package si.goat.mobile.navigation

import java.time.Instant
import java.time.OffsetDateTime
import java.util.Locale
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi

data class ParsedHostScopedId(val isScoped: Boolean, val environmentId: String?, val threadId: String, val canonicalId: String)

/** R8-safe zero-reflection interface mirroring `origin/goat2_rust_wave2_base` `ConversationFindHandle`. */
interface RustWave2ConversationFindHandle : AutoCloseable {
    fun schemaVersion(): Int
    fun beginHistorySearchJson(requestEnvelopeJson: String, immediate: Boolean): String
    fun applyHistorySearchResponseJson(generation: Long, rawHostJson: String, filterEnvelopeJson: String?): String
    fun applyHistorySearchErrorJson(generation: Long, message: String, cancelled: Boolean): String
    fun cancelHistorySearch(): Long
    fun historyStateJson(): String
    fun beginFindInThreadJson(requestEnvelopeJson: String): String
    fun applyFindInThreadResponseJson(generation: Long, rawHostJson: String): String
    fun applyFindInThreadErrorJson(generation: Long, message: String, cancelled: Boolean): String
    fun cancelFindInThread(): Long
    fun extractSnippetJson(text: String, query: String, radiusUtf16: Int): String
    fun findUtf16HighlightsJson(text: String, query: String): String
    fun parseIso8601TimestampMs(iso: String): Long?
    override fun close() = Unit
}

/** Zero-reflection R8-safe adapter for Rust Wave-2 `wire_rich_ffi.rs` helpers & `ConversationFindHandle`. */
object RustWave2WireAndFindAdapter {
    private const val SCHEMA = 1
    private val KEYS = "device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof|noiseKey|api_key|apiKey|password|secret"
    private val JWT_RX = Regex("""eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*""")
    private val BEARER_RX = Regex("""(?i)Bearer\s+[A-Za-z0-9._~+/-]+=*""")
    private val JSON_SECRET_RX = Regex("""(?i)"($KEYS)"\s*:\s*"[^"]*"""")
    private val KV_SECRET_RX = Regex("""(?i)(?:$KEYS)=[^\s&"']+""")

    @Volatile private var findFactoryOverride: (() -> RustWave2ConversationFindHandle)? = null
    internal fun resetForTests() { findFactoryOverride = null }

    fun createConversationFindHandle(): RustWave2ConversationFindHandle =
        findFactoryOverride?.invoke()
            ?: Wave2DirectCorePlatformUniFfi.createConversationFindHandle()
            ?: InProcessConversationFindHandle()

    fun redactDiagnosticsText(text: String): String =
        Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsText(text)
            ?: text
                .replace(JWT_RX, "[redacted-jwt]").replace(BEARER_RX, "Bearer [redacted]")
                .replace(JSON_SECRET_RX, "\"$1\":\"[redacted]\"").replace(KV_SECRET_RX, "[redacted]")

    fun redactDiagnosticsJson(jsonStr: String): String =
        Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsJson(jsonStr)
            ?: jsonStr
                .replace(JSON_SECRET_RX, "\"$1\":\"[redacted]\"")
                .replace(JWT_RX, "[redacted-jwt]").replace(BEARER_RX, "Bearer [redacted]")

    fun parseHostScopedIdJson(raw: String): String {
        Wave2DirectCorePlatformUniFfi.wireParseHostScopedIdJson(raw)?.let { return it }
        val t = raw.trim().ifEmpty { return err("invalid_input", "raw id must not be empty") }
        if (t.any { it.code <= 0x1F || it.code in 0x7F..0x9F || it == '\u2028' || it == '\u2029' }) {
            return err("invalid_input", "raw id must not contain control characters")
        }
        val p = parseHostScopedId(t)
        return ok("""{"isScoped":${p.isScoped},"environmentId":${p.environmentId?.let(CompactJson::quote) ?: "null"},"threadId":${CompactJson.quote(p.threadId)},"canonicalId":${CompactJson.quote(p.canonicalId)}}""")
    }

    /** Exact parity with `goat2-client-wire::id::parse_host_scoped_thread_id_strict` (`::$<len>:<env><tid>` and `<env>::<tid>`). */
    fun parseHostScopedId(raw: String): ParsedHostScopedId {
        val t = raw.trim()
        if (t.startsWith("::$")) {
            val colon = t.indexOf(':', 3)
            val envLen = if (colon > 3) t.substring(3, colon).toIntOrNull() else null
            if (envLen != null && envLen > 0 && colon + 1 + envLen < t.length) {
                val env = t.substring(colon + 1, colon + 1 + envLen)
                val tid = t.substring(colon + 1 + envLen)
                if (env.isNotBlank() && tid.isNotBlank()) return ParsedHostScopedId(true, env, tid, formatCanonical(env, tid))
            }
        }
        val sep = t.indexOf("::")
        if (sep > 0 && sep + 2 < t.length) {
            val env = t.substring(0, sep).trim()
            val tid = t.substring(sep + 2).trim()
            if (env.isNotEmpty() && tid.isNotEmpty()) return ParsedHostScopedId(true, env, tid, formatCanonical(env, tid))
        }
        return ParsedHostScopedId(false, null, t, t)
    }

    private fun formatCanonical(env: String, tid: String): String =
        if ("::" in env || env.endsWith(':')) "::\$${env.length}:$env$tid" else "$env::$tid"

    fun unwrapThreadId(rawThreadId: String, environmentId: String): String {
        val p = parseHostScopedId(rawThreadId)
        return if (p.isScoped && p.environmentId == environmentId) p.threadId else rawThreadId
    }

    fun classifyRpcErrorJson(inputJson: String): String {
        Wave2DirectCorePlatformUniFfi.wireClassifyRpcErrorJson(inputJson)?.let { return it }
        val obj = CompactJson.parseObject(inputJson) ?: return err("invalid_json", "expected JSON object")
        val v = (obj["schemaVersion"] as? Number)?.toInt() ?: SCHEMA
        if (v != SCHEMA) return err("unsupported_schema_version", "unsupported schemaVersion $v")
        val msg = (obj["rawMessage"] as? String).orEmpty().lowercase(Locale.US)
        val code = (obj["code"] as? String).orEmpty().lowercase(Locale.US)
        val http = (obj["httpStatus"] as? Number)?.toInt()
        if (http != null && http !in 0..65535) return err("invalid_input", "httpStatus out of range")
        val kind = when {
            code == "not_authorized" || code == "forbidden" || http == 401 || http == 403 || msg.contains("forbidden") -> "auth"
            code == "timeout" || http == 504 || http == 408 || msg.contains("timed out") || msg.contains("timeout") -> "timeout"
            code == "not_available" || http == 503 || http == 502 || msg.contains("offline") || msg.contains("unavailable") -> "unavailable"
            code == "rate_limited" || http == 429 -> "rate_limited"
            else -> "unknown"
        }
        val retryable = kind == "timeout" || kind == "unavailable" || kind == "rate_limited"
        return ok("""{"kind":"$kind","retryable":$retryable,"sanitizedMessage":${CompactJson.quote(redactDiagnosticsText((obj["rawMessage"] as? String).orEmpty()))}}""")
    }

    fun formatRelativeTimeJson(iso: String, nowMs: Long): String {
        Wave2DirectCorePlatformUniFfi.wireFormatRelativeTimeJson(iso, nowMs)?.let { return it }
        val ts = parseIsoMs(iso) ?: return err("invalid_timestamp", "invalid RFC3339 timestamp")
        val d = (nowMs - ts).coerceAtLeast(0L)
        val (bucket, label, next) = when {
            d < 60_000L -> Triple("just_now", "now", 60_000L - d)
            d < 3_600_000L -> Triple("minutes", "${d / 60_000L}m", 60_000L - (d % 60_000L))
            d < 86_400_000L -> Triple("hours", "${d / 3_600_000L}h", 3_600_000L - (d % 3_600_000L))
            else -> Triple("days", "${d / 86_400_000L}d", 86_400_000L - (d % 86_400_000L))
        }
        return ok("""{"timestampMs":$ts,"bucket":"$bucket","compactLabel":"$label","msUntilChange":$next}""")
    }

    fun sortPriorityThreadsJson(inputJson: String): String {
        Wave2DirectCorePlatformUniFfi.wireSortPriorityThreadsJson(inputJson)?.let { return it }
        val obj = CompactJson.parseObject(inputJson) ?: return err("invalid_json", "expected JSON object")
        val v = (obj["schemaVersion"] as? Number)?.toInt() ?: SCHEMA
        if (v != SCHEMA) return err("unsupported_schema_version", "unsupported schemaVersion $v")
        val list = (obj["candidates"] as? List<*>).orEmpty().mapNotNull { it as? Map<*, *> }
        for (c in list) {
            if ((c["environmentId"] as? String).isNullOrBlank() || (c["threadId"] as? String).isNullOrBlank()) {
                return err("invalid_input", "candidate requires non-empty environmentId and threadId")
            }
        }
        fun rank(c: Map<*, *>): Int = when {
            (c["hasPendingApprovals"] as? Boolean) == true || (c["hasPendingApproval"] as? Boolean) == true ||
                ((c["pendingAskCount"] as? Number)?.toInt() ?: 0) > 0 -> 0
            (c["runtimeStatus"] as? String)?.lowercase(Locale.US) in setOf("running", "working", "streaming") -> 1
            (c["runtimeStatus"] as? String)?.lowercase(Locale.US) in setOf("failed", "error") -> 2
            else -> 3
        }
        val sorted = list.sortedWith(compareBy<Map<*, *>>(::rank).thenByDescending { (it["updatedAtMs"] as? Number)?.toLong() ?: 0L })
        val ids = sorted.joinToString(",") { c ->
            CompactJson.quote(formatCanonical(c["environmentId"] as String, c["threadId"] as String))
        }
        return ok("""{"orderedThreadKeys":[$ids],"count":${sorted.size}}""")
    }

    internal fun parseIsoMs(iso: String): Long? =
        runCatching { Instant.parse(iso.trim()).toEpochMilli() }.getOrNull()
            ?: runCatching { OffsetDateTime.parse(iso.trim()).toInstant().toEpochMilli() }.getOrNull()

    private fun ok(data: String) = """{"schemaVersion":$SCHEMA,"ok":true,"data":$data}"""
    private fun err(code: String, msg: String) = """{"schemaVersion":$SCHEMA,"ok":false,"error":{"code":${CompactJson.quote(code)},"message":${CompactJson.quote(msg)}}}"""
}

private class InProcessConversationFindHandle : RustWave2ConversationFindHandle {
    private val lock = Any()
    private var historyGen = 0L; private var findGen = 0L; private var lastQuery = ""

    override fun schemaVersion() = 1
    override fun beginHistorySearchJson(requestEnvelopeJson: String, immediate: Boolean) = synchronized(lock) {
        lastQuery = (((CompactJson.parseObject(requestEnvelopeJson)?.get("payload") as? Map<*, *>)?.get("query")) as? String).orEmpty().trim()
        """{"schemaVersion":1,"payload":{"generation":${++historyGen},"query":${CompactJson.quote(lastQuery)},"immediate":$immediate}}"""
    }
    override fun applyHistorySearchResponseJson(generation: Long, rawHostJson: String, filterEnvelopeJson: String?) = synchronized(lock) {
        val outcome = if (generation != historyGen) "stale_ignored" else "applied"
        """{"schemaVersion":1,"payload":{"outcome":"$outcome","generation":$generation,"activeGeneration":$historyGen}}"""
    }
    override fun applyHistorySearchErrorJson(generation: Long, message: String, cancelled: Boolean) = synchronized(lock) {
        val outcome = if (generation != historyGen) "stale_ignored" else "applied"
        """{"schemaVersion":1,"payload":{"outcome":"$outcome","generation":$generation,"cancelled":$cancelled,"error":${CompactJson.quote(message)}}}"""
    }
    override fun cancelHistorySearch() = synchronized(lock) { ++historyGen }
    override fun historyStateJson() = synchronized(lock) { """{"schemaVersion":1,"payload":{"generation":$historyGen,"query":${CompactJson.quote(lastQuery)}}}""" }
    override fun beginFindInThreadJson(requestEnvelopeJson: String) = synchronized(lock) { """{"schemaVersion":1,"payload":{"generation":${++findGen}}}""" }
    override fun applyFindInThreadResponseJson(generation: Long, rawHostJson: String) = synchronized(lock) {
        val outcome = if (generation != findGen) "stale_ignored" else "applied"
        """{"schemaVersion":1,"payload":{"outcome":"$outcome","generation":$generation}}"""
    }
    override fun applyFindInThreadErrorJson(generation: Long, message: String, cancelled: Boolean) = synchronized(lock) {
        val outcome = if (generation != findGen) "stale_ignored" else "applied"
        """{"schemaVersion":1,"payload":{"outcome":"$outcome","generation":$generation,"cancelled":$cancelled,"error":${CompactJson.quote(message)}}}"""
    }
    override fun cancelFindInThread() = synchronized(lock) { ++findGen }
    override fun extractSnippetJson(text: String, query: String, radiusUtf16: Int): String {
        val r = radiusUtf16.coerceAtLeast(4); val needle = query.trim()
        val idx = if (needle.isEmpty()) -1 else text.indexOf(needle, ignoreCase = true)
        val snippet = if (idx < 0) text.take(r * 2) else {
            val start = (idx - r).coerceAtLeast(0)
            val end = (idx + needle.length + r).coerceAtMost(text.length)
            text.substring(start, end)
        }
        return """{"schemaVersion":1,"payload":{"snippet":${CompactJson.quote(snippet)},"matchIndex":$idx}}"""
    }
    override fun findUtf16HighlightsJson(text: String, query: String): String {
        val needle = query.trim(); val ranges = mutableListOf<String>()
        if (needle.isNotEmpty()) {
            var pos = 0
            while (pos < text.length) {
                val hit = text.indexOf(needle, pos, ignoreCase = true); if (hit < 0) break
                ranges += """{"start":$hit,"end":${hit + needle.length}}"""; pos = hit + needle.length
            }
        }
        return """{"schemaVersion":1,"payload":{"ranges":[${ranges.joinToString(",")}]}}"""
    }
    override fun parseIso8601TimestampMs(iso: String) = RustWave2WireAndFindAdapter.parseIsoMs(iso)
}

/** Single shared pure-Kotlin JSON codec used by ArtifactCacheCodec and SubscriptionUsageWidgetModel. */
internal object CompactJson {
    fun quote(value: String): String = buildString(value.length + 2) { appendQuoted(value) }
    fun StringBuilder.appendQuoted(value: String): StringBuilder {
        append('"')
        for (ch in value) when (ch) {
            '"' -> append("\\\""); '\\' -> append("\\\\"); '\b' -> append("\\b"); '\u000C' -> append("\\f")
            '\n' -> append("\\n"); '\r' -> append("\\r"); '\t' -> append("\\t")
            else -> if (ch.code < 0x20) append("\\u").append(ch.code.toString(16).padStart(4, '0')) else append(ch)
        }
        return append('"')
    }
    @Suppress("UNCHECKED_CAST") fun parseObject(raw: String): Map<String, Any?>? = parseValue(raw) as? Map<String, Any?>
    fun parseValue(raw: String): Any? = runCatching { Cursor(raw).run { val v = readVal(); ws(); if (eof()) v else null } }.getOrNull()

    private class Cursor(private val s: String) {
        private var i = 0
        fun eof() = i >= s.length
        fun ws() { while (i < s.length && s[i].isWhitespace()) i++ }
        fun readVal(): Any? {
            ws(); check(i < s.length)
            return when (s[i]) {
                '{' -> readObj(); '[' -> readArr(); '"' -> readStr()
                't' -> lit("true", true); 'f' -> lit("false", false); 'n' -> lit("null", null); else -> readNum()
            }
        }
        private fun readObj(): Map<String, Any?> {
            i++; ws(); val m = LinkedHashMap<String, Any?>(); if (i < s.length && s[i] == '}') { i++; return m }
            while (true) { ws(); val k = readStr(); ws(); check(i < s.length && s[i++] == ':'); m[k] = readVal(); ws(); check(i < s.length); when (s[i++]) { ',' -> continue; '}' -> return m; else -> error("obj") } }
        }
        private fun readArr(): List<Any?> {
            i++; ws(); val out = ArrayList<Any?>(); if (i < s.length && s[i] == ']') { i++; return out }
            while (true) { out.add(readVal()); ws(); check(i < s.length); when (s[i++]) { ',' -> continue; ']' -> return out; else -> error("arr") } }
        }
        private fun readStr(): String {
            check(i < s.length && s[i++] == '"'); val sb = StringBuilder()
            while (i < s.length) when (val ch = s[i++]) {
                '"' -> return sb.toString()
                '\\' -> {
                    check(i < s.length)
                    when (val e = s[i++]) {
                        '"', '\\', '/' -> sb.append(e); 'b' -> sb.append('\b'); 'f' -> sb.append('\u000C'); 'n' -> sb.append('\n'); 'r' -> sb.append('\r'); 't' -> sb.append('\t')
                        'u' -> { check(i + 4 <= s.length); sb.append(s.substring(i, i + 4).toInt(16).toChar()); i += 4 }
                        else -> error("esc")
                    }
                }
                else -> sb.append(ch)
            }
            error("str")
        }
        private fun lit(tok: String, v: Any?): Any? { check(s.startsWith(tok, i)); i += tok.length; return v }
        private fun readNum(): Number {
            val start = i; if (i < s.length && s[i] == '-') i++; while (i < s.length && s[i].isDigit()) i++
            var f = false; if (i < s.length && s[i] == '.') { f = true; i++; while (i < s.length && s[i].isDigit()) i++ }
            if (i < s.length && (s[i] == 'e' || s[i] == 'E')) { f = true; i++; if (i < s.length && (s[i] == '+' || s[i] == '-')) i++; while (i < s.length && s[i].isDigit()) i++ }
            val tok = s.substring(start, i); return if (f) tok.toDouble() else tok.toLong()
        }
    }
}
