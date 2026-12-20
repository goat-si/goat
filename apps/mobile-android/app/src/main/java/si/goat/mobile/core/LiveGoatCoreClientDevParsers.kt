package si.goat.mobile.core

import org.json.JSONObject

/**
 * Pure JSON parsers for M4-A developer surface HostFrame payloads (Diff, Files, Terminal, PRs).
 */
internal object LiveGoatCoreClientDevParsers {

    fun parseDiffSnapshot(rawJson: String, scope: DiffScope): DiffSnapshot {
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
                    val oldPath = f.optNonNullString("previousPath").ifBlank { f.optNonNullString("oldPath") }.ifBlank { null }
                    add(
                        DiffFileSummaryItem(
                            path = f.optNonNullString("path"),
                            oldPath = oldPath,
                            status = status,
                            additions = f.optInt("additions", 0),
                            deletions = f.optInt("deletions", 0),
                            isBinary = isBinary,
                            reviewed = f.optBoolean("viewed", false),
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
        )
    }

    fun parseDiffFileDetail(rawJson: String, path: String): DiffFileDetail {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val contentsObj = root.optJSONObject("contents")
            ?: root.optJSONObject("pullRequestDiffFileContents")
            ?: root.takeIf { it.has("oldContents") || it.has("newContents") }
        val patchObj = root.optJSONObject("patch")
            ?: root.optJSONObject("pullRequestDiff")
        val patchText = patchObj?.optNonNullString("patch")?.takeIf { it.isNotEmpty() }
            ?: root.optNonNullString("patch").takeIf { it.isNotEmpty() }

        val hunks = when {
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
        val status = when {
            contentsObj != null && contentsObj.optNonNullString("oldContents").isEmpty() && contentsObj.optNonNullString("newContents").isNotEmpty() ->
                DiffFileStatus.ADDED
            contentsObj != null && contentsObj.optNonNullString("newContents").isEmpty() && contentsObj.optNonNullString("oldContents").isNotEmpty() ->
                DiffFileStatus.DELETED
            else -> DiffFileStatus.MODIFIED
        }
        return DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = path,
                status = status,
                additions = additions,
                deletions = deletions,
                isBinary = root.optBoolean("binary", root.optBoolean("isBinary", false)),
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

    private fun computeLineDiffOps(oldLines: List<String>, newLines: List<String>): List<RawDiffOp> {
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
        val arr = root.optJSONArray("comments") ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                val cPath = c.optString("path", "")
                if (cPath.isNotEmpty() && cPath != path) continue
                add(
                    PrReviewCommentItem(
                        commentId = c.optString("id", "c-$i"),
                        author = c.optString("author", "Reviewer"),
                        body = c.optString("body", ""),
                        path = cPath.ifBlank { path },
                        line = if (c.has("line")) c.optInt("line") else null,
                        resolved = c.optBoolean("resolved", false),
                    ),
                )
            }
        }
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
            visibleEntries = entries,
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
        val encoding = fileObj.optJSONObject("textFormat")?.optNonNullString("encoding").orEmpty()
        val isBinary = fileObj.optBoolean("isBinary", false) || encoding.equals("unsupported", ignoreCase = true)
        val lines = if (isBinary || content.isEmpty()) {
            emptyList()
        } else {
            content.lines().mapIndexed { idx, line -> FileLineItem(startLine + idx, line) }
        }
        val totalBytes = when {
            fileObj.has("byteLength") && !fileObj.isNull("byteLength") -> fileObj.optLong("byteLength")
            fileObj.has("totalBytes") && !fileObj.isNull("totalBytes") -> fileObj.optLong("totalBytes")
            else -> content.toByteArray(Charsets.UTF_8).size.toLong()
        }
        val truncated = fileObj.optBoolean("truncated", false)
        val exceeds = totalBytes > 262_144L
        return FilePreviewResult(
            meta = FilePreviewMetaItem(
                path = fileObj.optNonNullString("relativePath").ifBlank { path },
                totalBytes = totalBytes,
                totalLines = fileObj.optInt("totalLines", lines.size),
                isBinary = isBinary,
                truncated = truncated,
                exceedsSizeLimit = exceeds,
            ),
            slice = if (isBinary || exceeds) {
                null
            } else {
                FileLineSliceItem(
                    path = fileObj.optNonNullString("relativePath").ifBlank { path },
                    startLine = startLine,
                    endLine = endLine.coerceAtLeast(startLine),
                    totalLines = lines.size,
                    isBinary = false,
                    hasMore = fileObj.optBoolean("hasMore", truncated),
                    lines = lines,
                )
            },
        )
    }

    fun parseFileSearchMatches(rawJson: String): List<FileSearchMatchItem> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val payload = root.optJSONObject("workspaceSearchEntries") ?: root
        val arr = payload.optJSONArray("entries") ?: payload.optJSONArray("matches") ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val e = arr.optJSONObject(i) ?: continue
                val path = e.optNonNullString("path")
                val name = e.optNonNullString("name").ifBlank { path.substringAfterLast('/').ifBlank { path } }
                add(
                    FileSearchMatchItem(
                        path = path,
                        name = name,
                        kind = FileEntryKind.FILE,
                        score = e.optInt("score", 100),
                    ),
                )
            }
        }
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

    fun parseTerminalSession(rawJson: String, fallbackCwd: String, fallbackTitle: String): TerminalSessionItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        return parseTerminalSessionObject(root.optJSONObject("terminal") ?: root, fallbackCwd, fallbackTitle)
    }

    private fun parseTerminalSessionObject(
        obj: JSONObject,
        fallbackCwd: String = "~",
        fallbackTitle: String = "Shell",
    ): TerminalSessionItem = TerminalSessionItem(
        sessionId = obj.optString("terminalId", obj.optString("id", "term-1")),
        environmentId = obj.optString("environmentId", ""),
        threadId = obj.optString("threadId", ""),
        cwd = obj.optString("cwd", fallbackCwd),
        status = when (obj.optString("status", "").trim().lowercase()) {
            "exited" -> TerminalStatus.EXITED
            "closed" -> TerminalStatus.CLOSED
            "error" -> TerminalStatus.ERROR
            "starting", "running" -> TerminalStatus.RUNNING
            else -> if (obj.has("live") && !obj.optBoolean("live", true)) TerminalStatus.EXITED else TerminalStatus.RUNNING
        },
        metadata = TerminalMetadata(
            title = obj.optString("title", fallbackTitle),
            scrollbackLines = obj.optInt("scrollbackLines", 0),
        ),
    )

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
