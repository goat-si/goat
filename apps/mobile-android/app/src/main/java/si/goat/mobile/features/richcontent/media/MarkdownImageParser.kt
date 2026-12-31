package si.goat.mobile.features.richcontent.media

import java.util.Locale
import kotlin.math.min
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
import si.goat.mobile.features.richcontent.markdown.findSvgOpenTagAttributes
import si.goat.mobile.features.richcontent.markdown.findSvgSizeAttributes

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
private val SVG_NUMBER_REGEX = Regex("""^\s*(\d+(?:\.\d+)?)(?:px)?\s*$""")

/** Every image of [paragraph] outside code, in order. None without the Rust core, where nothing may load. */
internal fun parseMarkdownImageMatches(paragraph: String): List<ParsedMarkdownImageMatch> {
    if (!paragraph.contains("![")) return emptyList()
    return DirectRichMarkdownUniFfi.findImagesOrNull(paragraph).orEmpty().map { image ->
        ParsedMarkdownImageMatch(
            ref = MarkdownImageRef(source = image.source, alt = image.alt, title = image.title),
            range = image.span.utf16Start.toInt() until image.span.utf16End.toInt(),
        )
    }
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
    // Linear scans (MarkdownLinearScanners.kt) in place of <svg\b([^>]*)> and the attribute regex, which rescanned to
    // the end from every start on an unterminated tag or quote.
    val openTag = findSvgOpenTagAttributes(svgXml) ?: return null
    val attrs = mutableMapOf<String, String>()
    for (attr in findSvgSizeAttributes(openTag)) {
        attrs[attr.name.lowercase(Locale.US)] = attr.value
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
