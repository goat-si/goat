package si.goat.mobile.features.richcontent.media

import java.io.ByteArrayOutputStream
import java.util.zip.DataFormatException
import java.util.zip.Inflater

private const val INFLATE_CHUNK_BYTES: Int = 4096

/** Inflates a Flate (zlib) stream of the PDF link reader into at most [maxOutputBytes]; null if cut short, too big or invalid. */
internal fun inflateBounded(
    input: ByteArray,
    offset: Int,
    length: Int,
    maxOutputBytes: Int,
): ByteArray? {
    if (maxOutputBytes <= 0 || length <= 0 || offset < 0 || offset + length > input.size) return null
    val inflater = Inflater(false)
    return try {
        inflater.setInput(input, offset, length)
        val out = ByteArrayOutputStream(minOf(length * 2, maxOutputBytes))
        val buffer = ByteArray(INFLATE_CHUNK_BYTES)
        while (!inflater.finished()) {
            val produced = inflater.inflate(buffer)
            if (produced > 0) {
                if (out.size() + produced > maxOutputBytes) return null
                out.write(buffer, 0, produced)
            } else {
                break
            }
        }
        // Inflate stops early on truncated data or a preset dictionary; a partial stream counts as unread.
        if (inflater.finished()) out.toByteArray() else null
    } catch (_: DataFormatException) {
        null
    } finally {
        inflater.end()
    }
}
