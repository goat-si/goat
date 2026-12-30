package si.goat.mobile.features.richcontent.genui

import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo

/**
 * RFC 8259 reader for the JSON the app itself reads: answers of the Rust library and messages of visuals.
 * It skips only JSON whitespace, limits bytes and nesting, and does not recurse, so deep input cannot overflow the stack.
 * A repeated key keeps its last value.
 */
internal sealed interface GenUiJsonValue {
    data object Null : GenUiJsonValue
    data class Bool(val value: Boolean) : GenUiJsonValue

    /**
     * Lexically valid RFC 8259 JSON number.
     * - [value] is `null` when the token overflows finite IEEE-754 `Double` (e.g. `1e999`).
     * - [exactInt] is populated only when the raw token had pure integer syntax (no `.` and no
     *   `e`/`E`) and fit in a signed 64-bit `Long`, matching Rust `serde` integer deserialization
     *   for `u32`/`u8` fields (`version`, `columns`, `level`, `line`).
     */
    data class Num(
        val rawToken: String,
        val value: Double?,
        val exactInt: Long?,
    ) : GenUiJsonValue

    data class Str(
        val value: String,
        val hasLoneSurrogate: Boolean = false,
    ) : GenUiJsonValue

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
    val reader = StrictJsonCursor(raw, maxDepth)
    reader.skipWhitespace()
    if (reader.isEof()) {
        throw GenUiValidationException("empty", "empty card payload")
    }
    val value = reader.readValue()
    reader.skipWhitespace()
    if (!reader.isEof()) {
        throw GenUiValidationException(
            "invalid_json",
            "trailing content at offset ${reader.pos}",
        )
    }
    return value
}

private class StrictJsonCursor(
    private val input: String,
    private val maxDepth: Int,
) {
    private sealed interface Frame {
        class Arr(val items: ArrayList<GenUiJsonValue> = ArrayList()) : Frame
        class Obj(
            val map: LinkedHashMap<String, GenUiJsonValue> = LinkedHashMap(),
            var pendingKey: String? = null,
        ) : Frame
    }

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

    fun readValue(): GenUiJsonValue {
        val stack = ArrayList<Frame>()
        while (true) {
            skipWhitespace()
            if (pos >= len) {
                syntaxError("unexpected end of JSON input")
            }
            val value: GenUiJsonValue = when (input[pos]) {
                '{' -> {
                    if (stack.size >= maxDepth) {
                        throw GenUiValidationException("max_depth_exceeded", "JSON nesting depth exceeds $maxDepth")
                    }
                    pos += 1 // consume '{'
                    skipWhitespace()
                    if (pos < len && input[pos] == '}') {
                        pos += 1
                        GenUiJsonValue.Obj(emptyMap())
                    } else {
                        val frame = Frame.Obj()
                        readNextObjectKey(frame)
                        stack.add(frame)
                        continue
                    }
                }
                '[' -> {
                    if (stack.size >= maxDepth) {
                        throw GenUiValidationException("max_depth_exceeded", "JSON nesting depth exceeds $maxDepth")
                    }
                    pos += 1 // consume '['
                    skipWhitespace()
                    if (pos < len && input[pos] == ']') {
                        pos += 1
                        GenUiJsonValue.Arr(emptyList())
                    } else {
                        stack.add(Frame.Arr())
                        continue
                    }
                }
                '"' -> readString()
                't' -> readLiteral("true", GenUiJsonValue.Bool(true))
                'f' -> readLiteral("false", GenUiJsonValue.Bool(false))
                'n' -> readLiteral("null", GenUiJsonValue.Null)
                '-', in '0'..'9' -> readNumber()
                else -> syntaxError("unexpected token '${input[pos]}' at offset $pos")
            }

            var completed = value
            while (true) {
                if (stack.isEmpty()) {
                    return completed
                }
                when (val top = stack[stack.lastIndex]) {
                    is Frame.Arr -> {
                        top.items.add(completed)
                        skipWhitespace()
                        if (pos >= len) syntaxError("unterminated JSON array")
                        when (input[pos]) {
                            ',' -> {
                                pos += 1
                                break
                            }
                            ']' -> {
                                pos += 1
                                stack.removeAt(stack.lastIndex)
                                completed = GenUiJsonValue.Arr(top.items)
                            }
                            else -> syntaxError("expected ',' or ']' at offset $pos")
                        }
                    }
                    is Frame.Obj -> {
                        val key = top.pendingKey!!
                        top.pendingKey = null
                        top.map[key] = completed
                        skipWhitespace()
                        if (pos >= len) syntaxError("unterminated JSON object")
                        when (input[pos]) {
                            ',' -> {
                                pos += 1
                                readNextObjectKey(top)
                                break
                            }
                            '}' -> {
                                pos += 1
                                stack.removeAt(stack.lastIndex)
                                completed = GenUiJsonValue.Obj(top.map)
                            }
                            else -> syntaxError("expected ',' or '}' at offset $pos")
                        }
                    }
                }
            }
        }
    }

    private fun readNextObjectKey(frame: Frame.Obj) {
        skipWhitespace()
        if (pos >= len || input[pos] != '"') {
            syntaxError("expected object key string at offset $pos")
        }
        val key = readString().value
        skipWhitespace()
        if (pos >= len || input[pos] != ':') {
            syntaxError("expected ':' after object key at offset $pos")
        }
        pos += 1 // consume ':'
        frame.pendingKey = key
    }

    private fun readString(): GenUiJsonValue.Str {
        pos += 1 // consume '"'
        val sb = StringBuilder()
        var hasLoneSurrogate = false
        while (pos < len) {
            val ch = input[pos]
            if (ch == '"') {
                pos += 1
                return GenUiJsonValue.Str(sb.toString(), hasLoneSurrogate)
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
                        if (codeUnit in 0xD800..0xDBFF) {
                            if (pos + 2 <= len && input[pos] == '\\' && input[pos + 1] == 'u') {
                                val savedPos = pos
                                pos += 2
                                val low = readHex4()
                                if (low in 0xDC00..0xDFFF) {
                                    sb.append(codeUnit.toChar())
                                    sb.append(low.toChar())
                                } else {
                                    pos = savedPos
                                    hasLoneSurrogate = true
                                    sb.append(codeUnit.toChar())
                                }
                            } else {
                                hasLoneSurrogate = true
                                sb.append(codeUnit.toChar())
                            }
                        } else if (codeUnit in 0xDC00..0xDFFF) {
                            hasLoneSurrogate = true
                            sb.append(codeUnit.toChar())
                        } else {
                            sb.append(codeUnit.toChar())
                        }
                    }
                    else -> syntaxError("invalid escape '\\$esc' at offset $pos")
                }
            } else {
                val code = ch.code
                if (code < 0x20) {
                    syntaxError("unescaped control character U+${code.toString(16)} at offset $pos")
                }
                if (ch.isHighSurrogate()) {
                    if (pos + 1 < len && input[pos + 1].isLowSurrogate()) {
                        sb.append(ch)
                        sb.append(input[pos + 1])
                        pos += 2
                    } else {
                        hasLoneSurrogate = true
                        sb.append(ch)
                        pos += 1
                    }
                } else if (ch.isLowSurrogate()) {
                    hasLoneSurrogate = true
                    sb.append(ch)
                    pos += 1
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
        val parsed = token.toDoubleOrNull()?.takeIf { it.isFinite() }
        // serde_json reads "-0" as the float -0.0 (de.rs parse_integer), so integer fields reject it like 1.0.
        val exactInt = if (!isFloatSyntax && token != "-0") token.toLongOrNull() else null
        return GenUiJsonValue.Num(rawToken = token, value = parsed, exactInt = exactInt)
    }

    private fun syntaxError(message: String): Nothing {
        throw GenUiValidationException("invalid_json", message)
    }
}
