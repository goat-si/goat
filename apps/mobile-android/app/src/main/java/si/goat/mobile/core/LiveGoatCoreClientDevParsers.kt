package si.goat.mobile.core

import org.json.JSONObject

/**
 * Pure JSON parsers for M4-A developer surface HostFrame payloads (Diff, Files, Terminal, PRs).
 */
internal object LiveGoatCoreClientDevParsers {

    fun parseDiffSnapshot(rawJson: String, scope: DiffScope): DiffSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val filesArr = root.optJSONArray("files")
        val files = buildList {
            if (filesArr != null) {
                for (i in 0 until filesArr.length()) {
                    val f = filesArr.optJSONObject(i) ?: continue
                    val status = when (f.optString("status", "M").uppercase()) {
                        "A", "ADDED" -> DiffFileStatus.ADDED
                        "D", "DELETED" -> DiffFileStatus.DELETED
                        "R", "RENAMED" -> DiffFileStatus.RENAMED
                        "B", "BINARY" -> DiffFileStatus.BINARY
                        else -> DiffFileStatus.MODIFIED
                    }
                    add(
                        DiffFileSummaryItem(
                            path = f.optString("path", ""),
                            oldPath = f.optString("oldPath", "").ifBlank { null },
                            status = status,
                            additions = f.optInt("additions", 0),
                            deletions = f.optInt("deletions", 0),
                            isBinary = f.optBoolean("isBinary", false),
                            reviewed = f.optBoolean("viewed", false),
                        ),
                    )
                }
            }
        }
        return DiffSnapshot(
            scope = scope,
            revision = root.optLong("revision", 1L),
            totalFiles = files.size,
            reviewedFiles = files.count { it.reviewed },
            totalAdditions = files.sumOf { it.additions },
            totalDeletions = files.sumOf { it.deletions },
            files = files,
        )
    }

    fun parseDiffFileDetail(rawJson: String, path: String): DiffFileDetail {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        return DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = path,
                status = DiffFileStatus.MODIFIED,
                additions = root.optInt("additions", 0),
                deletions = root.optInt("deletions", 0),
                isBinary = root.optBoolean("isBinary", false),
            ),
            hunks = emptyList(),
        )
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
        val arr = root.optJSONArray("entries")
        val entries = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val e = arr.optJSONObject(i) ?: continue
                    val kind = when (e.optString("kind", "file").lowercase()) {
                        "directory", "dir" -> FileEntryKind.DIRECTORY
                        "symlink" -> FileEntryKind.SYMLINK
                        else -> FileEntryKind.FILE
                    }
                    add(
                        FileTreeEntryItem(
                            path = e.optString("path", ""),
                            name = e.optString("name", e.optString("path", "")),
                            kind = kind,
                            depth = e.optInt("depth", 0),
                            sizeBytes = if (e.has("sizeBytes")) e.optLong("sizeBytes") else null,
                            ignored = e.optBoolean("ignored", false),
                        ),
                    )
                }
            }
        }
        return FilesSnapshot(
            revision = root.optLong("revision", 1L),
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
        val content = root.optString("content", "")
        val isBinary = root.optBoolean("isBinary", false)
        val lines = if (isBinary || content.isEmpty()) {
            emptyList()
        } else {
            content.lines().mapIndexed { idx, line -> FileLineItem(startLine + idx, line) }
        }
        val totalBytes = root.optLong("totalBytes", content.toByteArray().size.toLong())
        val exceeds = totalBytes > 262_144L
        return FilePreviewResult(
            meta = FilePreviewMetaItem(
                path = path,
                totalBytes = totalBytes,
                totalLines = root.optInt("totalLines", lines.size),
                isBinary = isBinary,
                truncated = root.optBoolean("truncated", false),
                exceedsSizeLimit = exceeds,
            ),
            slice = if (isBinary || exceeds) {
                null
            } else {
                FileLineSliceItem(
                    path = path,
                    startLine = startLine,
                    endLine = endLine.coerceAtLeast(startLine),
                    totalLines = lines.size,
                    isBinary = false,
                    hasMore = root.optBoolean("hasMore", false),
                    lines = lines,
                )
            },
        )
    }

    fun parseFileSearchMatches(rawJson: String): List<FileSearchMatchItem> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("entries") ?: root.optJSONArray("matches") ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val e = arr.optJSONObject(i) ?: continue
                add(
                    FileSearchMatchItem(
                        path = e.optString("path", ""),
                        name = e.optString("name", e.optString("path", "")),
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
        val arr = root.optJSONArray("pullRequests") ?: root.optJSONArray("items")
        val items = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val p = arr.optJSONObject(i) ?: continue
                    add(parsePrSummaryObject(p))
                }
            }
        }
        return PrSnapshot(
            revision = root.optLong("revision", 1L),
            filter = filter,
            totalCount = items.size,
            watchedCount = items.count { it.watched },
            items = items,
        )
    }

    fun parsePrDetail(rawJson: String, fallbackId: String): PrDetailItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val prObj = root.optJSONObject("pullRequest") ?: root
        return PrDetailItem(
            summary = parsePrSummaryObject(prObj, fallbackId),
            body = prObj.optString("body", ""),
            url = prObj.optString("url", "").ifBlank { null },
        )
    }

    fun parsePrSummary(rawJson: String, fallbackId: String, watched: Boolean): PrSummaryItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        return parsePrSummaryObject(root.optJSONObject("pullRequest") ?: root, fallbackId)
            .copy(watched = watched)
    }

    private fun parsePrSummaryObject(obj: JSONObject, fallbackId: String = "pr-1"): PrSummaryItem =
        PrSummaryItem(
            prId = obj.optString("id", obj.optString("prId", fallbackId)),
            repo = obj.optString("repo", ""),
            number = obj.optLong("number", 0L),
            title = obj.optString("title", "Pull Request"),
            author = obj.optString("author", ""),
            state = when (obj.optString("state", "open").lowercase()) {
                "draft" -> PrState.DRAFT
                "merged" -> PrState.MERGED
                "closed" -> PrState.CLOSED
                else -> PrState.OPEN
            },
            mergeable = PrMergeableState.UNKNOWN,
            headRef = obj.optString("headRef", ""),
            baseRef = obj.optString("baseRef", ""),
            headSha = obj.optString("headSha", ""),
            watched = obj.optBoolean("watched", false),
            checkRollup = PrCheckRollupItem(PrCheckRollupState.EMPTY, 0, 0, 0, 0),
        )
}
