package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.data.PullRequestReviewGuide
import si.goat.mobile.features.prs.data.PullRequestReviewGuideAttentionKind
import si.goat.mobile.features.prs.data.PullRequestReviewGuideExcerpt
import si.goat.mobile.features.prs.data.PullRequestReviewGuideNote
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewGuideRun
import si.goat.mobile.features.prs.data.PullRequestReviewGuideStop

/**
 * Pure review guide state derivation, tour helpers, unified diff excerpt extraction, and diff focus.
 *
 * Ports:
 * - apps/mobile/src/features/pull-requests/guide/reviewGuideState.ts:1-74
 * - apps/mobile/src/features/pull-requests/guide/guideDiffFocus.ts:1-43
 * - apps/mobile/src/features/pull-requests/guide/PullRequestGuideScreen.tsx:46-60
 * - packages/goat2-client/src/shared/reviewGuideTour.ts:40-205
 */
data class ReviewGuideDerivedState(
    val guide: PullRequestReviewGuide?,
    val running: Boolean,
    val stale: Boolean,
    val failure: String?,
)

fun deriveReviewGuideState(data: PullRequestReviewGuideResult?): ReviewGuideDerivedState {
    val guide = data?.guide
    val run = data?.run
    val stale = guide != null && data.currentHeadSha != null && guide.headSha != data.currentHeadSha
    val failure = (run as? PullRequestReviewGuideRun.Failed)
        ?.takeIf { it.headSha == data.currentHeadSha }
        ?.detail
    return ReviewGuideDerivedState(
        guide = guide,
        running = run is PullRequestReviewGuideRun.Running,
        stale = stale,
        failure = failure,
    )
}

enum class GuideNoticeKind { WRITING, FAILED, UNAVAILABLE, LOADING, STALE, READY, EMPTY }

data class GuideNoticeModel(
    val kind: GuideNoticeKind,
    val title: String,
    val description: String,
    val action: String,
)

/** Exact RN guideNoticeState copy (guide/reviewGuideState.ts:16-74). */
fun computeGuideNoticeState(
    data: PullRequestReviewGuideResult?,
    isPending: Boolean,
    running: Boolean,
    startError: String?,
    error: String?,
): GuideNoticeModel {
    val (guide, _, stale, failure) = deriveReviewGuideState(data)
    if (running) {
        return GuideNoticeModel(
            kind = GuideNoticeKind.WRITING,
            title = "Rewriting guide",
            description = if (guide != null) {
                "You can keep reading this guide while the agent writes the update."
            } else {
                "An agent is reading the change and writing the tour. You can leave and come back when it’s ready."
            },
            action = if (guide != null) "Rewriting…" else "Writing guide…",
        )
    }
    val writeError = startError ?: failure
    if (writeError != null) {
        return GuideNoticeModel(
            kind = GuideNoticeKind.FAILED,
            title = "Could not write guide",
            description = writeError,
            action = "Try again",
        )
    }
    if (error != null) {
        return GuideNoticeModel(
            kind = GuideNoticeKind.UNAVAILABLE,
            title = "Could not refresh guide",
            description = error,
            action = "Try again",
        )
    }
    if (data == null || (isPending && guide == null && data.run == null)) {
        return GuideNoticeModel(
            kind = GuideNoticeKind.LOADING,
            title = "Review guide",
            description = "Checking for a saved guide…",
            action = "Loading guide…",
        )
    }
    if (stale) {
        return GuideNoticeModel(
            kind = GuideNoticeKind.STALE,
            title = "New changes since this guide",
            description = "You can read the previous guide, or rewrite it for the latest changes.",
            action = "Rewrite guide",
        )
    }
    return GuideNoticeModel(
        kind = if (guide != null) GuideNoticeKind.READY else GuideNoticeKind.EMPTY,
        title = "Review guide",
        description = "Get a tour of the change, with code excerpts and notes on what needs a closer look.",
        action = "Write guide",
    )
}

/** RN PullRequestGuideScreen.tsx:46-60. */
fun guideAttentionLabel(kind: PullRequestReviewGuideAttentionKind): String = when (kind) {
    PullRequestReviewGuideAttentionKind.TRADEOFF -> "A tradeoff to weigh"
    PullRequestReviewGuideAttentionKind.CONTRACT -> "A contract to check"
    PullRequestReviewGuideAttentionKind.PRODUCT -> "A product call"
    PullRequestReviewGuideAttentionKind.RISK -> "A risk to judge"
    PullRequestReviewGuideAttentionKind.ACCESSIBILITY -> "An accessibility call"
}

/** RN reviewGuideTour.ts:40-42. */
fun stepTourPosition(current: Int, delta: Int, stopCount: Int): Int =
    if (stopCount <= 0) 0 else (current + delta).coerceIn(0, stopCount - 1)

/** RN reviewGuideTour.ts:44-51. */
fun stopFilePaths(stop: PullRequestReviewGuideStop): List<String> =
    (stop.excerpts.map { it.path } + stop.files.map { it.path }).distinct()

data class LetteredGuideNote(
    val marker: String,
    val note: PullRequestReviewGuideNote,
)

/** RN reviewGuideTour.ts:53-55 and 187-188. */
fun letterStopNotes(stop: PullRequestReviewGuideStop): List<LetteredGuideNote> =
    stop.notes.mapIndexed { index, note ->
        val marker = if (index < 26) ('A' + index).toString() else (index + 1).toString()
        LetteredGuideNote(marker = marker, note = note)
    }

enum class GuideDiffRowKind { CONTEXT, ADDITION, DELETION }

data class GuideDiffRow(
    val kind: GuideDiffRowKind,
    val oldLine: Int?,
    val newLine: Int?,
    val text: String,
    val hunk: Int,
)

private val HUNK_HEADER_REGEX = Regex("""^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@""")

/**
 * Parses a unified git patch into per-file diff rows, keyed by both new path and previous path
 * (for renamed files), matching RN PullRequestGuideScreen.tsx:354-365 and reviewGuideTour.ts:67-115.
 */
fun parseUnifiedPatchFiles(patchText: String): Map<String, List<GuideDiffRow>> {
    if (patchText.isBlank()) return emptyMap()
    val result = LinkedHashMap<String, List<GuideDiffRow>>()
    val lines = patchText.split("\n")

    var oldPath: String? = null
    var newPath: String? = null
    var currentRows = mutableListOf<GuideDiffRow>()
    var hunkIndex = -1
    var oldLine = 0
    var newLine = 0
    var inHunk = false

    fun flush() {
        val target = newPath ?: oldPath
        if (target != null) {
            val snapshot = currentRows.toList()
            result[target] = snapshot
            if (oldPath != null && oldPath != target) {
                result[oldPath!!] = snapshot
            }
        }
        oldPath = null
        newPath = null
        currentRows = mutableListOf()
        hunkIndex = -1
        inHunk = false
    }

    for (rawLine in lines) {
        val line = rawLine.removeSuffix("\r")
        when {
            line.startsWith("diff --git ") -> {
                flush()
                val headerPaths = parseDiffGitPaths(line.removePrefix("diff --git "))
                if (headerPaths != null) {
                    oldPath = headerPaths.first
                    newPath = headerPaths.second
                }
            }
            line.startsWith("--- ") && !inHunk -> {
                val parsed = normalizePatchPath(line.removePrefix("--- "))
                if (parsed != null) oldPath = parsed
            }
            line.startsWith("+++ ") && !inHunk -> {
                val parsed = normalizePatchPath(line.removePrefix("+++ "))
                if (parsed != null) newPath = parsed
            }
            line.startsWith("@@ ") -> {
                val match = HUNK_HEADER_REGEX.find(line)
                val oldStart = match?.groupValues?.get(1)?.toIntOrNull()
                val newStart = match?.groupValues?.get(2)?.toIntOrNull()
                // Lines after a header that cannot be read have no numbers to show, so they are left out.
                inHunk = oldStart != null && newStart != null
                if (oldStart != null && newStart != null) {
                    hunkIndex += 1
                    oldLine = oldStart
                    newLine = newStart
                }
            }
            inHunk && line.startsWith("+") -> {
                currentRows.add(
                    GuideDiffRow(
                        kind = GuideDiffRowKind.ADDITION,
                        oldLine = null,
                        newLine = newLine,
                        text = line.substring(1),
                        hunk = hunkIndex,
                    ),
                )
                newLine += 1
            }
            inHunk && line.startsWith("-") -> {
                currentRows.add(
                    GuideDiffRow(
                        kind = GuideDiffRowKind.DELETION,
                        oldLine = oldLine,
                        newLine = null,
                        text = line.substring(1),
                        hunk = hunkIndex,
                    ),
                )
                oldLine += 1
            }
            inHunk && line.startsWith(" ") -> {
                currentRows.add(
                    GuideDiffRow(
                        kind = GuideDiffRowKind.CONTEXT,
                        oldLine = oldLine,
                        newLine = newLine,
                        text = line.substring(1),
                        hunk = hunkIndex,
                    ),
                )
                oldLine += 1
                newLine += 1
            }
            inHunk && line.startsWith("\\") -> {
                // "\ No newline at end of file" metadata line
            }
        }
    }
    flush()
    return result
}

private fun normalizePatchPath(raw: String): String? {
    val trimmed = raw.trim().substringBefore('\t')
    if (trimmed == "/dev/null") return null
    val unquoted = if (trimmed.startsWith("\"") && trimmed.endsWith("\"") && trimmed.length >= 2) {
        unescapeGitPath(trimmed.substring(1, trimmed.length - 1))
    } else {
        trimmed
    }
    return when {
        unquoted.startsWith("a/") -> unquoted.removePrefix("a/")
        unquoted.startsWith("b/") -> unquoted.removePrefix("b/")
        else -> unquoted
    }
}

private fun parseDiffGitPaths(rest: String): Pair<String, String>? {
    val tokens = mutableListOf<String>()
    var i = 0
    while (i < rest.length && tokens.size < 2) {
        while (i < rest.length && rest[i] == ' ') i++
        if (i >= rest.length) break
        if (rest[i] == '"') {
            val sb = StringBuilder()
            i++
            while (i < rest.length && rest[i] != '"') {
                if (rest[i] == '\\' && i + 1 < rest.length) {
                    sb.append(rest[i]).append(rest[i + 1])
                    i += 2
                } else {
                    sb.append(rest[i])
                    i++
                }
            }
            if (i < rest.length && rest[i] == '"') i++
            tokens.add(unescapeGitPath(sb.toString()))
        } else {
            val start = i
            while (i < rest.length && rest[i] != ' ') i++
            tokens.add(rest.substring(start, i))
        }
    }
    if (tokens.size < 2) return null
    val first = tokens[0].removePrefix("a/")
    val second = tokens[1].removePrefix("b/")
    return first to second
}

private fun unescapeGitPath(escaped: String): String {
    val sb = StringBuilder(escaped.length)
    var i = 0
    while (i < escaped.length) {
        val c = escaped[i]
        if (c == '\\' && i + 1 < escaped.length) {
            when (escaped[i + 1]) {
                'n' -> { sb.append('\n'); i += 2 }
                't' -> { sb.append('\t'); i += 2 }
                'r' -> { sb.append('\r'); i += 2 }
                '\\' -> { sb.append('\\'); i += 2 }
                '"' -> { sb.append('"'); i += 2 }
                else -> { sb.append(escaped[i + 1]); i += 2 }
            }
        } else {
            sb.append(c)
            i++
        }
    }
    return sb.toString()
}

/**
 * Extracts rows matching [excerpt] from parsed file diff rows, including replaced deletions before
 * a new-side addition and replacement additions after an old-side deletion (reviewGuideTour.ts:117-146).
 */
fun extractGuideExcerptRows(
    rows: List<GuideDiffRow>,
    excerpt: PullRequestReviewGuideExcerpt,
): List<GuideDiffRow> {
    fun lineOf(row: GuideDiffRow): Int? = if (excerpt.side == "new") row.newLine else row.oldLine
    fun inRange(row: GuideDiffRow): Boolean {
        val line = lineOf(row)
        return line != null && line in excerpt.start..excerpt.end
    }

    var first = rows.indexOfFirst(::inRange)
    if (first == -1) return emptyList()
    var last = rows.indexOfLast(::inRange)

    fun sameHunk(index: Int, anchor: Int): Boolean = rows[index].hunk == rows[anchor].hunk

    if (excerpt.side == "new" && rows[first].kind == GuideDiffRowKind.ADDITION) {
        while (first > 0 && rows[first - 1].kind == GuideDiffRowKind.DELETION && sameHunk(first - 1, first)) {
            first -= 1
        }
    }
    if (excerpt.side == "old" && rows[last].kind == GuideDiffRowKind.DELETION) {
        while (last < rows.lastIndex && rows[last + 1].kind == GuideDiffRowKind.ADDITION && sameHunk(last + 1, last)) {
            last += 1
        }
    }
    return rows.subList(first, last + 1)
}

/** RN guide/guideDiffFocus.ts:3-43. */
data class GuideDiffFocus(
    val side: String,
    val start: Int,
    val end: Int,
    val endSide: String? = null,
)

data class GuideFocusableRow(
    val id: String,
    val fileId: String?,
    val isLine: Boolean,
    val oldLineNumber: Int? = null,
    val newLineNumber: Int? = null,
)

fun guideFocusedRows(
    rows: List<GuideFocusableRow>,
    fileId: String?,
    focus: GuideDiffFocus?,
): List<GuideFocusableRow> {
    if (fileId == null || focus == null) return emptyList()
    if (focus.endSide != null && focus.endSide != focus.side) {
        val startIdx = rows.indexOfFirst { row ->
            row.fileId == fileId &&
                (if (focus.side == "old") row.oldLineNumber else row.newLineNumber) == focus.start
        }
        val endIdx = rows.indexOfFirst { row ->
            row.fileId == fileId &&
                (if (focus.endSide == "old") row.oldLineNumber else row.newLineNumber) == focus.end
        }
        if (startIdx < 0 || endIdx < 0) return emptyList()
        val low = minOf(startIdx, endIdx)
        val high = maxOf(startIdx, endIdx)
        return rows.subList(low, high + 1).filter { it.fileId == fileId && it.isLine }
    }
    return rows.filter { row ->
        val line = if (focus.side == "old") row.oldLineNumber else row.newLineNumber
        row.fileId == fileId && row.isLine && line != null && line in focus.start..focus.end
    }
}
