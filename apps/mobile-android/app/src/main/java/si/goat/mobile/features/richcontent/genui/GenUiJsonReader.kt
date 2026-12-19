package si.goat.mobile.features.richcontent.genui

import java.util.Locale
import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo

/**
 * Strict, pure-Kotlin RFC 8259 JSON reader for the GenUI v1 trust boundary.
 *
 * Deliberate security invariants (never repairs or silently drops):
 * - UTF-8 payload byte cap ([MAX_CARD_BYTES] = 65,536) checked before parsing.
 * - Rejects raw NUL bytes (`\u0000`) and decoded NUL characters (`invalid_control_char`).
 * - Rejects duplicate object keys anywhere in the document (`duplicate_key`).
 *   (Deliberate choice: RN `JSON.parse` silently keeps the last key; Rust `serde` rejects
 *   duplicate struct fields. At the trust boundary we reject all duplicate object keys.)
 * - Rejects forbidden prototype-pollution keys (`__proto__`, `constructor`, `prototype`,
 *   `tostring`, `valueof`, `hasownproperty`, case-insensitive via `Locale.ROOT`) on every
 *   JSON object at root or nested depth (`forbidden_key`).
 * - Rejects container nesting deeper than [maxDepth] (default [MAX_JSON_DEPTH] = 64)
 *   (`max_depth_exceeded`).
 * - Rejects trailing non-whitespace content, malformed numbers, unescaped control chars,
 *   bad escapes, and lone UTF-16 surrogates (`invalid_json`), and non-finite numbers (`invalid_number`).
 */
internal sealed interface GenUiJsonValue {
    data object Null : GenUiJsonValue
    data class Bool(val value: Boolean) : GenUiJsonValue

    /**
     * Parsed JSON number. [exactInt] is populated only when the raw JSON token had pure
     * integer syntax (no `.` and no `e`/`E`) and fit in a signed 64-bit `Long`, allowing
     * strict Rust-serde parity on integer schema fields (`version`, `columns`, `level`, `line`).
     */
    data class Num(val value: Double, val exactInt: Long?) : GenUiJsonValue
    data class Str(val value: String) : GenUiJsonValue
    data class Arr(val items: List<GenUiJsonValue>) : GenUiJsonValue
    data class Obj(val entries: Map<String, GenUiJsonValue>) : GenUiJsonValue
}

internal fun parseStrictGenUiJson(
    raw: String,
    maxBytes: Int = MAX_CARD_BYTES,
    maxDepth: Int = MAX_JSON_DEPTH,
): GenUiJsonValue {
    if (utf8ByteCountUpTo(raw, maxBytes) > maxBytes) {
        throw GenUiValidationException("payload_too_large", "card exceeds $maxBytes UTF-8 bytes")
    }
    if (raw.indexOf('\u0000') >= 0) {
        throw GenUiValidationException("invalid_control_char", "JSON payload contains NUL byte")
    }
    val reader = StrictJsonCursor(raw, maxDepth)
    reader.skipWhitespace()
    if (reader.isEof()) {
        throw GenUiValidationException("empty", "empty card payload", syntaxIncompleteEligible = true)
    }
    val value = reader.readValue(depth = 0)
    reader.skipWhitespace()
    if (!reader.isEof()) {
        throw GenUiValidationException(
            "invalid_json",
            "trailing content at offset ${reader.pos}",
            syntaxIncompleteEligible = true,
        )
    }
    return value
}

private class StrictJsonCursor(
    private val input: String,
    private val maxDepth: Int,
) {
    var pos: Int = 0
    private val len: Int = input.length

    fun isEof(): Boolean = pos >= len

    fun skipWhitespace() {
        while (pos < len) {
            when (input[pos]) {
                ' ', '\t', '\r', '\n' -> pos += 1
                else -> return
            }
        }
    }

    fun readValue(depth: Int): GenUiJsonValue {
        skipWhitespace()
        if (pos >= len) {
            syntaxError("unexpected end of JSON input")
        }
        return when (input[pos]) {
            '{' -> readObject(depth + 1)
            '[' -> readArray(depth + 1)
            '"' -> GenUiJsonValue.Str(readString())
            't' -> readLiteral("true", GenUiJsonValue.Bool(true))
            'f' -> readLiteral("false", GenUiJsonValue.Bool(false))
            'n' -> readLiteral("null", GenUiJsonValue.Null)
            '-', in '0'..'9' -> readNumber()
            else -> syntaxError("unexpected token '${input[pos]}' at offset $pos")
        }
    }

    private fun readObject(nextDepth: Int): GenUiJsonValue.Obj {
        if (nextDepth > maxDepth) {
            throw GenUiValidationException("max_depth_exceeded", "JSON nesting depth exceeds $maxDepth")
        }
        pos += 1 // consume '{'
        skipWhitespace()
        val map = LinkedHashMap<String, GenUiJsonValue>()
        if (pos < len && input[pos] == '}') {
            pos += 1
            return GenUiJsonValue.Obj(map)
        }
        while (true) {
            skipWhitespace()
            if (pos >= len || input[pos] != '"') {
                syntaxError("expected object key string at offset $pos")
            }
            val key = readString()
            if (FORBIDDEN_KEYS.contains(key.lowercase(Locale.ROOT))) {
                throw GenUiValidationException("forbidden_key", "object uses a forbidden key: $key")
            }
            if (map.containsKey(key)) {
                throw GenUiValidationException("duplicate_key", "duplicate JSON object key: $key")
            }
            skipWhitespace()
            if (pos >= len || input[pos] != ':') {
                syntaxError("expected ':' after object key at offset $pos")
            }
            pos += 1 // consume ':'
            val value = readValue(nextDepth)
            map[key] = value
            skipWhitespace()
            if (pos >= len) {
                syntaxError("unterminated JSON object")
            }
            when (input[pos]) {
                ',' -> pos += 1
                '}' -> {
                    pos += 1
                    return GenUiJsonValue.Obj(map)
                }
                else -> syntaxError("expected ',' or '}' at offset $pos")
            }
        }
    }

    private fun readArray(nextDepth: Int): GenUiJsonValue.Arr {
        if (nextDepth > maxDepth) {
            throw GenUiValidationException("max_depth_exceeded", "JSON nesting depth exceeds $maxDepth")
        }
        pos += 1 // consume '['
        skipWhitespace()
        val list = ArrayList<GenUiJsonValue>()
        if (pos < len && input[pos] == ']') {
            pos += 1
            return GenUiJsonValue.Arr(list)
        }
        while (true) {
            list.add(readValue(nextDepth))
            skipWhitespace()
            if (pos >= len) {
                syntaxError("unterminated JSON array")
            }
            when (input[pos]) {
                ',' -> pos += 1
                ']' -> {
                    pos += 1
                    return GenUiJsonValue.Arr(list)
                }
                else -> syntaxError("expected ',' or ']' at offset $pos")
            }
        }
    }

    private fun readString(): String {
        pos += 1 // consume '"'
        val sb = StringBuilder()
        while (pos < len) {
            val ch = input[pos]
            if (ch == '"') {
                pos += 1
                return sb.toString()
            }
            if (ch == '\\') {
                pos += 1
                if (pos >= len) syntaxError("unterminated escape sequence")
                when (val esc = input[pos]) {
                    '"' -> { sb.append('"'); pos += 1 }
                    '\\' -> { sb.append('\\'); pos += 1 }
                    '/' -> { sb.append('/'); pos += 1 }
                    'b' -> { sb.append('\b'); pos += 1 }
                    'f' -> { sb.append('\u000C'); pos += 1 }
                    'n' -> { sb.append('\n'); pos += 1 }
                    'r' -> { sb.append('\r'); pos += 1 }
                    't' -> { sb.append('\t'); pos += 1 }
                    'u' -> {
                        pos += 1
                        val codeUnit = readHex4()
                        if (codeUnit == 0) {
                            throw GenUiValidationException("invalid_control_char", "JSON string contains NUL escape")
                        }
                        if (codeUnit in 0xD800..0xDBFF) {
                            if (pos + 6 > len || input[pos] != '\\' || input[pos + 1] != 'u') {
                                syntaxError("unpaired high surrogate in JSON string")
                            }
                            pos += 2
                            val low = readHex4()
                            if (low !in 0xDC00..0xDFFF) {
                                syntaxError("invalid low surrogate in JSON string")
                            }
                            sb.append(codeUnit.toChar())
                            sb.append(low.toChar())
                        } else if (codeUnit in 0xDC00..0xDFFF) {
                            syntaxError("unpaired low surrogate in JSON string")
                        } else {
                            sb.append(codeUnit.toChar())
                        }
                    }
                    else -> syntaxError("invalid escape '\\$esc' at offset $pos")
                }
            } else {
                val code = ch.code
                if (code == 0) {
                    throw GenUiValidationException("invalid_control_char", "JSON string contains NUL byte")
                }
                if (code < 0x20) {
                    syntaxError("unescaped control character U+${code.toString(16)} at offset $pos")
                }
                if (ch.isHighSurrogate()) {
                    if (pos + 1 >= len || !input[pos + 1].isLowSurrogate()) {
                        syntaxError("unpaired high surrogate at offset $pos")
                    }
                    sb.append(ch)
                    sb.append(input[pos + 1])
                    pos += 2
                } else if (ch.isLowSurrogate()) {
                    syntaxError("unpaired low surrogate at offset $pos")
                } else {
                    sb.append(ch)
                    pos += 1
                }
            }
        }
        syntaxError("unterminated JSON string")
    }

    private fun readHex4(): Int {
        if (pos + 4 > len) syntaxError("truncated \\uXXXX escape")
        var acc = 0
        for (i in 0 until 4) {
            val ch = input[pos + i]
            val digit = when (ch) {
                in '0'..'9' -> ch - '0'
                in 'a'..'f' -> ch - 'a' + 10
                in 'A'..'F' -> ch - 'A' + 10
                else -> syntaxError("invalid hex digit '$ch' in \\uXXXX escape")
            }
            acc = (acc shl 4) or digit
        }
        pos += 4
        return acc
    }

    private fun readLiteral(expected: String, result: GenUiJsonValue): GenUiJsonValue {
        if (pos + expected.length > len || !input.regionMatches(pos, expected, 0, expected.length)) {
            syntaxError("invalid literal at offset $pos")
        }
        pos += expected.length
        return result
    }

    private fun readNumber(): GenUiJsonValue.Num {
        val start = pos
        if (input[pos] == '-') {
            pos += 1
            if (pos >= len) syntaxError("incomplete negative number")
        }
        if (input[pos] == '0') {
            pos += 1
            if (pos < len && input[pos] in '0'..'9') {
                syntaxError("leading zeros are not allowed in JSON numbers")
            }
        } else if (input[pos] in '1'..'9') {
            while (pos < len && input[pos] in '0'..'9') pos += 1
        } else {
            syntaxError("expected digit in JSON number at offset $pos")
        }
        var isFloatSyntax = false
        if (pos < len && input[pos] == '.') {
            isFloatSyntax = true
            pos += 1
            if (pos >= len || input[pos] !in '0'..'9') {
                syntaxError("expected digit after decimal point at offset $pos")
            }
            while (pos < len && input[pos] in '0'..'9') pos += 1
        }
        if (pos < len && (input[pos] == 'e' || input[pos] == 'E')) {
            isFloatSyntax = true
            pos += 1
            if (pos < len && (input[pos] == '+' || input[pos] == '-')) pos += 1
            if (pos >= len || input[pos] !in '0'..'9') {
                syntaxError("expected digit in exponent at offset $pos")
            }
            while (pos < len && input[pos] in '0'..'9') pos += 1
        }
        val token = input.substring(start, pos)
        val parsed = token.toDoubleOrNull()
            ?: throw GenUiValidationException("invalid_number", "unparseable number: $token")
        if (!parsed.isFinite()) {
            throw GenUiValidationException("invalid_number", "number out of finite range: $token")
        }
        val exactInt = if (!isFloatSyntax) token.toLongOrNull() else null
        return GenUiJsonValue.Num(value = parsed, exactInt = exactInt)
    }

    private fun syntaxError(message: String): Nothing {
        throw GenUiValidationException("invalid_json", message, syntaxIncompleteEligible = true)
    }
}
