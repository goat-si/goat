package si.goat.mobile.terminal

/** Terminal columns of one code point: 0 joins the cell before it, 2 covers East Asian wide text and emoji. */
internal object TerminalCharWidth {
  private const val ZERO_WIDTH_JOINER = 0x200D

  fun of(codePoint: Int): Int = when {
    codePoint < 0x300 -> 1
    joinsPrevious(codePoint) -> 0
    isWide(codePoint) -> 2
    else -> 1
  }

  fun endsWithJoiner(text: String): Boolean = text.isNotEmpty() && text.last().code == ZERO_WIDTH_JOINER

  private fun joinsPrevious(codePoint: Int): Boolean {
    if (codePoint == ZERO_WIDTH_JOINER || codePoint == 0x20E3) return true
    if (codePoint in 0xFE00..0xFE0F || codePoint in 0x1F3FB..0x1F3FF) return true
    if (codePoint in 0xE0020..0xE01EF) return true
    val type = Character.getType(codePoint)
    return type == Character.NON_SPACING_MARK.toInt() || type == Character.ENCLOSING_MARK.toInt()
  }

  private fun isWide(codePoint: Int): Boolean =
    codePoint in 0x1100..0x115F ||
      codePoint in 0x2E80..0x303E ||
      codePoint in 0x3041..0x33FF ||
      codePoint in 0x3400..0x4DBF ||
      codePoint in 0x4E00..0x9FFF ||
      codePoint in 0xA000..0xA4CF ||
      codePoint in 0xA960..0xA97C ||
      codePoint in 0xAC00..0xD7A3 ||
      codePoint in 0xF900..0xFAFF ||
      codePoint in 0xFE30..0xFE6F ||
      codePoint in 0xFF00..0xFF60 ||
      codePoint in 0xFFE0..0xFFE6 ||
      codePoint in 0x1F300..0x1F64F ||
      codePoint in 0x1F680..0x1F6FF ||
      codePoint in 0x1F900..0x1F9FF ||
      codePoint in 0x20000..0x3FFFD
}
