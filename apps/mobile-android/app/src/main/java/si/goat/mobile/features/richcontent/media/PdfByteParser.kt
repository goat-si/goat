package si.goat.mobile.features.richcontent.media

import java.io.ByteArrayOutputStream

/** Minimal PDF object AST used by the defensive link-annotation reader. */
internal sealed interface PdfObj {
    data object Null : PdfObj
    data class Bool(val value: Boolean) : PdfObj
    data class IntNum(val value: Long) : PdfObj
    data class RealNum(val value: Double) : PdfObj
    data class Name(val value: String) : PdfObj
    data class Str(val bytes: ByteArray) : PdfObj {
        fun decodeText(): String {
            if (bytes.size >= 2 && bytes[0] == 0xFE.toByte() && bytes[1] == 0xFF.toByte()) {
                return String(bytes, 2, bytes.size - 2, Charsets.UTF_16BE)
            }
            if (bytes.size >= 3 &&
                bytes[0] == 0xEF.toByte() &&
                bytes[1] == 0xBB.toByte() &&
                bytes[2] == 0xBF.toByte()
            ) {
                return String(bytes, 3, bytes.size - 3, Charsets.UTF_8)
            }
            return String(bytes, Charsets.UTF_8)
        }
    }

    data class Array(val items: List<PdfObj>) : PdfObj
    data class Dict(val entries: Map<String, PdfObj>) : PdfObj {
        operator fun get(key: String): PdfObj? = entries[key]
        fun name(key: String): String? = (entries[key] as? Name)?.value
    }

    data class Ref(val objNum: Int, val gen: Int) : PdfObj
}

internal fun PdfObj.asDoubleOrNull(): Double? = when (this) {
    is PdfObj.IntNum -> value.toDouble()
    is PdfObj.RealNum -> value.takeIf { it.isFinite() }
    else -> null
}

internal fun PdfObj.asLongOrNull(): Long? = when (this) {
    is PdfObj.IntNum -> value
    else -> null
}

/**
 * Linear, non-regex byte cursor for parsing PDF values defensively from untrusted input.
 *
 * Enforces [PDF_LINK_MAX_DEPTH], [PDF_LINK_MAX_TOKEN_BYTES], and [PDF_LINK_MAX_COLLECTION_ITEMS]
 * so malformed or hostile PDFs cannot trigger stack overflows, exponential backtracking, or OOM, and
 * charges every value it builds to [budget], which one document's cursors share.
 */
internal class PdfByteCursor(
    val data: ByteArray,
    var pos: Int = 0,
    val end: Int = data.size,
    val budget: PdfParseBudget = PdfParseBudget(),
) {
    fun skipWhitespaceAndComments() {
        while (pos < end) {
            val b = data[pos].toInt() and 0xFF
            if (isPdfWhitespace(b)) {
                pos++
            } else if (b == '%'.code) {
                pos++
                while (pos < end) {
                    val c = data[pos].toInt() and 0xFF
                    if (c == '\n'.code || c == '\r'.code) break
                    pos++
                }
            } else {
                break
            }
        }
    }

    fun readValue(depth: Int = 0): PdfObj? {
        val value = readValueUncharged(depth) ?: return null
        budget.charge(value)
        return value
    }

    private fun readValueUncharged(depth: Int): PdfObj? {
        if (depth > PDF_LINK_MAX_DEPTH) {
            budget.markTruncated()
            return null
        }
        skipWhitespaceAndComments()
        if (pos >= end) return null
        return when (data[pos].toInt() and 0xFF) {
            '/'.code -> readName()
            '('.code -> readLiteralString()
            '<'.code -> {
                if (pos + 1 < end && (data[pos + 1].toInt() and 0xFF) == '<'.code) {
                    readDict(depth + 1)
                } else {
                    readHexString()
                }
            }
            '['.code -> readArray(depth + 1)
            '>'.code, ']'.code -> null
            else -> readAtomOrRef()
        }
    }

    fun readIntOrNull(): Long? {
        skipWhitespaceAndComments()
        val saved = pos
        val token = readRegularToken() ?: return null
        val parsed = token.toLongOrNull()
        if (parsed == null) {
            pos = saved
        }
        return parsed
    }

    fun matchesKeyword(keyword: String): Boolean {
        if (pos + keyword.length > end) return false
        for (i in keyword.indices) {
            if ((data[pos + i].toInt() and 0xFF) != keyword[i].code) return false
        }
        val after = pos + keyword.length
        if (after >= end) return true
        val next = data[after].toInt() and 0xFF
        return isPdfWhitespace(next) || isPdfDelimiter(next)
    }

    fun tryReadIndirectObjectHeader(): Pair<Int, Int>? {
        val saved = pos
        val objNum = readNonNegativeIntToken() ?: run {
            pos = saved
            return null
        }
        skipWhitespaceAndComments()
        val gen = readNonNegativeIntToken() ?: run {
            pos = saved
            return null
        }
        skipWhitespaceAndComments()
        if (!matchesKeyword("obj")) {
            pos = saved
            return null
        }
        pos += 3
        return objNum to gen
    }

    fun skipToken() {
        if (pos >= end) return
        val b = data[pos].toInt() and 0xFF
        if (isPdfDelimiter(b)) {
            pos++
            return
        }
        while (pos < end) {
            val c = data[pos].toInt() and 0xFF
            if (isPdfWhitespace(c) || isPdfDelimiter(c)) break
            pos++
        }
    }

    private fun readNonNegativeIntToken(): Int? {
        if (pos >= end) return null
        var value = 0L
        var digits = 0
        val start = pos
        while (pos < end && digits < 10) {
            val c = data[pos].toInt() and 0xFF
            if (c !in '0'.code..'9'.code) break
            value = value * 10 + (c - '0'.code)
            digits++
            pos++
        }
        if (digits == 0 || value > Int.MAX_VALUE) {
            pos = start
            return null
        }
        if (pos < end) {
            val next = data[pos].toInt() and 0xFF
            if (!isPdfWhitespace(next) && !isPdfDelimiter(next)) {
                pos = start
                return null
            }
        }
        return value.toInt()
    }

    private fun readName(): PdfObj.Name {
        pos++ // skip '/'
        val sb = StringBuilder()
        var count = 0
        while (pos < end) {
            val b = data[pos].toInt() and 0xFF
            if (isPdfWhitespace(b) || isPdfDelimiter(b)) break
            pos++
            if (b == '#'.code && pos + 1 < end) {
                val hi = hexNibble(data[pos].toInt() and 0xFF)
                val lo = hexNibble(data[pos + 1].toInt() and 0xFF)
                if (hi >= 0 && lo >= 0) {
                    pos += 2
                    if (count < PDF_LINK_MAX_TOKEN_BYTES) {
                        sb.append(((hi shl 4) or lo).toChar())
                        count++
                    }
                    continue
                }
            }
            if (count < PDF_LINK_MAX_TOKEN_BYTES) {
                sb.append(b.toChar())
                count++
            }
        }
        return PdfObj.Name(sb.toString())
    }

    private fun readLiteralString(): PdfObj.Str {
        pos++ // skip '('
        val out = ByteArrayOutputStream()
        var parenDepth = 1
        while (pos < end && parenDepth > 0) {
            val b = data[pos++].toInt() and 0xFF
            when (b) {
                '('.code -> {
                    parenDepth++
                    if (out.size() < PDF_LINK_MAX_TOKEN_BYTES) out.write(b)
                }
                ')'.code -> {
                    parenDepth--
                    if (parenDepth > 0 && out.size() < PDF_LINK_MAX_TOKEN_BYTES) out.write(b)
                }
                '\\'.code -> {
                    if (pos >= end) break
                    val esc = data[pos++].toInt() and 0xFF
                    when (esc) {
                        'n'.code -> appendBounded(out, '\n'.code)
                        'r'.code -> appendBounded(out, '\r'.code)
                        't'.code -> appendBounded(out, '\t'.code)
                        'b'.code -> appendBounded(out, '\b'.code)
                        'f'.code -> appendBounded(out, 0x0C)
                        '('.code, ')'.code, '\\'.code -> appendBounded(out, esc)
                        '\r'.code -> {
                            if (pos < end && (data[pos].toInt() and 0xFF) == '\n'.code) pos++
                        }
                        '\n'.code -> Unit // line continuation
                        in '0'.code..'7'.code -> {
                            var oct = esc - '0'.code
                            var extra = 0
                            while (extra < 2 && pos < end) {
                                val next = data[pos].toInt() and 0xFF
                                if (next !in '0'.code..'7'.code) break
                                oct = (oct shl 3) or (next - '0'.code)
                                pos++
                                extra++
                            }
                            appendBounded(out, oct and 0xFF)
                        }
                        else -> appendBounded(out, esc)
                    }
                }
                '\r'.code -> {
                    if (pos < end && (data[pos].toInt() and 0xFF) == '\n'.code) pos++
                    appendBounded(out, '\n'.code)
                }
                else -> appendBounded(out, b)
            }
        }
        return PdfObj.Str(out.toByteArray())
    }

    private fun readHexString(): PdfObj.Str {
        pos++ // skip '<'
        val out = ByteArrayOutputStream()
        var high = -1
        while (pos < end) {
            val b = data[pos++].toInt() and 0xFF
            if (b == '>'.code) break
            if (isPdfWhitespace(b)) continue
            val nibble = hexNibble(b)
            if (nibble < 0) continue
            if (high < 0) {
                high = nibble
            } else {
                appendBounded(out, (high shl 4) or nibble)
                high = -1
            }
        }
        if (high >= 0) {
            appendBounded(out, high shl 4)
        }
        return PdfObj.Str(out.toByteArray())
    }

    private fun readArray(depth: Int): PdfObj.Array {
        pos++ // skip '['
        val items = ArrayList<PdfObj>()
        while (pos < end) {
            skipWhitespaceAndComments()
            if (pos >= end) break
            if ((data[pos].toInt() and 0xFF) == ']'.code) {
                pos++
                break
            }
            if (items.size >= PDF_LINK_MAX_COLLECTION_ITEMS) {
                budget.markTruncated()
                skipToDelimiter(']'.code)
                break
            }
            val before = pos
            val value = readValue(depth)
            if (value != null) {
                items.add(value)
            } else if (pos == before) {
                pos++
            }
        }
        return PdfObj.Array(items)
    }

    private fun readDict(depth: Int): PdfObj.Dict {
        pos += 2 // skip '<<'
        val entries = LinkedHashMap<String, PdfObj>()
        while (pos < end) {
            skipWhitespaceAndComments()
            if (pos >= end) break
            if (pos + 1 < end &&
                (data[pos].toInt() and 0xFF) == '>'.code &&
                (data[pos + 1].toInt() and 0xFF) == '>'.code
            ) {
                pos += 2
                break
            }
            if (entries.size >= PDF_LINK_MAX_COLLECTION_ITEMS) {
                budget.markTruncated()
                skipToDictClose()
                break
            }
            if ((data[pos].toInt() and 0xFF) != '/'.code) {
                pos++
                continue
            }
            val key = readName().also(budget::charge).value
            val before = pos
            val value = readValue(depth)
            if (value != null) {
                entries[key] = value
            } else {
                skipWhitespaceAndComments()
                if (pos + 1 < end &&
                    (data[pos].toInt() and 0xFF) == '>'.code &&
                    (data[pos + 1].toInt() and 0xFF) == '>'.code
                ) {
                    pos += 2
                    break
                }
                if (pos == before) pos++
            }
        }
        return PdfObj.Dict(entries)
    }

    private fun readAtomOrRef(): PdfObj? {
        val token = readRegularToken() ?: run {
            if (pos < end) pos++
            return null
        }
        return when (token) {
            "true" -> PdfObj.Bool(true)
            "false" -> PdfObj.Bool(false)
            "null" -> PdfObj.Null
            else -> {
                val asLong = token.toLongOrNull()
                if (asLong != null) {
                    if (asLong in 1L..Int.MAX_VALUE.toLong()) {
                        val afterFirst = pos
                        skipWhitespaceAndComments()
                        val gen = readNonNegativeIntToken()
                        if (gen != null && gen <= 65535) {
                            skipWhitespaceAndComments()
                            if (matchesKeyword("R")) {
                                pos += 1
                                return PdfObj.Ref(objNum = asLong.toInt(), gen = gen)
                            }
                        }
                        pos = afterFirst
                    }
                    PdfObj.IntNum(asLong)
                } else {
                    val asDouble = token.toDoubleOrNull()
                    if (asDouble != null && asDouble.isFinite()) PdfObj.RealNum(asDouble) else null
                }
            }
        }
    }

    private fun readRegularToken(): String? {
        if (pos >= end) return null
        val start = pos
        while (pos < end) {
            val b = data[pos].toInt() and 0xFF
            if (isPdfWhitespace(b) || isPdfDelimiter(b)) break
            pos++
        }
        val len = pos - start
        if (len <= 0) return null
        val boundedLen = minOf(len, PDF_LINK_MAX_TOKEN_BYTES)
        return String(data, start, boundedLen, Charsets.ISO_8859_1)
    }

    private fun skipToDelimiter(target: Int) {
        while (pos < end) {
            if ((data[pos++].toInt() and 0xFF) == target) return
        }
    }

    private fun skipToDictClose() {
        while (pos + 1 < end) {
            if ((data[pos].toInt() and 0xFF) == '>'.code &&
                (data[pos + 1].toInt() and 0xFF) == '>'.code
            ) {
                pos += 2
                return
            }
            pos++
        }
        pos = end
    }

    private fun appendBounded(out: ByteArrayOutputStream, value: Int) {
        if (out.size() < PDF_LINK_MAX_TOKEN_BYTES) {
            out.write(value)
        }
    }
}

internal fun isPdfWhitespace(b: Int): Boolean =
    b == 0x00 || b == 0x09 || b == 0x0A || b == 0x0C || b == 0x0D || b == 0x20

internal fun isPdfDelimiter(b: Int): Boolean = when (b) {
    '('.code, ')'.code, '<'.code, '>'.code, '['.code, ']'.code, '{'.code, '}'.code, '/'.code, '%'.code -> true
    else -> false
}

private fun hexNibble(b: Int): Int = when (b) {
    in '0'.code..'9'.code -> b - '0'.code
    in 'a'.code..'f'.code -> 10 + (b - 'a'.code)
    in 'A'.code..'F'.code -> 10 + (b - 'A'.code)
    else -> -1
}

/** Values one document may parse in total, so entries that point into the same bytes cannot multiply work. */
internal const val PDF_LINK_MAX_PARSED_VALUES: Int = 1_000_000

/** Bytes one document may keep in parsed strings and names in total (16 MiB). */
internal const val PDF_LINK_MAX_RETAINED_TOKEN_BYTES: Long = 16L * 1024 * 1024

/** Thrown when a document passes its [PdfParseBudget]; the link reader then returns no links. */
internal class PdfBudgetExceeded : RuntimeException("PDF parse budget exceeded", null, false, false)

/**
 * Document-wide count of parsed values and retained string and name bytes, shared by its cursors, and
 * whether any array, dictionary, string or name was cut at its cap, so the reader knows it may miss links.
 */
internal class PdfParseBudget(
    private val maxValues: Int = PDF_LINK_MAX_PARSED_VALUES,
    private val maxTokenBytes: Long = PDF_LINK_MAX_RETAINED_TOKEN_BYTES,
) {
    var values: Int = 0
        private set
    var tokenBytes: Long = 0
        private set
    var truncated: Boolean = false
        private set

    fun markTruncated() {
        truncated = true
    }

    fun charge(value: PdfObj) {
        values += 1
        val size = when (value) {
            is PdfObj.Str -> value.bytes.size.toLong()
            is PdfObj.Name -> value.value.length.toLong()
            else -> 0L
        }
        tokenBytes += size
        // A token at the cap may have been cut short.
        if (size >= PDF_LINK_MAX_TOKEN_BYTES) truncated = true
        if (values > maxValues || tokenBytes > maxTokenBytes) throw PdfBudgetExceeded()
    }
}
