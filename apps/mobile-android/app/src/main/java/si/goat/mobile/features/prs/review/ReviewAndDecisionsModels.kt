package si.goat.mobile.features.prs.review

import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.diff.FfiDiffScope
import si.goat.mobile.features.devtools.diff.RustWave2DiffReadStoreAdapter

/** Review rows, hunk parsing (backed by [RustWave2DiffReadStoreAdapter]), and preview suppression. */
enum class ReviewChange { CONTEXT, ADD, DELETE }

data class ReviewLine(
    val rowId: String,
    val change: ReviewChange,
    val oldLineNumber: Int?,
    val newLineNumber: Int?,
    val content: String,
    /** Index into [ReviewFile.lines] of the paired line. reviewModel.ts:360-404. */
    val comparisonIndex: Int? = null,
)

sealed interface ReviewRow {
    val id: String
    data class Hunk(override val id: String, val header: String, val context: String?) : ReviewRow
    data class Line(override val id: String, val line: ReviewLine) : ReviewRow
}

data class ReviewFile(val id: String, val path: String, val rows: List<ReviewRow>) {
    val lines: List<ReviewLine> get() = rows.mapNotNull { (it as? ReviewRow.Line)?.line }
}

enum class ReviewSuppressReason { NON_TEXT, LARGE }

sealed interface ReviewFilePreview {
    data object Render : ReviewFilePreview
    data class Suppressed(
        val reason: ReviewSuppressReason,
        val title: String,
        val message: String,
        val actionLabel: String?,
    ) : ReviewFilePreview
}

object ReviewDiffParser {
    fun parseFilePatch(fileId: String, path: String, patch: String): ReviewFile {
        val normalized = if (hasLeadingDiffHeader(patch)) {
            patch
        } else {
            val aPath = quoteGitPathIfNeeded("a/$path")
            val bPath = quoteGitPathIfNeeded("b/$path")
            "diff --git $aPath $bPath\n--- $aPath\n+++ $bPath\n$patch"
        }
        val store = RustWave2DiffReadStoreAdapter.create()
        val summaries = store.loadUnifiedDiff(FfiDiffScope.BRANCH_BASE, normalized).getOrNull().orEmpty()
        val first = summaries.firstOrNull()?.let { store.fileDiff(FfiDiffScope.BRANCH_BASE, it.path).getOrNull() }
            ?: return ReviewFile(fileId, path, emptyList())
        return fromHunks(fileId, path, RustWave2DiffReadStoreAdapter.toUiDetail(first).hunks)
    }

    private fun hasLeadingDiffHeader(patch: String): Boolean {
        var sawMinus = false
        var sawPlus = false
        for (raw in patch.lineSequence()) {
            val line = raw.trimEnd('\r')
            if (line.startsWith("@@ ")) break
            if (line.startsWith("diff --git ")) return true
            if (line.startsWith("--- ")) sawMinus = true
            if (line.startsWith("+++ ")) sawPlus = true
        }
        return sawMinus && sawPlus
    }

    private fun quoteGitPathIfNeeded(raw: String): String {
        val needsQuote = raw.any { it == ' ' || it == '"' || it == '\\' || it.code < 0x20 || it.code >= 0x7f }
        if (!needsQuote) return raw
        return buildString(raw.length + 4) {
            append('"')
            for (b in raw.toByteArray(Charsets.UTF_8)) {
                val u = b.toInt() and 0xff
                when (u) {
                    '"'.code -> append("\\\"")
                    '\\'.code -> append("\\\\")
                    '\n'.code -> append("\\n")
                    '\r'.code -> append("\\r")
                    '\t'.code -> append("\\t")
                    in 0x20..0x7e -> append(u.toChar())
                    else -> append('\\').append(u.toString(8).padStart(3, '0'))
                }
            }
            append('"')
        }
    }

    fun fromHunks(fileId: String, path: String, hunks: List<DiffHunkItem>): ReviewFile {
        val rows = mutableListOf<ReviewRow>()
        var rowIndex = 0
        var lineBase = 0
        hunks.forEachIndexed { hunkIndex, hunk ->
            rows += ReviewRow.Hunk(
                id = "$fileId:hunk:$hunkIndex",
                header = "@@ -${hunk.oldStart},${hunk.oldCount} +${hunk.newStart},${hunk.newCount} @@",
                context = hunk.heading?.let { stripOneTrailingNewline(it).ifBlank { null } },
            )
            val hunkLines = mutableListOf<ReviewLine>()
            hunk.lines.forEach { line ->
                val change = when (line.kind) {
                    DiffLineKind.ADDITION -> ReviewChange.ADD
                    DiffLineKind.DELETION -> ReviewChange.DELETE
                    DiffLineKind.CONTEXT -> ReviewChange.CONTEXT
                    DiffLineKind.NO_NEWLINE -> return@forEach
                }
                val id = "$fileId:row:${rowIndex++}"
                hunkLines += ReviewLine(
                    rowId = id,
                    change = change,
                    oldLineNumber = if (change == ReviewChange.ADD) null else line.oldLine,
                    newLineNumber = if (change == ReviewChange.DELETE) null else line.newLine,
                    content = stripOneTrailingNewline(line.content),
                )
            }
            assignComparisonIndices(hunkLines, lineBase).forEach { rows += ReviewRow.Line(it.rowId, it) }
            lineBase += hunkLines.size
        }
        return ReviewFile(fileId, path, rows)
    }

    private fun assignComparisonIndices(lines: List<ReviewLine>, base: Int): List<ReviewLine> {
        val comparison = arrayOfNulls<Int>(lines.size)
        var index = 0
        while (index < lines.size) {
            if (lines[index].change == ReviewChange.CONTEXT) { index++; continue }
            val start = index
            while (index < lines.size && lines[index].change != ReviewChange.CONTEXT) index++
            val deletes = (start until index).filter { lines[it].change == ReviewChange.DELETE }
            val adds = (start until index).filter { lines[it].change == ReviewChange.ADD }
            repeat(minOf(deletes.size, adds.size)) { pair ->
                comparison[deletes[pair]] = base + adds[pair]
                comparison[adds[pair]] = base + deletes[pair]
            }
        }
        return lines.mapIndexed { idx, line -> line.copy(comparisonIndex = comparison[idx]) }
    }
}

object ReviewPreviewPolicy {
    const val MAX_ROWS = 400
    const val MAX_CHARS = 24_000
    private val nonTextExtensions = setOf(
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "avif", "heic", "tif", "tiff",
        "mp3", "wav", "flac", "ogg", "m4a", "aac", "mp4", "mov", "avi", "mkv", "webm", "pdf",
        "zip", "gz", "tgz", "bz2", "7z", "rar", "woff", "woff2", "ttf", "otf", "eot", "wasm", "exe", "dll", "so", "dylib",
    )
    private val extensionPattern = Regex("\\.([A-Za-z0-9]+)$")

    fun previewState(file: ReviewFile, revealed: Boolean = false): ReviewFilePreview {
        val ext = extensionPattern.find(file.path)?.groupValues?.get(1)?.lowercase()
        if (ext != null && ext in nonTextExtensions) {
            return ReviewFilePreview.Suppressed(ReviewSuppressReason.NON_TEXT, "Non-text file", "Diff preview is not available for this file format.", null)
        }
        val lineCount = file.rows.count { it is ReviewRow.Line }
        val characterCount = file.rows.sumOf { when (it) { is ReviewRow.Hunk -> it.header.length; is ReviewRow.Line -> it.line.content.length } }
        return if (!revealed && (lineCount > MAX_ROWS || characterCount > MAX_CHARS)) {
            ReviewFilePreview.Suppressed(ReviewSuppressReason.LARGE, "Large diff", "Large diffs are not rendered by default.", "Load diff")
        } else {
            ReviewFilePreview.Render
        }
    }
}

internal fun stripOneTrailingNewline(value: String): String =
    if (value.endsWith("\n")) value.dropLast(1) else value
