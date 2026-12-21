package si.goat.mobile.core.ffi

import java.security.MessageDigest

/**
 * Deterministic `scopeId` compactor keeping every subscription identifier sent across Rust FFI
 * (`HostRpcClientHandle.subscribe` / `removeScope`) strictly within [MAX_COMPACT_SCOPE_ID_BYTES]
 * (128 UTF-8 bytes, well below Rust `MAX_RPC_IDENTIFIER_BYTES = 256`) while preserving short
 * human-readable prefixes (`thread:`, `bot-thread:`, `ws:cards:`) and stripping control chars.
 */
internal object RpcScopeIdCompactor {
    const val MAX_COMPACT_SCOPE_ID_BYTES: Int = 128
    private const val SHA256_HEX_BYTES: Int = 64
    private const val MAX_PREFIX_BYTES: Int = MAX_COMPACT_SCOPE_ID_BYTES - 1 - SHA256_HEX_BYTES // 63

    fun compact(rawScopeId: String): String {
        val cleaned = sanitize(rawScopeId)
        val effective = cleaned.ifEmpty { "scope" }
        val utf8 = effective.toByteArray(Charsets.UTF_8)
        if (utf8.size <= MAX_COMPACT_SCOPE_ID_BYTES) return effective
        val digestHex = sha256Hex(rawScopeId)
        val prefix = utf8SafePrefix(effective, MAX_PREFIX_BYTES).trimEnd(':', ' ')
        return if (prefix.isEmpty()) digestHex else "$prefix:$digestHex"
    }

    private fun sanitize(raw: String): String = buildString(raw.length) {
        for (ch in raw) {
            if (!ch.isISOControl() && ch != '\u2028' && ch != '\u2029') append(ch)
        }
    }.trim()

    private fun utf8SafePrefix(value: String, maxBytes: Int): String {
        if (maxBytes <= 0) return ""
        val sb = StringBuilder(minOf(value.length, maxBytes))
        var bytes = 0
        var i = 0
        while (i < value.length) {
            val cp = value.codePointAt(i)
            val charCount = Character.charCount(cp)
            val cpBytes = when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (bytes + cpBytes > maxBytes) break
            sb.appendCodePoint(cp)
            bytes += cpBytes
            i += charCount
        }
        return sb.toString()
    }

    private fun sha256Hex(input: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(input.toByteArray(Charsets.UTF_8))
        val hex = "0123456789abcdef"
        return buildString(digest.size * 2) {
            for (b in digest) {
                val v = b.toInt() and 0xFF
                append(hex[v ushr 4])
                append(hex[v and 0x0F])
            }
        }
    }
}
