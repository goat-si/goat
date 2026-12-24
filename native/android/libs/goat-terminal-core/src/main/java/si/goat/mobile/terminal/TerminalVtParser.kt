package si.goat.mobile.terminal

/** Reads terminal output byte by byte, across chunk borders, and applies it to a [TerminalVtScreen]. */
@Suppress("TooManyFunctions")
internal class TerminalVtParser(
  private val screen: TerminalVtScreen,
  /** The theme color an OSC 10, 11 or 12 query asks for, as 0xRRGGBB. */
  private val themeColor: (code: Int) -> Int,
) {
  private enum class State { GROUND, ESCAPE, ESCAPE_ARGUMENT, CSI, OSC, STRING }

  private var state = State.GROUND
  private val params = StringBuilder()
  private var intermediate = 0.toChar()
  private var stringEscape = false
  private var utf8Remaining = 0
  private var utf8Value = 0
  private var utf8Minimum = 0
  private var lastPrinted = 0
  private val replies = StringBuilder()

  /** Applies [bytes] and returns what the terminal answers to the queries in them. */
  fun feed(bytes: ByteArray): ByteArray {
    for (byte in bytes) decode(byte.toInt() and 0xFF)
    val answer = replies.toString().toByteArray(Charsets.UTF_8)
    replies.setLength(0)
    return answer
  }

  private fun decode(byte: Int) {
    if (utf8Remaining > 0) {
      if (byte and 0xC0 == 0x80) {
        utf8Value = (utf8Value shl 6) or (byte and 0x3F)
        utf8Remaining -= 1
        if (utf8Remaining == 0) accept(validCodePoint(utf8Value))
        return
      }
      utf8Remaining = 0
      accept(REPLACEMENT)
    }
    when {
      byte < 0x80 -> accept(byte)
      byte in 0xC2..0xDF -> startSequence(byte and 0x1F, 1, 0x80)
      byte in 0xE0..0xEF -> startSequence(byte and 0x0F, 2, 0x800)
      byte in 0xF0..0xF4 -> startSequence(byte and 0x07, 3, 0x10000)
      else -> accept(REPLACEMENT)
    }
  }

  private fun startSequence(value: Int, remaining: Int, minimum: Int) {
    utf8Value = value
    utf8Remaining = remaining
    utf8Minimum = minimum
  }

  private fun validCodePoint(value: Int): Int =
    if (value < utf8Minimum || value > 0x10FFFF || value in 0xD800..0xDFFF) REPLACEMENT else value

  private fun accept(code: Int) {
    if (state == State.OSC || state == State.STRING) {
      acceptString(code)
      return
    }
    when {
      code == ESC -> startEscape()
      code == CAN || code == SUB -> state = State.GROUND
      code < 0x20 -> control(code)
      code == 0x7F -> Unit
      else -> when (state) {
        State.GROUND -> {
          if (code >= 0xA0 || code < 0x80) {
            lastPrinted = code
            screen.print(code)
          }
        }
        State.ESCAPE -> escape(code)
        State.ESCAPE_ARGUMENT -> escapeArgument(code)
        else -> csi(code)
      }
    }
  }

  private fun startEscape() {
    state = State.ESCAPE
    params.setLength(0)
    intermediate = 0.toChar()
    stringEscape = false
  }

  private fun control(code: Int) {
    when (code) {
      0x08 -> screen.backspace()
      0x09 -> screen.tab(1)
      0x0A, 0x0B, 0x0C -> screen.lineFeed()
      0x0D -> screen.carriageReturn()
      0x0E -> screen.activeCharset = 1
      0x0F -> screen.activeCharset = 0
    }
  }

  private fun escape(code: Int) {
    state = State.GROUND
    when (code.toChar()) {
      '[' -> state = State.CSI
      ']' -> state = State.OSC
      'P', 'X', '^', '_' -> state = State.STRING
      '(', ')', '*', '+', '#', '%', ' ' -> {
        intermediate = code.toChar()
        state = State.ESCAPE_ARGUMENT
      }
      '7' -> screen.saveCursor()
      '8' -> screen.restoreCursor()
      'D' -> screen.lineFeed()
      'E' -> {
        screen.carriageReturn()
        screen.lineFeed()
      }
      'H' -> screen.setTabStop()
      'M' -> screen.reverseLineFeed()
      'c' -> screen.reset()
    }
  }

  private fun escapeArgument(code: Int) {
    state = State.GROUND
    when (intermediate) {
      '(' -> screen.lineDrawing[0] = code == '0'.code
      ')' -> screen.lineDrawing[1] = code == '0'.code
      '#' -> if (code == '8'.code) screen.fillWithE()
      else -> Unit
    }
  }

  private fun acceptString(code: Int) {
    when {
      code == BEL -> endString()
      stringEscape && code == '\\'.code -> endString()
      code == ESC -> stringEscape = true
      stringEscape -> {
        // An escape that does not end the string starts a new sequence.
        startEscape()
        accept(code)
      }
      code == CAN || code == SUB -> state = State.GROUND
      state == State.OSC && params.length < MAX_STRING_CHARS -> params.appendCodePoint(code)
    }
  }

  private fun endString() {
    val osc = state == State.OSC
    state = State.GROUND
    stringEscape = false
    if (!osc) return
    val code = params.substring(0, params.indexOf(";").coerceAtLeast(0)).toIntOrNull() ?: return
    // OSC 8 ; parameters ; address. An empty address ends the link.
    if (code == 8) screen.style = screen.style.withLink(params.split(";", limit = 3).getOrNull(2)?.ifEmpty { null })
    if (code in 10..12 && params.endsWith(";?")) {
      val rgb = themeColor(code)
      val channels = listOf(rgb shr 16, rgb shr 8, rgb).joinToString("/") { part ->
        (part and 0xFF).toString(16).padStart(2, '0').repeat(2)
      }
      replies.append("\u001B]$code;rgb:$channels\u001B\\")
    }
  }

  private fun csi(code: Int) {
    val char = code.toChar()
    when (code) {
      in 0x30..0x3F -> if (params.length < MAX_PARAM_CHARS) params.append(char)
      in 0x20..0x2F -> intermediate = char
      in 0x40..0x7E -> {
        state = State.GROUND
        dispatch(char)
      }
      else -> state = State.GROUND
    }
  }

  private fun dispatch(final: Char) {
    val marker = params.firstOrNull()?.takeIf { it in '<'..'?' }
    val body = if (marker == null) params.toString() else params.substring(1)
    when {
      marker == '?' && final == 'h' -> numbers(body).forEach { setPrivateMode(it, true) }
      marker == '?' && final == 'l' -> numbers(body).forEach { setPrivateMode(it, false) }
      marker == '>' && final == 'c' -> replies.append("\u001B[>1;10;0c")
      marker == '?' && (final == 'J' || final == 'K') -> erase(final, numbers(body).first())
      marker != null -> Unit
      intermediate == ' ' && final == 'q' -> setCursorStyle(numbers(body).first())
      intermediate == '!' && final == 'p' -> softReset()
      intermediate != 0.toChar() -> Unit
      final == 'm' -> screen.style = TerminalVtSgr.apply(body, screen.style).withLink(screen.style.link)
      else -> dispatchPlain(final, numbers(body))
    }
  }

  private fun numbers(body: String): List<Int> = body.split(';').map { it.substringBefore(':').toIntOrNull() ?: 0 }

  @Suppress("CyclomaticComplexMethod")
  private fun dispatchPlain(final: Char, values: List<Int>) {
    val first = values[0]
    val count = first.coerceAtLeast(1)
    val second = values.getOrElse(1) { 0 }
    when (final) {
      '@' -> screen.insertCells(count)
      'A', 'k' -> screen.moveBy(0, -count)
      'B', 'e' -> screen.moveBy(0, count)
      'C', 'a' -> screen.moveBy(count, 0)
      'D', 'j' -> screen.moveBy(-count, 0)
      'E' -> {
        screen.moveBy(0, count)
        screen.carriageReturn()
      }
      'F' -> {
        screen.moveBy(0, -count)
        screen.carriageReturn()
      }
      'G', '`' -> screen.moveToCol(count - 1)
      'H', 'f' -> screen.moveTo(second.coerceAtLeast(1) - 1, count - 1)
      'I' -> screen.tab(count)
      'J', 'K' -> erase(final, first)
      'L' -> screen.insertLines(count)
      'M' -> screen.deleteLines(count)
      'P' -> screen.deleteCells(count)
      'S' -> screen.scrollUp(count)
      'T' -> if (values.size == 1) screen.scrollDown(count)
      'X' -> screen.eraseCells(count)
      'Z' -> screen.tab(-count)
      'b' -> if (lastPrinted != 0) repeat(count.coerceAtMost(screen.cols * screen.rows)) { screen.print(lastPrinted) }
      'c' -> if (first == 0) replies.append("\u001B[?62;22c")
      'd' -> moveToRow(count - 1)
      'g' -> if (first == 0 || first == 3) screen.clearTabStops(all = first == 3)
      'h', 'l' -> if (4 in values) screen.insertMode = final == 'h'
      'n' -> reportStatus(first)
      'r' -> screen.setScrollRegion(count - 1, if (second == 0) screen.rows - 1 else second - 1)
      's' -> screen.saveCursor()
      'u' -> screen.restoreCursor()
    }
  }

  private fun moveToRow(row: Int) {
    val col = screen.cursorCol
    screen.moveTo(col, row)
  }

  private fun erase(final: Char, mode: Int) = if (final == 'J') screen.eraseDisplay(mode) else screen.eraseLine(mode)

  private fun reportStatus(request: Int) {
    when (request) {
      5 -> replies.append("\u001B[0n")
      6 -> replies.append("\u001B[${screen.reportedRow + 1};${screen.cursorCol + 1}R")
    }
  }

  private fun setPrivateMode(mode: Int, on: Boolean) {
    when (mode) {
      1 -> screen.setMode(TerminalModes.CURSOR_KEYS, on)
      1000, 1002, 1003 -> screen.setMode(TerminalModes.MOUSE, on)
      1005 -> screen.setMode(TerminalModes.MOUSE_UTF8, on)
      1006 -> screen.setMode(TerminalModes.MOUSE_SGR, on)
      1007 -> screen.setMode(TerminalModes.ALTERNATE_SCROLL, on)
      1015 -> screen.setMode(TerminalModes.MOUSE_URXVT, on)
      1016 -> screen.setMode(TerminalModes.MOUSE_SGR_PIXELS, on)
      6 -> screen.originMode = on
      7 -> screen.autoWrap = on
      12 -> screen.cursorBlinking = on
      25 -> screen.cursorVisible = on
      47, 1047 -> screen.setAlternate(on, clear = mode == 1047)
      1048 -> if (on) screen.saveCursor() else screen.restoreCursor()
      1049 -> if (on) {
        if (!screen.isAlternate) screen.saveCursor()
        screen.setAlternate(true, clear = true)
      } else if (screen.isAlternate) {
        screen.setAlternate(false, clear = false)
        screen.restoreCursor()
      }
    }
  }

  private fun setCursorStyle(value: Int) {
    screen.cursorBlinking = value == 0 || value % 2 == 1
    screen.cursorStyle = when (value) {
      3, 4 -> TerminalVtScreen.CURSOR_UNDERLINE
      5, 6 -> TerminalVtScreen.CURSOR_BAR
      else -> TerminalVtScreen.CURSOR_BLOCK
    }
  }

  /** DECSTR. */
  private fun softReset() {
    screen.style = VtStyle.DEFAULT
    screen.cursorVisible = true
    screen.insertMode = false
    screen.autoWrap = true
    screen.lineDrawing.fill(false)
    screen.activeCharset = 0
  }

  private companion object {
    const val ESC = 0x1B
    const val BEL = 0x07
    const val CAN = 0x18
    const val SUB = 0x1A
    const val REPLACEMENT = 0xFFFD
    const val MAX_PARAM_CHARS = 256
    const val MAX_STRING_CHARS = 4096
  }
}

/** Select Graphic Rendition: colors and text attributes, with both ; and : separators. */
internal object TerminalVtSgr {
  private const val BOLD = 1 shl 0
  private const val ITALIC = 1 shl 1
  const val FAINT = 1 shl 2
  const val INVERSE = 1 shl 3
  private const val INVISIBLE = 1 shl 4
  private const val STRIKETHROUGH = 1 shl 5
  private const val OVERLINE = 1 shl 6
  private const val UNDERLINE = 1 shl 7

  fun apply(params: String, initial: VtStyle): VtStyle {
    var style = initial
    val tokens = params.split(';')
    var index = 0
    while (index < tokens.size) {
      val parts = tokens[index].split(':')
      val code = parts[0].toIntOrNull() ?: 0
      if (code == 38 || code == 48) {
        val (color, used) = if (parts.size > 1) subparameterColor(parts) to 0 else listColor(tokens, index + 1)
        if (color != null) style = if (code == 38) style.with(foreground = color) else style.with(background = color)
        index += used
      } else {
        style = attribute(code, parts.getOrNull(1), style)
      }
      index += 1
    }
    return style
  }

  /** 38;5;n and 38;2;r;g;b, with the number of extra parameters they use. */
  private fun listColor(tokens: List<String>, start: Int): Pair<Int?, Int> {
    fun value(offset: Int) = tokens.getOrNull(start + offset)?.toIntOrNull() ?: 0
    return when (tokens.getOrNull(start)?.toIntOrNull()) {
      5 -> VtColor.palette(value(1)) to 2
      2 -> VtColor.rgb(value(1), value(2), value(3)) to 4
      else -> null to 1
    }
  }

  /** 38:5:n, 38:2:r:g:b and 38:2:colorspace:r:g:b. */
  private fun subparameterColor(parts: List<String>): Int? {
    fun value(index: Int) = parts.getOrNull(index)?.toIntOrNull() ?: 0
    val first = if (parts.size >= 6) 3 else 2
    return when (value(1)) {
      5 -> VtColor.palette(value(2))
      2 -> VtColor.rgb(value(first), value(first + 1), value(first + 2))
      else -> null
    }
  }

  private fun attribute(code: Int, subparameter: String?, style: VtStyle): VtStyle {
    fun on(flag: Int) = style.with(flags = style.flags or flag)
    fun off(flag: Int) = style.with(flags = style.flags and flag.inv())
    return when (code) {
      0 -> VtStyle.DEFAULT
      1 -> on(BOLD)
      2 -> on(FAINT)
      3 -> on(ITALIC)
      4 -> if (subparameter == "0") off(UNDERLINE) else on(UNDERLINE)
      7 -> on(INVERSE)
      8 -> on(INVISIBLE)
      9 -> on(STRIKETHROUGH)
      21 -> on(UNDERLINE)
      22 -> off(BOLD or FAINT)
      23 -> off(ITALIC)
      24 -> off(UNDERLINE)
      27 -> off(INVERSE)
      28 -> off(INVISIBLE)
      29 -> off(STRIKETHROUGH)
      53 -> on(OVERLINE)
      55 -> off(OVERLINE)
      in 30..37 -> style.with(foreground = VtColor.palette(code - 30))
      39 -> style.with(foreground = VtColor.DEFAULT)
      in 40..47 -> style.with(background = VtColor.palette(code - 40))
      49 -> style.with(background = VtColor.DEFAULT)
      in 90..97 -> style.with(foreground = VtColor.palette(code - 90 + 8))
      in 100..107 -> style.with(background = VtColor.palette(code - 100 + 8))
      else -> style
    }
  }
}
