package si.goat.mobile.features.richcontent.livehtml

import si.goat.mobile.features.richcontent.genui.GenUiJsonValue
import si.goat.mobile.features.richcontent.genui.parseStrictGenUiJson

/**
 * Inline-script-safe JSON serializer + strict RFC 8259 JSON object reader delegating to the
 * shared iterative [parseStrictGenUiJson] parser so bridge message parsing, patch script escaping,
 * and Wave-2 FFI JSON envelopes run identically in JVM tests and on Android with zero reflection.
 */
internal fun serializeScriptValue(value: Any?): String {
    val sb = StringBuilder()
    appendJsonValue(sb, value)
    return sb.toString()
}

private fun appendJsonValue(sb: StringBuilder, value: Any?) {
    when (value) {
        null -> sb.append("null")
        is Boolean -> sb.append(if (value) "true" else "false")
        is Int -> sb.append(value)
        is Long -> sb.append(value)
        is Float -> {
            if (value.isFinite()) sb.append(formatNumber(value.toDouble())) else sb.append("null")
        }
        is Double -> {
            if (value.isFinite()) sb.append(formatNumber(value)) else sb.append("null")
        }
        is String -> appendEscapedScriptJsonString(sb, value)
        is Map<*, *> -> {
            sb.append('{')
            var first = true
            for ((k, v) in value) {
                if (k !is String) continue
                if (!first) sb.append(',')
                first = false
                appendEscapedScriptJsonString(sb, k)
                sb.append(':')
                appendJsonValue(sb, v)
            }
            sb.append('}')
        }
        is Iterable<*> -> {
            sb.append('[')
            var first = true
            for (item in value) {
                if (!first) sb.append(',')
                first = false
                appendJsonValue(sb, item)
            }
            sb.append(']')
        }
        else -> appendEscapedScriptJsonString(sb, value.toString())
    }
}

private fun formatNumber(value: Double): String {
    val asLong = value.toLong()
    return if (value == asLong.toDouble() && !value.toString().contains('E')) {
        asLong.toString()
    } else {
        value.toString()
    }
}

private fun appendEscapedScriptJsonString(sb: StringBuilder, value: String) {
    sb.append('"')
    for (ch in value) {
        when (ch) {
            '"' -> sb.append("\\\"")
            '\\' -> sb.append("\\\\")
            '\b' -> sb.append("\\b")
            '\u000C' -> sb.append("\\f")
            '\n' -> sb.append("\\n")
            '\r' -> sb.append("\\r")
            '\t' -> sb.append("\\t")
            '<' -> sb.append("\\u003c")
            '\u2028' -> sb.append("\\u2028")
            '\u2029' -> sb.append("\\u2029")
            else -> {
                val code = ch.code
                if (code < 0x20) {
                    sb.append("\\u")
                    sb.append(code.toString(16).padStart(4, '0'))
                } else {
                    sb.append(ch)
                }
            }
        }
    }
    sb.append('"')
}

internal fun parseStrictJsonObject(raw: String): Map<String, Any?>? {
    val root = runCatching {
        parseStrictGenUiJson(raw, maxBytes = Int.MAX_VALUE, maxDepth = 32)
    }.getOrNull() as? GenUiJsonValue.Obj ?: return null
    @Suppress("UNCHECKED_CAST")
    return toPlainJsonValue(root) as? Map<String, Any?>
}

private val NON_FINITE_SENTINEL = Any()

private fun toPlainJsonValue(value: GenUiJsonValue): Any? = when (value) {
    GenUiJsonValue.Null -> null
    is GenUiJsonValue.Bool -> value.value
    is GenUiJsonValue.Num -> value.value ?: NON_FINITE_SENTINEL
    is GenUiJsonValue.Str -> value.value
    is GenUiJsonValue.Arr -> ArrayList<Any?>(value.items.size).apply {
        for (item in value.items) {
            val converted = toPlainJsonValue(item)
            if (converted === NON_FINITE_SENTINEL) return NON_FINITE_SENTINEL
            add(converted)
        }
    }
    is GenUiJsonValue.Obj -> LinkedHashMap<String, Any?>(value.entries.size).apply {
        for ((k, v) in value.entries) {
            val converted = toPlainJsonValue(v)
            if (converted === NON_FINITE_SENTINEL) return NON_FINITE_SENTINEL
            put(k, converted)
        }
    }
}
