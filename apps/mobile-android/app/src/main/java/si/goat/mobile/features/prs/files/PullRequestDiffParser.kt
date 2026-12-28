package si.goat.mobile.features.prs.files

import si.goat.mobile.features.devtools.diff.FfiDiffScope
import si.goat.mobile.features.devtools.diff.RustWave2DiffReadStoreAdapter
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.review.ReviewChange
import si.goat.mobile.features.prs.review.ReviewDiffParser
import si.goat.mobile.features.prs.review.ReviewFile
import si.goat.mobile.features.prs.review.ReviewRow

/**
 * Multi-file unified patch parsing and paged diff merging backed by [RustWave2DiffReadStoreAdapter]
 * (`DiffReadStoreHandle`) + [ReviewDiffParser.fromHunks].
 */
data class PullRequestDiffFile(
    val id: String,
    val path: String,
    val previousPath: String? = null,
    val additions: Int,
    val deletions: Int,
    val additionLines: List<String>,
    val deletionLines: List<String>,
    val reviewFile: ReviewFile,
    val withheld: Boolean = false,
    val notice: String? = null,
    val noticeActionable: Boolean = false,
    val isBinary: Boolean = false,
) {
    val rows: List<ReviewRow> get() = reviewFile.rows
}

sealed interface PullRequestParsedDiff {
    data object Empty : PullRequestParsedDiff
    data class Raw(val text: String, val reason: String, val notice: String?) : PullRequestParsedDiff
    data class Files(
        val files: List<PullRequestDiffFile>,
        val fileCount: Int,
        val additions: Int,
        val deletions: Int,
        val notice: String?,
    ) : PullRequestParsedDiff
}

data class PullRequestDiffPage(val cursor: String?, val result: PullRequestDiffResult)

sealed interface WithheldFileLoad {
    data object Loading : WithheldFileLoad
    data object Error : WithheldFileLoad
    data class Loaded(val result: PullRequestDiffResult) : WithheldFileLoad
}

private val TRUNCATION_MARKER = Regex("""(?:(?:\r?\n){1,2}|^)\[truncated]\s*$""")

/** Parses a multi-file unified patch into [PullRequestParsedDiff] via [RustWave2DiffReadStoreAdapter]. */
fun parsePullRequestUnifiedPatch(diff: String?, scope: String): PullRequestParsedDiff {
    if (diff.isNullOrBlank()) return PullRequestParsedDiff.Empty
    val marker = TRUNCATION_MARKER.find(diff)
    val text = if (marker != null) diff.substring(0, marker.range.first) else diff
    val truncated = marker != null
    if (text.isBlank()) return PullRequestParsedDiff.Empty

    val notice = if (truncated) "Diff output hit the server size cap. Showing the available excerpt." else null
    val rawFallbackReason = if (truncated) {
        "Diff was truncated before it could be parsed completely. Showing the raw excerpt."
    } else {
        "Unsupported diff format. Showing raw patch."
    }

    val diffStore = RustWave2DiffReadStoreAdapter.create()
    val summaries = diffStore.loadUnifiedDiff(FfiDiffScope.BRANCH_BASE, text).getOrElse {
        return PullRequestParsedDiff.Raw(text = text, reason = rawFallbackReason, notice = notice)
    }
    if (summaries.isEmpty()) {
        return PullRequestParsedDiff.Raw(text = text, reason = rawFallbackReason, notice = notice)
    }

    val files = summaries.mapIndexedNotNull { index, summary ->
        val ffiFile = diffStore.fileDiff(FfiDiffScope.BRANCH_BASE, summary.path).getOrNull() ?: return@mapIndexedNotNull null
        val detail = RustWave2DiffReadStoreAdapter.toUiDetail(ffiFile)
        val id = "$scope:f${index.toString(36)}"
        val reviewFile = ReviewDiffParser.fromHunks(id, summary.path, detail.hunks)
        val additionLines = mutableListOf<String>()
        val deletionLines = mutableListOf<String>()
        for (row in reviewFile.rows) {
            if (row is ReviewRow.Line) {
                when (row.line.change) {
                    ReviewChange.ADD -> additionLines += row.line.content
                    ReviewChange.DELETE -> deletionLines += row.line.content
                    ReviewChange.CONTEXT -> Unit
                }
            }
        }
        PullRequestDiffFile(
            id = id,
            path = summary.path,
            previousPath = summary.oldPath,
            additions = additionLines.size,
            deletions = deletionLines.size,
            additionLines = additionLines,
            deletionLines = deletionLines,
            reviewFile = reviewFile,
            isBinary = summary.isBinary,
            notice = if (summary.isBinary && reviewFile.rows.isEmpty()) "Binary file not shown." else null,
        )
    }
    if (files.isEmpty()) return PullRequestParsedDiff.Raw(text = text, reason = rawFallbackReason, notice = notice)
    return PullRequestParsedDiff.Files(
        files = files,
        fileCount = files.size,
        additions = files.sumOf { it.additions },
        deletions = files.sumOf { it.deletions },
        notice = notice,
    )
}

/** retainPullRequestDiffPage: a changed page invalidates later cursors belonging to the previous patch. */
fun retainPullRequestDiffPage(
    pages: List<PullRequestDiffPage>,
    cursor: String?,
    result: PullRequestDiffResult,
): List<PullRequestDiffPage> {
    val index = pages.indexOfFirst { it.cursor == cursor }
    if (index == -1) return pages + PullRequestDiffPage(cursor, result)
    return if (pages[index].result == result) pages else pages.take(index) + PullRequestDiffPage(cursor, result)
}

/** combinePullRequestDiffPages (pullRequestDiffPages.ts:78-129). */
fun combinePullRequestDiffPages(
    pages: List<PullRequestDiffPage>,
    scope: String,
    terminology: ChangeRequestTerminology,
): PullRequestParsedDiff {
    if (pages.isEmpty()) return PullRequestParsedDiff.Empty
    val parsedPages = pages.map { page ->
        var value = parsePullRequestUnifiedPatch(page.result.patch, "$scope:${page.cursor ?: "first"}")
        if (value is PullRequestParsedDiff.Files && page.result.omittedFileStats.isNotEmpty()) {
            val statsByPath = page.result.omittedFileStats.associateBy { it.path }
            val files = value.files.map { file ->
                val stat = statsByPath[file.path] ?: return@map file
                file.copy(additions = stat.additions, deletions = stat.deletions, withheld = file.rows.isEmpty())
            }
            value = value.copy(files = files, additions = files.sumOf { it.additions }, deletions = files.sumOf { it.deletions })
        }
        value
    }

    val allFiles = orderDiffFilesForReview(
        // A commit between two pages can move a file from one to the next.
        parsedPages.flatMap { page -> if (page is PullRequestParsedDiff.Files) page.files else emptyList() }.distinctBy { it.path },
    )
    if (allFiles.isEmpty()) return parsedPages.firstOrNull() ?: PullRequestParsedDiff.Empty

    val hasTruncated = pages.any { it.result.truncated } ||
        parsedPages.any { it is PullRequestParsedDiff.Raw || (it is PullRequestParsedDiff.Files && it.notice != null) }

    return PullRequestParsedDiff.Files(
        files = allFiles,
        fileCount = allFiles.size,
        additions = allFiles.sumOf { it.additions },
        deletions = allFiles.sumOf { it.deletions },
        notice = if (hasTruncated) {
            "Some file contents are unavailable. Open the ${terminology.singular} on its provider to see the full changes."
        } else {
            null
        },
    )
}

private fun withheldFileNotice(load: WithheldFileLoad?, canLoad: Boolean): String = when (load) {
    null -> if (canLoad) "Diff too large to display. Tap to load it." else "Diff too large to display here."
    WithheldFileLoad.Loading -> "Loading diff…"
    WithheldFileLoad.Error -> "Couldn't load this diff. Tap to try again."
    is WithheldFileLoad.Loaded -> "No text diff for this file."
}

/** withWithheldFiles (pullRequestDiffPages.ts:163-201). */
fun withWithheldFiles(
    parsed: PullRequestParsedDiff,
    loads: Map<String, WithheldFileLoad>,
    canLoad: Boolean,
    scope: String,
): PullRequestParsedDiff {
    if (parsed !is PullRequestParsedDiff.Files || parsed.files.none { it.withheld }) return parsed
    val files = parsed.files.map { file ->
        if (!file.withheld) return@map file
        val load = loads[file.path]
        val loadedFile = if (load is WithheldFileLoad.Loaded) {
            (parsePullRequestUnifiedPatch(load.result.patch, "$scope:withheld:${file.path}") as? PullRequestParsedDiff.Files)
                ?.files?.singleOrNull()
        } else {
            null
        }
        if (loadedFile != null && loadedFile.path == file.path && loadedFile.previousPath == file.previousPath && loadedFile.rows.isNotEmpty()) {
            loadedFile.copy(id = file.id)
        } else {
            file.copy(
                notice = withheldFileNotice(load, canLoad),
                noticeActionable = canLoad && (load == null || load is WithheldFileLoad.Error),
            )
        }
    }
    return parsed.copy(files = files, additions = files.sumOf { it.additions }, deletions = files.sumOf { it.deletions })
}
