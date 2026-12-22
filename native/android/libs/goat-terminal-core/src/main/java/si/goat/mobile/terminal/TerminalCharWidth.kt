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

  /** Symbols below U+1F300 that are drawn as emoji by default (Unicode Emoji_Presentation), as first and last pairs. */
  private val EMOJI = intArrayOf(
    0x231A, 0x231B, 0x23E9, 0x23EC, 0x23F0, 0x23F0, 0x23F3, 0x23F3, 0x25FD, 0x25FE, 0x2614, 0x2615, 0x2648, 0x2653,
    0x267F, 0x267F, 0x2693, 0x2693, 0x26A1, 0x26A1, 0x26AA, 0x26AB, 0x26BD, 0x26BE, 0x26C4, 0x26C5, 0x26CE, 0x26CE,
    0x26D4, 0x26D4, 0x26EA, 0x26EA, 0x26F2, 0x26F3, 0x26F5, 0x26F5, 0x26FA, 0x26FA, 0x26FD, 0x26FD, 0x2705, 0x2705,
    0x270A, 0x270B, 0x2728, 0x2728, 0x274C, 0x274C, 0x274E, 0x274E, 0x2753, 0x2755, 0x2757, 0x2757, 0x2795, 0x2797,
    0x27B0, 0x27B0, 0x27BF, 0x27BF, 0x2B1B, 0x2B1C, 0x2B50, 0x2B50, 0x2B55, 0x2B55, 0x1F004, 0x1F004, 0x1F0CF, 0x1F0CF,
    0x1F18E, 0x1F18E, 0x1F191, 0x1F19A, 0x1F200, 0x1F265, 0x1F7E0, 0x1F7EB, 0x1FA70, 0x1FAFF,
  )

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
      codePoint in 0x20000..0x3FFFD ||
      (codePoint in 0x231A..0x1FAFF && (EMOJI.indices step 2).any { codePoint in EMOJI[it]..EMOJI[it + 1] })
}
