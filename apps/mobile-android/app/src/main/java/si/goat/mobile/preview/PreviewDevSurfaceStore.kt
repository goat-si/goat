package si.goat.mobile.preview

import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrCheckRollupState
import si.goat.mobile.features.devtools.PrDetailItem
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.PrMergeableState
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.devtools.PrReviewEvent
import si.goat.mobile.features.devtools.PrSnapshot
import si.goat.mobile.features.devtools.PrState
import si.goat.mobile.features.devtools.PrSummaryItem
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.PREVIEW_LISTED_SAMPLE_ID

/**
 * In-memory backing store for M4-A Developer Surfaces owned by [PreviewGoatCoreClient],
 * mirroring iOS `PreviewGoatCoreClient+DiffAndFiles.swift` and `+TerminalAndPrs.swift`.
 */
class PreviewDevSurfaceStore(
    private val sequence: AtomicInteger,
    private val activeEnvironmentProvider: () -> String,
    private val isOfflineProvider: () -> Boolean,
) {
    private val lock = Any()
    private val diffFilesByScope = PreviewDevSurfaceFixtures.sampleDiffFilesByScope()
    private val diffReviewComments = PreviewDevSurfaceFixtures.sampleDiffReviewComments()
    private var diffRevision = 1L

    private val directoryEntries = PreviewDevSurfaceFixtures.sampleDirectoryEntries()
    private val expandedDirectories = mutableSetOf("apps", "apps/mobile-ios")
    private val filePreviews = PreviewDevSurfaceFixtures.sampleFilePreviews()
    private var filesRevision = 1L

    internal val terminalSessions = PreviewDevSurfaceFixtures.sampleTerminalSessions()
    internal var activeTerminalSessionId: String? = terminalSessions.firstOrNull()?.sessionId
    private var terminalRevision = 1L

    private val prDetailsById = PreviewDevSurfaceFixtures.samplePullRequestDetails()
        .associateBy { it.summary.prId }
        .toMutableMap()
    private val prOrder = PreviewDevSurfaceFixtures.samplePullRequestDetails().map { it.summary.prId }
    private var prRevision = 1L

    fun loadDiffSnapshot(scope: DiffScope): CoreValueResult<DiffSnapshot> {
        if (isOfflineProvider()) return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
        return synchronized(lock) {
            val summaries = (diffFilesByScope[scope] ?: emptyList()).map { it.summary }
            CoreValueResult.Success(
                DiffSnapshot(
                    scope = scope,
                    revision = diffRevision,
                    totalFiles = summaries.size,
                    reviewedFiles = summaries.count { it.reviewed },
                    totalAdditions = summaries.sumOf { it.additions },
                    totalDeletions = summaries.sumOf { it.deletions },
                    files = summaries,
                ),
            )
        }
    }

    fun loadDiffFile(scope: DiffScope, path: String): CoreValueResult<DiffFileDetail> {
        if (isOfflineProvider()) return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
        return synchronized(lock) {
            val found = (diffFilesByScope[scope] ?: emptyList()).firstOrNull { it.summary.path == path }
                ?: return CoreValueResult.Failure("Diff file '$path' not found in ${scope.label}.")
            CoreValueResult.Success(found)
        }
    }

    fun toggleDiffFileReviewed(scope: DiffScope, path: String): CoreValueResult<Boolean> {
        if (isOfflineProvider()) return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
        return synchronized(lock) {
            val files = diffFilesByScope[scope]?.toMutableList()
                ?: return CoreValueResult.Failure("Diff scope ${scope.label} not found.")
            val idx = files.indexOfFirst { it.summary.path == path }
            if (idx < 0) return CoreValueResult.Failure("Diff file '$path' not found.")
            val current = files[idx]
            val nextReviewed = !current.summary.reviewed
            files[idx] = current.copy(summary = current.summary.copy(reviewed = nextReviewed))
            diffFilesByScope[scope] = files
            diffRevision += 1L
            CoreValueResult.Success(nextReviewed)
        }
    }

    fun loadDiffReviewComments(path: String): CoreValueResult<List<PrReviewCommentItem>> =
        synchronized(lock) {
            CoreValueResult.Success(diffReviewComments.filter { it.path == path })
        }

    fun loadFilesSnapshot(dirPath: String): CoreValueResult<FilesSnapshot> {
        validateRelativePath(dirPath, allowEmpty = true)?.let { return CoreValueResult.Failure(it) }
        if (isOfflineProvider()) return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
        return synchronized(lock) {
            CoreValueResult.Success(buildFilesSnapshotLocked())
        }
    }

    fun setDirectoryExpanded(dirPath: String, expanded: Boolean): CoreValueResult<FilesSnapshot> {
        validateRelativePath(dirPath, allowEmpty = false)?.let { return CoreValueResult.Failure(it) }
        return synchronized(lock) {
            if (expanded) expandedDirectories.add(dirPath) else expandedDirectories.remove(dirPath)
            filesRevision += 1L
            CoreValueResult.Success(buildFilesSnapshotLocked())
        }
    }

    fun loadFilePreview(path: String, startLine: Int, endLine: Int): CoreValueResult<FilePreviewResult> {
        validateRelativePath(path, allowEmpty = false)?.let { return CoreValueResult.Failure(it) }
        if (isOfflineProvider()) return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
        return synchronized(lock) {
            val preview = filePreviews[path] ?: return CoreValueResult.Failure("File '$path' not found.")
            if (preview.meta.isBinary || preview.meta.exceedsSizeLimit) {
                return CoreValueResult.Success(preview.copy(slice = null))
            }
            val fullSlice = preview.slice ?: return CoreValueResult.Success(preview)
            val clampedStart = maxOf(1, startLine)
            val maxSpan = 200
            val clampedEnd = minOf(maxOf(clampedStart, endLine), clampedStart + maxSpan - 1)
            val filtered = fullSlice.lines.filter { it.lineNumber in clampedStart..clampedEnd }
            val actualEnd = filtered.lastOrNull()?.lineNumber ?: clampedStart
            CoreValueResult.Success(
                preview.copy(
                    slice = fullSlice.copy(
                        startLine = clampedStart,
                        endLine = actualEnd,
                        hasMore = actualEnd < fullSlice.totalLines,
                        lines = filtered,
                    ),
                ),
            )
        }
    }

    fun searchFiles(query: String, limit: Int): CoreValueResult<List<FileSearchMatchItem>> {
        val needle = query.trim().lowercase()
        if (needle.isEmpty()) return CoreValueResult.Success(emptyList())
        return synchronized(lock) {
            val all = directoryEntries.values.flatten()
            val matches = all.mapNotNull { entry ->
                val lowerName = entry.name.lowercase()
                val lowerPath = entry.path.lowercase()
                when {
                    lowerName == needle -> FileSearchMatchItem(entry.path, entry.name, entry.kind, 100)
                    lowerName.contains(needle) -> FileSearchMatchItem(entry.path, entry.name, entry.kind, 75)
                    lowerPath.contains(needle) -> FileSearchMatchItem(entry.path, entry.name, entry.kind, 50)
                    else -> null
                }
            }.sortedWith(compareByDescending<FileSearchMatchItem> { it.score }.thenBy { it.path })
            CoreValueResult.Success(matches.take(maxOf(1, limit)))
        }
    }

    fun invalidateFilePath(path: String): CoreValueResult<FilesSnapshot> {
        validateRelativePath(path, allowEmpty = true)?.let { return CoreValueResult.Failure(it) }
        return synchronized(lock) {
            filesRevision += 1L
            CoreValueResult.Success(buildFilesSnapshotLocked())
        }
    }

    fun loadTerminalSnapshot(): CoreValueResult<TerminalSnapshot> = synchronized(lock) {
        CoreValueResult.Success(
            TerminalSnapshot(
                revision = terminalRevision,
                activeSessionId = activeTerminalSessionId,
                sessions = terminalSessions.toList(),
            ),
        )
    }

    fun selectTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> = synchronized(lock) {
        if (terminalSessions.none { it.sessionId == sessionId }) {
            return CoreValueResult.Failure("Terminal session '$sessionId' not found.")
        }
        activeTerminalSessionId = sessionId
        terminalRevision += 1L
        CoreValueResult.Success(
            TerminalSnapshot(terminalRevision, activeTerminalSessionId, sessions = terminalSessions.toList()),
        )
    }

    fun createTerminalSession(threadId: String?, cwd: String?, title: String?): CoreValueResult<TerminalSessionItem> =
        synchronized(lock) {
            val id = "term-${sequence.incrementAndGet()}"
            val resolvedCwd = cwd ?: "/Users/jun/Developer/goat"
            val session = TerminalSessionItem(
                sessionId = id,
                environmentId = activeEnvironmentProvider().ifBlank { "mac-studio" },
                threadId = threadId ?: "thread-m3b",
                cwd = resolvedCwd,
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(
                    title = title ?: "zsh · ${terminalSessions.size + 1}",
                    scrollbackLines = 1,
                    scrollbackLimit = 500,
                ),
                outputLines = listOf(TerminalOutputLine("$id-boot", "\u001B[32mConnected to $resolvedCwd\u001B[0m")),
            )
            terminalSessions.add(session)
            activeTerminalSessionId = id
            terminalRevision += 1L
            CoreValueResult.Success(session)
        }

    fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> = synchronized(lock) {
        val idx = terminalSessions.indexOfFirst { it.sessionId == sessionId }
        if (idx < 0) return CoreValueResult.Failure("Terminal session '$sessionId' not found.")
        val current = terminalSessions[idx]
        if (!current.status.isInteractive) {
            return CoreValueResult.Failure("Session '${current.metadata.title}' is ${current.status.label.lowercase()}. Reconnect before sending input.")
        }
        val lines = current.outputLines.toMutableList()
        for (text in simulateTerminalOutput(input, current.cwd)) {
            lines.add(TerminalOutputLine("ln-${sequence.incrementAndGet()}", text))
        }
        val cap = maxOf(1, current.metadata.scrollbackLimit)
        val bounded = if (lines.size > cap) lines.takeLast(cap) else lines
        val updated = current.copy(
            metadata = current.metadata.copy(scrollbackLines = bounded.size),
            cursor = current.cursor.copy(byteOffset = current.cursor.byteOffset + input.toByteArray().size.toLong()),
            outputLines = bounded,
        )
        terminalSessions[idx] = updated
        terminalRevision += 1L
        CoreValueResult.Success(updated)
    }

    fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> = synchronized(lock) {
        val idx = terminalSessions.indexOfFirst { it.sessionId == sessionId }
        if (idx < 0) return CoreValueResult.Failure("Terminal session '$sessionId' not found.")
        val current = terminalSessions[idx]
        val updated = current.copy(
            metadata = current.metadata.copy(scrollbackLines = 0),
            outputLines = emptyList(),
        )
        terminalSessions[idx] = updated
        terminalRevision += 1L
        CoreValueResult.Success(updated)
    }

    fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> = synchronized(lock) {
        val idx = terminalSessions.indexOfFirst { it.sessionId == sessionId }
        if (idx < 0) return CoreValueResult.Failure("Terminal session '$sessionId' not found.")
        val current = terminalSessions[idx]
        val nextGen = current.reconnectGeneration + 1L
        val lines = (current.outputLines + TerminalOutputLine(
            "ln-${sequence.incrementAndGet()}",
            "\u001B[32mReconnected (generation $nextGen)\u001B[0m",
        )).takeLast(maxOf(1, current.metadata.scrollbackLimit))
        val updated = current.copy(
            status = TerminalStatus.RUNNING,
            exitCode = null,
            metadata = current.metadata.copy(scrollbackLines = lines.size),
            reconnectGeneration = nextGen,
            cursor = current.cursor.copy(epoch = current.cursor.epoch + 1L),
            outputLines = lines,
        )
        terminalSessions[idx] = updated
        terminalRevision += 1L
        CoreValueResult.Success(updated)
    }

    /** Set once the sample terminal of the terminal list, which has no session behind it, is closed. */
    @Volatile
    var listedSampleClosed: Boolean = false
        private set

    fun closeListedTerminal(terminalId: String): CoreValueResult<TerminalSnapshot> {
        if (terminalId != PREVIEW_LISTED_SAMPLE_ID) return closeTerminalSession(terminalId)
        listedSampleClosed = true
        return loadTerminalSnapshot()
    }

    fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> = synchronized(lock) {
        if (terminalSessions.none { it.sessionId == sessionId }) {
            return CoreValueResult.Failure("Terminal session '$sessionId' not found.")
        }
        terminalSessions.removeAll { it.sessionId == sessionId }
        if (activeTerminalSessionId == sessionId) {
            activeTerminalSessionId = terminalSessions.firstOrNull()?.sessionId
        }
        terminalRevision += 1L
        CoreValueResult.Success(
            TerminalSnapshot(terminalRevision, activeTerminalSessionId, sessions = terminalSessions.toList()),
        )
    }

    fun loadPullRequests(filter: PrFilter): CoreValueResult<PrSnapshot> = synchronized(lock) {
        val all = prOrder.mapNotNull { prDetailsById[it]?.summary }
        val needle = filter.searchQuery?.trim()?.lowercase().orEmpty()
        val filtered = all.filter { item ->
            if (filter.state != null && item.state != filter.state) return@filter false
            if (!filter.repo.isNullOrBlank() && item.repo != filter.repo) return@filter false
            if (filter.watchedOnly && !item.watched) return@filter false
            if (needle.isNotEmpty()) {
                val match = item.title.lowercase().contains(needle) ||
                    item.author.lowercase().contains(needle) ||
                    item.headRef.lowercase().contains(needle) ||
                    "#${item.number}".contains(needle)
                if (!match) return@filter false
            }
            true
        }
        CoreValueResult.Success(
            PrSnapshot(
                revision = prRevision,
                filter = filter,
                totalCount = all.size,
                watchedCount = all.count { it.watched },
                items = filtered,
            ),
        )
    }

    fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem> = synchronized(lock) {
        val detail = prDetailsById[prId] ?: return CoreValueResult.Failure("Pull request '$prId' not found.")
        CoreValueResult.Success(detail)
    }

    fun setPullRequestWatched(prId: String, watched: Boolean): CoreValueResult<PrSummaryItem> = synchronized(lock) {
        val detail = prDetailsById[prId] ?: return CoreValueResult.Failure("Pull request '$prId' not found.")
        val nextSummary = detail.summary.copy(observedSeq = detail.summary.observedSeq + 1L, watched = watched)
        prDetailsById[prId] = detail.copy(summary = nextSummary)
        prRevision += 1L
        CoreValueResult.Success(nextSummary)
    }

    fun performPullRequestAction(prId: String, action: PrActionKind): CoreValueResult<PrDetailItem> = synchronized(lock) {
        val detail = prDetailsById[prId] ?: return CoreValueResult.Failure("Pull request '$prId' not found.")
        val s = detail.summary
        if (action.expectedHeadSha != s.headSha) {
            return CoreValueResult.Failure(
                "Head SHA changed on remote (expected ${action.expectedHeadSha.take(7)}, current ${s.headSha.take(7)}). Refresh before acting.",
            )
        }
        var nextState = s.state
        val nextComments = detail.reviewComments.toMutableList()
        when (action) {
            is PrActionKind.Merge -> {
                if (s.state != PrState.OPEN) {
                    return CoreValueResult.Failure("Only open pull requests can be merged (current state: ${s.state.label}).")
                }
                if (s.mergeable != PrMergeableState.MERGEABLE) {
                    return CoreValueResult.Failure("Cannot merge PR #${s.number}: ${s.mergeable.label}.")
                }
                if (s.checkRollup.state == PrCheckRollupState.FAILING) {
                    return CoreValueResult.Failure("Cannot merge PR #${s.number} while required checks are failing.")
                }
                nextState = PrState.MERGED
            }
            is PrActionKind.Approve -> {
                nextComments.add(
                    PrReviewCommentItem(
                        commentId = "rc-app-${nextComments.size + 1}",
                        author = "You",
                        body = "Approved PR #${s.number} at ${s.headSha.take(7)}.",
                        resolved = true,
                        createdAtMs = s.updatedAtMs + 1L,
                        event = PrReviewEvent.APPROVE,
                    ),
                )
            }
            is PrActionKind.RequestChanges -> {
                val trimmed = action.body.trim()
                if (trimmed.isEmpty()) return CoreValueResult.Failure("Provide feedback when requesting changes.")
                nextComments.add(
                    PrReviewCommentItem(
                        commentId = "rc-req-${nextComments.size + 1}",
                        author = "You",
                        body = trimmed,
                        resolved = false,
                        createdAtMs = s.updatedAtMs + 1L,
                        event = PrReviewEvent.REQUEST_CHANGES,
                    ),
                )
            }
            is PrActionKind.Close -> {
                if (s.state != PrState.OPEN && s.state != PrState.DRAFT) {
                    return CoreValueResult.Failure("PR #${s.number} cannot be closed from ${s.state.label}.")
                }
                nextState = PrState.CLOSED
            }
            is PrActionKind.Reopen -> {
                if (s.state != PrState.CLOSED) {
                    return CoreValueResult.Failure("Only closed pull requests can be reopened.")
                }
                nextState = PrState.OPEN
            }
        }
        val nextSummary = s.copy(
            state = nextState,
            mergeable = if (nextState == PrState.MERGED) PrMergeableState.UNKNOWN else s.mergeable,
            observedSeq = s.observedSeq + 1L,
            commentCount = nextComments.size,
            unresolvedCommentCount = nextComments.count { !it.resolved },
            updatedAtMs = s.updatedAtMs + 1L,
        )
        val updated = detail.copy(summary = nextSummary, reviewComments = nextComments)
        prDetailsById[prId] = updated
        prRevision += 1L
        CoreValueResult.Success(updated)
    }

    private fun buildFilesSnapshotLocked(): FilesSnapshot {
        val visible = mutableListOf<FileTreeEntryItem>()
        fun appendChildren(dir: String) {
            for (entry in directoryEntries[dir].orEmpty()) {
                val isExpanded = entry.kind == FileEntryKind.DIRECTORY && entry.path in expandedDirectories
                visible.add(entry.copy(expanded = isExpanded))
                if (isExpanded) appendChildren(entry.path)
            }
        }
        appendChildren("")
        return FilesSnapshot(filesRevision, directoryEntries.size, filePreviews.size, visible)
    }

    private fun validateRelativePath(path: String, allowEmpty: Boolean): String? {
        if (path.isEmpty()) return if (allowEmpty) null else "Path cannot be empty."
        if (path.contains('\u0000') || path.contains('\\') || path.startsWith("/") || path.split("/").contains("..")) {
            return "Invalid workspace path '$path': traversal rejected."
        }
        return null
    }

    private fun simulateTerminalOutput(input: String, cwd: String): List<String> = when (input) {
        "\u0003" -> listOf("^C")
        "\t" -> listOf("[tab-complete] apps/  crates/  README.md")
        "\u001B" -> listOf("^[ (ESC)")
        "\u001B[A" -> listOf("[history↑] swift test")
        "\u001B[B" -> listOf("[history↓]")
        "\u001B[C", "\u001B[D" -> listOf("[cursor]")
        else -> {
            val trimmed = input.trim()
            if (trimmed == "pwd") listOf("% pwd", cwd) else listOf("% $trimmed", "\u001B[32mok\u001B[0m ($trimmed)")
        }
    }
}
