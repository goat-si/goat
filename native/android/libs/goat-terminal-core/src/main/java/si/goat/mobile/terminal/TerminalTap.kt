package si.goat.mobile.terminal

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * What a tap hit: the whole line the program printed, also where it wraps or runs off the screen, the character under the
 * finger, and the address the program attached to that text (OSC 8), if any.
 */
class TerminalTap(val line: String, val index: Int, val link: String?) {
  internal companion object {
    private const val HEADER_BYTES = 8

    /** The layout of nativeTapTarget: the character's offset and the link's length in UTF-8 bytes, the link, the line. */
    fun decode(bytes: ByteArray): TerminalTap? {
      if (bytes.size < HEADER_BYTES) return null
      val header = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
      val offset = header.int
      val linkLength = header.int
      val lineStart = HEADER_BYTES + linkLength
      if (linkLength < 0 || offset < 0 || lineStart + offset > bytes.size) return null
      return TerminalTap(
        line = String(bytes, lineStart, bytes.size - lineStart, Charsets.UTF_8),
        index = String(bytes, lineStart, offset, Charsets.UTF_8).length,
        link = String(bytes, HEADER_BYTES, linkLength, Charsets.UTF_8).ifEmpty { null },
      )
    }

    fun encode(line: ByteArray, offset: Int, link: ByteArray): ByteArray =
      ByteBuffer.allocate(HEADER_BYTES + link.size + line.size).order(ByteOrder.LITTLE_ENDIAN)
        .putInt(offset).putInt(link.size).put(link).put(line).array()
  }
}
