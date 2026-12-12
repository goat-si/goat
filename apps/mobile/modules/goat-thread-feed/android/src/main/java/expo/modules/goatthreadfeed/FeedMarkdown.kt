package expo.modules.goatthreadfeed

data class MarkdownRun(val kind: Kind, val text: String, val url: String? = null) {
  enum class Kind(val wire: String) { TEXT("text"), CODE("code"), BOLD("bold"), ITALIC("italic"), LINK("link"), IMAGE("image") }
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
  private const val FENCE = "\u0060\u0060\u0060"

  private class ListState(val ordered: Boolean, val start: Int, val items: MutableList<String>)

  fun parse(source: String): List<MarkdownBlock> {
    val text = source.replace("\r\n", "\n")
    val blocks = ArrayList<MarkdownBlock>()
    val paragraph = ArrayList<String>()
    val quote = ArrayList<String>()
    var list: ListState? = null
    var fenceLang: String? = null
    val fenceLines = ArrayList<String>()

    fun flush() {
      if (paragraph.isNotEmpty()) { blocks.add(MarkdownBlock.Paragraph(inline(paragraph.joinToString("\n")))); paragraph.clear() }
      if (quote.isNotEmpty()) { blocks.add(MarkdownBlock.Quote(inline(quote.joinToString("\n")))); quote.clear() }
      list?.let { blocks.add(MarkdownBlock.ListBlock(it.ordered, it.start, it.items.map(::inline))) }
      list = null
    }

    for (line in text.split("\n")) {
      if (fenceLang != null) {
        if (line.startsWith(FENCE)) {
          blocks.add(MarkdownBlock.Code(fenceLang!!, fenceLines.joinToString("\n"), false))
          fenceLang = null
          fenceLines.clear()
        } else {
          fenceLines.add(line)
        }
        continue
      }
      if (line.startsWith(FENCE)) {
        flush()
        fenceLang = line.substring(3).trim(' ', '\t')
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
    fenceLang?.let { blocks.add(MarkdownBlock.Code(it, fenceLines.joinToString("\n"), true)) }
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

  /** Inline runs; unmatched markers stay literal text. */
  fun inline(text: String): List<MarkdownRun> {
    val runs = ArrayList<MarkdownRun>()
    val plain = StringBuilder()
    fun push(run: MarkdownRun) {
      if (plain.isNotEmpty()) { runs.add(MarkdownRun(MarkdownRun.Kind.TEXT, plain.toString())); plain.setLength(0) }
      runs.add(run)
    }
    fun isWord(at: Int): Boolean = at >= 0 && at < text.length && text[at].isLetterOrDigit()
    fun bracketed(at: Int): Triple<String, String, Int>? {
      if (text[at] != '[') return null
      val close = text.indexOf(']', at + 1)
      if (close == -1 || close + 1 >= text.length || text[close + 1] != '(') return null
      val end = text.indexOf(')', close + 2)
      if (end == -1) return null
      val label = text.substring(at + 1, close)
      val url = text.substring(close + 2, end)
      if ('\n' in label || '\n' in url || ' ' in url) return null
      return Triple(label, url, end)
    }

    var at = 0
    while (at < text.length) {
      val c = text[at]
      if (c == '\u0060') {
        val end = text.indexOf('\u0060', at + 1)
        if (end > at + 1) { push(MarkdownRun(MarkdownRun.Kind.CODE, text.substring(at + 1, end))); at = end + 1; continue }
      }
      if (c == '!' && at + 1 < text.length && text[at + 1] == '[') {
        val link = bracketed(at + 1)
        if (link != null) { push(MarkdownRun(MarkdownRun.Kind.IMAGE, link.first, link.second)); at = link.third + 1; continue }
      }
      if (c == '[') {
        val link = bracketed(at)
        if (link != null) { push(MarkdownRun(MarkdownRun.Kind.LINK, link.first, link.second)); at = link.third + 1; continue }
      }
      if (c == '*' && at + 2 < text.length && text[at + 1] == '*' && text[at + 2] != ' ') {
        val end = text.indexOf("**", at + 2)
        if (end > at + 2 && text[end - 1] != ' ') { push(MarkdownRun(MarkdownRun.Kind.BOLD, text.substring(at + 2, end))); at = end + 2; continue }
      }
      if ((c == '*' || c == '_') && at + 1 < text.length && text[at + 1] != ' ' && text[at + 1] != c && !(c == '_' && isWord(at - 1))) {
        val end = text.indexOf(c, at + 1)
        if (end > at + 1 && text[end - 1] != ' ' && !(c == '_' && isWord(end + 1))) {
          push(MarkdownRun(MarkdownRun.Kind.ITALIC, text.substring(at + 1, end))); at = end + 1; continue
        }
      }
      plain.append(c)
      at++
    }
    if (plain.isNotEmpty()) runs.add(MarkdownRun(MarkdownRun.Kind.TEXT, plain.toString()))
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
      var inFence = false
      var boundary = 0
      var lineStart = 0
      var previousBlank = false
      for (index in text.indices) {
        if (text[index] != '\n') continue
        val line = text.substring(lineStart, index)
        if (line.startsWith("\u0060\u0060\u0060")) {
          inFence = !inFence
          previousBlank = false
        } else {
          val blank = line.all { it == ' ' || it == '\t' }
          if (blank && !inFence && !previousBlank) boundary = index + 1
          previousBlank = blank
        }
        lineStart = index + 1
      }
      return boundary
    }
  }
}
