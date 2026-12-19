package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.features.pullrequests.data.PendingReviewComment
import si.goat.mobile.features.pullrequests.data.PullRequestDiffSide
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.PullRequestReviewThread
import si.goat.mobile.features.reviewdecisions.ReviewChange
import si.goat.mobile.features.reviewdecisions.ReviewLine
import si.goat.mobile.features.reviewdecisions.ReviewRow

/**
 * Diff row model, review position calculation, and inline thread/draft annotation.
 *
 * Ports apps/mobile/src/features/pull-requests/pullRequestDiffComments.ts:1-106.
 */
sealed interface PullRequestDiffRow {
    val id: String
    val fileId: String
    val filePath: String

    data class FileHeader(
        override val id: String,
        override val fileId: String,
        val file: PullRequestDiffFile,
    ) : PullRequestDiffRow {
        override val filePath: String get() = file.path
    }

    data class FileNotice(
        override val id: String,
        override val fileId: String,
        override val filePath: String,
        val text: String,
        val actionable: Boolean,
    ) : PullRequestDiffRow

    data class Hunk(
        override val id: String,
        override val fileId: String,
        override val filePath: String,
        val header: String,
        val context: String?,
    ) : PullRequestDiffRow

    data class Line(
        override val id: String,
        override val fileId: String,
        override val filePath: String,
        val line: ReviewLine,
        val lineIndexInFile: Int,
    ) : PullRequestDiffRow

    data class Comment(
        override val id: String,
        override val fileId: String,
        override val filePath: String,
        val commentText: String,
        val commentRangeLabel: String,
        val discussionId: String? = null,
        val draftId: String? = null,
    ) : PullRequestDiffRow
}

/** reviewPosition (pullRequestDiffComments.ts:6-20). */
fun reviewPosition(row: PullRequestDiffRow): PullRequestReviewPosition? {
    if (row !is PullRequestDiffRow.Line) return null
    val line = row.line
    if (line.change == ReviewChange.ADD && line.newLineNumber != null) {
        return PullRequestReviewPosition.Added(line.newLineNumber)
    }
    if (line.change == ReviewChange.DELETE && line.oldLineNumber != null) {
        return PullRequestReviewPosition.Deleted(line.oldLineNumber)
    }
    if (line.oldLineNumber != null && line.newLineNumber != null) {
        return PullRequestReviewPosition.Context(
            oldLine = line.oldLineNumber,
            newLine = line.newLineNumber,
            side = PullRequestDiffSide.RIGHT,
        )
    }
    return null
}

/** discussionCommentCountLabel (pullRequestDiffComments.ts:21-23). */
fun discussionCommentCountLabel(count: Int): String =
    "$count ${if (count == 1) "comment" else "comments"}"

/** reviewPositionLabel (pullRequestDiffComments.ts:24-28). */
fun reviewPositionLabel(position: PullRequestReviewPosition): String {
    val oldSide = position is PullRequestReviewPosition.Deleted ||
        (position is PullRequestReviewPosition.Context && position.side == PullRequestDiffSide.LEFT)
    return "${if (oldSide) "Old line" else "Line"} ${reviewLineNumber(position)}"
}

private fun reviewLineNumber(position: PullRequestReviewPosition): Int = when (position) {
    is PullRequestReviewPosition.Added -> position.newLine
    is PullRequestReviewPosition.Deleted -> position.oldLine
    is PullRequestReviewPosition.Context -> if (position.side == PullRequestDiffSide.LEFT) position.oldLine else position.newLine
}

/** Builds flat diff rows (file header, optional notice, hunks, lines) from a parsed diff. */
fun buildPullRequestDiffRows(parsed: PullRequestParsedDiff): List<PullRequestDiffRow> {
    if (parsed !is PullRequestParsedDiff.Files) return emptyList()
    val rows = mutableListOf<PullRequestDiffRow>()
    for (file in parsed.files) {
        rows += PullRequestDiffRow.FileHeader(
            id = "file:${file.id}",
            fileId = file.id,
            file = file,
        )
        if (file.notice != null) {
            rows += PullRequestDiffRow.FileNotice(
                id = "notice:${file.id}",
                fileId = file.id,
                filePath = file.path,
                text = file.notice,
                actionable = file.noticeActionable,
            )
        }
        var lineIndex = 0
        for (row in file.rows) {
            when (row) {
                is ReviewRow.Hunk -> rows += PullRequestDiffRow.Hunk(
                    id = row.id,
                    fileId = file.id,
                    filePath = file.path,
                    header = row.header,
                    context = row.context,
                )
                is ReviewRow.Line -> {
                    rows += PullRequestDiffRow.Line(
                        id = row.id,
                        fileId = file.id,
                        filePath = file.path,
                        line = row.line,
                        lineIndexInFile = lineIndex,
                    )
                    lineIndex += 1
                }
            }
        }
    }
    return rows
}

/** annotatePullRequestDiff (pullRequestDiffComments.ts:34-106). */
fun annotatePullRequestDiff(
    rows: List<PullRequestDiffRow>,
    files: List<PullRequestDiffFile>,
    threads: List<PullRequestReviewThread>,
    drafts: List<PendingReviewComment>,
    headSha: String?,
): List<PullRequestDiffRow> {
    if (threads.isEmpty() && drafts.isEmpty()) return rows
    val anchors = mutableMapOf<String, MutableList<PullRequestDiffRow.Comment>>()
    val firstByPath = mutableMapOf<String, PullRequestDiffRow>()
    val lines = mutableMapOf<Triple<String, PullRequestDiffSide, Int>, PullRequestDiffRow>()
    val pathsById = files.associate { it.id to it.path }

    for (row in rows) {
        val path = row.filePath.ifEmpty { pathsById[row.fileId].orEmpty() }
        if (path.isEmpty()) continue
        if (row is PullRequestDiffRow.FileHeader) {
            firstByPath[path] = row
        }
        if (row is PullRequestDiffRow.Line) {
            row.line.oldLineNumber?.let { old -> lines[Triple(path, PullRequestDiffSide.LEFT, old)] = row }
            row.line.newLineNumber?.let { new -> lines[Triple(path, PullRequestDiffSide.RIGHT, new)] = row }
        }
    }

    fun attach(
        anchor: PullRequestDiffRow?,
        id: String,
        body: String,
        label: String,
        discussionId: String? = null,
        draftId: String? = null,
    ) {
        if (anchor == null) return
        anchors.getOrPut(anchor.id) { mutableListOf() } += PullRequestDiffRow.Comment(
            id = id,
            fileId = anchor.fileId,
            filePath = anchor.filePath,
            commentText = body,
            commentRangeLabel = label,
            discussionId = discussionId,
            draftId = draftId,
        )
    }

    for (thread in threads) {
        if (thread.isOutdated || thread.path == null) continue
        val anchor = if (thread.line == null) {
            firstByPath[thread.path]
        } else {
            lines[Triple(thread.path, thread.side, thread.line)]
        }
        val first = thread.comments.firstOrNull()
        val count = thread.commentCount ?: thread.comments.size
        val header = "${first?.author?.login ?: "Discussion"}${if (thread.isResolved) " · Resolved" else ""}"
        val body = "$header\n${first?.body.orEmpty()}\n${discussionCommentCountLabel(count)} · Tap to open"
        attach(
            anchor = anchor,
            id = "discussion:${thread.id}",
            body = body,
            label = thread.line?.toString() ?: "file",
            discussionId = thread.id,
        )
    }

    for (draft in drafts) {
        if (draft.headSha != headSha) continue
        val side = when (val pos = draft.position) {
            is PullRequestReviewPosition.Deleted -> PullRequestDiffSide.LEFT
            is PullRequestReviewPosition.Context -> pos.side
            is PullRequestReviewPosition.Added -> PullRequestDiffSide.RIGHT
        }
        val line = reviewLineNumber(draft.position)
        attach(
            anchor = lines[Triple(draft.path, side, line)],
            id = "draft:${draft.id}",
            body = "Pending review · Tap to edit\n${draft.body}",
            label = line.toString(),
            draftId = draft.id,
        )
    }

    return rows.flatMap { row -> listOf(row) + anchors[row.id].orEmpty() }
}
