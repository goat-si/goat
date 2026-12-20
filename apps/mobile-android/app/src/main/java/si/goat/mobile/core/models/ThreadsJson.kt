package si.goat.mobile.core.models

internal fun encodeJsonString(value: String): String = buildString(value.length + 2) {
    append('"')
    for (ch in value) {
        when (ch) {
            '\\' -> append("\\\\")
            '"' -> append("\\\"")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            else -> if (ch.code < 0x20) append("\\u%04x".format(ch.code)) else append(ch)
        }
    }
    append('"')
}

/** Minimal pure-Kotlin JSON object parser so preference stores work in plain JVM tests and Android alike. */
internal fun parseJsonObject(raw: String): Map<String, Any?>? {
    var pos = 0
    fun skipWs() { while (pos < raw.length && raw[pos].isWhitespace()) pos++ }
    fun parseString(): String? {
        skipWs()
        if (pos >= raw.length || raw[pos] != '"') return null
        pos++
        val out = StringBuilder()
        while (pos < raw.length) {
            val ch = raw[pos++]
            if (ch == '"') return out.toString()
            if (ch == '\\') {
                if (pos >= raw.length) return null
                when (val esc = raw[pos++]) {
                    '"', '\\', '/' -> out.append(esc)
                    'n' -> out.append('\n')
                    'r' -> out.append('\r')
                    't' -> out.append('\t')
                    'b' -> out.append('\b')
                    'f' -> out.append('\u000C')
                    'u' -> {
                        if (pos + 4 > raw.length) return null
                        val hex = raw.substring(pos, pos + 4).toIntOrNull(16) ?: return null
                        out.append(hex.toChar())
                        pos += 4
                    }
                    else -> return null
                }
            } else {
                out.append(ch)
            }
        }
        return null
    }
    fun parseValue(): Pair<Boolean, Any?> {
        skipWs()
        if (pos >= raw.length) return false to null
        return when (raw[pos]) {
            '"' -> parseString()?.let { true to it } ?: (false to null)
            '[' -> {
                pos++
                val items = mutableListOf<Any?>()
                skipWs()
                if (pos < raw.length && raw[pos] == ']') { pos++; return true to items }
                while (pos < raw.length) {
                    val (ok, v) = parseValue()
                    if (!ok) return false to null
                    items.add(v)
                    skipWs()
                    if (pos < raw.length && raw[pos] == ',') { pos++; continue }
                    if (pos < raw.length && raw[pos] == ']') { pos++; return true to items }
                    return false to null
                }
                false to null
            }
            '{' -> {
                pos++
                val obj = linkedMapOf<String, Any?>()
                skipWs()
                if (pos < raw.length && raw[pos] == '}') { pos++; return true to obj }
                while (pos < raw.length) {
                    val key = parseString() ?: return false to null
                    skipWs()
                    if (pos >= raw.length || raw[pos] != ':') return false to null
                    pos++
                    val (ok, v) = parseValue()
                    if (!ok) return false to null
                    obj[key] = v
                    skipWs()
                    if (pos < raw.length && raw[pos] == ',') { pos++; continue }
                    if (pos < raw.length && raw[pos] == '}') { pos++; return true to obj }
                    return false to null
                }
                false to null
            }
            't' -> if (raw.startsWith("true", pos)) { pos += 4; true to true } else false to null
            'f' -> if (raw.startsWith("false", pos)) { pos += 5; true to false } else false to null
            'n' -> if (raw.startsWith("null", pos)) { pos += 4; true to null } else false to null
            else -> {
                val start = pos
                if (raw[pos] == '-') pos++
                while (pos < raw.length && (raw[pos].isDigit() || raw[pos] in ".eE+-")) pos++
                val token = raw.substring(start, pos)
                val num: Number = token.toLongOrNull() ?: token.toDoubleOrNull() ?: return false to null
                true to num
            }
        }
    }
    val (ok, value) = parseValue()
    skipWs()
    @Suppress("UNCHECKED_CAST")
    return if (ok && pos == raw.length && value is Map<*, *>) value as Map<String, Any?> else null
}
