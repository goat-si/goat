package si.goat.mobile.features.prs.review

import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineKind

/**
 * Review rows, hunk parsing, and preview suppression.
 * Anchors: reviewModel.ts:190-309 and :315-412.
 */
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
    val lines: List<ReviewLine>
        get() = rows.mapNotNull { (it as? ReviewRow.Line)?.line }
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
    private val hunkHeader = Regex("^@@ -(\\d+)(?:,(\\d+))? \\+(\\d+)(?:,(\\d+))? @@[ ]?(.*)$")

    fun parseFilePatch(fileId: String, path: String, patch: String): ReviewFile {
        val rows = mutableListOf<ReviewRow>()
        var rowIndex = 0
        var hunkIndex = 0
        var lineBase = 0
        var inHunk = false
        var oldNumber = 0
        var newNumber = 0
        val hunkLines = mutableListOf<ReviewLine>()
        fun flushHunkLines() {
            if (hunkLines.isEmpty()) return
            assignComparisonIndices(hunkLines, lineBase).forEach { line ->
                rows += ReviewRow.Line(line.rowId, line)
            }
            lineBase += hunkLines.size
            hunkLines.clear()
        }
        for (raw in patch.split('\n')) {
            val text = raw.trimEnd('\r')
            if (isGitMetadata(text)) continue
            if (!inHunk && (text.startsWith("--- ") || text.startsWith("+++ "))) continue
            val header = hunkHeader.matchEntire(text)
            if (header != null) {
                flushHunkLines()
                inHunk = true
                oldNumber = header.groupValues[1].toInt()
                newNumber = header.groupValues[3].toInt()
                val oldCount = header.groupValues[2].toIntOrNull() ?: 1
                val newCount = header.groupValues[4].toIntOrNull() ?: 1
                val context = stripOneTrailingNewline(header.groupValues[5]).ifBlank { null }
                rows += ReviewRow.Hunk(
                    id = "$fileId:hunk:$hunkIndex",
                    header = "@@ -$oldNumber,$oldCount +$newNumber,$newCount @@",
                    context = context,
                )
                hunkIndex += 1
                continue
            }
            if (!inHunk || text.isEmpty() || text.startsWith("\\")) continue
            val marker = text[0]
            val content = stripOneTrailingNewline(text.drop(1))
            val change = when (marker) {
                '+' -> ReviewChange.ADD
                '-' -> ReviewChange.DELETE
                ' ' -> ReviewChange.CONTEXT
                else -> continue
            }
            val id = "$fileId:row:$rowIndex"
            rowIndex += 1
            val line = when (change) {
                ReviewChange.CONTEXT -> ReviewLine(id, change, oldNumber, newNumber, content).also {
                    oldNumber += 1
                    newNumber += 1
                }
                ReviewChange.DELETE -> ReviewLine(id, change, oldNumber, null, content).also { oldNumber += 1 }
                ReviewChange.ADD -> ReviewLine(id, change, null, newNumber, content).also { newNumber += 1 }
            }
            hunkLines += line
        }
        flushHunkLines()
        return ReviewFile(fileId, path, rows)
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
                if (line.kind == DiffLineKind.NO_NEWLINE) return@forEach
                val change = when (line.kind) {
                    DiffLineKind.ADDITION -> ReviewChange.ADD
                    DiffLineKind.DELETION -> ReviewChange.DELETE
                    DiffLineKind.CONTEXT -> ReviewChange.CONTEXT
                    DiffLineKind.NO_NEWLINE -> return@forEach
                }
                val id = "$fileId:row:$rowIndex"
                rowIndex += 1
                hunkLines += ReviewLine(
                    rowId = id,
                    change = change,
                    oldLineNumber = if (change == ReviewChange.ADD) null else line.oldLine,
                    newLineNumber = if (change == ReviewChange.DELETE) null else line.newLine,
                    content = stripOneTrailingNewline(line.content),
                )
            }
            assignComparisonIndices(hunkLines, lineBase).forEach { line ->
                rows += ReviewRow.Line(line.rowId, line)
            }
            lineBase += hunkLines.size
        }
        return ReviewFile(fileId, path, rows)
    }

    private fun isGitMetadata(text: String): Boolean =
        text.startsWith("diff --git ") ||
            text.startsWith("index ") ||
            text.startsWith("new file ") ||
            text.startsWith("deleted file ") ||
            text.startsWith("old mode ") ||
            text.startsWith("new mode ") ||
            text.startsWith("similarity ") ||
            text.startsWith("rename from ") ||
            text.startsWith("rename to ") ||
            text.startsWith("Binary files ")

    private fun assignComparisonIndices(lines: List<ReviewLine>, base: Int): List<ReviewLine> {
        val comparison = arrayOfNulls<Int>(lines.size)
        var index = 0
        while (index < lines.size) {
            if (lines[index].change == ReviewChange.CONTEXT) {
                index += 1
                continue
            }
            val start = index
            while (index < lines.size && lines[index].change != ReviewChange.CONTEXT) index += 1
            val deletes = (start until index).filter { lines[it].change == ReviewChange.DELETE }
            val adds = (start until index).filter { lines[it].change == ReviewChange.ADD }
            repeat(minOf(deletes.size, adds.size)) { pair ->
                comparison[deletes[pair]] = base + adds[pair]
                comparison[adds[pair]] = base + deletes[pair]
            }
        }
        return lines.mapIndexed { lineIndex, line -> line.copy(comparisonIndex = comparison[lineIndex]) }
    }
}

object ReviewPreviewPolicy {
    const val MAX_ROWS = 400
    const val MAX_CHARS = 24_000
    private val nonTextExtensions = setOf(
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "avif", "heic", "tif", "tiff",
        "mp3", "wav", "flac", "ogg", "m4a", "aac",
        "mp4", "mov", "avi", "mkv", "webm",
        "pdf",
        "zip", "gz", "tgz", "bz2", "7z", "rar",
        "woff", "woff2", "ttf", "otf", "eot",
        "wasm", "exe", "dll", "so", "dylib",
    )
    private val extensionPattern = Regex("\\.([A-Za-z0-9]+)$")

    fun previewState(file: ReviewFile, revealed: Boolean = false): ReviewFilePreview {
        val extension = extensionPattern.find(file.path)?.groupValues?.get(1)?.lowercase()
        if (extension != null && extension in nonTextExtensions) {
            return ReviewFilePreview.Suppressed(
                reason = ReviewSuppressReason.NON_TEXT,
                title = "Non-text file",
                message = "Diff preview is not available for this file format.",
                actionLabel = null,
            )
        }
        val lineCount = file.rows.count { it is ReviewRow.Line }
        val characterCount = file.rows.sumOf { row ->
            when (row) {
                is ReviewRow.Hunk -> row.header.length
                is ReviewRow.Line -> row.line.content.length
            }
        }
        if (!revealed && (lineCount > MAX_ROWS || characterCount > MAX_CHARS)) {
            return ReviewFilePreview.Suppressed(
                reason = ReviewSuppressReason.LARGE,
                title = "Large diff",
                message = "Large diffs are not rendered by default.",
                actionLabel = "Load diff",
            )
        }
        return ReviewFilePreview.Render
    }
}

internal fun stripOneTrailingNewline(value: String): String =
    if (value.endsWith("\n")) value.dropLast(1) else value
