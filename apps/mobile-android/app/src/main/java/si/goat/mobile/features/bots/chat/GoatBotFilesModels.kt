package si.goat.mobile.features.bots.chat

import java.time.Instant
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import java.util.Locale

/** Filter pill in Bot Home Files (`S2-P1-8`, iOS `GoatBotFilesFilter`). */
enum class GoatBotFilesFilter {
    ALL,
    MEDIA,
    FILES,
    ;

    fun label(locale: Locale = Locale.getDefault()): String {
        val ko = locale.language.equals("ko", ignoreCase = true)
        return when (this) {
            ALL -> if (ko) "전체" else "All"
            MEDIA -> if (ko) "미디어" else "Media"
            FILES -> if (ko) "파일" else "Files"
        }
    }
}

/** Calendar period heading (`S2-P1-8`, iOS `GoatBotFilesPeriod`). */
enum class GoatBotFilesPeriod {
    TODAY,
    WEEK,
    OLDER,
    ;

    fun label(locale: Locale = Locale.getDefault()): String {
        val ko = locale.language.equals("ko", ignoreCase = true)
        return when (this) {
            TODAY -> if (ko) "오늘" else "Today"
            WEEK -> if (ko) "이번 주" else "This week"
            OLDER -> if (ko) "이전" else "Older"
        }
    }
}

/** File kind derived from extension / artifact kind / MIME type for icons and previews. */
enum class GoatBotFileKind {
    IMAGE,
    VIDEO,
    AUDIO,
    MARKDOWN,
    CODE,
    HTML,
    DOCUMENT,
    FILE,
    ;

    fun label(locale: Locale = Locale.getDefault()): String {
        val ko = locale.language.equals("ko", ignoreCase = true)
        return when (this) {
            IMAGE -> if (ko) "이미지" else "Image"
            VIDEO -> if (ko) "동영상" else "Video"
            AUDIO -> if (ko) "오디오" else "Audio"
            MARKDOWN -> "Markdown"
            CODE -> if (ko) "코드" else "Code"
            HTML -> "HTML"
            DOCUMENT -> if (ko) "문서" else "Document"
            FILE -> if (ko) "파일" else "File"
        }
    }
}

/** Load phase for Bot Home Files (`S2-P1-8`, iOS `GoatBotFullViewModel.botFilesPhase`). */
enum class GoatBotFilesLoadPhase {
    IDLE,
    LOADING,
    LOADED,
    FAILED,
}

/** Listing response from `list_bot_artifacts` or hydrated `artifact_list` + `artifact_get`. */
data class GoatBotFilesListingResult(
    val files: List<GoatBotLibraryFile>,
    val truncated: Boolean = false,
    val supported: Boolean = true,
)

/** Preview payload loaded when opening a bot file (`read_bot_artifact` or `artifact_read_text`). */
sealed interface GoatBotFilePreview {
    data class Text(val text: String, val truncated: Boolean = false) : GoatBotFilePreview
    data class Image(val bytes: ByteArray, val mimeType: String) : GoatBotFilePreview {
        override fun equals(other: Any?): Boolean =
            this === other || (other is Image && mimeType == other.mimeType && bytes.contentEquals(other.bytes))
        override fun hashCode(): Int = 31 * bytes.contentHashCode() + mimeType.hashCode()
    }
    data class Unavailable(val reason: String) : GoatBotFilePreview
}

/** Presentation state for the inline Bot Home file preview sheet. */
data class GoatBotPresentedFilePreview(
    val file: GoatBotLibraryFile,
    val isLoading: Boolean,
    val preview: GoatBotFilePreview? = null,
    val errorMessage: String? = null,
)

/** One calendar period group in Bot Home Files (`Today` / `This week` / `Older`). */
data class GoatBotFilesPeriodGroup(
    val period: GoatBotFilesPeriod,
    val files: List<GoatBotLibraryFile>,
)

data class GoatBotFilesGroupedPage(
    val groups: List<GoatBotFilesPeriodGroup>,
    val hiddenCount: Int,
)

/**
 * Pure formatting, filtering, period grouping, and path safety rules aligned with iOS
 * `GoatBotFilesFormatting` (`GoatBotFilesModels.swift`) and RN `mobileBotLibraryView.ts`.
 */
object GoatBotFilesFormatting {
    const val PAGE_SIZE: Int = 20

    private val imageExtensions = setOf(
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "svg", "bmp", "tif", "tiff",
    )
    private val videoExtensions = setOf("mp4", "mov", "m4v", "webm", "mkv", "avi")
    private val audioExtensions = setOf("mp3", "m4a", "wav", "aac", "flac", "ogg", "opus")
    private val markdownExtensions = setOf("md", "markdown", "mdx")
    private val htmlExtensions = setOf("html", "htm")
    private val codeExtensions = setOf(
        "swift", "ts", "tsx", "js", "jsx", "rs", "go", "py", "rb", "kt", "java", "c", "h", "cpp", "cc",
        "json", "yaml", "yml", "toml", "xml", "css", "scss", "sql", "sh", "zsh", "bash", "mmd",
    )
    private val docExtensions = setOf("txt", "pdf", "csv", "log", "rtf", "doc", "docx")

    fun fileName(relativePath: String): String {
        val trimmed = relativePath.trim('/')
        val slash = trimmed.lastIndexOf('/')
        return if (slash >= 0) trimmed.substring(slash + 1) else trimmed
    }

    fun folderName(relativePath: String): String {
        val trimmed = relativePath.trim('/')
        val slash = trimmed.lastIndexOf('/')
        return if (slash >= 0) trimmed.substring(0, slash) else ""
    }

    fun pathExtension(relativePath: String): String {
        val name = fileName(relativePath)
        val dot = name.lastIndexOf('.')
        return if (dot > 0 && dot < name.lastIndex) name.substring(dot + 1).lowercase(Locale.ROOT) else ""
    }

    fun isMedia(relativePath: String, mimeType: String? = null, artifactKind: String? = null): Boolean {
        val mime = mimeType?.lowercase(Locale.ROOT).orEmpty()
        if (mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")) return true
        if (artifactKind?.equals("svg", ignoreCase = true) == true) return true
        val ext = pathExtension(relativePath)
        return ext in imageExtensions || ext in videoExtensions || ext in audioExtensions
    }

    fun classifyKind(relativePath: String, mimeType: String? = null, artifactKind: String? = null): GoatBotFileKind {
        val ext = pathExtension(relativePath)
        val kindLower = artifactKind?.lowercase(Locale.ROOT).orEmpty()
        val mimeLower = mimeType?.lowercase(Locale.ROOT).orEmpty()
        return when {
            ext in imageExtensions || kindLower == "svg" || mimeLower.startsWith("image/") -> GoatBotFileKind.IMAGE
            ext in videoExtensions || mimeLower.startsWith("video/") -> GoatBotFileKind.VIDEO
            ext in audioExtensions || mimeLower.startsWith("audio/") -> GoatBotFileKind.AUDIO
            ext in markdownExtensions || kindLower == "markdown" || mimeLower == "text/markdown" -> GoatBotFileKind.MARKDOWN
            ext in htmlExtensions || kindLower == "html" || mimeLower == "text/html" -> GoatBotFileKind.HTML
            ext in codeExtensions || kindLower in setOf("code", "chart_json", "mermaid") -> GoatBotFileKind.CODE
            ext in docExtensions || mimeLower.startsWith("text/") -> GoatBotFileKind.DOCUMENT
            else -> GoatBotFileKind.FILE
        }
    }

    fun sizeLabel(bytes: Long): String {
        val safe = maxOf(0L, bytes)
        if (safe < 1_024L) return "$safe B"
        val kb = safe.toDouble() / 1_024.0
        if (kb < 1_024.0) return formatUnit(kb, "KB")
        val mb = kb / 1_024.0
        if (mb < 1_024.0) return formatUnit(mb, "MB")
        return formatUnit(mb / 1_024.0, "GB")
    }

    private fun formatUnit(value: Double, unit: String): String {
        val rounded = Math.round(value * 10.0) / 10.0
        return if (rounded % 1.0 == 0.0) {
            "${rounded.toLong()} $unit"
        } else {
            String.format(Locale.US, "%.1f %s", rounded, unit)
        }
    }

    fun filter(
        files: List<GoatBotLibraryFile>,
        filter: GoatBotFilesFilter,
        query: String,
    ): List<GoatBotLibraryFile> {
        val needle = query.trim().lowercase(Locale.ROOT)
        return files.filter { file ->
            val matchesKind = when (filter) {
                GoatBotFilesFilter.ALL -> true
                GoatBotFilesFilter.MEDIA -> file.isMedia
                GoatBotFilesFilter.FILES -> !file.isMedia
            }
            if (!matchesKind) return@filter false
            if (needle.isEmpty()) return@filter true
            file.relativePath.lowercase(Locale.ROOT).contains(needle)
        }
    }

    fun periodFor(updatedAtMillis: Long, nowMillis: Long, zone: ZoneId = ZoneId.systemDefault()): GoatBotFilesPeriod {
        val nowDate = Instant.ofEpochMilli(nowMillis).atZone(zone).toLocalDate()
        val fileDate = Instant.ofEpochMilli(updatedAtMillis).atZone(zone).toLocalDate()
        val days = ChronoUnit.DAYS.between(fileDate, nowDate)
        return when {
            days <= 0L -> GoatBotFilesPeriod.TODAY
            days <= 6L -> GoatBotFilesPeriod.WEEK
            else -> GoatBotFilesPeriod.OLDER
        }
    }

    fun groupByPeriod(
        files: List<GoatBotLibraryFile>,
        nowMillis: Long,
        limit: Int = PAGE_SIZE,
        zone: ZoneId = ZoneId.systemDefault(),
    ): GoatBotFilesGroupedPage {
        val visible = files.take(limit.coerceAtLeast(0))
        val buckets = LinkedHashMap<GoatBotFilesPeriod, MutableList<GoatBotLibraryFile>>()
        for (file in visible) {
            val period = periodFor(file.updatedAtMillis, nowMillis, zone)
            buckets.getOrPut(period) { ArrayList() }.add(file)
        }
        val groups = GoatBotFilesPeriod.entries.mapNotNull { period ->
            buckets[period]?.takeIf { it.isNotEmpty() }?.let { GoatBotFilesPeriodGroup(period, it) }
        }
        return GoatBotFilesGroupedPage(
            groups = groups,
            hiddenCount = (files.size - visible.size).coerceAtLeast(0),
        )
    }

    /** Client-side path-traversal guard before sending `read_bot_artifact` (`S2-P1-8`). */
    fun isSafeBotArtifactRelativePath(path: String): Boolean {
        val trimmed = path.trim()
        if (trimmed.isEmpty() ||
            trimmed.startsWith("/") ||
            trimmed.contains('\\') ||
            trimmed.contains('\u0000')
        ) {
            return false
        }
        val segments = trimmed.split('/')
        return segments.none { it.isEmpty() || it == "." || it == ".." }
    }

    fun defaultExtension(artifactKind: String): String = when (artifactKind.lowercase(Locale.ROOT)) {
        "markdown" -> "md"
        "html" -> "html"
        "svg" -> "svg"
        "mermaid" -> "mmd"
        "chart_json" -> "json"
        else -> ""
    }

    fun defaultMimeType(artifactKind: String): String = when (artifactKind.lowercase(Locale.ROOT)) {
        "markdown" -> "text/markdown"
        "html" -> "text/html"
        "svg" -> "image/svg+xml"
        "mermaid" -> "text/plain"
        "chart_json" -> "application/json"
        else -> "text/plain"
    }
}
