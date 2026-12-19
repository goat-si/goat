package si.goat.mobile.features.richcontent.media

/**
 * Text preview decoding (1 MB limit) and CSV/TSV delimited table parser.
 *
 * Parity references:
 * - `packages/goat2-client/src/shared/filePreview.ts` (`FILE_TEXT_PREVIEW_MAX_BYTES`)
 * - `packages/goat2-client/src/shared/delimitedPreview.ts` (`filePreviewDelimiter`, `parseDelimitedPreview`)
 */

const val FILE_TEXT_PREVIEW_MAX_BYTES: Int = 1024 * 1024

private val DELIMITED_GENERIC_MIMES: Set<String> = setOf(
    "text/plain",
    "application/octet-stream",
    "binary/octet-stream",
    "application/unknown",
    "video/mp2t",
    "video/vnd.dlna.mpeg-tts",
)

private val CSV_EXTENSION_REGEX = Regex("""\.csv$""", RegexOption.IGNORE_CASE)
private val TSV_EXTENSION_REGEX = Regex("""\.tsv$""", RegexOption.IGNORE_CASE)

/** UTF-8 text decoded from attachment bytes, capped at [FILE_TEXT_PREVIEW_MAX_BYTES]. */
data class DecodedTextPreview(
    val text: String,
    val truncated: Boolean,
)

/** Parsed delimited preview table (`parseDelimitedPreview`). */
data class DelimitedTable(
    val rows: List<List<String>>,
    val truncated: Boolean,
)

/**
 * Decodes up to [maxBytes] of UTF-8 from [bytes], backing off across any split multi-byte UTF-8
 * sequence at the truncation boundary so the last character is never corrupted.
 */
fun decodeTextPreview(
    bytes: ByteArray,
    maxBytes: Int = FILE_TEXT_PREVIEW_MAX_BYTES,
): DecodedTextPreview {
    if (maxBytes <= 0) return DecodedTextPreview(text = "", truncated = bytes.isNotEmpty())
    if (bytes.size <= maxBytes) {
        return DecodedTextPreview(text = bytes.toString(Charsets.UTF_8), truncated = false)
    }
    val safeEnd = findValidUtf8Boundary(bytes, maxBytes)
    val text = String(bytes, 0, safeEnd, Charsets.UTF_8)
    return DecodedTextPreview(text = text, truncated = true)
}

private fun findValidUtf8Boundary(bytes: ByteArray, limit: Int): Int {
    if (limit <= 0 || limit >= bytes.size) return limit.coerceIn(0, bytes.size)
    // If byte at `limit` is NOT a UTF-8 continuation byte (10xxxxxx), `limit` is already a valid boundary.
    if ((bytes[limit].toInt() and 0xC0) != 0x80) return limit
    // Walk back to the leading byte of the interrupted sequence.
    var start = limit - 1
    while (start > 0 && (bytes[start].toInt() and 0xC0) == 0x80) {
        start--
    }
    return start
}

/** RN `filePreviewDelimiter` (`packages/goat2-client/src/shared/delimitedPreview.ts:3-11`). */
fun attachmentDelimiter(name: String, mimeType: String? = null): Char? {
    val mime = normalizeMimeType(mimeType)
    if (mime == "text/csv") return ','
    if (mime == "text/tab-separated-values") return '\t'
    if (mime.isNotEmpty() && mime !in DELIMITED_GENERIC_MIMES) return null
    val cleanName = name.substringBefore('?').substringBefore('#')
    if (CSV_EXTENSION_REGEX.containsMatchIn(cleanName)) return ','
    if (TSV_EXTENSION_REGEX.containsMatchIn(cleanName)) return '\t'
    return null
}

/** RN `parseDelimitedPreview` (`packages/goat2-client/src/shared/delimitedPreview.ts:13-77`). */
fun parseDelimitedPreview(
    text: String,
    delimiter: Char,
    maxRows: Int = 100,
    maxColumns: Int = 30,
    maxCellLength: Int = 2000,
): DelimitedTable {
    val rows = mutableListOf<List<String>>()
    var row = mutableListOf<String>()
    val cell = StringBuilder()
    var quoted = false
    var truncated = false
    var rowStart = if (text.isNotEmpty() && text[0] == '\uFEFF') 1 else 0

    fun endCell() {
        var value = cell.toString()
        if (value.length > maxCellLength) {
            var end = maxCellLength
            if (end > 0 && end < value.length &&
                Character.isHighSurrogate(value[end - 1]) &&
                Character.isLowSurrogate(value[end])
            ) {
                end--
            }
            value = value.substring(0, end)
            truncated = true
        }
        if (row.size < maxColumns) {
            row += value
        } else {
            truncated = true
        }
        cell.setLength(0)
    }

    var index = rowStart
    while (index < text.length) {
        val ch = text[index]
        if (ch == '"') {
            if (quoted && index + 1 < text.length && text[index + 1] == '"') {
                if (cell.length <= maxCellLength) {
                    cell.append('"')
                } else {
                    truncated = true
                }
                index += 2
                continue
            }
            if (quoted || cell.isEmpty()) {
                quoted = !quoted
                index++
                continue
            }
        }
        if (!quoted && (ch == delimiter || ch == '\n' || ch == '\r')) {
            endCell()
            if (ch != delimiter) {
                rows += row
                row = mutableListOf()
                if (ch == '\r' && index + 1 < text.length && text[index + 1] == '\n') {
                    index++
                }
                rowStart = index + 1
                if (rows.size == maxRows) {
                    return DelimitedTable(
                        rows = rows,
                        truncated = truncated || index < text.length - 1,
                    )
                }
            }
        } else if (cell.length <= maxCellLength) {
            cell.append(ch)
        } else {
            truncated = true
        }
        index++
    }
    if (rowStart < text.length) {
        endCell()
        rows += row
    }
    return DelimitedTable(rows = rows, truncated = truncated || quoted)
}
