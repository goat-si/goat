package si.goat.mobile.terminal

/** Colors of a cell: 0 is the theme default, 1..256 is palette entry n - 1, and RGB carries [RGB_BIT]. */
internal object VtColor {
  const val DEFAULT = 0
  const val RGB_BIT = 0x1000000

  fun palette(index: Int): Int = index.coerceIn(0, 255) + 1

  fun rgb(red: Int, green: Int, blue: Int): Int =
    RGB_BIT or (red.coerceIn(0, 255) shl 16) or (green.coerceIn(0, 255) shl 8) or blue.coerceIn(0, 255)
}

internal class VtStyle(val foreground: Int = 0, val background: Int = 0, val flags: Int = 0, val link: String? = null) {
  fun with(foreground: Int = this.foreground, background: Int = this.background, flags: Int = this.flags) =
    VtStyle(foreground, background, flags, link)

  /** SGR changes the look only; the link stays until OSC 8 ends it. */
  fun withLink(link: String?) = if (link == this.link) this else VtStyle(foreground, background, flags, link)

  /** Erased cells keep only the background color (xterm's background color erase). */
  fun erased() = if (foreground == 0 && flags == 0 && link == null) this else VtStyle(background = background)

  companion object {
    val DEFAULT = VtStyle()
  }
}

/** One row. A wide glyph sits in its first cell; the cell after it has [WIDE_TAIL] as text. */
internal class VtLine(cols: Int, style: VtStyle = VtStyle.DEFAULT) {
  var text = arrayOfNulls<String>(cols)
    private set
  var styles = Array(cols) { style }
    private set
  var wrapped = false

  fun set(col: Int, value: String?, style: VtStyle) {
    text[col] = value
    styles[col] = style
  }

  fun clear(from: Int, untilExclusive: Int, style: VtStyle) {
    for (col in from.coerceAtLeast(0) until untilExclusive.coerceAtMost(text.size)) set(col, null, style)
  }

  /** Writing over half of a wide glyph removes the other half. */
  fun splitWideAt(col: Int) {
    if (col !in text.indices) return
    if (text[col] === WIDE_TAIL) {
      text[col] = null
      if (col > 0) text[col - 1] = null
    } else if (col + 1 < text.size && text[col + 1] === WIDE_TAIL) {
      text[col] = null
      text[col + 1] = null
    }
  }

  /** Moves the cells from [col] on by [count] columns; positive makes room, negative closes a gap. */
  fun shift(col: Int, count: Int, style: VtStyle) {
    splitWideAt(col)
    val size = text.size
    if (count > 0) {
      for (target in size - 1 downTo col + count) set(target, text[target - count], styles[target - count])
      clear(col, col + count, style)
      if (size > 0 && text[size - 1] != null && text[size - 1] !== WIDE_TAIL) {
        // A wide glyph pushed half over the edge is gone.
        if (TerminalCharWidth.of(text[size - 1]!!.codePointAt(0)) == 2) text[size - 1] = null
      }
    } else {
      val gap = -count
      splitWideAt(col + gap)
      for (target in col until size - gap) set(target, text[target + gap], styles[target + gap])
      clear(size - gap, size, style)
    }
  }

  fun resize(cols: Int) {
    if (cols == text.size) return
    val old = text.size
    if (cols < old) splitWideAt(cols)
    text = text.copyOf(cols)
    styles = Array(cols) { if (it < old) styles[it] else VtStyle.DEFAULT }
  }

  companion object {
    @Suppress("StringOperationCanBeSimplified")
    val WIDE_TAIL: String = String(CharArray(0))
  }
}

/** The cells of a terminal and the edits escape sequences make to them. [TerminalVtParser] drives it. */
@Suppress("TooManyFunctions")
internal class TerminalVtScreen(cols: Int, rows: Int) {
  class SavedCursor(val col: Int, val row: Int, val style: VtStyle, val origin: Boolean, val graphics: BooleanArray)

  var cols = cols
    private set
  var rows = rows
    private set
  private var primary = newRows()
  private var alternate = newRows()
  private val history = ArrayDeque<VtLine>()

  /** Rows dropped from the start of [history], so a selection keeps its place while output scrolls. */
  private var droppedRows = 0L
  private var savedPrimary: SavedCursor? = null
  private var savedAlternate: SavedCursor? = null
  private var wrapPending = false
  private var top = 0
  private var bottom = rows - 1
  private var tabStops = defaultTabs(cols)

  var isAlternate = false
    private set
  var cursorCol = 0
    private set
  var cursorRow = 0
    private set
  var style = VtStyle.DEFAULT
  var cursorVisible = true
  var cursorStyle = CURSOR_BLOCK
  var cursorBlinking = false
  var autoWrap = true
  var insertMode = false
  var originMode = false
    set(value) {
      field = value
      moveTo(0, 0)
    }

  /** Private modes for the mouse and the arrow keys, as [TerminalModes] bits. */
  private var programModes = TerminalModes.ALTERNATE_SCROLL
  val modes: Int get() = programModes or if (isAlternate) TerminalModes.ALTERNATE_SCREEN else 0

  fun setMode(bit: Int, on: Boolean) {
    programModes = if (on) programModes or bit else programModes and bit.inv()
  }

  /** G0 and G1 hold DEC line drawing when true; [activeCharset] picks one. */
  val lineDrawing = BooleanArray(2)
  var activeCharset = 0

  /** The cursor's row as a position report names it: from the scroll region's top in origin mode. */
  val reportedRow: Int get() = if (originMode) cursorRow - top else cursorRow

  /** Rows the viewport is scrolled back from the newest output. */
  var scrollback = 0
    private set

  private val lines get() = if (isAlternate) alternate else primary
  private val line get() = lines[cursorRow]

  private fun newRows() = MutableList(rows) { VtLine(cols) }

  // Printing

  fun print(codePoint: Int) {
    val glyph = String(Character.toChars(if (lineDrawing[activeCharset]) DecLineDrawing.map(codePoint) else codePoint))
    val width = TerminalCharWidth.of(codePoint)
    if (width == 0 || precedingEndsWithJoiner()) {
      appendToPreceding(glyph)
      return
    }
    if (width > cols) return
    if (wrapPending && autoWrap) wrapLine()
    if (cursorCol + width > cols) {
      if (autoWrap) wrapLine() else cursorCol = cols - width
    }
    if (insertMode) line.shift(cursorCol, width, style.erased())
    line.splitWideAt(cursorCol)
    if (width == 2) line.splitWideAt(cursorCol + 1)
    line.set(cursorCol, glyph, style)
    if (width == 2) line.set(cursorCol + 1, VtLine.WIDE_TAIL, style)
    if (cursorCol + width >= cols) {
      cursorCol = cols - 1
      wrapPending = true
    } else {
      cursorCol += width
      wrapPending = false
    }
  }

  private fun wrapLine() {
    line.wrapped = true
    carriageReturn()
    lineFeed()
  }

  private fun precedingCol(): Int {
    var col = if (wrapPending) cursorCol else cursorCol - 1
    if (col > 0 && line.text[col] === VtLine.WIDE_TAIL) col -= 1
    return col
  }

  private fun precedingEndsWithJoiner(): Boolean {
    val col = precedingCol()
    return col >= 0 && line.text[col]?.let(TerminalCharWidth::endsWithJoiner) == true
  }

  private fun appendToPreceding(glyph: String) {
    val col = precedingCol()
    if (col < 0) return
    val current = line.text[col] ?: return
    if (current.length < MAX_CLUSTER_CHARS) line.text[col] = current + glyph
  }

  // Cursor

  fun carriageReturn() {
    cursorCol = 0
    wrapPending = false
  }

  fun lineFeed() {
    wrapPending = false
    if (cursorRow == bottom) scrollUp(1) else if (cursorRow < rows - 1) cursorRow += 1
  }

  fun reverseLineFeed() {
    wrapPending = false
    if (cursorRow == top) scrollDown(1) else if (cursorRow > 0) cursorRow -= 1
  }

  fun backspace() = moveBy(-1, 0)

  /** CUP. Row and column count from 0, from the scroll region's top in origin mode. */
  fun moveTo(col: Int, row: Int) {
    val first = if (originMode) top else 0
    val last = if (originMode) bottom else rows - 1
    cursorCol = col.coerceIn(0, cols - 1)
    cursorRow = (first + row.coerceIn(0, rows)).coerceIn(first, last)
    wrapPending = false
  }

  fun moveToCol(col: Int) {
    cursorCol = col.coerceIn(0, cols - 1)
    wrapPending = false
  }

  /** CUU and CUD stop at the scroll region the cursor is in. */
  fun moveBy(columns: Int, rowDelta: Int) {
    cursorCol = (cursorCol + columns.coerceIn(-cols, cols)).coerceIn(0, cols - 1)
    val first = if (cursorRow >= top) top else 0
    val last = if (cursorRow <= bottom) bottom else rows - 1
    cursorRow = (cursorRow + rowDelta.coerceIn(-rows, rows)).coerceIn(first, last)
    wrapPending = false
  }

  fun tab(count: Int) {
    var col = cursorCol
    val step = if (count < 0) -1 else 1
    repeat(minOf(kotlin.math.abs(count), cols)) {
      col += step
      while (col in 1 until cols - 1 && !tabStops[col]) col += step
    }
    moveToCol(col)
  }

  fun setTabStop() {
    tabStops[cursorCol] = true
  }

  fun clearTabStops(all: Boolean) {
    if (all) tabStops.fill(false) else tabStops[cursorCol] = false
  }

  fun saveCursor() {
    val saved = SavedCursor(cursorCol, cursorRow, style, originMode, lineDrawing.copyOf())
    if (isAlternate) savedAlternate = saved else savedPrimary = saved
  }

  fun restoreCursor() {
    val saved = if (isAlternate) savedAlternate else savedPrimary
    originMode = saved?.origin ?: false
    style = saved?.style ?: VtStyle.DEFAULT
    val graphics = saved?.graphics ?: BooleanArray(2)
    graphics.copyInto(lineDrawing)
    cursorCol = (saved?.col ?: 0).coerceIn(0, cols - 1)
    cursorRow = (saved?.row ?: 0).coerceIn(0, rows - 1)
    wrapPending = false
  }

  // Screen

  fun setAlternate(on: Boolean, clear: Boolean) {
    if (on && clear) alternate = newRows()
    if (isAlternate == on) return
    isAlternate = on
    scrollback = 0
    wrapPending = false
  }

  fun setScrollRegion(first: Int, last: Int) {
    val end = last.coerceIn(0, rows - 1)
    if (first < 0 || first >= end) return
    top = first
    bottom = end
    moveTo(0, 0)
  }

  fun scrollUp(count: Int) {
    repeat(minOf(count, bottom - top + 1)) {
      val removed = lines.removeAt(top)
      lines.add(bottom, VtLine(cols, style.erased()))
      if (!isAlternate && top == 0) pushHistory(removed)
    }
  }

  fun scrollDown(count: Int) {
    repeat(minOf(count, bottom - top + 1)) {
      lines.removeAt(bottom)
      lines.add(top, VtLine(cols, style.erased()))
    }
  }

  private fun pushHistory(removed: VtLine) {
    history.addLast(removed)
    if (scrollback > 0) scrollback += 1
    if (history.size > HISTORY_ROWS) {
      history.removeFirst()
      droppedRows += 1
    }
    scrollback = scrollback.coerceAtMost(history.size)
  }

  fun insertLines(count: Int) = inRegionFromCursor { scrollDown(count) }

  fun deleteLines(count: Int) = inRegionFromCursor {
    repeat(minOf(count, bottom - top + 1)) {
      lines.removeAt(top)
      lines.add(bottom, VtLine(cols, style.erased()))
    }
  }

  private fun inRegionFromCursor(edit: () -> Unit) {
    if (cursorRow !in top..bottom) return
    val first = top
    top = cursorRow
    edit()
    top = first
    carriageReturn()
  }

  fun insertCells(count: Int) {
    line.shift(cursorCol, count.coerceIn(1, cols - cursorCol), style.erased())
    wrapPending = false
  }

  fun deleteCells(count: Int) {
    line.shift(cursorCol, -count.coerceIn(1, cols - cursorCol), style.erased())
    wrapPending = false
  }

  fun eraseCells(count: Int) = eraseInLine(cursorCol, cursorCol + count.coerceIn(1, cols - cursorCol))

  /** EL: 0 to the end of the line, 1 to the cursor, 2 the whole line. */
  fun eraseLine(mode: Int) {
    when (mode) {
      0 -> eraseInLine(cursorCol, cols)
      1 -> eraseInLine(0, cursorCol + 1)
      2 -> eraseInLine(0, cols)
    }
  }

  private fun eraseInLine(from: Int, untilExclusive: Int) {
    line.splitWideAt(from)
    if (untilExclusive < cols) line.splitWideAt(untilExclusive)
    line.clear(from, untilExclusive, style.erased())
    if (untilExclusive >= cols) line.wrapped = false
    wrapPending = false
  }

  /** ED: 0 below, 1 above, 2 everything, 3 the scrollback. */
  fun eraseDisplay(mode: Int) {
    when (mode) {
      0 -> {
        eraseLine(0)
        for (row in cursorRow + 1 until rows) lines[row] = VtLine(cols, style.erased())
      }
      1 -> {
        eraseLine(1)
        for (row in 0 until cursorRow) lines[row] = VtLine(cols, style.erased())
      }
      2 -> for (row in 0 until rows) lines[row] = VtLine(cols, style.erased())
      3 -> {
        droppedRows += history.size
        history.clear()
        scrollback = 0
      }
    }
    wrapPending = false
  }

  /** DECALN fills the screen with E. */
  fun fillWithE() {
    top = 0
    bottom = rows - 1
    for (row in lines) for (col in 0 until cols) row.set(col, "E", VtStyle.DEFAULT)
    moveTo(0, 0)
  }

  fun reset() {
    primary = newRows()
    alternate = newRows()
    droppedRows += history.size
    history.clear()
    savedPrimary = null
    savedAlternate = null
    isAlternate = false
    top = 0
    bottom = rows - 1
    tabStops = defaultTabs(cols)
    style = VtStyle.DEFAULT
    cursorVisible = true
    cursorStyle = CURSOR_BLOCK
    cursorBlinking = false
    autoWrap = true
    insertMode = false
    lineDrawing.fill(false)
    activeCharset = 0
    scrollback = 0
    originMode = false
    programModes = TerminalModes.ALTERNATE_SCROLL
  }

  /** Keeps the cursor's row on screen. Rows that no longer fit go to the scrollback; text is not reflowed. */
  fun resize(newCols: Int, newRows: Int) {
    if (newCols == cols && newRows == rows) return
    for (row in primary) row.resize(newCols)
    for (row in alternate) row.resize(newCols)
    for (row in history) row.resize(newCols)
    val primaryRow = if (isAlternate) savedPrimary?.row ?: 0 else cursorRow
    val shift = fitRows(primary, primaryRow, newRows, newCols, keepsHistory = true)
    val alternateShift = fitRows(alternate, if (isAlternate) cursorRow else 0, newRows, newCols, keepsHistory = false)
    savedPrimary = savedPrimary?.let { SavedCursor(it.col, it.row + shift, it.style, it.origin, it.graphics) }
    cursorRow = (cursorRow + if (isAlternate) alternateShift else shift).coerceIn(0, newRows - 1)
    cursorCol = cursorCol.coerceIn(0, newCols - 1)
    cols = newCols
    rows = newRows
    top = 0
    bottom = rows - 1
    tabStops = defaultTabs(cols)
    wrapPending = false
    scrollback = scrollback.coerceAtMost(history.size)
  }

  private fun fitRows(target: MutableList<VtLine>, cursor: Int, count: Int, width: Int, keepsHistory: Boolean): Int {
    var shift = 0
    while (target.size > count) {
      if (cursor + shift < target.size - 1) {
        target.removeAt(target.lastIndex)
      } else {
        val removed = target.removeAt(0)
        if (keepsHistory) pushHistory(removed)
        shift -= 1
      }
    }
    while (target.size < count) {
      if (keepsHistory && history.isNotEmpty()) {
        target.add(0, history.removeLast())
        shift += 1
      } else {
        target.add(VtLine(width))
      }
    }
    return shift
  }

  // Viewport and text

  /** Positive scrolls toward the newest output. The alternate screen has no scrollback. */
  fun scrollViewport(delta: Int) {
    if (isAlternate) return
    scrollback = (scrollback.toLong() - delta).coerceIn(0L, history.size.toLong()).toInt()
  }

  fun viewportLine(row: Int): VtLine {
    val index = history.size - scrollback + row
    return if (!isAlternate && index < history.size) history[index] else lines[if (isAlternate) row else index - history.size]
  }

  /** A row number that stays with its text while output scrolls. */
  fun absoluteRow(viewportRow: Int): Long =
    if (isAlternate) viewportRow.toLong() else droppedRows + history.size - scrollback + viewportRow

  val firstAbsoluteRow: Long get() = if (isAlternate) 0L else droppedRows
  val lastAbsoluteRow: Long get() = if (isAlternate) rows - 1L else droppedRows + history.size + rows - 1

  fun absoluteLine(row: Long): VtLine? {
    if (row !in firstAbsoluteRow..lastAbsoluteRow) return null
    if (isAlternate) return alternate[row.toInt()]
    val index = (row - droppedRows).toInt()
    return if (index < history.size) history[index] else primary[index - history.size]
  }

  companion object {
    const val CURSOR_BAR = 0
    const val CURSOR_BLOCK = 1
    const val CURSOR_UNDERLINE = 2
    private const val HISTORY_ROWS = 2000
    private const val MAX_CLUSTER_CHARS = 32

    private fun defaultTabs(cols: Int) = BooleanArray(cols) { it > 0 && it % 8 == 0 }
  }
}

/** DEC special graphics, which ncurses programs such as htop draw boxes with. */
internal object DecLineDrawing {
  private const val GLYPHS = "◆▒␉␌␍␊°±␤␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·"

  fun map(codePoint: Int): Int = if (codePoint in 0x60..0x7E) GLYPHS[codePoint - 0x60].code else codePoint
}
