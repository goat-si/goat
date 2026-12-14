package expo.modules.goatthreadfeed

data class MarkdownRun(
  val kind: Kind, val text: String, val url: String? = null,
  val bold: Boolean = false, val italic: Boolean = false, val strike: Boolean = false,
) {
  enum class Kind(val wire: String) { TEXT("text"), CODE("code"), LINK("link"), IMAGE("image") }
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

  internal fun fenceOf(line: String): Fence? {
    val indent = line.takeWhile { it == ' ' }.length
    if (indent > 3 || indent == line.length) return null
    val marker = line[indent]
    if (marker != '`' && marker != '~') return null
    var end = indent + 1
    while (end < line.length && line[end] == marker) end++
    if (end - indent < 3) return null
    val lang = line.substring(end).trim(' ', '\t')
    if (marker == '`' && '`' in lang) return null
    return Fence(marker, end - indent, lang)
  }

  private class ListState(val ordered: Boolean, val start: Int, val items: MutableList<String>)

  fun parse(source: String): List<MarkdownBlock> {
    val text = source.replace("\r\n", "\n")
    val blocks = ArrayList<MarkdownBlock>()
    val paragraph = ArrayList<String>()
    val quote = ArrayList<String>()
    var list: ListState? = null
    var fence: Fence? = null
    val fenceLines = ArrayList<String>()
    val indented = ArrayList<String>()

    fun flush() {
      if (indented.isNotEmpty()) {
        blocks.add(MarkdownBlock.Code("", indented.joinToString("\n"), false))
        indented.clear()
      }
      if (paragraph.isNotEmpty()) { blocks.add(MarkdownBlock.Paragraph(inline(paragraph.joinToString("\n")))); paragraph.clear() }
      if (quote.isNotEmpty()) { blocks.add(MarkdownBlock.Quote(inline(quote.joinToString("\n")))); quote.clear() }
      list?.let { blocks.add(MarkdownBlock.ListBlock(it.ordered, it.start, it.items.map(::inline))) }
      list = null
    }

    for (line in text.split("\n")) {
      val marker = fenceOf(line)
      if (fence != null) {
        if (marker?.closes(fence) == true) {
          blocks.add(MarkdownBlock.Code(fence.lang, fenceLines.joinToString("\n"), false))
          fence = null
          fenceLines.clear()
        } else {
          fenceLines.add(line)
        }
        continue
      }
      if (list == null && paragraph.isEmpty() && quote.isEmpty() && (line.startsWith("    ") || line.startsWith("\t"))) {
        indented.add(line.drop(if (line.first() == '\t') 1 else 4))
        continue
      }
      if (indented.isNotEmpty()) flush()
      if (marker != null) {
        flush()
        fence = marker
        continue
      }
      if (line.trim(' ', '\t').isEmpty()) { flush(); continue }
      val heading = headingOf(line)
      if (heading != null) { flush(); blocks.add(MarkdownBlock.Heading(heading.first, inline(heading.second))); continue }
      if (isRule(line)) { flush(); blocks.add(MarkdownBlock.Rule); continue }
      if (line.startsWith(">")) {
        if (paragraph.isNotEmpty() || list != null) {
          val held = ArrayList(quote)
          quote.clear()
          flush()
          quote.addAll(held)
        }
        var inner = line.substring(1)
        if (inner.startsWith(" ")) inner = inner.substring(1)
        quote.add(inner)
        continue
      }
      val item = listItem(line)
      if (item != null) {
        val current = list
        if (current != null && current.ordered == item.first) {
          current.items.add(item.third)
        } else {
          flush()
          list = ListState(item.first, item.second, mutableListOf(item.third))
        }
        continue
      }
      val current = list
      if (current != null) { current.items[current.items.size - 1] = current.items.last() + "\n" + line; continue }
      if (quote.isNotEmpty()) flush()
      paragraph.add(line)
    }
    fence?.let { blocks.add(MarkdownBlock.Code(it.lang, fenceLines.joinToString("\n"), true)) }
    flush()
    return blocks
  }

  private fun headingOf(line: String): Pair<Int, String>? {
    val hashes = line.takeWhile { it == '#' }.length
    if (hashes !in 1..6) return null
    val rest = line.substring(hashes)
    if (!rest.startsWith(" ")) return null
    return hashes to rest.trim(' ', '\t')
  }

  private fun isRule(line: String): Boolean {
    val trimmed = line.trim(' ', '\t')
    if (trimmed.length < 3) return false
    val first = trimmed[0]
    return first in "-*_" && trimmed.all { it == first }
  }

  private fun listItem(line: String): Triple<Boolean, Int, String>? {
    val body = line.trimStart(' ')
    if (body.isEmpty()) return null
    if (body[0] in "-*+") {
      val rest = body.substring(1)
      if (!rest.startsWith(" ")) return null
      return Triple(false, 1, rest.trim(' ', '\t'))
    }
    val digits = body.takeWhile { it in '0'..'9' }
    if (digits.length !in 1..9) return null
    val rest = body.substring(digits.length)
    if (rest.isEmpty() || (rest[0] != '.' && rest[0] != ')') || !rest.substring(1).startsWith(" ")) return null
    return Triple(true, digits.toInt(), rest.substring(1).trim(' ', '\t'))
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
    var end = at + 1
    while (end < text.length && text[end] == text[at]) end++
    return end
  }

  // Index opaque spans before matching emphasis. Even a long series of failed openers
  // only visits each character a bounded number of times.
  private fun inlineEnds(text: String): Map<Int, Int> {
    val ends = HashMap<Int, Int>()
    val previous = HashMap<Int, Int>()
    // Code has priority over math. A backslash inside a span is literal,
    // so index all runs before skipping escapes in the prose pass.
    var tick = 0
    while (tick < text.length) {
      if (text[tick] != '`') { tick++; continue }
      val end = runEnd(text, tick)
      previous.put(end - tick, tick)?.let { ends[it] = tick }
      tick = end
    }
    previous.clear()
    val labels = ArrayList<Int>()
    val parens = ArrayList<Int>()
    val math = HashMap<Char, MutableList<Int>>()
    var i = 0
    while (i < text.length) {
      val ch = text[i]
      if (ch == '`') {
        val end = runEnd(text, i)
        i = (ends[i] ?: i) + (end - i)
        continue
      }
      if (ch == '$') {
        val end = runEnd(text, i)
        previous.put(end - i, i)?.let { ends[it] = i }
        i = end
        continue
      }
      when (ch) {
        '\\' -> {
          when (val next = text.getOrNull(i + 1)) {
            '(' -> math.getOrPut(')') { ArrayList() }.add(i)
            '[' -> math.getOrPut(']') { ArrayList() }.add(i)
            ')', ']' -> math[next]?.removeLastOrNull()?.let { ends[it] = i + 1 }
          }
          i += 2
          continue
        }
        '[' -> labels.add(i)
        ']' -> if (labels.isNotEmpty()) ends[labels.removeAt(labels.lastIndex)] = i
        '(' -> parens.add(i)
        ')' -> if (parens.isNotEmpty()) ends[parens.removeAt(parens.lastIndex)] = i
        '\n' -> { labels.clear(); parens.clear() }
        ' ', '\t' -> parens.clear()
      }
      i++
    }

    // Tags, quoted attributes, angle autolinks and matching raw HTML elements.
    val tags = HashMap<String, MutableList<Int>>()
    i = 0
    while (i + 1 < text.length) {
      if (text[i] != '<' || !(text[i + 1].isLetter() || text[i + 1] in "/!?")) { i++; continue }
      val start = i++
      val closing = text[i] == '/'
      if (closing) i++
      val name = i
      while (i < text.length && (text[i].isLetterOrDigit() || text[i] == '-')) i++
      val tag = text.substring(name, i).lowercase()
      var quote: Char? = null
      while (i < text.length) {
        val c = text[i]
        if (quote != null) { if (c == quote) quote = null }
        else if (c == '"' || c == '\'') quote = c
        else if (c == '>') break
        i++
      }
      if (i == text.length) break
      ends[start] = i
      if (tag.isNotEmpty()) {
        val stack = tags.getOrPut(tag) { ArrayList() }
        if (closing && stack.isNotEmpty()) ends[stack.removeAt(stack.lastIndex)] = i
        else if (!closing && text[i - 1] != '/') stack.add(start)
      }
      i++
    }
    return ends
  }

  private data class Token(
    val start: Int, val end: Int, val run: MarkdownRun? = null, val marker: String = "", var delta: Int = 0,
  )

  fun inline(text: String): List<MarkdownRun> {
    if (text.isEmpty()) return emptyList()
    if (text.none { it in "*_~`[" }) return listOf(MarkdownRun(MarkdownRun.Kind.TEXT, text))
    val ends = inlineEnds(text)
    val tokens = ArrayList<Token>()
    val pending = ArrayList<Int>()
    val openers = HashMap<String, MutableList<Int>>()

    fun delimiter(start: Int, end: Int) {
      val ch = text[start]
      if (end - start > 3 || (ch == '~' && end - start != 2)) return
      val before = if (start > 0) text.codePointBefore(start) else 32
      val after = if (end < text.length) text.codePointAt(end) else 32
      val bw = Character.isWhitespace(before) || Character.isSpaceChar(before)
      val aw = Character.isWhitespace(after) || Character.isSpaceChar(after)
      val bp = punctuation(before)
      val ap = punctuation(after)
      val left = !aw && (!ap || bw || bp || cjk(before))
      val right = !bw && (!bp || aw || ap || cjk(after))
      val canOpen = left && (ch != '_' || !right || bp || (cjk(before) && ap))
      val canClose = right && (ch != '_' || !left || ap || (cjk(after) && bp))
      val mark = text.substring(start, end)
      val open = openers[mark]?.lastOrNull()
      if (canClose && open != null) {
        // Discard crossing openers. Every pending token is pushed and popped at most once.
        while (pending.isNotEmpty() && pending.last() >= open) {
          val stack = openers.getValue(tokens[pending.removeAt(pending.lastIndex)].marker)
          stack.removeAt(stack.lastIndex)
        }
        tokens[open].delta = 1
        tokens.add(Token(start, end, marker = mark, delta = -1))
      } else if (canOpen) {
        openers.getOrPut(mark) { ArrayList() }.add(tokens.size)
        pending.add(tokens.size)
        tokens.add(Token(start, end, marker = mark))
      }
    }

    var at = 0
    while (at < text.length) {
      val c = text[at]
      if (c == '\\' && at + 1 < text.length) {
        val close = ends[at]
        if (close != null) { at = close + 1; continue }
        at = if (text[at + 1] in "*_~`") runEnd(text, at + 1) else at + 2
        continue
      }
      if (c == '<' && ends.containsKey(at)) { at = ends.getValue(at) + 1; continue }
      if (c == '`' || c == '$') {
        val end = runEnd(text, at)
        val close = ends[at]
        if (close == null) { at = end; continue }
        val next = close + end - at
        if (c == '`') tokens.add(Token(at, next, MarkdownRun(MarkdownRun.Kind.CODE, text.substring(end, close))))
        at = next
        continue
      }
      if (c == '[' || (c == '!' && text.getOrNull(at + 1) == '[')) {
        val bracket = if (c == '!') at + 1 else at
        val label = ends[bracket]
        if (label != null && text.getOrNull(label + 1) == '(') {
          val close = ends[label + 1]
          if (close != null) {
            val kind = if (c == '!') MarkdownRun.Kind.IMAGE else MarkdownRun.Kind.LINK
            tokens.add(Token(at, close + 1, MarkdownRun(kind, text.substring(bracket + 1, label), text.substring(label + 2, close))))
            at = close + 1
            continue
          }
        }
      }
      if (text.startsWith("://", at) || text.startsWith("www.", at, ignoreCase = true)) {
        while (at < text.length && !text[at].isWhitespace() && text[at] !in "<>") at++
        continue
      }
      if (c in "*_~") {
        val end = runEnd(text, at)
        delimiter(at, end)
        at = end
      } else at++
    }

    val runs = ArrayList<MarkdownRun>()
    var bold = 0
    var italic = 0
    var strike = 0
    var plain = 0
    fun emit(run: MarkdownRun) {
      runs.add(run.copy(bold = bold > 0, italic = italic > 0, strike = strike > 0))
    }
    for (token in tokens) {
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
    if (plain < text.length) emit(MarkdownRun(MarkdownRun.Kind.TEXT, text.substring(plain)))
    return runs
  }
}

/** Re-parses only the text after the last blank line outside a fence (streaming costs the open tail). */
class MarkdownCache {
  private var stableText = ""
  private var stableBlocks: List<MarkdownBlock> = emptyList()
  var blocks: List<MarkdownBlock> = emptyList()
    private set
  /** Leading blocks of the last `update` that are identical to the previous update's output. */
  var unchangedPrefix = 0
    private set

  fun update(source: String): List<MarkdownBlock> {
    val text = if ('\r' in source) source.replace("\r\n", "\n") else source
    if (stableText.isNotEmpty() && !text.startsWith(stableText)) {
      stableText = ""
      stableBlocks = emptyList()
    }
    unchangedPrefix = minOf(stableBlocks.size, blocks.size)
    var tail = text.substring(stableText.length)
    val boundary = lastStableBoundary(tail)
    if (boundary > 0) {
      val settled = tail.substring(0, boundary)
      stableBlocks = stableBlocks + FeedMarkdown.parse(settled)
      stableText += settled
      tail = tail.substring(boundary)
    }
    blocks = stableBlocks + FeedMarkdown.parse(tail)
    return blocks
  }

  companion object {
    /** Length up to and including the last blank line that is outside a code fence. */
    fun lastStableBoundary(text: String): Int {
      var fence: FeedMarkdown.Fence? = null
      var boundary = 0
      var lineStart = 0
      for (index in text.indices) {
        if (text[index] != '\n') continue
        val line = text.substring(lineStart, index)
        val marker = FeedMarkdown.fenceOf(line)
        if (marker != null) {
          if (fence == null) fence = marker
          else if (marker.closes(fence)) fence = null
        } else if (fence == null && line.all { it == ' ' || it == '\t' }) {
          boundary = index + 1
        }
        lineStart = index + 1
      }
      return boundary
    }
  }
}
