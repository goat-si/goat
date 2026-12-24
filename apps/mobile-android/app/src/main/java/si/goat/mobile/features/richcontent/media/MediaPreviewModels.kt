package si.goat.mobile.features.richcontent.media

import android.content.res.Resources
import si.goat.mobile.R
import si.goat.mobile.core.media.MessageAttachmentRef
import java.util.Locale

/**
 * Pure attachment classification, size formatting, collage layout and gallery index math.
 *
 * Parity references:
 * - RN `lib/filePreview.ts`, `lib/filePreviewGallery.ts`
 * - RN `features/threads/MessageAttachmentImage.tsx`, `MessageImageCollage.tsx`, `MessageAttachments.tsx`
 * - RN `features/files/AttachmentFileScreen.tsx`, `lib/attachmentDocumentPresentation.ts`
 * - `@goat2/client` `filePreview.ts`, `image.ts`, `mediaPreview.ts`, `video.ts`
 * - `@goat2/client-runtime` `attachments.ts` (`formatAttachmentSize`)
 */

private const val MIN_LONE_ASPECT_RATIO: Float = 0.6f
private const val MAX_LONE_ASPECT_RATIO: Float = 2.0f
private const val DEFAULT_LONE_ASPECT_RATIO: Float = 4f / 3f

/** Attachment preview category (`packages/goat2-client/src/shared/filePreview.ts`, `richDocuments = false`). */
enum class AttachmentPreviewKind {
    IMAGE,
    VIDEO,
    AUDIO,
    PDF,
    HTML,
    MARKDOWN,
    TEXT,
    ARCHIVE,
    SQLITE,
    UNSUPPORTED,
}

/** Rendered tab mode when an attachment supports both rendered and source views (`attachmentDocumentPresentation.ts`). */
enum class AttachmentRenderedMode {
    TABLE,
    MARKDOWN,
    HTML,
}

/** Active display mode in [AttachmentFileScreen]. */
enum class AttachmentActiveMode {
    TABLE,
    MARKDOWN,
    HTML,
    SOURCE,
}

/** Image collage arrangement (`MessageImageCollage.tsx:14-21`). */
enum class CollageLayoutMode {
    SINGLE,
    PAIR,
    TRIPLE,
    GRID,
}

private val GENERIC_MIME_TYPES: Set<String> = setOf(
    "application/octet-stream",
    "binary/octet-stream",
    "application/unknown",
    "video/mp2t",
    "video/vnd.dlna.mpeg-tts",
)

private val COLLAGE_IMAGE_MIME_TYPES: Set<String> = setOf(
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/heic",
    "image/heif",
    "image/avif",
)

private val COLLAGE_IMAGE_EXTENSIONS: Set<String> = setOf(
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "heic",
    "heif",
    "bmp",
    "avif",
)

private val WORKSPACE_IMAGE_EXTENSIONS: Set<String> = setOf(
    ".avif",
    ".bmp",
    ".gif",
    ".ico",
    ".heic",
    ".heif",
    ".jpeg",
    ".jpg",
    ".png",
    ".svg",
    ".tif",
    ".tiff",
    ".webp",
)

private val VIDEO_EXTENSIONS: Set<String> = setOf(
    ".avi",
    ".m4v",
    ".mkv",
    ".mov",
    ".mp4",
    ".ogv",
    ".webm",
)

private val AUDIO_EXTENSIONS: Set<String> = setOf(
    ".mp3",
    ".wav",
    ".ogg",
    ".oga",
    ".flac",
    ".aac",
    ".m4a",
    ".opus",
    ".aiff",
    ".webm-audio",
    ".weba",
)

private val ARCHIVE_MIME_TYPES: Set<String> = setOf(
    "application/zip",
    "application/x-zip-compressed",
    "application/java-archive",
    "application/x-java-archive",
    "application/x-tar",
    "application/gzip",
    "application/x-gzip",
    "application/x-compressed-tar",
)

private val ARCHIVE_EXTENSIONS: Set<String> = setOf(
    ".zip",
    ".jar",
    ".tar",
    ".gz",
    ".tgz",
)

private val SQLITE_MIME_TYPES: Set<String> = setOf(
    "application/vnd.sqlite3",
    "application/x-sqlite3",
    "application/x-sqlite",
)

private val SQLITE_EXTENSIONS: Set<String> = setOf(
    ".sqlite",
    ".sqlite3",
    ".db",
)

private val TEXT_EXTENSIONS_REGEX = Regex(
    """^\.(txt|log|json|jsonc|jsonl|ndjson|yaml|yml|toml|ini|conf|config|env|csv|tsv|xml|css|scss|sass|less|js|jsx|mjs|cjs|ts|tsx|mts|cts|py|pyi|rb|go|rs|swift|kt|kts|java|c|h|cc|cpp|hpp|cs|php|sh|bash|zsh|fish|sql|graphql|gql|vue|svelte|r|lua|ex|exs|erl|hs|clj|dart|diff|patch|lock|properties|gradle)$""",
)

private val EXTENSIONLESS_TEXT_NAME_REGEX = Regex(
    """^(dockerfile|makefile|gemfile|rakefile|license|readme|\.gitignore|\.gitattributes|\.editorconfig|\.env)(\.|$)""",
    RegexOption.IGNORE_CASE,
)

private val TEXT_APPLICATION_MIME_REGEX = Regex(
    """^application/(json|.*\+json|xml|.*\+xml|javascript|x-javascript|yaml|x-yaml|toml|sql)$""",
)

private val FILE_TYPE_EXTENSION_REGEX = Regex("""\.([a-z0-9]{1,8})$""", RegexOption.IGNORE_CASE)
private val PDF_EXTENSION_REGEX = Regex("""\.pdf$""", RegexOption.IGNORE_CASE)
private val HTML_EXTENSION_REGEX = Regex("""^\.html?$""")
private val MARKDOWN_EXTENSION_REGEX = Regex("""^\.(md|markdown|mdown|mkd|mdx)$""")

/** RN `formatAttachmentSize` (`packages/client-runtime/src/state/attachments.ts:213-218`). */
fun formatAttachmentSize(sizeBytes: Long): String {
    if (sizeBytes <= 0L) return "0 bytes"
    val kilobytes = maxOf(1L, (sizeBytes + 1023L) / 1024L)
    return if (kilobytes >= 1024L) {
        String.format(Locale.US, "%.1f MB", sizeBytes.toDouble() / (1024.0 * 1024.0))
    } else {
        "$kilobytes KB"
    }
}

/** RN `isPdfFile` (`apps/mobile/src/lib/filePreview.ts:7-11`). */
fun isPdfFile(name: String, mimeType: String? = null): Boolean {
    val mime = normalizeMimeType(mimeType)
    if (mime.isNotEmpty() && mime != "application/octet-stream") {
        return mime == "application/pdf"
    }
    val cleanName = name.substringBefore('?').substringBefore('#')
    return PDF_EXTENSION_REGEX.containsMatchIn(cleanName)
}

/** RN `MessageAttachments.tsx:46-48`: `"PDF"`, upper-case extension (1-8 chars), or `"File"`. */
fun attachmentFileTypeLabel(
    name: String,
    mimeType: String? = null,
    defaultFileLabel: String,
    pdfLabel: String,
): String {
    if (isPdfFile(name, mimeType)) return pdfLabel
    val ext = FILE_TYPE_EXTENSION_REGEX.find(name)?.groupValues?.get(1)
    return ext?.uppercase(Locale.US) ?: defaultFileLabel
}

fun attachmentFileTypeLabel(
    name: String,
    mimeType: String? = null,
    resources: Resources,
): String = attachmentFileTypeLabel(
    name = name,
    mimeType = mimeType,
    defaultFileLabel = resources.getString(R.string.files_type_file),
    pdfLabel = resources.getString(R.string.files_type_pdf),
)

/**
 * True when an attachment should render in the raster image collage (`MessageAttachments.tsx:222`).
 * Non-raster images (such as SVG) stay in the file list so BitmapFactory decoding never rejects them.
 */
fun isImageAttachment(name: String, mimeType: String? = null): Boolean {
    val mime = normalizeMimeType(mimeType)
    if (mime == "image/svg+xml") return false
    if (mime in COLLAGE_IMAGE_MIME_TYPES) return true
    if (mime.startsWith("image/")) return false
    if (mime.isNotEmpty() && mime !in GENERIC_MIME_TYPES) return false
    val dot = name.lastIndexOf('.')
    if (dot < 0) return false
    return name.substring(dot + 1).trim().lowercase(Locale.US) in COLLAGE_IMAGE_EXTENSIONS
}

/** RN `videoMimeType` (`packages/goat2-client/src/shared/video.ts`). */
fun isVideoAttachment(name: String, mimeType: String? = null): Boolean {
    val mime = normalizeMimeType(mimeType)
    if (mime.startsWith("video/") && mime !in GENERIC_MIME_TYPES) return true
    if (mime.isNotEmpty() && mime !in GENERIC_MIME_TYPES) return false
    return lowerExtension(name) in VIDEO_EXTENSIONS
}

/** RN `inlineFilePreviewKind` (`apps/mobile/src/lib/filePreview.ts:3-5`). */
fun inlineFilePreviewKind(name: String, mimeType: String? = null): String? =
    if (classifyAttachmentPreviewKind(name, mimeType) == AttachmentPreviewKind.AUDIO) "audio" else null

/** True when a [MessageAttachmentRef] has no openable file payload (renders as RN `MessageAttachmentUnknown`). */
fun isUnknownAttachment(attachment: MessageAttachmentRef): Boolean =
    attachment.attachmentId.isBlank() ||
        attachment.sizeBytes < 0L ||
        attachment.mimeType.trim().equals("unknown", ignoreCase = true)

/** RN `filePreviewKind(file, { richDocuments: false })` (`packages/goat2-client/src/shared/filePreview.ts:45-100`). */
fun classifyAttachmentPreviewKind(name: String, mimeType: String? = null): AttachmentPreviewKind {
    val mime = normalizeMimeType(mimeType)
    val extension = lowerExtension(name)
    val generic = mime.isEmpty() || mime in GENERIC_MIME_TYPES || mime == "text/plain"

    binaryPreviewKind(name, mime)?.let { return it }
    if (mime == "application/pdf") return AttachmentPreviewKind.PDF
    if (mime == "text/html") return AttachmentPreviewKind.HTML
    if (mime == "text/markdown" || mime == "text/x-markdown") return AttachmentPreviewKind.MARKDOWN
    if (mime.startsWith("image/")) return AttachmentPreviewKind.IMAGE
    if (mime.startsWith("video/") && !generic) return AttachmentPreviewKind.VIDEO
    if (mime.startsWith("audio/")) return AttachmentPreviewKind.AUDIO

    if (generic) {
        if (extension == ".pdf") return AttachmentPreviewKind.PDF
        if (HTML_EXTENSION_REGEX.matches(extension)) return AttachmentPreviewKind.HTML
        if (MARKDOWN_EXTENSION_REGEX.matches(extension)) return AttachmentPreviewKind.MARKDOWN
        if (extension in WORKSPACE_IMAGE_EXTENSIONS) return AttachmentPreviewKind.IMAGE
        if (extension in VIDEO_EXTENSIONS) return AttachmentPreviewKind.VIDEO
        if (extension in AUDIO_EXTENSIONS) return AttachmentPreviewKind.AUDIO
        val baseName = name.substringAfterLast('/').substringAfterLast('\\')
        if (TEXT_EXTENSIONS_REGEX.matches(extension) || EXTENSIONLESS_TEXT_NAME_REGEX.containsMatchIn(baseName)) {
            return AttachmentPreviewKind.TEXT
        }
    }

    if (mime.startsWith("text/") || TEXT_APPLICATION_MIME_REGEX.matches(mime)) {
        return AttachmentPreviewKind.TEXT
    }
    return AttachmentPreviewKind.UNSUPPORTED
}

private fun binaryPreviewKind(name: String, mime: String): AttachmentPreviewKind? {
    if (mime in SQLITE_MIME_TYPES) return AttachmentPreviewKind.SQLITE
    if (mime in ARCHIVE_MIME_TYPES) return AttachmentPreviewKind.ARCHIVE
    if (mime.isNotEmpty() && mime !in GENERIC_MIME_TYPES && mime != "text/plain") return null
    val ext = lowerExtension(name)
    return when {
        ext in SQLITE_EXTENSIONS -> AttachmentPreviewKind.SQLITE
        ext in ARCHIVE_EXTENSIONS -> AttachmentPreviewKind.ARCHIVE
        else -> null
    }
}

/** RN `attachmentDocumentPresentation` (`apps/mobile/src/lib/attachmentDocumentPresentation.ts`). */
fun resolveAttachmentPresentation(
    kind: AttachmentPreviewKind,
    hasTable: Boolean,
    rendered: Boolean,
): Pair<AttachmentRenderedMode?, AttachmentActiveMode> {
    val renderedMode = when {
        hasTable -> AttachmentRenderedMode.TABLE
        kind == AttachmentPreviewKind.MARKDOWN -> AttachmentRenderedMode.MARKDOWN
        kind == AttachmentPreviewKind.HTML -> AttachmentRenderedMode.HTML
        else -> null
    }
    val activeMode = if (rendered && renderedMode != null) {
        when (renderedMode) {
            AttachmentRenderedMode.TABLE -> AttachmentActiveMode.TABLE
            AttachmentRenderedMode.MARKDOWN -> AttachmentActiveMode.MARKDOWN
            AttachmentRenderedMode.HTML -> AttachmentActiveMode.HTML
        }
    } else {
        AttachmentActiveMode.SOURCE
    }
    return renderedMode to activeMode
}

/** RN `resolveCollageLayoutMode` (`MessageImageCollage.tsx:16-21`). */
fun resolveCollageLayoutMode(count: Int): CollageLayoutMode = when {
    count <= 1 -> CollageLayoutMode.SINGLE
    count == 2 -> CollageLayoutMode.PAIR
    count == 3 -> CollageLayoutMode.TRIPLE
    else -> CollageLayoutMode.GRID
}

/** RN `partitionCollageGridRows` (`MessageImageCollage.tsx:23-29`). */
fun <T> partitionCollageGridRows(items: List<T>): List<List<T>> = items.chunked(2)

/** RN `clampImageAspectRatio` (`MessageAttachmentImage.tsx:26-31`). */
fun clampImageAspectRatio(ratio: Float?): Float {
    if (ratio == null || !ratio.isFinite() || ratio <= 0f) return DEFAULT_LONE_ASPECT_RATIO
    return ratio.coerceIn(MIN_LONE_ASPECT_RATIO, MAX_LONE_ASPECT_RATIO)
}

private val TOOL_OUTPUT_IMAGE_NAME = Regex("""tool-image-\d+\.png""")

/**
 * True for the name the thread feed gives an image a tool returned (`TurnItemLazyDetail.kt`,
 * `Beta18TurnItemParsers.kt`). React Native shows those whole, and crops sent images and `screen_cell` captures.
 */
fun isToolOutputImageName(name: String): Boolean = TOOL_OUTPUT_IMAGE_NAME.matches(name)

/**
 * Deduplicates [gallery] by [keyOf] preserving order, swaps in [selected] at its matching slot (or inserts
 * it at index 0 when absent), and returns `(deduplicatedItems, selectedIndex)` (`filePreviewGallery.ts:44-57`).
 */
fun <T> buildDeduplicatedGallery(
    selected: T,
    gallery: List<T>,
    keyOf: (T) -> String,
): Pair<List<T>, Int> {
    val selectedKey = keyOf(selected)
    val seen = LinkedHashSet<String>()
    val items = mutableListOf<T>()
    var selectedIndex = -1
    for (item in gallery) {
        val key = keyOf(item)
        if (!seen.add(key)) continue
        if (key == selectedKey) {
            selectedIndex = items.size
            items += selected
        } else {
            items += item
        }
    }
    if (selectedIndex < 0) {
        items.add(0, selected)
        selectedIndex = 0
    }
    return items to selectedIndex
}

/** Clamps a gallery page index into `0 until count` (or `0` when empty). */
fun clampGalleryIndex(index: Int, count: Int): Int {
    if (count <= 0) return 0
    return index.coerceIn(0, count - 1)
}

/** Power-of-two `BitmapFactory.Options.inSampleSize` bounding the decoded image to [maxDimensionPx]. */
fun computeSampleSize(width: Int, height: Int, maxDimensionPx: Int): Int {
    if (width <= 0 || height <= 0 || maxDimensionPx <= 0) return 1
    var sampleSize = 1
    while (width / sampleSize > maxDimensionPx || height / sampleSize > maxDimensionPx) {
        sampleSize *= 2
    }
    return sampleSize
}

internal fun normalizeMimeType(mimeType: String?): String =
    mimeType?.substringBefore(';')?.trim()?.lowercase(Locale.US).orEmpty()

private fun lowerExtension(name: String): String {
    val clean = name.substringBefore('?').substringBefore('#')
    val dot = clean.lastIndexOf('.')
    return if (dot < 0) "" else clean.substring(dot).lowercase(Locale.US)
}
