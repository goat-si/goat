package expo.modules.goatthreadfeed

data class MarkdownRun(
  val kind: Kind, val text: String, val url: String? = null,
  val bold: Boolean = false, val italic: Boolean = false, val strike: Boolean = false,
) {
  enum class Kind(val wire: String) { TEXT("text"), CODE("code"), LINK("link"), IMAGE("image"), MATH("math") }
}

sealed class MarkdownBlock {
  data class Paragraph(val runs: List<MarkdownRun>) : MarkdownBlock()
  data class Heading(val level: Int, val runs: List<MarkdownRun>) : MarkdownBlock()
  data class Code(val lang: String, val code: String, val open: Boolean) : MarkdownBlock()
  data class Quote(val runs: List<MarkdownRun>) : MarkdownBlock()
  data class ListBlock(val ordered: Boolean, val start: Int, val items: List<List<MarkdownRun>>) : MarkdownBlock()
  object Rule : MarkdownBlock()
}

/**
 * The feed's markdown subset; the same grammar as the Swift `FeedMarkdown` (`tests/fixtures/markdown.json`).
 */
object FeedMarkdown {
  // The cache and block parser must agree about blank lines inside fences.
  internal data class Fence(val marker: Char, val width: Int, val lang: String) {
    fun closes(open: Fence) = marker == open.marker && width >= open.width && lang.isEmpty()
  }

  internal fun fenceOf(line: String): Fence? = fenceOf(line, 0, line.length)

  internal fun fenceOf(text: String, start: Int, end: Int): Fence? {
    var indent = start
    val maxIndent = minOf(end, start + 4)
    while (indent < maxIndent && text[indent] == ' ') indent++
    if (indent - start > 3 || indent >= end) return null
    val marker = text[indent]
    if (marker != '`' && marker != '~') return null
    var markerEnd = indent + 1
    while (markerEnd < end && text[markerEnd] == marker) markerEnd++
    val width = markerEnd - indent
    if (width < 3) return null
    var langStart = markerEnd
    while (langStart < end && (text[langStart] == ' ' || text[langStart] == '\t')) langStart++
    var langEnd = end
    while (langEnd > langStart && (text[langEnd - 1] == ' ' || text[langEnd - 1] == '\t')) langEnd--
    if (marker == '`') {
      for (i in langStart until langEnd) {
        if (text[i] == '`') return null
      }
    }
    val lang = if (langStart == langEnd) "" else text.substring(langStart, langEnd)
    return Fence(marker, width, lang)
  }

  internal fun isBlankLine(text: String, start: Int, end: Int): Boolean {
    var i = start
    while (i < end) {
      val c = text[i]
      if (c != ' ' && c != '\t') return false
      i++
    }
    return true
  }

  private class ListState(val ordered: Boolean, val start: Int, val items: MutableList<String>)

  private fun joinLines(lines: ArrayList<String>): String =
    if (lines.size == 1) lines[0] else lines.joinToString("\n")

  fun parse(source: String): List<MarkdownBlock> {
    val text = if (source.indexOf('\r') >= 0) source.replace("\r\n", "\n") else source
    val blocks = ArrayList<MarkdownBlock>()
    var paragraph: ArrayList<String>? = null
    var quote: ArrayList<String>? = null
    var list: ListState? = null
    var fence: Fence? = null
    var fenceLines: ArrayList<String>? = null
    var indented: ArrayList<String>? = null

    fun flush() {
      val ind = indented
      if (ind != null && ind.isNotEmpty()) {
        blocks.add(MarkdownBlock.Code("", joinLines(ind), false))
        ind.clear()
      }
      val para = paragraph
      if (para != null && para.isNotEmpty()) {
        blocks.add(MarkdownBlock.Paragraph(inline(joinLines(para))))
        para.clear()
      }
      val q = quote
      if (q != null && q.isNotEmpty()) {
        blocks.add(MarkdownBlock.Quote(inline(joinLines(q))))
        q.clear()
      }
      list?.let {
        val parsedItems = ArrayList<List<MarkdownRun>>(it.items.size)
        for (item in it.items) parsedItems.add(inline(item))
        blocks.add(MarkdownBlock.ListBlock(it.ordered, it.start, parsedItems))
      }
      list = null
    }

    var lineStart = 0
    val len = text.length
    while (true) {
      val nl = text.indexOf('\n', lineStart)
      val lineEnd = if (nl < 0) len else nl
      val firstChar = if (lineStart < lineEnd) text[lineStart] else '\u0000'
      val maybeFence = firstChar == '`' || firstChar == '~' || firstChar == ' '
      val marker = if (maybeFence) fenceOf(text, lineStart, lineEnd) else null
      if (fence != null) {
        if (marker?.closes(fence) == true) {
          val fl = fenceLines
          blocks.add(MarkdownBlock.Code(fence.lang, if (fl == null || fl.isEmpty()) "" else joinLines(fl), false))
          fence = null
          fl?.clear()
        } else {
          val fl = fenceLines ?: ArrayList<String>().also { fenceLines = it }
          fl.add(text.substring(lineStart, lineEnd))
        }
      } else if (
        list == null &&
        (paragraph == null || paragraph!!.isEmpty()) &&
        (quote == null || quote!!.isEmpty()) &&
        (firstChar == '\t' || (firstChar == ' ' && lineEnd - lineStart >= 4 &&
          text[lineStart + 1] == ' ' && text[lineStart + 2] == ' ' && text[lineStart + 3] == ' '))
      ) {
        val ind = indented ?: ArrayList<String>().also { indented = it }
        ind.add(text.substring(lineStart + if (firstChar == '\t') 1 else 4, lineEnd))
      } else {
        if (indented != null && indented!!.isNotEmpty()) flush()
        if (marker != null) {
          flush()
          fence = marker
        } else if (lineStart == lineEnd || ((firstChar == ' ' || firstChar == '\t') && isBlankLine(text, lineStart, lineEnd))) {
          flush()
        } else if (firstChar == '#' && tryHeading(text, lineStart, lineEnd, blocks, ::flush)) {
          // handled
        } else if ((firstChar == '-' || firstChar == '*' || firstChar == '_' || firstChar == ' ' || firstChar == '\t') &&
          isRule(text, lineStart, lineEnd)
        ) {
          flush()
          blocks.add(MarkdownBlock.Rule)
        } else if (firstChar == '>') {
          if ((paragraph != null && paragraph!!.isNotEmpty()) || list != null) {
            val existingQuote = quote
            val held = if (existingQuote != null && existingQuote.isNotEmpty()) ArrayList(existingQuote) else null
            existingQuote?.clear()
            flush()
            if (held != null) {
              val q = quote ?: ArrayList<String>().also { quote = it }
              q.addAll(held)
            }
          }
          var innerStart = lineStart + 1
          if (innerStart < lineEnd && text[innerStart] == ' ') innerStart++
          val q = quote ?: ArrayList<String>().also { quote = it }
          q.add(text.substring(innerStart, lineEnd))
        } else {
          val maybeList = firstChar == '-' || firstChar == '*' || firstChar == '+' || firstChar == ' ' || (firstChar in '0'..'9')
          val item = if (maybeList) listItem(text, lineStart, lineEnd) else null
          if (item != null) {
            val current = list
            if (current != null && current.ordered == item.first) {
              current.items.add(item.third)
            } else {
              flush()
              list = ListState(item.first, item.second, mutableListOf(item.third))
            }
          } else {
            val current = list
            if (current != null) {
              val lastIdx = current.items.size - 1
              current.items[lastIdx] = current.items[lastIdx] + "\n" + text.substring(lineStart, lineEnd)
            } else {
              if (quote != null && quote!!.isNotEmpty()) flush()
              val para = paragraph ?: ArrayList<String>().also { paragraph = it }
              para.add(text.substring(lineStart, lineEnd))
            }
          }
        }
      }
      if (nl < 0) break
      lineStart = nl + 1
    }
    fence?.let {
      val fl = fenceLines
      blocks.add(MarkdownBlock.Code(it.lang, if (fl == null || fl.isEmpty()) "" else joinLines(fl), true))
    }
    flush()
    return blocks
  }

  private inline fun tryHeading(
    text: String,
    start: Int,
    end: Int,
    blocks: ArrayList<MarkdownBlock>,
    flush: () -> Unit,
  ): Boolean {
    var i = start
    val maxHashes = minOf(end, start + 7)
    while (i < maxHashes && text[i] == '#') i++
    val hashes = i - start
    if (hashes !in 1..6 || i >= end || text[i] != ' ') return false
    var bodyStart = i + 1
    while (bodyStart < end && (text[bodyStart] == ' ' || text[bodyStart] == '\t')) bodyStart++
    var bodyEnd = end
    while (bodyEnd > bodyStart && (text[bodyEnd - 1] == ' ' || text[bodyEnd - 1] == '\t')) bodyEnd--
    flush()
    blocks.add(MarkdownBlock.Heading(hashes, inline(text.substring(bodyStart, bodyEnd))))
    return true
  }

  private fun isRule(text: String, start: Int, end: Int): Boolean {
    var s = start
    while (s < end && (text[s] == ' ' || text[s] == '\t')) s++
    var e = end
    while (e > s && (text[e - 1] == ' ' || text[e - 1] == '\t')) e--
    if (e - s < 3) return false
    val first = text[s]
    if (first != '-' && first != '*' && first != '_') return false
    var i = s + 1
    while (i < e) {
      if (text[i] != first) return false
      i++
    }
    return true
  }

  private fun listItem(text: String, start: Int, end: Int): Triple<Boolean, Int, String>? {
    var s = start
    while (s < end && text[s] == ' ') s++
    if (s >= end) return null
    val c = text[s]
    if (c == '-' || c == '*' || c == '+') {
      if (s + 1 >= end || text[s + 1] != ' ') return null
      var bodyStart = s + 2
      while (bodyStart < end && (text[bodyStart] == ' ' || text[bodyStart] == '\t')) bodyStart++
      var bodyEnd = end
      while (bodyEnd > bodyStart && (text[bodyEnd - 1] == ' ' || text[bodyEnd - 1] == '\t')) bodyEnd--
      return Triple(false, 1, text.substring(bodyStart, bodyEnd))
    }
    if (c !in '0'..'9') return null
    var dEnd = s
    val maxDigits = minOf(end, s + 10)
    var num = 0
    while (dEnd < maxDigits && text[dEnd] in '0'..'9') {
      num = num * 10 + (text[dEnd] - '0')
      dEnd++
    }
    val digits = dEnd - s
    if (digits !in 1..9 || dEnd + 1 >= end) return null
    val punct = text[dEnd]
    if ((punct != '.' && punct != ')') || text[dEnd + 1] != ' ') return null
    var bodyStart = dEnd + 2
    while (bodyStart < end && (text[bodyStart] == ' ' || text[bodyStart] == '\t')) bodyStart++
    var bodyEnd = end
    while (bodyEnd > bodyStart && (text[bodyEnd - 1] == ' ' || text[bodyEnd - 1] == '\t')) bodyEnd--
    return Triple(true, num, text.substring(bodyStart, bodyEnd))
  }

  // Keep the CJK ranges in sync with goat2-client-markdown's inline flanking rules.
  private fun cjk(c: Int) = when (c) {
    in 0x1100..0x11ff, in 0x2e80..0x2fdf, in 0x3000..0x318f, in 0x31a0..0x9fff,
    in 0xa960..0xa97f, in 0xac00..0xd7ff, in 0xf900..0xfaff, in 0xfe30..0xfe4f,
    in 0xff00..0xffef, in 0x20000..0x3ffff -> true
    else -> false
  }

  private fun punctuation(c: Int) = when (Character.getType(c).toByte()) {
    Character.DASH_PUNCTUATION, Character.START_PUNCTUATION, Character.END_PUNCTUATION,
    Character.CONNECTOR_PUNCTUATION, Character.OTHER_PUNCTUATION, Character.INITIAL_QUOTE_PUNCTUATION,
    Character.FINAL_QUOTE_PUNCTUATION, Character.MATH_SYMBOL, Character.CURRENCY_SYMBOL,
    Character.MODIFIER_SYMBOL, Character.OTHER_SYMBOL -> true
    else -> false
  }

  private fun runEnd(text: String, at: Int): Int {
    val ch = text[at]
    var end = at + 1
    while (end < text.length && text[end] == ch) end++
    return end
  }

  private const val MASK_EMPH = 1
  private const val MASK_TICK = 2
  private const val MASK_BRACKET = 4
  private const val MASK_DOLLAR = 8
  private const val MASK_BACKSLASH = 16
  private const val MASK_LT = 32
  private const val MASK_ANY_END = MASK_TICK or MASK_BRACKET or MASK_DOLLAR or MASK_BACKSLASH or MASK_LT

  private fun scanInlineMask(text: String): Int {
    var mask = 0
    var i = 0
    val len = text.length
    while (i < len) {
      when (text[i]) {
        '*', '_', '~' -> mask = mask or MASK_EMPH
        '`' -> mask = mask or MASK_TICK
        '[' -> mask = mask or MASK_BRACKET
        '$' -> mask = mask or MASK_DOLLAR
        '\\' -> mask = mask or MASK_BACKSLASH
        '<' -> mask = mask or MASK_LT
      }
      i++
    }
    return mask
  }

  // Index opaque spans before matching emphasis. Even a long series of failed openers
  // only visits each character a bounded number of times.
  private fun inlineEnds(text: String, mask: Int): Map<Int, Int> {
    val ends = HashMap<Int, Int>()
    val hasTick = (mask and MASK_TICK) != 0
    var previous: HashMap<Int, Int>? = null
    // Code has priority over math. A backslash inside a span is literal,
    // so index all runs before skipping escapes in the prose pass.
    if (hasTick) {
      val prev = HashMap<Int, Int>()
      previous = prev
      var tick = 0
      while (tick < text.length) {
        if (text[tick] != '`') { tick++; continue }
        val end = runEnd(text, tick)
        prev.put(end - tick, tick)?.let { ends[it] = tick }
        tick = end
      }
    }
    if ((mask and (MASK_DOLLAR or MASK_BACKSLASH or MASK_BRACKET)) != 0) {
      previous?.clear()
      var labels: ArrayList<Int>? = null
      var parens: ArrayList<Int>? = null
      var math: HashMap<Char, MutableList<Int>>? = null
      var i = 0
      val len = text.length
      while (i < len) {
        val ch = text[i]
        if (ch == '`') {
          val end = runEnd(text, i)
          i = (ends[i] ?: i) + (end - i)
          continue
        }
        if (ch == '$') {
          val end = runEnd(text, i)
          val prev = previous ?: HashMap<Int, Int>().also { previous = it }
          prev.put(end - i, i)?.let { ends[it] = i }
          i = end
          continue
        }
        when (ch) {
          '\\' -> {
            if (i + 1 < len) {
              when (val next = text[i + 1]) {
                '(' -> {
                  val m = math ?: HashMap<Char, MutableList<Int>>().also { math = it }
                  m.getOrPut(')') { ArrayList() }.add(i)
                }
                '[' -> {
                  val m = math ?: HashMap<Char, MutableList<Int>>().also { math = it }
                  m.getOrPut(']') { ArrayList() }.add(i)
                }
                ')', ']' -> math?.get(next)?.removeLastOrNull()?.let { ends[it] = i + 1 }
              }
            }
            i += 2
            continue
          }
          '[' -> {
            val l = labels ?: ArrayList<Int>().also { labels = it }
            l.add(i)
          }
          ']' -> labels?.let { if (it.isNotEmpty()) ends[it.removeAt(it.lastIndex)] = i }
          '(' -> {
            val p = parens ?: ArrayList<Int>().also { parens = it }
            p.add(i)
          }
          ')' -> parens?.let { if (it.isNotEmpty()) ends[it.removeAt(it.lastIndex)] = i }
          '\n' -> { labels?.clear(); parens?.clear() }
          ' ', '\t' -> parens?.clear()
        }
        i++
      }
    }

    // Tags, quoted attributes, angle autolinks and matching raw HTML elements.
    if ((mask and MASK_LT) != 0) {
      var tags: HashMap<String, MutableList<Int>>? = null
      var i = 0
      val len = text.length
      while (i + 1 < len) {
        val nextCh = text[i + 1]
        if (text[i] != '<' || !(nextCh.isLetter() || nextCh == '/' || nextCh == '!' || nextCh == '?')) { i++; continue }
        val start = i++
        val closing = text[i] == '/'
        if (closing) i++
        val name = i
        while (i < len && (text[i].isLetterOrDigit() || text[i] == '-')) i++
        val tag = if (i > name) text.substring(name, i).lowercase() else ""
        var quote: Char? = null
        while (i < len) {
          val c = text[i]
          if (quote != null) { if (c == quote) quote = null }
          else if (c == '"' || c == '\'') quote = c
          else if (c == '>') break
          i++
        }
        if (i == len) break
        ends[start] = i
        if (tag.isNotEmpty()) {
          val t = tags ?: HashMap<String, MutableList<Int>>().also { tags = it }
          val stack = t.getOrPut(tag) { ArrayList() }
          if (closing && stack.isNotEmpty()) ends[stack.removeAt(stack.lastIndex)] = i
          else if (!closing && text[i - 1] != '/') stack.add(start)
        }
        i++
      }
    }
    return ends
  }

  private fun delimiterMarker(ch: Char, width: Int): String = when (ch) {
    '*' -> when (width) { 1 -> "*"; 2 -> "**"; else -> "***" }
    '_' -> when (width) { 1 -> "_"; 2 -> "__"; else -> "___" }
    else -> "~~"
  }

  private data class Token(
    val start: Int, val end: Int, val run: MarkdownRun? = null, val marker: String = "", var delta: Int = 0,
  )

  private val sigil by lazy { Regex("""(?:loop|cxc-loop|goat:[\w-]+|[A-Z_][A-Z0-9_]+)(?:\s+[a-zA-Z]+)*""") }

  private fun formula(text: String, start: Int, end: Int, width: Int): Boolean {
    if (end - start !in (2 * width + 1)..(4096 + 2 * width)) return false
    val body = text.substring(start + width, end - width)
    if (body.isBlank() || body.contains('`') || body.startsWith("**") || body.startsWith("__") || body.startsWith("~~")) return false
    if (width == 2) return true
    val after = text.getOrNull(end)
    return !body.first().isWhitespace() && !body.last().isWhitespace() && '\n' !in body &&
      !(after != null && (after in 'a'..'z' || after in 'A'..'Z' || after in '0'..'9' || after == '_')) &&
      !sigil.matches(body)
  }

  fun inline(text: String): List<MarkdownRun> {
    if (text.isEmpty()) return emptyList()
    val mask = scanInlineMask(text)
    if ((mask and (MASK_EMPH or MASK_TICK or MASK_BRACKET or MASK_DOLLAR or MASK_BACKSLASH)) == 0) {
      return listOf(MarkdownRun(MarkdownRun.Kind.TEXT, text))
    }
    val ends = if ((mask and MASK_ANY_END) != 0) inlineEnds(text, mask) else emptyMap()
    var tokens: ArrayList<Token>? = null
    var pending: ArrayList<Int>? = null
    var openers: HashMap<String, MutableList<Int>>? = null
    val len = text.length

    fun delimiter(start: Int, end: Int) {
      val ch = text[start]
      val width = end - start
      if (width > 3 || (ch == '~' && width != 2)) return
      val before = if (start > 0) text.codePointBefore(start) else 32
      val after = if (end < len) text.codePointAt(end) else 32
      val bw = Character.isWhitespace(before) || Character.isSpaceChar(before)
      val aw = Character.isWhitespace(after) || Character.isSpaceChar(after)
      val bp = punctuation(before)
      val ap = punctuation(after)
      val left = !aw && (!ap || bw || bp || cjk(before))
      val right = !bw && (!bp || aw || ap || cjk(after))
      val canOpen = left && (ch != '_' || !right || bp || (cjk(before) && ap))
      val canClose = right && (ch != '_' || !left || ap || (cjk(after) && bp))
      if (!canClose && !canOpen) return
      val mark = delimiterMarker(ch, width)
      val open = openers?.get(mark)?.lastOrNull()
      if (canClose && open != null) {
        val tokList = tokens!!
        val pendList = pending!!
        val openMap = openers!!
        // Discard crossing openers. Every pending token is pushed and popped at most once.
        while (pendList.isNotEmpty() && pendList.last() >= open) {
          val stack = openMap.getValue(tokList[pendList.removeAt(pendList.lastIndex)].marker)
          stack.removeAt(stack.lastIndex)
        }
        tokList[open].delta = 1
        tokList.add(Token(start, end, marker = mark, delta = -1))
      } else if (canOpen) {
        val tokList = tokens ?: ArrayList<Token>().also { tokens = it }
        val pendList = pending ?: ArrayList<Int>().also { pending = it }
        val openMap = openers ?: HashMap<String, MutableList<Int>>().also { openers = it }
        openMap.getOrPut(mark) { ArrayList() }.add(tokList.size)
        pendList.add(tokList.size)
        tokList.add(Token(start, end, marker = mark))
      }
    }

    var at = 0
    while (at < len) {
      val c = text[at]
      if (c == '\\' && at + 1 < len) {
        val close = ends[at]
        if (close != null) {
          if (formula(text, at, close + 1, 2)) {
            val list = tokens ?: ArrayList<Token>().also { tokens = it }
            list.add(Token(at, close + 1, MarkdownRun(MarkdownRun.Kind.MATH, text.substring(at, close + 1))))
          }
          at = close + 1
          continue
        }
        val next = text[at + 1]
        at = if (next == '*' || next == '_' || next == '~' || next == '`') runEnd(text, at + 1) else at + 2
        continue
      }
      if (c == '<' && ends.isNotEmpty()) {
        val close = ends[at]
        if (close != null) { at = close + 1; continue }
      }
      if (c == '`' || c == '$') {
        val end = runEnd(text, at)
        val close = ends[at]
        if (close == null) { at = end; continue }
        val next = close + end - at
        if (c == '`') {
          val tokList = tokens ?: ArrayList<Token>().also { tokens = it }
          tokList.add(Token(at, next, MarkdownRun(MarkdownRun.Kind.CODE, text.substring(end, close))))
        } else if (end - at <= 2 && formula(text, at, next, end - at)) {
          val list = tokens ?: ArrayList<Token>().also { tokens = it }
          list.add(Token(at, next, MarkdownRun(MarkdownRun.Kind.MATH, text.substring(at, next))))
        } else if (text[close - 1].isWhitespace() || (!text.startsWith("**", end) && !text.startsWith("__", end) &&
          !text.startsWith("~~", end) && !text.substring(end, close).contains('`'))) {
          // A price or skill before a real opener must not consume that opener.
          at = end
          continue
        }
        at = next
        continue
      }
      if (c == '[' || (c == '!' && at + 1 < len && text[at + 1] == '[')) {
        val bracket = if (c == '!') at + 1 else at
        val label = ends[bracket]
        if (label != null && label + 1 < len && text[label + 1] == '(') {
          val close = ends[label + 1]
          if (close != null) {
            val kind = if (c == '!') MarkdownRun.Kind.IMAGE else MarkdownRun.Kind.LINK
            val tokList = tokens ?: ArrayList<Token>().also { tokens = it }
            tokList.add(Token(at, close + 1, MarkdownRun(kind, text.substring(bracket + 1, label), text.substring(label + 2, close))))
            at = close + 1
            continue
          }
        }
      }
      if ((c == ':' && text.startsWith("://", at)) || ((c == 'w' || c == 'W') && text.startsWith("www.", at, ignoreCase = true))) {
        while (at < len) {
          val u = text[at]
          if (u.isWhitespace() || u == '<' || u == '>') break
          at++
        }
        continue
      }
      if (c == '*' || c == '_' || c == '~') {
        val end = runEnd(text, at)
        delimiter(at, end)
        at = end
      } else at++
    }

    val tokList = tokens
    if (tokList == null || tokList.isEmpty()) {
      return listOf(MarkdownRun(MarkdownRun.Kind.TEXT, text))
    }

    val runs = ArrayList<MarkdownRun>(tokList.size + 1)
    var bold = 0
    var italic = 0
    var strike = 0
    var plain = 0
    fun emit(run: MarkdownRun) {
      if (bold > 0 || italic > 0 || strike > 0) {
        runs.add(run.copy(bold = bold > 0, italic = italic > 0, strike = strike > 0))
      } else {
        runs.add(run)
      }
    }
    for (token in tokList) {
      if (token.run == null && token.delta == 0) continue
      if (plain < token.start) emit(MarkdownRun(MarkdownRun.Kind.TEXT, text.substring(plain, token.start)))
      if (token.run != null) emit(token.run)
      else if (token.marker == "~~") strike += token.delta
      else {
        if (token.marker.length >= 2) bold += token.delta
        if (token.marker.length != 2) italic += token.delta
      }
      plain = token.end
    }
    if (plain < len) emit(MarkdownRun(MarkdownRun.Kind.TEXT, text.substring(plain)))
    return runs
  }
}

/**
 * Re-parses only the text after the last blank line outside a fence (streaming costs the open tail).
 * Exact re-hits return in O(1); streaming appends advance line scanning incrementally and assemble
 * immutable `ConcatList` snapshots without copying settled blocks.
 */
class MarkdownCache {
  private class ConcatList(
    private val stable: ArrayList<MarkdownBlock>,
    private val stableCount: Int,
    private val tail: List<MarkdownBlock>,
  ) : AbstractList<MarkdownBlock>() {
    override val size: Int get() = stableCount + tail.size
    override fun get(index: Int): MarkdownBlock =
      if (index < stableCount) stable[index] else tail[index - stableCount]
  }

  private var lastRawSource: String? = null
  private var lastNormalized: String = ""
  private var verifiedAppendPrev: String? = null
  private var verifiedAppendNext: String? = null
  private var stableLength: Int = 0
  // Append-only for its lifetime; replaced with a fresh ArrayList on prefix reset so prior ConcatList snapshots stay immutable.
  private var stableBlocksList = ArrayList<MarkdownBlock>()
  private var tailScanPos: Int = 0
  private var tailOpenFence: FeedMarkdown.Fence? = null
  private var openFenceBodyStart: Int = -1
  private var tailPrefixBlocks: List<MarkdownBlock> = emptyList()
  private var tailPrefixEmitted: Boolean = false

  var blocks: List<MarkdownBlock> = emptyList()
    private set

  /** Leading blocks of the last `update` that are identical to the previous update's output. */
  var unchangedPrefix = 0
    private set

  /**
   * Records a proven exact append (`nextSource = prevSource + delta`) from `FeedTextLaneDelta.Append`
   * so the immediately following `update(nextSource)` verifies prefix identity in O(1) instead of O(L).
   */
  internal fun markExactAppend(prevSource: String, nextSource: String) {
    if (prevSource === lastRawSource) {
      verifiedAppendPrev = prevSource
      verifiedAppendNext = nextSource
    }
  }

  fun update(source: String): List<MarkdownBlock> {
    val prevRaw = lastRawSource
    val exactAppendVerified = prevRaw != null && source === verifiedAppendNext && prevRaw === verifiedAppendPrev
    verifiedAppendPrev = null
    verifiedAppendNext = null
    if (prevRaw != null && (source === prevRaw || (source.length == prevRaw.length && source == prevRaw))) {
      unchangedPrefix = blocks.size
      return blocks
    }

    val prevBlocksSize = blocks.size
    val prevStableSize = stableBlocksList.size

    // Fast incremental append path when the raw string strictly extends prevRaw with no CR interaction.
    if (
      prevRaw != null &&
      source.length > prevRaw.length &&
      (exactAppendVerified || source.regionMatches(0, prevRaw, 0, prevRaw.length)) &&
      !(prevRaw.isNotEmpty() && prevRaw[prevRaw.length - 1] == '\r') &&
      !containsCr(source, prevRaw.length, source.length)
    ) {
      val text = if (lastNormalized === prevRaw) source else lastNormalized + source.substring(prevRaw.length)
      val hadBoundaryBefore = stableLength
      val stayedInSameFence = advanceIncrementalTail(text)
      val tailBlocks = buildTailBlocks(text)
      val prefixStable = if (stayedInSameFence && stableLength == hadBoundaryBefore && tailPrefixEmitted) {
        prevStableSize + tailPrefixBlocks.size
      } else {
        prevStableSize
      }
      unchangedPrefix = minOf(prefixStable, prevBlocksSize)
      if (tailOpenFence != null && openFenceBodyStart >= 0) {
        tailPrefixEmitted = true
      } else {
        tailPrefixEmitted = false
      }
      lastRawSource = source
      lastNormalized = text
      blocks = makeBlocksView(tailBlocks)
      return blocks
    }

    // Full / CR / non-append path.
    val text = if (source.indexOf('\r') >= 0) source.replace("\r\n", "\n") else source
    if (stableLength > 0 && (text.length < stableLength || !text.regionMatches(0, lastNormalized, 0, stableLength))) {
      stableLength = 0
      stableBlocksList = ArrayList()
    }
    val stableBeforeRescan = stableBlocksList.size
    tailScanPos = stableLength
    tailOpenFence = null
    openFenceBodyStart = -1
    tailPrefixBlocks = emptyList()
    tailPrefixEmitted = false

    advanceIncrementalTail(text)
    val tailBlocks = buildTailBlocks(text)
    unchangedPrefix = minOf(stableBeforeRescan, prevBlocksSize)
    tailPrefixEmitted = tailOpenFence != null && openFenceBodyStart >= 0
    lastRawSource = source
    lastNormalized = text
    blocks = makeBlocksView(tailBlocks)
    return blocks
  }

  private fun makeBlocksView(tailBlocks: List<MarkdownBlock>): List<MarkdownBlock> {
    val stableCount = stableBlocksList.size
    if (stableCount == 0) return tailBlocks
    if (tailBlocks.isEmpty()) return ConcatList(stableBlocksList, stableCount, emptyList())
    return ConcatList(stableBlocksList, stableCount, tailBlocks)
  }

  /**
   * Scans newly completed `\n`-terminated lines starting from `tailScanPos`.
   * Returns true iff an already-open fence remained open across every newly completed line.
   */
  private fun advanceIncrementalTail(text: String): Boolean {
    val initialFence = tailOpenFence
    val initialBodyStart = openFenceBodyStart
    var pos = tailScanPos
    val len = text.length
    var pendingBoundary = -1
    var pendingFenceStart = -1
    var fence = tailOpenFence
    var bodyStart = openFenceBodyStart

    while (pos < len) {
      val nl = text.indexOf('\n', pos)
      if (nl < 0) break
      val marker = FeedMarkdown.fenceOf(text, pos, nl)
      if (fence != null) {
        if (marker != null && marker.closes(fence)) {
          fence = null
          bodyStart = -1
          pendingFenceStart = -1
        }
      } else if (marker != null) {
        fence = marker
        bodyStart = nl + 1
        pendingFenceStart = pos
      } else if (FeedMarkdown.isBlankLine(text, pos, nl)) {
        pendingBoundary = nl + 1
        pendingFenceStart = -1
      }
      pos = nl + 1
    }

    tailScanPos = pos
    if (pendingBoundary > stableLength) {
      val settled = text.substring(stableLength, pendingBoundary)
      stableBlocksList.addAll(FeedMarkdown.parse(settled))
      stableLength = pendingBoundary
      tailPrefixBlocks = emptyList()
      tailPrefixEmitted = false
    }

    val stayedInSameFence = initialFence != null && initialBodyStart >= 0 && fence === initialFence && bodyStart == initialBodyStart
    tailOpenFence = fence
    openFenceBodyStart = bodyStart
    if (fence != null && bodyStart >= 0) {
      if (!stayedInSameFence) {
        val fenceStart = if (pendingFenceStart >= stableLength) pendingFenceStart else stableLength
        tailPrefixBlocks = if (fenceStart > stableLength) {
          FeedMarkdown.parse(text.substring(stableLength, fenceStart))
        } else {
          emptyList()
        }
        tailPrefixEmitted = false
      }
    } else {
      tailPrefixBlocks = emptyList()
      tailPrefixEmitted = false
    }
    return stayedInSameFence
  }

  private fun buildTailBlocks(text: String): List<MarkdownBlock> {
    val fence = tailOpenFence
    if (fence != null && openFenceBodyStart >= 0) {
      val closeMarker = FeedMarkdown.fenceOf(text, tailScanPos, text.length)
      val closed = closeMarker != null && closeMarker.closes(fence)
      val codeText = if (closed) {
        if (tailScanPos > openFenceBodyStart) text.substring(openFenceBodyStart, tailScanPos - 1) else ""
      } else {
        text.substring(openFenceBodyStart)
      }
      val codeBlock = MarkdownBlock.Code(fence.lang, codeText, !closed)
      if (tailPrefixBlocks.isEmpty()) return listOf(codeBlock)
      val combined = ArrayList<MarkdownBlock>(tailPrefixBlocks.size + 1)
      combined.addAll(tailPrefixBlocks)
      combined.add(codeBlock)
      return combined
    }
    if (stableLength >= text.length) return emptyList()
    return FeedMarkdown.parse(text.substring(stableLength))
  }

  private fun containsCr(s: String, start: Int, end: Int): Boolean {
    var i = start
    while (i < end) {
      if (s[i] == '\r') return true
      i++
    }
    return false
  }

  companion object {
    /** Length up to and including the last blank line that is outside a code fence. */
    fun lastStableBoundary(text: String): Int {
      var fence: FeedMarkdown.Fence? = null
      var boundary = 0
      var lineStart = 0
      val len = text.length
      while (lineStart < len) {
        val nl = text.indexOf('\n', lineStart)
        if (nl < 0) break
        val marker = FeedMarkdown.fenceOf(text, lineStart, nl)
        if (marker != null) {
          if (fence == null) fence = marker
          else if (marker.closes(fence)) fence = null
        } else if (fence == null && FeedMarkdown.isBlankLine(text, lineStart, nl)) {
          boundary = nl + 1
        }
        lineStart = nl + 1
      }
      return boundary
    }
  }
}
