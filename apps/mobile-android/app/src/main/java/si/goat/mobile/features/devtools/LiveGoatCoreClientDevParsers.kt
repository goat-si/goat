package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.features.devtools.files.WorkspaceFileText

/**
 * Pure JSON parsers for M4-A developer surface HostFrame payloads (Diff, Files, Terminal, PRs).
 */
internal object LiveGoatCoreClientDevParsers {

    fun parseVcsCommits(rawJson: String): List<DiffCommitItem> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val listObj = root.optJSONObject("list") ?: root
        val arr = listObj.optJSONArray("commits") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                val sha = c.optNonNullString("sha").trim()
                if (sha.isEmpty()) continue
                add(
                    DiffCommitItem(
                        sha = sha,
                        shortSha = sha.take(7),
                        subject = c.optNonNullString("subject").trim(),
                        author = c.optNonNullString("author").trim().ifEmpty { null },
                        committedAt = c.optNonNullString("committedAt").trim().ifEmpty { null },
                    ),
                )
            }
        }
    }

    fun parseDiffSnapshot(
        rawJson: String,
        scope: DiffScope,
        reviewedOverrides: Map<String, Boolean> = emptyMap(),
        requestedCommitSha: String? = null,
    ): DiffSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val diffObj = root.optJSONObject("diff") ?: root
        val filesArr = diffObj.optJSONArray("files")
        val files = buildList {
            if (filesArr != null) {
                for (i in 0 until filesArr.length()) {
                    val f = filesArr.optJSONObject(i) ?: continue
                    val isBinary = f.optBoolean("binary", f.optBoolean("isBinary", false))
                    val rawChange = f.optNonNullString("changeType").ifBlank { f.optNonNullString("status") }.lowercase()
                    val status = when {
                        isBinary || rawChange == "b" || rawChange == "binary" -> DiffFileStatus.BINARY
                        rawChange == "new" || rawChange == "a" || rawChange == "added" -> DiffFileStatus.ADDED
                        rawChange == "deleted" || rawChange == "d" -> DiffFileStatus.DELETED
                        rawChange == "rename-pure" || rawChange == "rename-changed" || rawChange == "r" || rawChange == "renamed" ->
                            DiffFileStatus.RENAMED
                        else -> DiffFileStatus.MODIFIED
                    }
                    val canonicalWireChange = when (rawChange) {
                        "new", "a", "added" -> "new"
                        "deleted", "d" -> "deleted"
                        "rename-pure" -> "rename-pure"
                        "rename-changed", "r", "renamed" -> "rename-changed"
                        "change", "m", "modified" -> "change"
                        else -> null
                    }
                    val path = f.optNonNullString("path")
                    val oldPath = f.optNonNullString("previousPath").ifBlank { f.optNonNullString("oldPath") }.ifBlank { null }
                    val reviewed = reviewedOverrides[path] ?: f.optBoolean("viewed", f.optBoolean("reviewed", false))
                    add(
                        DiffFileSummaryItem(
                            path = path,
                            oldPath = oldPath,
                            status = status,
                            additions = f.optInt("additions", 0),
                            deletions = f.optInt("deletions", 0),
                            isBinary = isBinary,
                            reviewed = reviewed,
                            syntaxHint = f.optNonNullString("syntaxHint").ifBlank { inferSyntaxHint(path) },
                            wireChangeType = canonicalWireChange,
                        ),
                    )
                }
            }
        }
        val turnsArr = diffObj.optJSONArray("turns")
        val turns = buildList {
            if (turnsArr != null) {
                for (i in 0 until turnsArr.length()) {
                    val t = turnsArr.optJSONObject(i) ?: continue
                    val turnNum = t.optInt("turn", i + 1)
                    val runId = t.optNonNullString("runId").ifBlank { null }
                    val title = t.optNonNullString("label")
                        .ifBlank { t.optNonNullString("summary") }
                        .ifBlank { "Turn $turnNum" }
                    add(
                        DiffTurnCheckpointItem(
                            turn = turnNum,
                            runId = runId,
                            label = title,
                            fromCommit = t.optNonNullString("from").ifBlank { null },
                            toCommit = t.optNonNullString("to").ifBlank { null },
                        ),
                    )
                }
            }
        }
        val totals = diffObj.optJSONObject("totals")
        return DiffSnapshot(
            scope = scope,
            revision = diffObj.optLong("revision", root.optLong("revision", 1L)),
            totalFiles = totals?.optInt("count", files.size) ?: files.size,
            reviewedFiles = files.count { it.reviewed },
            totalAdditions = totals?.optInt("additions", files.sumOf { it.additions }) ?: files.sumOf { it.additions },
            totalDeletions = totals?.optInt("deletions", files.sumOf { it.deletions }) ?: files.sumOf { it.deletions },
            files = files,
            fromCommit = diffObj.optNonNullString("from").ifBlank { null },
            toCommit = diffObj.optNonNullString("to").ifBlank { null },
            baseRef = diffObj.optNonNullString("baseRef").ifBlank { null },
            headRef = diffObj.optNonNullString("headRef").ifBlank { null },
            activeRunId = diffObj.optNonNullString("runId").ifBlank { null },
            activeCommitSha = diffObj.optNonNullString("commitSha").ifBlank { requestedCommitSha },
            turns = turns,
            message = diffObj.optNonNullString("message").ifBlank { null },
        )
    }

    fun parseDiffFileDetail(
        rawJson: String,
        path: String,
        oldPath: String? = null,
        wireChangeType: String? = null,
    ): DiffFileDetail {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val contentsObj = root.optJSONObject("contents")
            ?: root.optJSONObject("pullRequestDiffFileContents")
            ?: root.takeIf { it.has("oldContents") || it.has("newContents") }
        val patchObj = root.optJSONObject("patch")
            ?: root.optJSONObject("pullRequestDiff")
        val patchText = patchObj?.optNonNullString("patch")?.takeIf { it.isNotEmpty() }
            ?: root.optNonNullString("patch").takeIf { it.isNotEmpty() }

        val isBinary = root.optBoolean("binary", root.optBoolean("isBinary", false)) ||
            contentsObj?.optBoolean("binary", contentsObj.optBoolean("isBinary", false)) == true
        val hunks = when {
            isBinary -> emptyList()
            contentsObj != null -> buildHunksFromContents(
                oldContents = contentsObj.optNonNullString("oldContents"),
                newContents = contentsObj.optNonNullString("newContents"),
            )
            patchText != null -> parseUnifiedPatchHunks(patchText)
            else -> emptyList()
        }
        val allLines = hunks.flatMap { it.lines }
        val additions = allLines.count { it.kind == DiffLineKind.ADDITION }
            .takeIf { hunks.isNotEmpty() } ?: root.optInt("additions", 0)
        val deletions = allLines.count { it.kind == DiffLineKind.DELETION }
            .takeIf { hunks.isNotEmpty() } ?: root.optInt("deletions", 0)
        val normalizedChange = wireChangeType?.trim()?.lowercase().orEmpty()
        val resolvedOldPath = oldPath?.takeIf { it.isNotBlank() && it != path }
        val status = when {
            isBinary -> DiffFileStatus.BINARY
            normalizedChange == "new" || normalizedChange == "added" -> DiffFileStatus.ADDED
            normalizedChange == "deleted" -> DiffFileStatus.DELETED
            normalizedChange == "rename-pure" || normalizedChange == "rename-changed" || resolvedOldPath != null ->
                DiffFileStatus.RENAMED
            contentsObj != null && contentsObj.optNonNullString("oldContents").isEmpty() && contentsObj.optNonNullString("newContents").isNotEmpty() ->
                DiffFileStatus.ADDED
            contentsObj != null && contentsObj.optNonNullString("newContents").isEmpty() && contentsObj.optNonNullString("oldContents").isNotEmpty() ->
                DiffFileStatus.DELETED
            else -> DiffFileStatus.MODIFIED
        }
        return DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = path,
                oldPath = resolvedOldPath,
                status = status,
                additions = additions,
                deletions = deletions,
                isBinary = isBinary,
                syntaxHint = inferSyntaxHint(path),
                wireChangeType = wireChangeType,
            ),
            hunks = hunks,
        )
    }

    private fun buildHunksFromContents(oldContents: String, newContents: String): List<DiffHunkItem> {
        if (oldContents == newContents) return emptyList()
        val oldLines = if (oldContents.isEmpty()) emptyList() else oldContents.split('\n')
        val newLines = if (newContents.isEmpty()) emptyList() else newContents.split('\n')
        val ops = computeLineDiffOps(oldLines, newLines)
        if (ops.none { it.kind != DiffLineKind.CONTEXT }) return emptyList()

        val contextRadius = 3
        val changeIndices = ops.indices.filter { ops[it].kind != DiffLineKind.CONTEXT }
        val ranges = mutableListOf<IntRange>()
        var rangeStart = (changeIndices.first() - contextRadius).coerceAtLeast(0)
        var rangeEnd = (changeIndices.first() + contextRadius).coerceAtMost(ops.lastIndex)
        for (idx in changeIndices.drop(1)) {
            val nextStart = (idx - contextRadius).coerceAtLeast(0)
            val nextEnd = (idx + contextRadius).coerceAtMost(ops.lastIndex)
            if (nextStart <= rangeEnd + 1) {
                rangeEnd = maxOf(rangeEnd, nextEnd)
            } else {
                ranges.add(rangeStart..rangeEnd)
                rangeStart = nextStart
                rangeEnd = nextEnd
            }
        }
        ranges.add(rangeStart..rangeEnd)

        return ranges.mapIndexed { hunkIdx, range ->
            val slice = ops.subList(range.first, range.last + 1)
            val oldStart = slice.firstNotNullOfOrNull { it.oldLine } ?: 1
            val newStart = slice.firstNotNullOfOrNull { it.newLine } ?: 1
            val oldCount = slice.count { it.kind == DiffLineKind.CONTEXT || it.kind == DiffLineKind.DELETION }
            val newCount = slice.count { it.kind == DiffLineKind.CONTEXT || it.kind == DiffLineKind.ADDITION }
            val header = "@@ -$oldStart,$oldCount +$newStart,$newCount @@"
            val items = slice.mapIndexed { lineIdx, op ->
                DiffLineItem(
                    id = "h$hunkIdx-l$lineIdx",
                    kind = op.kind,
                    oldLine = op.oldLine,
                    newLine = op.newLine,
                    content = op.content,
                )
            }
            DiffHunkItem(
                id = "hunk-$hunkIdx",
                header = header,
                oldStart = oldStart,
                oldCount = oldCount,
                newStart = newStart,
                newCount = newCount,
                lines = items,
            )
        }
    }

    private data class RawDiffOp(
        val kind: DiffLineKind,
        val oldLine: Int?,
        val newLine: Int?,
        val content: String,
    )

    /** Equal lines at both ends are matched first, so the bound below counts only the part that changed. */
    private fun computeLineDiffOps(oldLines: List<String>, newLines: List<String>): List<RawDiffOp> {
        val shorter = minOf(oldLines.size, newLines.size)
        var head = 0
        while (head < shorter && oldLines[head] == newLines[head]) head++
        var tail = 0
        while (tail < shorter - head && oldLines[oldLines.lastIndex - tail] == newLines[newLines.lastIndex - tail]) tail++
        val out = ArrayList<RawDiffOp>(oldLines.size + newLines.size - head - tail)
        for (i in 0 until head) out.add(RawDiffOp(DiffLineKind.CONTEXT, i + 1, i + 1, oldLines[i]))
        computeChangedLineOps(oldLines.subList(head, oldLines.size - tail), newLines.subList(head, newLines.size - tail)).forEach {
            out.add(it.copy(oldLine = it.oldLine?.plus(head), newLine = it.newLine?.plus(head)))
        }
        for (i in tail downTo 1) {
            val oldIndex = oldLines.size - i
            out.add(RawDiffOp(DiffLineKind.CONTEXT, oldIndex + 1, newLines.size - i + 1, oldLines[oldIndex]))
        }
        return out
    }

    private fun computeChangedLineOps(oldLines: List<String>, newLines: List<String>): List<RawDiffOp> {
        val m = oldLines.size
        val n = newLines.size
        // Keep O(m*n) LCS bounded for very large files by falling back to whole-hunk replace above 250_000 cells.
        if (m.toLong() * n.toLong() > 250_000L) {
            return buildList(m + n) {
                oldLines.forEachIndexed { idx, line -> add(RawDiffOp(DiffLineKind.DELETION, idx + 1, null, line)) }
                newLines.forEachIndexed { idx, line -> add(RawDiffOp(DiffLineKind.ADDITION, null, idx + 1, line)) }
            }
        }
        val dp = Array(m + 1) { IntArray(n + 1) }
        for (i in m - 1 downTo 0) {
            for (j in n - 1 downTo 0) {
                dp[i][j] = if (oldLines[i] == newLines[j]) {
                    dp[i + 1][j + 1] + 1
                } else {
                    maxOf(dp[i + 1][j], dp[i][j + 1])
                }
            }
        }
        val out = ArrayList<RawDiffOp>(m + n)
        var i = 0
        var j = 0
        while (i < m || j < n) {
            when {
                i < m && j < n && oldLines[i] == newLines[j] -> {
                    out.add(RawDiffOp(DiffLineKind.CONTEXT, i + 1, j + 1, oldLines[i]))
                    i++
                    j++
                }
                i < m && (j == n || dp[i + 1][j] >= dp[i][j + 1]) -> {
                    out.add(RawDiffOp(DiffLineKind.DELETION, i + 1, null, oldLines[i]))
                    i++
                }
                else -> {
                    out.add(RawDiffOp(DiffLineKind.ADDITION, null, j + 1, newLines[j]))
                    j++
                }
            }
        }
        return out
    }

    private fun parseUnifiedPatchHunks(patch: String): List<DiffHunkItem> {
        val hunkHeaderRegex = Regex("^@@ -(\\d+)(?:,(\\d+))? \\+(\\d+)(?:,(\\d+))? @@(?:\\s*(.*))?$")
        val hunks = mutableListOf<DiffHunkItem>()
        var currentHeader: String? = null
        var currentHeading: String? = null
        var oldStart = 1
        var oldCount = 0
        var newStart = 1
        var newCount = 0
        var oldCur = 1
        var newCur = 1
        var lines = mutableListOf<DiffLineItem>()

        fun flush() {
            val header = currentHeader ?: return
            hunks.add(
                DiffHunkItem(
                    id = "hunk-${hunks.size}",
                    header = header,
                    heading = currentHeading,
                    oldStart = oldStart,
                    oldCount = oldCount,
                    newStart = newStart,
                    newCount = newCount,
                    lines = lines.toList(),
                ),
            )
            currentHeader = null
            lines = mutableListOf()
        }

        for (rawLine in patch.lines()) {
            val match = hunkHeaderRegex.matchEntire(rawLine)
            if (match != null) {
                flush()
                currentHeader = rawLine
                currentHeading = match.groupValues[5].trim().ifEmpty { null }
                oldStart = match.groupValues[1].toIntOrNull() ?: 1
                oldCount = match.groupValues[2].toIntOrNull() ?: 1
                newStart = match.groupValues[3].toIntOrNull() ?: 1
                newCount = match.groupValues[4].toIntOrNull() ?: 1
                oldCur = oldStart
                newCur = newStart
                continue
            }
            if (currentHeader == null) continue
            val idx = lines.size
            when {
                rawLine.startsWith("+") -> {
                    lines.add(DiffLineItem("h${hunks.size}-l$idx", DiffLineKind.ADDITION, null, newCur++, rawLine.drop(1)))
                }
                rawLine.startsWith("-") -> {
                    lines.add(DiffLineItem("h${hunks.size}-l$idx", DiffLineKind.DELETION, oldCur++, null, rawLine.drop(1)))
                }
                rawLine.startsWith("\\") -> {
                    lines.add(DiffLineItem("h${hunks.size}-l$idx", DiffLineKind.NO_NEWLINE, null, null, rawLine))
                }
                rawLine.startsWith(" ") -> {
                    lines.add(DiffLineItem("h${hunks.size}-l$idx", DiffLineKind.CONTEXT, oldCur++, newCur++, rawLine.drop(1)))
                }
            }
        }
        flush()
        return hunks
    }

    fun parseReviewComments(rawJson: String, path: String): List<PrReviewCommentItem> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val detail = root.optJSONObject("pullRequestDetail")
            ?: root.optJSONObject("pullRequestActivity")
            ?: root
        val out = mutableListOf<PrReviewCommentItem>()

        fun extractAuthor(obj: JSONObject): String =
            obj.optJSONObject("author")?.optNonNullString("login")?.ifBlank { null }
                ?: obj.optNonNullString("author").ifBlank { "Reviewer" }

        val flatArr = detail.optJSONArray("comments") ?: root.optJSONArray("comments")
        if (flatArr != null) {
            for (i in 0 until flatArr.length()) {
                val c = flatArr.optJSONObject(i) ?: continue
                val cPath = c.optNonNullString("path")
                if (cPath.isNotEmpty() && cPath != path) continue
                out.add(
                    PrReviewCommentItem(
                        commentId = c.optNonNullString("id").ifBlank { "c-$i" },
                        author = extractAuthor(c),
                        body = c.optNonNullString("body"),
                        path = cPath.ifBlank { path },
                        line = if (c.has("line") && !c.isNull("line")) c.optInt("line") else null,
                        resolved = c.optBoolean("resolved", c.optBoolean("isResolved", false)),
                    ),
                )
            }
        }

        val threadsArr = detail.optJSONArray("reviewThreads")
            ?: detail.optJSONArray("threads")
            ?: root.optJSONArray("reviewThreads")
        if (threadsArr != null) {
            for (i in 0 until threadsArr.length()) {
                val thread = threadsArr.optJSONObject(i) ?: continue
                val tPath = thread.optNonNullString("path")
                if (tPath.isNotEmpty() && tPath != path) continue
                val threadLine = when {
                    thread.has("line") && !thread.isNull("line") -> thread.optInt("line")
                    thread.has("originalLine") && !thread.isNull("originalLine") -> thread.optInt("originalLine")
                    else -> null
                }
                val threadResolved = thread.optBoolean("isResolved", thread.optBoolean("resolved", false))
                val threadComments = thread.optJSONArray("comments") ?: continue
                for (j in 0 until threadComments.length()) {
                    val c = threadComments.optJSONObject(j) ?: continue
                    val cPath = c.optNonNullString("path").ifBlank { tPath }.ifBlank { path }
                    if (cPath != path) continue
                    val line = if (c.has("line") && !c.isNull("line")) c.optInt("line") else threadLine
                    out.add(
                        PrReviewCommentItem(
                            commentId = c.optNonNullString("id").ifBlank { "rt-$i-$j" },
                            author = extractAuthor(c),
                            body = c.optNonNullString("body"),
                            path = cPath,
                            line = line,
                            resolved = c.optBoolean("resolved", threadResolved),
                        ),
                    )
                }
            }
        }
        // The one of the review thread, which comes later, knows its line and whether it is resolved.
        return out.associateBy { it.commentId }.values.toList()
    }

    fun parseFilesSnapshot(rawJson: String): FilesSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val listing = root.optJSONObject("workspaceListing") ?: root
        val arr = listing.optJSONArray("entries")
        val entries = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val e = arr.optJSONObject(i) ?: continue
                    val path = e.optNonNullString("path")
                    val name = e.optNonNullString("name").ifBlank { path.substringAfterLast('/').ifBlank { path } }
                    val kind = when (e.optNonNullString("kind").ifBlank { "file" }.lowercase()) {
                        "directory", "dir" -> FileEntryKind.DIRECTORY
                        "symlink" -> FileEntryKind.SYMLINK
                        else -> FileEntryKind.FILE
                    }
                    add(
                        FileTreeEntryItem(
                            path = path,
                            name = name,
                            kind = kind,
                            depth = e.optInt("depth", path.count { it == '/' }),
                            sizeBytes = if (e.has("sizeBytes") && !e.isNull("sizeBytes")) e.optLong("sizeBytes") else null,
                            ignored = e.optBoolean("ignored", false),
                        ),
                    )
                }
            }
        }
        return FilesSnapshot(
            revision = listing.optLong("revision", root.optLong("revision", 1L)),
            cachedDirectoryCount = 1,
            cachedPreviewCount = 0,
            visibleEntries = entries.distinctBy { it.path },
        )
    }

    fun parseFilePreview(
        rawJson: String,
        path: String,
        startLine: Int,
        endLine: Int,
    ): FilePreviewResult {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val fileObj = root.optJSONObject("workspaceFile") ?: root
        val content = if (fileObj.has("contents")) {
            fileObj.optNonNullString("contents")
        } else {
            fileObj.optNonNullString("content")
        }
        val totalBytes = when {
            fileObj.has("byteLength") && !fileObj.isNull("byteLength") -> fileObj.optLong("byteLength")
            fileObj.has("totalBytes") && !fileObj.isNull("totalBytes") -> fileObj.optLong("totalBytes")
            else -> content.toByteArray(Charsets.UTF_8).size.toLong()
        }
        val encoding = fileObj.optJSONObject("textFormat")?.optNonNullString("encoding").orEmpty()
        // Host-decoded non-UTF-8 text (e.g. EUC-KR/CP949) returns encoding="unsupported" with valid
        // UTF-8 `contents`; only treat as binary when explicitly flagged or empty with non-zero bytes.
        val isBinary = fileObj.optBoolean("isBinary", false) ||
            (encoding.equals("unsupported", ignoreCase = true) && content.isEmpty() && totalBytes > 0L)
        val allLines = if (isBinary || content.isEmpty()) emptyList() else content.lines()
        val reportedTotalLines = if (fileObj.has("totalLines") && !fileObj.isNull("totalLines")) {
            fileObj.optInt("totalLines", allLines.size)
        } else {
            allLines.size
        }
        val totalLines = maxOf(reportedTotalLines, allLines.size)
        val safeStart = startLine.coerceAtLeast(1)
        val safeRequestedEnd = endLine.coerceAtLeast(safeStart)
        val clampedStart = if (allLines.isEmpty()) 1 else safeStart.coerceAtMost(allLines.size)
        val actualEnd = if (allLines.isEmpty()) 0 else safeRequestedEnd.coerceAtMost(allLines.size)
        val slicedLines = if (isBinary || allLines.isEmpty() || actualEnd < clampedStart) {
            emptyList()
        } else {
            allLines.subList(clampedStart - 1, actualEnd).mapIndexed { idx, line ->
                FileLineItem(clampedStart + idx, line)
            }
        }
        val truncated = fileObj.optBoolean("truncated", false)
        val exceeds = totalBytes > 262_144L
        val resolvedPath = fileObj.optNonNullString("relativePath").ifBlank { path }
        val hasMore = (!isBinary && actualEnd < totalLines) || fileObj.optBoolean("hasMore", truncated)
        return FilePreviewResult(
            meta = FilePreviewMetaItem(
                path = resolvedPath,
                totalBytes = totalBytes,
                totalLines = totalLines,
                isBinary = isBinary,
                truncated = truncated || (!isBinary && actualEnd < totalLines),
                exceedsSizeLimit = exceeds,
            ),
            slice = if (isBinary || exceeds) {
                null
            } else {
                FileLineSliceItem(
                    path = resolvedPath,
                    startLine = clampedStart,
                    endLine = if (actualEnd == 0) clampedStart else actualEnd,
                    totalLines = totalLines,
                    isBinary = false,
                    hasMore = hasMore,
                    lines = slicedLines,
                )
            },
            syntaxHint = inferSyntaxHint(resolvedPath),
        )
    }

    /** All the text of a `workspace_read_file` answer; null for a binary file or an answer without contents. */
    fun parseFileText(rawJson: String): WorkspaceFileText? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val file = root.optJSONObject("workspaceFile") ?: root
        val key = listOf("contents", "content").firstOrNull { file.has(it) && !file.isNull(it) } ?: return null
        val text = file.optString(key)
        val more = file.optBoolean("truncated", false) || file.optBoolean("hasMore", false)
        return if (file.optBoolean("isBinary", false) || text.isEmpty()) null else WorkspaceFileText(text, more)
    }

    fun parseFileSearchMatches(rawJson: String): List<FileSearchMatchItem> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val payload = root.optJSONObject("workspaceSearchEntries") ?: root
        val arr = payload.optJSONArray("entries") ?: payload.optJSONArray("matches") ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val e = arr.optJSONObject(i) ?: continue
                val path = e.optNonNullString("path").ifBlank { null } ?: continue
                val name = e.optNonNullString("name").ifBlank { path.substringAfterLast('/').ifBlank { path } }
                val kind = when (e.optNonNullString("kind").ifBlank { "file" }.lowercase()) {
                    "directory", "dir" -> FileEntryKind.DIRECTORY
                    "symlink" -> FileEntryKind.SYMLINK
                    else -> FileEntryKind.FILE
                }
                add(
                    FileSearchMatchItem(
                        path = path,
                        name = name,
                        kind = kind,
                        score = e.optInt("score", 100),
                    ),
                )
            }
        }.distinctBy { it.kind to it.path }
    }

    fun inferSyntaxHint(path: String): String = when (path.substringAfterLast('.', "").lowercase()) {
        "kt", "kts" -> "kotlin"
        "swift" -> "swift"
        "ts", "tsx" -> "typescript"
        "js", "jsx", "mjs", "cjs" -> "javascript"
        "rs" -> "rust"
        "py" -> "python"
        "md", "mdx", "markdown" -> "markdown"
        "json" -> "json"
        "yaml", "yml" -> "yaml"
        "toml" -> "toml"
        "xml" -> "xml"
        "sh", "bash", "zsh" -> "shell"
        "go" -> "go"
        "java" -> "java"
        "c", "h" -> "c"
        "cpp", "cc", "cxx", "hpp" -> "cpp"
        "css", "scss" -> "css"
        "html", "htm" -> "html"
        "sql" -> "sql"
        else -> "text"
    }

    fun parseTerminalSnapshot(rawJson: String): TerminalSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val arr = root.optJSONArray("terminals") ?: root.optJSONArray("sessions")
        val sessions = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val t = arr.optJSONObject(i) ?: continue
                    add(parseTerminalSessionObject(t))
                }
            }
        }
        return TerminalSnapshot(
            revision = root.optLong("revision", 1L),
            activeSessionId = sessions.firstOrNull()?.sessionId,
            sessions = sessions,
        )
    }

    fun parseTerminalSession(
        rawJson: String,
        fallbackCwd: String,
        fallbackTitle: String,
        fallbackWorktreePath: String? = null,
    ): TerminalSessionItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        return parseTerminalSessionObject(
            obj = root.optJSONObject("terminal") ?: root,
            fallbackCwd = fallbackCwd,
            fallbackTitle = fallbackTitle,
            fallbackWorktreePath = fallbackWorktreePath,
        )
    }

    private fun parseTerminalSessionObject(
        obj: JSONObject,
        fallbackCwd: String = "~",
        fallbackTitle: String = "Shell",
        fallbackWorktreePath: String? = null,
    ): TerminalSessionItem {
        val rawCwd = obj.optNonNullString("cwd").trim()
        val resolvedCwd = rawCwd.ifEmpty { fallbackCwd }
        return TerminalSessionItem(
            sessionId = obj.optNonNullString("terminalId").ifBlank { obj.optNonNullString("id").ifBlank { "term-1" } },
            environmentId = obj.optNonNullString("environmentId"),
            threadId = obj.optNonNullString("threadId"),
            cwd = resolvedCwd,
            status = when (obj.optNonNullString("status").trim().lowercase()) {
                "exited" -> TerminalStatus.EXITED
                "closed" -> TerminalStatus.CLOSED
                "error" -> TerminalStatus.ERROR
                "starting", "running" -> TerminalStatus.RUNNING
                else -> if (obj.has("live") && !obj.optBoolean("live", true)) TerminalStatus.EXITED else TerminalStatus.RUNNING
            },
            metadata = TerminalMetadata(
                title = obj.optNonNullString("title").ifBlank { fallbackTitle },
                scrollbackLines = obj.optInt("scrollbackLines", 0),
            ),
            worktreePath = when {
                obj.has("worktreePath") -> obj.optNonNullString("worktreePath").trim().ifEmpty { null }
                rawCwd.isEmpty() || resolvedCwd == fallbackCwd -> fallbackWorktreePath.normalizedTerminalPathOrNull()
                else -> null
            },
        )
    }

    fun parsePrSnapshot(rawJson: String, filter: PrFilter): PrSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val wrapper = root.optJSONObject("pullRequestList") ?: root
        val arr = wrapper.optJSONArray("items") ?: wrapper.optJSONArray("pullRequests") ?: wrapper.optJSONArray("entries")
        val items = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val p = arr.optJSONObject(i) ?: continue
                    add(parsePrSummaryObject(p))
                }
            }
        }
        return PrSnapshot(
            revision = wrapper.optLong("revision", root.optLong("revision", 1L)),
            filter = filter,
            totalCount = items.size,
            watchedCount = items.count { it.watched },
            items = items,
        )
    }

    fun parsePrDetail(rawJson: String, fallbackId: String): PrDetailItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val detailObj = root.optJSONObject("pullRequestDetail")
        val summaryObj = detailObj?.optJSONObject("summary")
            ?: root.optJSONObject("pullRequest")
            ?: detailObj
            ?: root
        val metaObj = detailObj ?: summaryObj
        val url = summaryObj.optNonNullString("url").ifBlank { metaObj.optNonNullString("url") }.ifBlank { null }
        return PrDetailItem(
            summary = parsePrSummaryObject(summaryObj, fallbackId),
            body = metaObj.optNonNullString("body"),
            url = url,
        )
    }

    fun parsePrSummary(rawJson: String, fallbackId: String, watched: Boolean): PrSummaryItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val prObj = root.optJSONObject("threadPullRequest")?.optJSONObject("pullRequest")
            ?: root.optJSONObject("pullRequest")
            ?: root
        return parsePrSummaryObject(prObj, fallbackId).copy(watched = watched)
    }

    private fun parsePrSummaryObject(obj: JSONObject, fallbackId: String = "pr-1"): PrSummaryItem =
        PrSummaryItem(
            prId = obj.optNonNullString("id").ifBlank { obj.optNonNullString("prId").ifBlank { fallbackId } },
            repo = obj.optNonNullString("repository").ifBlank { obj.optNonNullString("repo") },
            number = obj.optLong("number", 0L),
            title = obj.optNonNullString("title").ifBlank { "Pull Request" },
            author = obj.optJSONObject("author")?.optNonNullString("login") ?: obj.optNonNullString("author"),
            state = when (obj.optNonNullString("state").ifBlank { "open" }.lowercase()) {
                "draft" -> PrState.DRAFT
                "merged" -> PrState.MERGED
                "closed" -> PrState.CLOSED
                else -> PrState.OPEN
            },
            mergeable = PrMergeableState.UNKNOWN,
            headRef = obj.optNonNullString("headBranch").ifBlank { obj.optNonNullString("headRef") },
            baseRef = obj.optNonNullString("baseBranch").ifBlank { obj.optNonNullString("baseRef") },
            headSha = obj.optNonNullString("headSha"),
            watched = obj.optBoolean("watched", false),
            checkRollup = PrCheckRollupItem(PrCheckRollupState.EMPTY, 0, 0, 0, 0),
        )

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
