package si.goat.mobile.terminal

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * A terminal in plain Kotlin behind [TerminalNativeBridge], for processes without the native library (JVM unit tests,
 * and an app build that lacks it). It draws the same screens and keeps scrollback, but does not reflow text on resize
 * and leaves out what libghostty-vt alone supports (images, extended keyboard protocols).
 */
@Suppress("TooManyFunctions")
object TerminalKotlinBridge : TerminalNativeBridge {
  private val sessions = ConcurrentHashMap<Long, KotlinSession>()
  private val nextHandle = AtomicLong(1L)

  private inline fun <T> with(handle: Long, missing: T, block: KotlinSession.() -> T): T {
    val session = sessions[handle] ?: return missing
    return synchronized(session) { session.block() }
  }

  override fun nativeCreate(
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  ): Long {
    val handle = nextHandle.getAndIncrement()
    sessions[handle] = KotlinSession(cols.coerceAtLeast(1), rows.coerceAtLeast(1)).apply {
      setTheme(foreground, background, cursor, palette)
    }
    return handle
  }

  override fun nativeDestroy(handle: Long) {
    sessions.remove(handle)
  }

  override fun nativeFeed(handle: Long, data: ByteArray): ByteArray = with(handle, ByteArray(0)) { parser.feed(data) }

  override fun nativeResize(handle: Long, cols: Int, rows: Int, cellWidth: Int, cellHeight: Int): ByteArray =
    with(handle, ByteArray(0)) {
      screen.resize(cols.coerceAtLeast(1), rows.coerceAtLeast(1))
      ByteArray(0)
    }

  override fun nativeScroll(handle: Long, rows: Int) = with(handle, Unit) { screen.scrollViewport(rows) }

  override fun nativeSetTheme(handle: Long, foreground: Int, background: Int, cursor: Int, palette: IntArray) =
    with(handle, Unit) { setTheme(foreground, background, cursor, palette) }

  override fun nativeSnapshot(handle: Long): ByteArray = with(handle, ByteArray(0)) { snapshot() }

  override fun nativeSelectWordAt(handle: Long, col: Int, row: Int): Boolean =
    with(handle, false) { selectWordAt(col, row) }

  override fun nativeExtendSelection(handle: Long, anchorCol: Int, anchorRow: Int, col: Int, row: Int) =
    with(handle, Unit) { select(anchorCol, anchorRow, col, row) }

  override fun nativeSelectAll(handle: Long): Boolean = with(handle, false) { selectAll() }

  override fun nativeClearSelection(handle: Long) = with(handle, Unit) { clearSelection() }

  override fun nativeGetSelectionText(handle: Long): ByteArray? =
    with(handle, null) { selectionText()?.toByteArray(Charsets.UTF_8) }

  override fun nativeModes(handle: Long): Int = with(handle, 0) { screen.modes }

  override fun nativeTapTarget(handle: Long, col: Int, row: Int): ByteArray? = with(handle, null) { tapTarget(col, row) }
}

private class KotlinSession(cols: Int, rows: Int) {
  private data class Point(val row: Long, val col: Int) : Comparable<Point> {
    override fun compareTo(other: Point): Int = compareValuesBy(this, other, Point::row, Point::col)
  }

  val screen = TerminalVtScreen(cols, rows)
  private var foreground = 0
  private var background = 0
  private var cursor = 0
  private val palette = defaultPalette()
  private var selectionStart: Point? = null
  private var selectionEnd: Point? = null
  val parser = TerminalVtParser(screen) { code ->
    when (code) {
      10 -> foreground
      11 -> background
      else -> cursor
    } and 0xFFFFFF
  }

  fun setTheme(foreground: Int, background: Int, cursor: Int, colors: IntArray) {
    this.foreground = foreground or OPAQUE
    this.background = background or OPAQUE
    this.cursor = cursor or OPAQUE
    colors.copyInto(palette, endIndex = minOf(colors.size, palette.size))
  }

  private fun resolve(color: Int, default: Int): Int = when {
    color == VtColor.DEFAULT -> default
    color and VtColor.RGB_BIT != 0 -> OPAQUE or (color and 0xFFFFFF)
    else -> OPAQUE or (palette[color - 1] and 0xFFFFFF)
  }

  /** The layout goat_terminal_jni.cpp writes and [TerminalFrame.decode] reads. */
  fun snapshot(): ByteArray {
    val cells = screen.cols * screen.rows
    val visible = Array(screen.rows) { screen.viewportLine(it) }
    val texts = arrayOfNulls<ByteArray>(cells)
    var size = HEADER_BYTES + cells * CELL_BYTES
    for (row in 0 until screen.rows) for (col in 0 until screen.cols) {
      val encoded = visible[row].text[col]?.toByteArray(Charsets.UTF_8) ?: continue
      texts[row * screen.cols + col] = encoded
      size += encoded.size
    }
    val cursorRow = screen.cursorRow + screen.scrollback
    val cursorInView = cursorRow < screen.rows
    val out = ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN)
    out.putInt(MAGIC).putShort(1).putShort(screen.cols.toShort()).putShort(screen.rows.toShort())
    out.putShort(if (cursorInView) screen.cursorCol.toShort() else -1).putShort(if (cursorInView) cursorRow.toShort() else -1)
    out.put(if (screen.cursorVisible && cursorInView) 1 else 0).put(screen.cursorStyle.toByte())
    out.put(if (screen.cursorBlinking) 1 else 0).put(0)
    out.putInt(foreground).putInt(background).putInt(cursor)
    for (row in 0 until screen.rows) for (col in 0 until screen.cols) {
      val style = visible[row].styles[col]
      var front = resolve(style.foreground, foreground)
      var back = resolve(style.background, background)
      if (style.flags and TerminalVtSgr.INVERSE != 0) front = back.also { back = front }
      if (style.flags and TerminalVtSgr.FAINT != 0) front = blend(front, back)
      val flags = if (isSelected(row, col)) style.flags or SELECTED else style.flags
      val encoded = texts[row * screen.cols + col]
      out.putInt(front).putInt(back).putShort(flags.toShort()).putShort((encoded?.size ?: 0).toShort())
      if (encoded != null) out.put(encoded)
    }
    return out.array()
  }

  private fun blend(front: Int, back: Int): Int {
    fun channel(shift: Int) =
      ((((front shr shift) and 0xFF) * FAINT_WEIGHT + ((back shr shift) and 0xFF) * (255 - FAINT_WEIGHT)) / 255) shl shift
    return OPAQUE or channel(16) or channel(8) or channel(0)
  }

  // Selection

  private fun point(col: Int, row: Int) =
    Point(screen.absoluteRow(row.coerceIn(0, screen.rows - 1)), col.coerceIn(0, screen.cols - 1))

  private fun isSelected(row: Int, col: Int): Boolean {
    val start = selectionStart ?: return false
    val end = selectionEnd ?: return false
    return Point(screen.absoluteRow(row), col) in start..end
  }

  fun selectWordAt(col: Int, row: Int): Boolean {
    val at = point(col, row)
    val line = screen.absoluteLine(at.row) ?: return false
    fun isWord(index: Int): Boolean {
      val text = line.text.getOrNull(index) ?: return false
      return text === VtLine.WIDE_TAIL || (text.isNotBlank() && text !in WORD_BORDERS)
    }
    if (!isWord(at.col)) return false
    var first = at.col
    var last = at.col
    while (isWord(first - 1)) first -= 1
    while (isWord(last + 1)) last += 1
    selectionStart = Point(at.row, first)
    selectionEnd = Point(at.row, last)
    return true
  }

  fun select(anchorCol: Int, anchorRow: Int, col: Int, row: Int) {
    val anchor = point(anchorCol, anchorRow)
    val extent = point(col, row)
    selectionStart = minOf(anchor, extent)
    selectionEnd = maxOf(anchor, extent)
  }

  fun selectAll(): Boolean {
    selectionStart = Point(screen.firstAbsoluteRow, 0)
    selectionEnd = Point(screen.lastAbsoluteRow, screen.cols - 1)
    return true
  }

  fun clearSelection() {
    selectionStart = null
    selectionEnd = null
  }

  fun selectionText(): String? {
    val start = selectionStart ?: return null
    val end = selectionEnd ?: return null
    val out = StringBuilder()
    for (row in start.row..end.row) {
      val line = screen.absoluteLine(row) ?: continue
      val from = if (row == start.row) start.col else 0
      val to = if (row == end.row) end.col else line.text.size - 1
      val text = (from..to.coerceAtMost(line.text.size - 1)).joinToString("") { line.text[it] ?: " " }
      if (line.wrapped && row != end.row) out.append(text) else out.append(text.trimEnd()).append('\n')
    }
    return out.toString().trimEnd('\n')
  }

  fun tapTarget(col: Int, row: Int): ByteArray? {
    if (col !in 0 until screen.cols || row !in 0 until screen.rows) return null
    val tapped = screen.absoluteRow(row)
    var first = tapped
    while (tapped - first < MAX_WRAPPED_ROWS && screen.absoluteLine(first - 1)?.wrapped == true) first -= 1
    val text = StringBuilder()
    var index = 0
    var current = first
    while (true) {
      val line = screen.absoluteLine(current) ?: break
      for (cell in line.text.indices) {
        val glyph = line.text[cell]
        if (current == tapped && cell == col) index = if (glyph === VtLine.WIDE_TAIL) (text.length - 1).coerceAtLeast(0) else text.length
        // A wide glyph that did not fit left the row's last cell empty.
        if (glyph == null && line.wrapped && cell == line.text.lastIndex) continue
        text.append(glyph ?: " ")
      }
      if (!line.wrapped || current - tapped >= MAX_WRAPPED_ROWS) break
      current += 1
    }
    val link = screen.absoluteLine(tapped)?.styles?.getOrNull(col)?.link.orEmpty()
    return TerminalTap.encode(text.toString().toByteArray(), text.substring(0, index).toByteArray().size, link.toByteArray())
  }

  private companion object {
    const val MAX_WRAPPED_ROWS = 200
    const val OPAQUE = 0xFF000000.toInt()
    const val MAGIC = 0x54563354
    const val HEADER_BYTES = 32
    const val CELL_BYTES = 12
    const val FAINT_WEIGHT = 155
    const val SELECTED = 1 shl 8
    val WORD_BORDERS = setOf("\"", "'", "(", ")", "[", "]", "{", "}", "<", ">", ",", ";", "│", "|")
    val BASE_COLORS = intArrayOf(
      0x1D1F21, 0xCC6666, 0xB5BD68, 0xF0C674, 0x81A2BE, 0xB294BB, 0x8ABEB7, 0xC5C8C6,
      0x666666, 0xD54E53, 0xB9CA4A, 0xE7C547, 0x7AA6DA, 0xC397D8, 0x70C0B1, 0xEAEAEA,
    )

    /** xterm's 256 colors: 16 base colors, a 6x6x6 cube and 24 grays. */
    fun defaultPalette() = IntArray(256) { index ->
      fun level(value: Int) = if (value == 0) 0 else 55 + value * 40
      when {
        index < 16 -> BASE_COLORS[index]
        index < 232 -> {
          val cube = index - 16
          (level(cube / 36) shl 16) or (level(cube / 6 % 6) shl 8) or level(cube % 6)
        }
        else -> (8 + (index - 232) * 10) * 0x010101
      }
    }
  }
}
