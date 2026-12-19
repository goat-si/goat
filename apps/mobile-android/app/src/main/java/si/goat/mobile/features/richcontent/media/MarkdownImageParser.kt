package si.goat.mobile.features.richcontent.media

import java.util.Locale
import kotlin.math.min

/**
 * Markdown image syntax detection (`![alt](src "title")`, angle-bracket `<src>`, inline code span
 * skipping, SVG detection, standalone vs inline paragraph detection) and RN display size math.
 *
 * Parity references:
 * - RN `components/markdown/markdownImageSize.ts`
 * - RN `components/markdown/MarkdownImage.tsx`
 */

const val MARKDOWN_IMAGE_MAX_WIDTH: Float = 480f
const val MARKDOWN_IMAGE_MAX_HEIGHT: Float = 480f

/** A single Markdown image reference (`![alt](source "title")`). */
data class MarkdownImageRef(
    val source: String,
    val alt: String,
    val title: String?,
)

/** Computed display box in dp for a Markdown image (`markdownImageSize.ts`). */
data class MarkdownImageDisplaySize(
    val width: Float,
    val height: Float,
)

internal data class ParsedMarkdownImageMatch(
    val ref: MarkdownImageRef,
    val range: IntRange,
)

private val SVG_EXTENSION_REGEX = Regex("""\.svg(?:[?#]|$)""", RegexOption.IGNORE_CASE)
private val SVG_OPEN_TAG_REGEX = Regex(
    """<svg\b([^>]*)>""",
    setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
)
private val SVG_ATTR_REGEX = Regex(
    """\b(width|height|viewBox)\s*=\s*(?:"([^"]*)"|'([^']*)')""",
    RegexOption.IGNORE_CASE,
)
private val SVG_NUMBER_REGEX = Regex("""^\s*(\d+(?:\.\d+)?)(?:px)?\s*$""")

/**
 * Extracts all Markdown images (`![alt](src)`, `![alt](src "title")`, angle-bracket `<src>`) from [paragraph],
 * skipping inline code spans.
 */
fun parseMarkdownImages(paragraph: String): List<MarkdownImageRef> =
    parseMarkdownImageMatches(paragraph).map { it.ref }

/**
 * Returns true when [paragraph] consists solely of one or more Markdown images separated only by whitespace
 * (a standalone image block rather than inline prose mixed with an image).
 */
fun isStandaloneMarkdownImage(paragraph: String): Boolean {
    val matches = parseMarkdownImageMatches(paragraph)
    if (matches.isEmpty()) return false
    var cursor = 0
    for (match in matches) {
        if (paragraph.substring(cursor, match.range.first).isNotBlank()) return false
        cursor = match.range.last + 1
    }
    return paragraph.substring(cursor).isBlank()
}

internal fun parseMarkdownImageMatches(paragraph: String): List<ParsedMarkdownImageMatch> {
    if (!paragraph.contains("![")) return emptyList()
    val results = mutableListOf<ParsedMarkdownImageMatch>()
    val length = paragraph.length
    var i = 0
    while (i < length) {
        val ch = paragraph[i]
        if (ch == '\\' && i + 1 < length) {
            i += 2
            continue
        }
        if (ch == '`') {
            var tickCount = 0
            while (i + tickCount < length && paragraph[i + tickCount] == '`') tickCount++
            val closing = findClosingBackticks(paragraph, i + tickCount, tickCount)
            if (closing >= 0) {
                i = closing + tickCount
                continue
            }
            i += tickCount
            continue
        }
        if (ch == '!' && i + 1 < length && paragraph[i + 1] == '[') {
            val parsed = tryParseMarkdownImageAt(paragraph, i)
            if (parsed != null) {
                results += parsed
                i = parsed.range.last + 1
                continue
            }
        }
        i++
    }
    return results
}

private fun findClosingBackticks(text: String, start: Int, count: Int): Int {
    var i = start
    while (i < text.length) {
        if (text[i] == '`') {
            var run = 0
            while (i + run < text.length && text[i + run] == '`') run++
            if (run == count) return i
            i += run
        } else {
            i++
        }
    }
    return -1
}

private fun tryParseMarkdownImageAt(text: String, start: Int): ParsedMarkdownImageMatch? {
    val length = text.length
    val altBuilder = StringBuilder()
    var i = start + 2
    var bracketDepth = 1
    while (i < length && bracketDepth > 0) {
        val c = text[i]
        if (c == '\\' && i + 1 < length) {
            altBuilder.append(text[i + 1])
            i += 2
            continue
        }
        if (c == '[') {
            bracketDepth++
            altBuilder.append(c)
        } else if (c == ']') {
            bracketDepth--
            if (bracketDepth > 0) altBuilder.append(c)
        } else {
            altBuilder.append(c)
        }
        i++
    }
    if (bracketDepth != 0 || i >= length || text[i] != '(') return null
    i++ // consume '('

    while (i < length && text[i].isWhitespace()) i++
    if (i >= length) return null

    val srcBuilder = StringBuilder()
    if (text[i] == '<') {
        i++
        var closedAngle = false
        while (i < length) {
            val c = text[i]
            if (c == '\n' || c == '\r') return null
            if (c == '\\' && i + 1 < length) {
                srcBuilder.append(text[i + 1])
                i += 2
                continue
            }
            if (c == '>') {
                closedAngle = true
                i++
                break
            }
            srcBuilder.append(c)
            i++
        }
        if (!closedAngle) return null
    } else {
        var parenDepth = 0
        while (i < length) {
            val c = text[i]
            if (c.isWhitespace() || c.code < 0x20) break
            if (c == '\\' && i + 1 < length) {
                srcBuilder.append(text[i + 1])
                i += 2
                continue
            }
            if (c == '(') {
                parenDepth++
                srcBuilder.append(c)
            } else if (c == ')') {
                if (parenDepth == 0) break
                parenDepth--
                srcBuilder.append(c)
            } else {
                srcBuilder.append(c)
            }
            i++
        }
    }

    val source = srcBuilder.toString().trim()
    if (source.isEmpty()) return null

    while (i < length && text[i].isWhitespace()) i++
    if (i >= length) return null

    var title: String? = null
    if (text[i] == '"' || text[i] == '\'' || text[i] == '(') {
        val openQuote = text[i]
        val closeQuote = if (openQuote == '(') ')' else openQuote
        i++
        val titleBuilder = StringBuilder()
        var closedTitle = false
        while (i < length) {
            val c = text[i]
            if (c == '\\' && i + 1 < length) {
                titleBuilder.append(text[i + 1])
                i += 2
                continue
            }
            if (c == closeQuote) {
                closedTitle = true
                i++
                break
            }
            titleBuilder.append(c)
            i++
        }
        if (!closedTitle) return null
        title = titleBuilder.toString()
        while (i < length && text[i].isWhitespace()) i++
    }

    if (i >= length || text[i] != ')') return null
    return ParsedMarkdownImageMatch(
        ref = MarkdownImageRef(source = source, alt = altBuilder.toString(), title = title),
        range = start..i,
    )
}

/** True when [source] points to an SVG file or `data:image/svg+xml` URI (`MarkdownImage.tsx:417, 474`). */
fun isSvgImageSource(source: String): Boolean {
    val trimmed = source.trim().let {
        if (it.startsWith("<") && it.endsWith(">") && it.length >= 2) it.substring(1, it.length - 1).trim() else it
    }
    return trimmed.startsWith("data:image/svg+xml", ignoreCase = true) || SVG_EXTENSION_REGEX.containsMatchIn(trimmed)
}

/** RN `resolveMarkdownImageDisplaySize` (`markdownImageSize.ts:32-55`). */
fun resolveMarkdownImageDisplaySize(
    sourceWidth: Float,
    sourceHeight: Float,
    availableWidth: Float,
): MarkdownImageDisplaySize? {
    if (
        !sourceWidth.isFinite() || !sourceHeight.isFinite() || !availableWidth.isFinite() ||
        sourceWidth <= 0f || sourceHeight <= 0f || availableWidth <= 0f
    ) {
        return null
    }
    val scale = min(
        min(1f, availableWidth / sourceWidth),
        min(MARKDOWN_IMAGE_MAX_WIDTH / sourceWidth, MARKDOWN_IMAGE_MAX_HEIGHT / sourceHeight),
    )
    return MarkdownImageDisplaySize(
        width = sourceWidth * scale,
        height = sourceHeight * scale,
    )
}

/** Parses intrinsic width/height or `viewBox` from an `<svg>` opening tag (`markdownImageSize.ts:8-30`). */
fun resolveSvgIntrinsicSize(svgXml: String): MarkdownImageDisplaySize? {
    val match = SVG_OPEN_TAG_REGEX.find(svgXml) ?: return null
    val attrs = mutableMapOf<String, String>()
    for (attr in SVG_ATTR_REGEX.findAll(match.groupValues[1])) {
        val key = attr.groupValues[1].lowercase(Locale.US)
        val value = attr.groupValues[2].ifEmpty { attr.groupValues[3] }
        attrs[key] = value
    }
    val width = attrs["width"]?.let { SVG_NUMBER_REGEX.matchEntire(it)?.groupValues?.get(1)?.toFloatOrNull() }
    val height = attrs["height"]?.let { SVG_NUMBER_REGEX.matchEntire(it)?.groupValues?.get(1)?.toFloatOrNull() }
    if (width != null && height != null && width.isFinite() && height.isFinite() && width > 0f && height > 0f) {
        return MarkdownImageDisplaySize(width, height)
    }
    val viewBox = attrs["viewbox"]?.trim()?.split(Regex("[\\s,]+"))?.mapNotNull { it.toFloatOrNull() }.orEmpty()
    if (viewBox.size == 4 && viewBox[2] > 0f && viewBox[3] > 0f) {
        return MarkdownImageDisplaySize(viewBox[2], viewBox[3])
    }
    return null
}

/** Fallback text shown when a Markdown image cannot render or has no active host scope. */
fun markdownImageFallbackLabel(image: MarkdownImageRef, defaultLabel: String): String {
    val alt = image.alt.trim()
    if (alt.isNotEmpty()) return alt
    val title = image.title?.trim().orEmpty()
    if (title.isNotEmpty()) return title
    val cleanSource = image.source.trim().substringBefore('?').substringBefore('#')
    val baseName = cleanSource.substringAfterLast('/').substringAfterLast('\\').trim()
    return baseName.ifEmpty { defaultLabel }
}
