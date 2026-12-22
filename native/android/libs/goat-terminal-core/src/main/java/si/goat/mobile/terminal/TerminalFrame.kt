package si.goat.mobile.terminal

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.CharBuffer
import java.nio.charset.CodingErrorAction

internal data class TerminalFrame(
  val cols: Int,
  val rows: Int,
  val cursorX: Int,
  val cursorY: Int,
  val cursorVisible: Boolean,
  val cursorStyle: Int,
  val cursorBlinking: Boolean,
  val foreground: Int,
  val background: Int,
  val cursorColor: Int,
  val cellForegrounds: IntArray,
  val cellBackgrounds: IntArray,
  val cellFlags: IntArray,
  /** Every cell's text in one buffer (cellTextStart, cellTextLength): drawing needs no String per cell. */
  val cellChars: CharArray,
  val cellTextStart: IntArray,
  val cellTextLength: IntArray,
) {
  /** One cell's text, for the rare paths that need a String (capture). */
  fun cellText(index: Int): String = String(cellChars, cellTextStart[index], cellTextLength[index])

  /** The React Native app's capture: printed cells only. */
  fun capturedText(): String = (0 until rows).joinToString("\n") { row ->
    (0 until cols).joinToString("") { col -> cellText(row * cols + col) }.trimEnd()
  }

  /**
   * The text of one row, and where each column starts in it. A cell nothing was printed to is a space, unless it is
   * the second half of a wide glyph.
   */
  fun rowText(row: Int): RowText {
    val out = StringBuilder(cols)
    val columnStarts = IntArray(cols)
    var afterWide = false
    for (col in 0 until cols) {
      val index = row * cols + col
      val length = cellTextLength[index]
      if (length == 0) {
        columnStarts[col] = if (afterWide) (out.length - 1).coerceAtLeast(0) else out.length
        if (!afterWide) out.append(' ')
        afterWide = false
      } else {
        columnStarts[col] = out.length
        out.append(cellChars, cellTextStart[index], length)
        afterWide = TerminalCharWidth.of(Character.codePointAt(cellChars, cellTextStart[index])) == 2
      }
    }
    return RowText(out.toString(), columnStarts)
  }

  /** Everything on screen, without the blanks at the ends of lines. */
  fun screenText(): String = (0 until rows).joinToString("\n") { rowText(it).text.trimEnd() }

  class RowText(val text: String, val columnStarts: IntArray)

  companion object {
    private const val MAGIC = 0x54563354
    private const val VERSION = 1
    private const val HEADER_BYTES = 32
    private const val CELL_HEADER_BYTES = 12

    @Suppress("ReturnCount")
    fun decode(bytes: ByteArray): TerminalFrame? {
      if (bytes.size < HEADER_BYTES) return null
      val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
      if (buffer.int != MAGIC || buffer.short.toInt() != VERSION) return null

      val cols = buffer.short.toInt() and 0xFFFF
      val rows = buffer.short.toInt() and 0xFFFF
      val cursorX = buffer.short.toInt() and 0xFFFF
      val cursorY = buffer.short.toInt() and 0xFFFF
      val cursorVisible = buffer.get().toInt() != 0
      val cursorStyle = buffer.get().toInt() and 0xFF
      val cursorBlinking = buffer.get().toInt() != 0
      buffer.get()
      val foreground = buffer.int
      val background = buffer.int
      val cursorColor = buffer.int
      val cellCount = cols * rows
      val foregrounds = IntArray(cellCount)
      val backgrounds = IntArray(cellCount)
      val flags = IntArray(cellCount)
      val starts = IntArray(cellCount)
      val lengths = IntArray(cellCount)
      // UTF-8 never decodes to more chars than it has bytes.
      val chars = CharBuffer.allocate(maxOf(bytes.size - HEADER_BYTES, 0))
      // Malformed bytes become U+FFFD, as String(bytes, UTF_8) did.
      val decoder = Charsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPLACE)
        .onUnmappableCharacter(CodingErrorAction.REPLACE)

      for (index in 0 until cellCount) {
        if (buffer.remaining() < CELL_HEADER_BYTES) return null
        foregrounds[index] = buffer.int
        backgrounds[index] = buffer.int
        flags[index] = buffer.short.toInt() and 0xFFFF
        val textLength = buffer.short.toInt() and 0xFFFF
        if (buffer.remaining() < textLength) return null
        starts[index] = chars.position()
        if (textLength > 0) {
          val cell = ByteBuffer.wrap(bytes, buffer.position(), textLength)
          decoder.reset()
          decoder.decode(cell, chars, true)
          decoder.flush(chars)
          buffer.position(buffer.position() + textLength)
        }
        lengths[index] = chars.position() - starts[index]
      }

      return TerminalFrame(
        cols = cols,
        rows = rows,
        cursorX = cursorX,
        cursorY = cursorY,
        cursorVisible = cursorVisible,
        cursorStyle = cursorStyle,
        cursorBlinking = cursorBlinking,
        foreground = foreground,
        background = background,
        cursorColor = cursorColor,
        cellForegrounds = foregrounds,
        cellBackgrounds = backgrounds,
        cellFlags = flags,
        cellChars = chars.array(),
        cellTextStart = starts,
        cellTextLength = lengths,
      )
    }
  }
}
