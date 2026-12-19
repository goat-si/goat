package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestDiffResult
import si.goat.mobile.features.reviewdecisions.ReviewChange
import si.goat.mobile.features.reviewdecisions.ReviewDiffParser
import si.goat.mobile.features.reviewdecisions.ReviewFile
import si.goat.mobile.features.reviewdecisions.ReviewRow

/**
 * Multi-file unified patch parsing and paged diff merging.
 *
 * Reuses lane 12G's [ReviewDiffParser] read-only for per-file hunk/line parsing and comparison-index
 * pairing, and ports:
 * - apps/mobile/src/features/review/reviewModel.ts:buildReviewParsedDiff (598-671)
 * - apps/mobile/src/features/pull-requests/pullRequestDiffPages.ts:1-201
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

    data class Raw(
        val text: String,
        val reason: String,
        val notice: String?,
    ) : PullRequestParsedDiff

    data class Files(
        val files: List<PullRequestDiffFile>,
        val fileCount: Int,
        val additions: Int,
        val deletions: Int,
        val notice: String?,
    ) : PullRequestParsedDiff
}

data class PullRequestDiffPage(
    val cursor: String?,
    val result: PullRequestDiffResult,
)

sealed interface WithheldFileLoad {
    data object Loading : WithheldFileLoad
    data object Error : WithheldFileLoad
    data class Loaded(val result: PullRequestDiffResult) : WithheldFileLoad
}

private val TRUNCATION_MARKER = Regex("""(?:(?:\r?\n){1,2}|^)\[truncated]\s*$""")
private val DIFF_GIT_SPLIT = Regex("""(?m)(?=^diff --git )""")
private val DIFF_GIT_HEADER = Regex("""^diff --git ("[^"]+"|\S+) ("[^"]+"|\S+)$""")

/** Parses a multi-file unified patch into [PullRequestParsedDiff] using [ReviewDiffParser]. */
fun parsePullRequestUnifiedPatch(
    diff: String?,
    scope: String,
): PullRequestParsedDiff {
    if (diff.isNullOrBlank()) return PullRequestParsedDiff.Empty
    val marker = TRUNCATION_MARKER.find(diff)
    val text = if (marker != null) diff.substring(0, marker.range.first) else diff
    val truncated = marker != null
    if (text.isBlank()) return PullRequestParsedDiff.Empty

    val notice = if (truncated) {
        "Diff output hit the server size cap. Showing the available excerpt."
    } else {
        null
    }

    val sections = splitPatchSections(text)
    if (sections.isEmpty()) {
        return PullRequestParsedDiff.Raw(
            text = text,
            reason = if (truncated) {
                "Diff was truncated before it could be parsed completely. Showing the raw excerpt."
            } else {
                "Unsupported diff format. Showing raw patch."
            },
            notice = notice,
        )
    }

    val files = sections.mapIndexedNotNull { index, rawSection ->
        parseSingleFileSection(rawSection, id = "$scope:f${index.toString(36)}")
    }
    if (files.isEmpty()) {
        return PullRequestParsedDiff.Raw(
            text = text,
            reason = if (truncated) {
                "Diff was truncated before it could be parsed completely. Showing the raw excerpt."
            } else {
                "Unsupported diff format. Showing raw patch."
            },
            notice = notice,
        )
    }
    return PullRequestParsedDiff.Files(
        files = files,
        fileCount = files.size,
        additions = files.sumOf { it.additions },
        deletions = files.sumOf { it.deletions },
        notice = notice,
    )
}

private fun splitPatchSections(text: String): List<String> {
    if (DIFF_GIT_SPLIT.containsMatchIn(text)) {
        return text.split(DIFF_GIT_SPLIT).filter { it.startsWith("diff --git ") }
    }
    // Fallback for raw unified diffs without `diff --git` headers (--- a/foo / +++ b/foo).
    val lines = text.split('\n')
    val sections = mutableListOf<String>()
    val current = mutableListOf<String>()
    for (line in lines) {
        if (line.startsWith("--- ") && current.isNotEmpty() && current.any { it.startsWith("+++ ") }) {
            sections += current.joinToString("\n")
            current.clear()
        }
        current += line
    }
    if (current.any { it.startsWith("--- ") } && current.any { it.startsWith("+++ ") }) {
        sections += current.joinToString("\n")
    }
    return sections
}

private fun parseSingleFileSection(rawSection: String, id: String): PullRequestDiffFile? {
    val lines = rawSection.split('\n').map { it.trimEnd('\r') }
    var headerOldPath: String? = null
    var headerNewPath: String? = null
    var renameFrom: String? = null
    var renameTo: String? = null
    var minusPath: String? = null
    var plusPath: String? = null
    var isBinary = false

    for (line in lines) {
        if (line.startsWith("@@ ")) break
        when {
            line.startsWith("diff --git ") -> {
                val match = DIFF_GIT_HEADER.matchEntire(line)
                if (match != null) {
                    headerOldPath = cleanGitPath(match.groupValues[1], stripPrefix = "a/")
                    headerNewPath = cleanGitPath(match.groupValues[2], stripPrefix = "b/")
                }
            }
            line.startsWith("rename from ") -> renameFrom = cleanGitPath(line.removePrefix("rename from "))
            line.startsWith("rename to ") -> renameTo = cleanGitPath(line.removePrefix("rename to "))
            line.startsWith("--- ") -> {
                val raw = line.removePrefix("--- ").substringBefore('\t')
                if (raw != "/dev/null") minusPath = cleanGitPath(raw, stripPrefix = "a/")
            }
            line.startsWith("+++ ") -> {
                val raw = line.removePrefix("+++ ").substringBefore('\t')
                if (raw != "/dev/null") plusPath = cleanGitPath(raw, stripPrefix = "b/")
            }
            line.startsWith("Binary files ") || line == "GIT binary patch" -> isBinary = true
        }
    }

    val newPath = renameTo ?: plusPath ?: headerNewPath
    val oldPath = renameFrom ?: minusPath ?: headerOldPath
    val path = newPath ?: oldPath ?: return null
    val previousPath = when {
        renameFrom != null && renameFrom != path -> renameFrom
        oldPath != null && newPath != null && oldPath != newPath -> oldPath
        else -> null
    }

    val reviewFile = ReviewDiffParser.parseFilePatch(id, path, rawSection)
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

    return PullRequestDiffFile(
        id = id,
        path = path,
        previousPath = previousPath,
        additions = additionLines.size,
        deletions = deletionLines.size,
        additionLines = additionLines,
        deletionLines = deletionLines,
        reviewFile = reviewFile,
        isBinary = isBinary,
        notice = if (isBinary && reviewFile.rows.isEmpty()) "Binary file not shown." else null,
    )
}

private fun cleanGitPath(raw: String, stripPrefix: String? = null): String {
    val unquoted = if (raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')) {
        raw.substring(1, raw.length - 1)
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        raw
    }
    return if (stripPrefix != null && unquoted.startsWith(stripPrefix)) {
        unquoted.removePrefix(stripPrefix)
    } else {
        unquoted
    }
}

/**
 * retainPullRequestDiffPage (pullRequestDiffPages.ts:55-76).
 * A changed page invalidates later cursors, which belong to the previous patch.
 */
fun retainPullRequestDiffPage(
    pages: List<PullRequestDiffPage>,
    cursor: String?,
    result: PullRequestDiffResult,
): List<PullRequestDiffPage> {
    val index = pages.indexOfFirst { it.cursor == cursor }
    if (index == -1) return pages + PullRequestDiffPage(cursor, result)
    val previous = pages[index].result
    if (previous == result) return pages
    return pages.take(index) + PullRequestDiffPage(cursor, result)
}

/**
 * combinePullRequestDiffPages (pullRequestDiffPages.ts:78-129).
 */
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
                file.copy(
                    additions = stat.additions,
                    deletions = stat.deletions,
                    withheld = file.rows.isEmpty(),
                )
            }
            value = value.copy(
                files = files,
                additions = files.sumOf { it.additions },
                deletions = files.sumOf { it.deletions },
            )
        }
        value
    }

    val allFiles = orderDiffFilesForReview(
        parsedPages.flatMap { page ->
            if (page is PullRequestParsedDiff.Files) page.files else emptyList()
        },
    )
    if (allFiles.isEmpty()) return parsedPages.firstOrNull() ?: PullRequestParsedDiff.Empty

    val hasTruncated = pages.any { it.result.truncated } ||
        parsedPages.any { page ->
            page is PullRequestParsedDiff.Raw || (page is PullRequestParsedDiff.Files && page.notice != null)
        }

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

/**
 * withWithheldFiles (pullRequestDiffPages.ts:163-201).
 */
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
            val single = parsePullRequestUnifiedPatch(load.result.patch, "$scope:withheld:${file.path}")
            (single as? PullRequestParsedDiff.Files)?.files?.singleOrNull()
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
    return parsed.copy(
        files = files,
        additions = files.sumOf { it.additions },
        deletions = files.sumOf { it.deletions },
    )
}
