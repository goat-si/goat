package si.goat.mobile.features.richcontent.media

/* Stream bodies of the PDF link reader: where a stream ends, and whether its endstream was found. */

private val ENDSTREAM_MAGIC = "endstream".toByteArray(Charsets.ISO_8859_1)

/** A stream body's bytes, and whether its `endstream` was found (a missing one swallows the rest of the file). */
internal class StreamBody(val start: Int, val end: Int, val terminated: Boolean)

internal fun consumeStreamBody(
    cursor: PdfByteCursor,
    bytes: ByteArray,
    dict: PdfObj.Dict?,
): StreamBody {
    cursor.pos += "stream".length
    // Per PDF spec, `stream` is followed by CRLF or LF (tolerate lone CR).
    if (cursor.pos < bytes.size && (bytes[cursor.pos].toInt() and 0xFF) == '\r'.code) {
        cursor.pos++
        if (cursor.pos < bytes.size && (bytes[cursor.pos].toInt() and 0xFF) == '\n'.code) {
            cursor.pos++
        }
    } else if (cursor.pos < bytes.size && (bytes[cursor.pos].toInt() and 0xFF) == '\n'.code) {
        cursor.pos++
    }

    val streamStart = cursor.pos
    val declaredLength = (dict?.get("Length") as? PdfObj.IntNum)?.value
    val available = bytes.size - streamStart
    if (declaredLength != null && declaredLength in 0L..available.toLong()) {
        val candidateEnd = streamStart + declaredLength.toInt()
        val afterWs = skipEolAndSpaces(bytes, candidateEnd)
        if (matchesEndstreamAt(bytes, afterWs)) {
            cursor.pos = afterWs + ENDSTREAM_MAGIC.size
            return StreamBody(streamStart, candidateEnd, terminated = true)
        }
    }

    // Fallback for indirect, missing, or hostile/oversized /Length: linear scan for endstream.
    val endstreamIdx = findEndstreamOffset(bytes, streamStart)
    if (endstreamIdx < 0) {
        cursor.pos = bytes.size
        return StreamBody(streamStart, bytes.size, terminated = false)
    }
    var streamEnd = endstreamIdx
    if (streamEnd > streamStart && (bytes[streamEnd - 1].toInt() and 0xFF) == '\n'.code) {
        streamEnd--
        if (streamEnd > streamStart && (bytes[streamEnd - 1].toInt() and 0xFF) == '\r'.code) {
            streamEnd--
        }
    } else if (streamEnd > streamStart && (bytes[streamEnd - 1].toInt() and 0xFF) == '\r'.code) {
        streamEnd--
    }
    cursor.pos = endstreamIdx + ENDSTREAM_MAGIC.size
    return StreamBody(streamStart, streamEnd, terminated = true)
}

private fun skipEolAndSpaces(bytes: ByteArray, start: Int): Int {
    var i = start
    while (i < bytes.size && isPdfWhitespace(bytes[i].toInt() and 0xFF)) {
        i++
    }
    return i
}

private fun matchesEndstreamAt(bytes: ByteArray, offset: Int): Boolean {
    if (offset < 0 || offset + ENDSTREAM_MAGIC.size > bytes.size) return false
    for (i in ENDSTREAM_MAGIC.indices) {
        if (bytes[offset + i] != ENDSTREAM_MAGIC[i]) return false
    }
    val after = offset + ENDSTREAM_MAGIC.size
    if (after >= bytes.size) return true
    val next = bytes[after].toInt() and 0xFF
    return isPdfWhitespace(next) || isPdfDelimiter(next)
}

private fun findEndstreamOffset(bytes: ByteArray, start: Int): Int {
    val limit = bytes.size - ENDSTREAM_MAGIC.size
    var i = start
    while (i <= limit) {
        if (bytes[i] == ENDSTREAM_MAGIC[0] && matchesEndstreamAt(bytes, i)) {
            return i
        }
        i++
    }
    return -1
}
