package si.goat.mobile.terminal

/** Modes a program turned on, as [TerminalNativeBridge.nativeModes] reports them (kMode* in goat_terminal_jni.cpp). */
object TerminalModes {
  const val ALTERNATE_SCREEN = 1 shl 0

  /** The program reads the mouse: DEC 1000, 1002 or 1003. Mode 9 (X10) reports no wheel, so it does not count. */
  const val MOUSE = 1 shl 1
  const val MOUSE_UTF8 = 1 shl 2
  const val MOUSE_SGR = 1 shl 3
  const val MOUSE_URXVT = 1 shl 4
  const val MOUSE_SGR_PIXELS = 1 shl 5

  /** DEC 1007: on the alternate screen the wheel becomes arrow keys. On unless a program turns it off. */
  const val ALTERNATE_SCROLL = 1 shl 6

  /** DECCKM: arrow keys are sent as ESC O. */
  const val CURSOR_KEYS = 1 shl 7
}

/** Turns a swipe into what the running program scrolls by, as a desktop terminal does with the wheel. */
internal class TerminalScrollEncoder {
  private var wheelRows = 0

  /**
   * What to send for a swipe over [rows] rows (positive: toward newer text) with the finger at a cell counted from 0.
   * Null when no program takes the scroll and the terminal's own history moves instead.
   */
  @Suppress("LongParameterList")
  fun encode(modes: Int, rows: Int, col: Int, row: Int, cellWidth: Int, cellHeight: Int): String? = when {
    modes and TerminalModes.MOUSE != 0 -> {
      wheelRows += rows
      val notches = wheelRows / ROWS_PER_NOTCH
      wheelRows -= notches * ROWS_PER_NOTCH
      wheel(modes, if (notches < 0) WHEEL_UP else WHEEL_DOWN, col, row, cellWidth, cellHeight).repeat(kotlin.math.abs(notches))
    }
    modes and TerminalModes.ALTERNATE_SCREEN == 0 -> null
    modes and TerminalModes.ALTERNATE_SCROLL == 0 -> ""
    else -> {
      val prefix = if (modes and TerminalModes.CURSOR_KEYS != 0) "\u001BO" else "\u001B["
      (prefix + if (rows < 0) 'A' else 'B').repeat(kotlin.math.abs(rows))
    }
  }

  @Suppress("LongParameterList")
  private fun wheel(modes: Int, button: Int, col: Int, row: Int, cellWidth: Int, cellHeight: Int): String = when {
    modes and TerminalModes.MOUSE_SGR_PIXELS != 0 ->
      "\u001B[<$button;${col * cellWidth + cellWidth / 2 + 1};${row * cellHeight + cellHeight / 2 + 1}M"
    modes and TerminalModes.MOUSE_SGR != 0 -> "\u001B[<$button;${col + 1};${row + 1}M"
    modes and TerminalModes.MOUSE_URXVT != 0 -> "\u001B[${button + LEGACY_OFFSET};${col + 1};${row + 1}M"
    else -> {
      // The oldest form has one character per number. Past ASCII only the UTF-8 mode says how it is written.
      val last = if (modes and TerminalModes.MOUSE_UTF8 != 0) LAST_UTF8_CELL else LAST_ASCII_CELL
      fun part(cell: Int) = Char(LEGACY_OFFSET + (cell + 1).coerceAtMost(last))
      "\u001B[M" + Char(LEGACY_OFFSET + button) + part(col) + part(row)
    }
  }

  private companion object {
    const val WHEEL_UP = 64
    const val WHEEL_DOWN = 65
    const val LEGACY_OFFSET = 32
    const val LAST_ASCII_CELL = 95
    const val LAST_UTF8_CELL = 2015

    /** Programs move about three lines per notch, so the text keeps pace with the finger. */
    const val ROWS_PER_NOTCH = 3
  }
}
