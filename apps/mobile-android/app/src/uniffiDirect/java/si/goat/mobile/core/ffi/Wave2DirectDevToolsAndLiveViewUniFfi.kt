package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.DiffReadStoreHandle
import expo.modules.goatpenrs.core.FfiControlLease
import expo.modules.goatpenrs.core.FfiControlLeaseHolder
import expo.modules.goatpenrs.core.FfiDiffChange as NativeDiffChange
import expo.modules.goatpenrs.core.FfiDiffFile as NativeDiffFile
import expo.modules.goatpenrs.core.FfiDiffFileSummary as NativeDiffFileSummary
import expo.modules.goatpenrs.core.FfiDiffHunk as NativeDiffHunk
import expo.modules.goatpenrs.core.FfiDiffLine as NativeDiffLine
import expo.modules.goatpenrs.core.FfiDiffParseConfig as NativeDiffParseConfig
import expo.modules.goatpenrs.core.FfiDiffScope as NativeDiffScope
import expo.modules.goatpenrs.core.FfiFileEntryKind
import expo.modules.goatpenrs.core.FfiFileTreeEntry
import expo.modules.goatpenrs.core.FfiFileTreeEntryInput
import expo.modules.goatpenrs.core.FfiLiveViewAccessMode
import expo.modules.goatpenrs.core.FfiLiveViewFrameTelemetryInput
import expo.modules.goatpenrs.core.FfiLiveViewInputAction
import expo.modules.goatpenrs.core.FfiLiveViewPointerButton
import expo.modules.goatpenrs.core.FfiLiveViewSession
import expo.modules.goatpenrs.core.FfiLiveViewSessionStatus
import expo.modules.goatpenrs.core.FfiLiveViewTargetKind
import expo.modules.goatpenrs.core.FfiLiveViewTelemetry
import expo.modules.goatpenrs.core.FfiPrivacyCurtainReason
import expo.modules.goatpenrs.core.FfiPrivacyCurtainState
import expo.modules.goatpenrs.core.FfiTerminalCursor
import expo.modules.goatpenrs.core.FfiTerminalDimensions
import expo.modules.goatpenrs.core.FfiTerminalResizeOutcome
import expo.modules.goatpenrs.core.FfiTerminalSession
import expo.modules.goatpenrs.core.FfiTerminalSessionInput
import expo.modules.goatpenrs.core.FfiTerminalStatus
import expo.modules.goatpenrs.core.FilesStoreHandle
import expo.modules.goatpenrs.core.LiveViewStoreHandle
import expo.modules.goatpenrs.core.MvpDomainException
import expo.modules.goatpenrs.core.TerminalStoreHandle
import expo.modules.goatpenrs.core.defaultDiffParseConfig as nativeDefaultDiffParseConfig
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileLineSliceItem
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.features.devtools.TerminalCursor
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.diff.FfiDiffChange
import si.goat.mobile.features.devtools.diff.FfiDiffChangeBatch
import si.goat.mobile.features.devtools.diff.FfiDiffFile
import si.goat.mobile.features.devtools.diff.FfiDiffFileStatus
import si.goat.mobile.features.devtools.diff.FfiDiffFileSummary
import si.goat.mobile.features.devtools.diff.FfiDiffHunk
import si.goat.mobile.features.devtools.diff.FfiDiffLine
import si.goat.mobile.features.devtools.diff.FfiDiffLineKind
import si.goat.mobile.features.devtools.diff.FfiDiffParseConfig
import si.goat.mobile.features.devtools.diff.FfiDiffScope
import si.goat.mobile.features.devtools.diff.FfiDiffSnapshot
import si.goat.mobile.features.devtools.diff.RustDiffReadStoreBinding
import si.goat.mobile.features.devtools.files.RustFilesStoreAdapter
import si.goat.mobile.features.devtools.files.WorkspacePathValidator
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeCommit
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeOutcome
import si.goat.mobile.features.devtools.terminal.RustTerminalSessionInput
import si.goat.mobile.features.devtools.terminal.RustTerminalStoreAdapter
import si.goat.mobile.features.liveview.RustControlLease
import si.goat.mobile.features.liveview.RustControlLeaseHolder
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustLiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.RustLiveViewInputAction
import si.goat.mobile.features.liveview.RustLiveViewPointerButton
import si.goat.mobile.features.liveview.RustLiveViewSession
import si.goat.mobile.features.liveview.RustLiveViewSessionStatus
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewTargetKind
import si.goat.mobile.features.liveview.RustLiveViewTelemetry
import si.goat.mobile.features.liveview.RustPrivacyCurtainReason
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.liveview.RustValidatedLiveViewInput

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for `DiffReadStoreHandle`,
 * `FilesStoreHandle`, `TerminalStoreHandle`, and `LiveViewStoreHandle`.
 */
internal object Wave2DirectDevToolsAndLiveViewUniFfi {
    fun defaultDiffParseConfig(): FfiDiffParseConfig? =
        try {
            val c = nativeDefaultDiffParseConfig()
            FfiDiffParseConfig(c.maxTotalBytes.toLong(), c.maxFileBytes.toLong(), c.maxLinesPerFile.toInt())
        } catch (_: LinkageError) {
            null
        }

    fun createDiffReadStore(config: FfiDiffParseConfig): RustDiffReadStoreBinding? =
        try {
            val nativeCfg = NativeDiffParseConfig(
                maxTotalBytes = config.maxTotalBytes.coerceAtLeast(0L).toULong(),
                maxFileBytes = config.maxFileBytes.coerceAtLeast(0L).toULong(),
                maxLinesPerFile = config.maxLinesPerFile.coerceAtLeast(0).toUInt(),
            )
            DirectDiffReadStoreBinding(DiffReadStoreHandle(nativeCfg))
        } catch (_: LinkageError) {
            null
        }

    fun createFilesStore(maxPreviewBytes: Long, maxSliceLines: Int): RustFilesStoreAdapter? =
        try {
            DirectFilesStoreAdapter(
                FilesStoreHandle(
                    maxPreviewBytes = maxPreviewBytes.coerceAtLeast(0L).toULong(),
                    maxSliceLines = maxSliceLines.coerceAtLeast(1).toUInt(),
                ),
            )
        } catch (_: LinkageError) {
            null
        }

    fun createTerminalStore(resizeDebounceMs: Long): RustTerminalStoreAdapter? =
        try {
            DirectTerminalStoreAdapter(TerminalStoreHandle(resizeDebounceMs.coerceAtLeast(0L).toULong()))
        } catch (_: LinkageError) {
            null
        }

    fun createLiveViewStore(environmentId: String): RustLiveViewStoreAdapter? =
        try {
            DirectLiveViewStoreAdapter(LiveViewStoreHandle(environmentId))
        } catch (_: LinkageError) {
            null
        }
}

private class DirectDiffReadStoreBinding(private val handle: DiffReadStoreHandle) : RustDiffReadStoreBinding {
    private fun FfiDiffScope.toNative() = NativeDiffScope.valueOf(name)
    private fun NativeDiffScope.toDomain() = FfiDiffScope.valueOf(name)

    private fun NativeDiffFileSummary.toDomain() = FfiDiffFileSummary(
        path = path,
        oldPath = oldPath,
        status = FfiDiffFileStatus.valueOf(status.name),
        additions = additions.toInt(),
        deletions = deletions.toInt(),
        isBinary = isBinary,
        isTruncated = isTruncated,
        reviewed = reviewed,
        syntaxHint = syntaxHint,
    )

    private fun NativeDiffLine.toDomain() = FfiDiffLine(
        kind = FfiDiffLineKind.valueOf(kind.name),
        oldLine = oldLine?.toInt(),
        newLine = newLine?.toInt(),
        content = content,
    )

    private fun NativeDiffHunk.toDomain() = FfiDiffHunk(
        header = header,
        heading = heading,
        oldStart = oldStart.toInt(),
        oldCount = oldCount.toInt(),
        newStart = newStart.toInt(),
        newCount = newCount.toInt(),
        lines = lines.map { it.toDomain() },
    )

    private fun NativeDiffFile.toDomain() = FfiDiffFile(
        summary = summary.toDomain(),
        truncationReason = truncationReason,
        hunks = hunks.map { it.toDomain() },
    )

    override fun loadUnifiedDiff(scope: FfiDiffScope, rawDiff: String): Result<List<FfiDiffFileSummary>> =
        runCatching { handle.loadUnifiedDiff(scope.toNative(), rawDiff).map { it.toDomain() } }

    override fun setReviewed(scope: FfiDiffScope, path: String, reviewed: Boolean): Result<Boolean> =
        runCatching { handle.setReviewed(scope.toNative(), path, reviewed) }

    override fun toggleReviewed(scope: FfiDiffScope, path: String): Result<Boolean> =
        runCatching { handle.toggleReviewed(scope.toNative(), path) }

    override fun clearScope(scope: FfiDiffScope): Result<Boolean> =
        runCatching { handle.clearScope(scope.toNative()) }

    override fun fileTreeSummary(scope: FfiDiffScope): Result<List<FfiDiffFileSummary>> =
        runCatching { handle.fileTreeSummary(scope.toNative()).map { it.toDomain() } }

    override fun fileDiff(scope: FfiDiffScope, path: String): Result<FfiDiffFile> =
        runCatching { handle.fileDiff(scope.toNative(), path).toDomain() }

    override fun snapshot(scope: FfiDiffScope): Result<FfiDiffSnapshot> = runCatching {
        val s = handle.snapshot(scope.toNative())
        FfiDiffSnapshot(
            scope = s.scope.toDomain(),
            revision = s.revision.toLong(),
            totalFiles = s.totalFiles.toInt(),
            reviewedFiles = s.reviewedFiles.toInt(),
            totalAdditions = s.totalAdditions.toInt(),
            totalDeletions = s.totalDeletions.toInt(),
            files = s.files.map { it.toDomain() },
        )
    }

    override fun revision(): Result<Long> = runCatching { handle.revision().toLong() }
    override fun pendingChanges(): Result<Long> = runCatching { handle.pendingChanges().toLong() }

    override fun drainChanges(byteBudget: Long): Result<FfiDiffChangeBatch> = runCatching {
        val b = handle.drainChanges(byteBudget.coerceAtLeast(0L).toULong())
        FfiDiffChangeBatch(
            fromRevision = b.fromRevision.toLong(),
            revision = b.revision.toLong(),
            changes = b.changes.map { c ->
                when (c) {
                    is NativeDiffChange.ScopeLoaded -> FfiDiffChange.ScopeLoaded(
                        c.scope.toDomain(), c.fileCount.toInt(), c.totalAdditions.toInt(), c.totalDeletions.toInt(),
                    )
                    is NativeDiffChange.FileReviewedChanged -> FfiDiffChange.FileReviewedChanged(
                        c.scope.toDomain(), c.path, c.reviewed,
                    )
                    is NativeDiffChange.ScopeCleared -> FfiDiffChange.ScopeCleared(c.scope.toDomain())
                }
            },
            hasMore = b.hasMore,
        )
    }
}

private class DirectFilesStoreAdapter(private val handle: FilesStoreHandle) : RustFilesStoreAdapter {
    private val lock = Any()
    private val entriesByDir = LinkedHashMap<String, List<FileTreeEntryItem>>()
    private val expandedDirs = LinkedHashSet<String>()

    private fun hasWindowsDrivePrefix(s: String): Boolean =
        s.length >= 2 && s[0].isLetter() && s[0].code < 0x80 && s[1] == ':'

    private fun validateBaseDir(raw: String): String {
        if (raw.any { it.code < 0x20 || it.code == 0x7F }) {
            throw IllegalArgumentException("Path contains control characters")
        }
        if (raw.contains('\\') || raw.startsWith('/') || raw.startsWith('~') || hasWindowsDrivePrefix(raw)) {
            throw IllegalArgumentException("Path outside workspace: $raw")
        }
        val segments = ArrayList<String>()
        for (seg in raw.split('/')) {
            if (seg.isEmpty() || seg == ".") continue
            if (seg == "..") throw IllegalArgumentException("Path traversal rejected: $raw")
            segments.add(seg)
        }
        val first = segments.firstOrNull()
        if (first != null && (hasWindowsDrivePrefix(first) || first.startsWith('~'))) {
            throw IllegalArgumentException("Path outside workspace: $raw")
        }
        val normalized = segments.joinToString("/")
        WorkspacePathValidator.validateRelativePath(normalized, allowEmpty = true)?.let {
            throw IllegalArgumentException(it)
        }
        return normalized
    }

    private fun FfiFileTreeEntry.toDomain() = FileTreeEntryItem(
        path = path,
        name = name,
        kind = FileEntryKind.valueOf(kind.name),
        depth = depth.toInt(),
        sizeBytes = sizeBytes?.toLong(),
        ignored = ignored,
        expanded = expanded,
        loaded = loaded,
    )

    override fun setDirectoryEntries(dirPath: String, entries: List<FileTreeEntryItem>): List<FileTreeEntryItem> {
        val normDir = validateBaseDir(dirPath)
        val result = handle.setDirectoryEntries(
            dirPath = normDir,
            entries = entries.map { e ->
                FfiFileTreeEntryInput(
                    path = e.path,
                    kind = FfiFileEntryKind.valueOf(e.kind.name),
                    sizeBytes = e.sizeBytes?.coerceAtLeast(0L)?.toULong(),
                    ignored = e.ignored,
                )
            },
        ).map { it.toDomain() }
        synchronized(lock) { entriesByDir[normDir] = result }
        return result
    }

    override fun setDirExpanded(dirPath: String, expanded: Boolean): Boolean {
        val normDir = validateBaseDir(dirPath)
        val updated = handle.setDirExpanded(normDir, expanded)
        synchronized(lock) {
            if (expanded) expandedDirs.add(normDir) else expandedDirs.remove(normDir)
        }
        return updated
    }

    private fun subtreeEntriesLocked(baseDir: String): List<FileTreeEntryItem> = buildList {
        fun append(dir: String) {
            for (e in entriesByDir[dir].orEmpty()) {
                val exp = e.kind == FileEntryKind.DIRECTORY && e.path in expandedDirs
                add(e.copy(expanded = exp, loaded = e.path in entriesByDir))
                if (exp) append(e.path)
            }
        }
        append(baseDir)
    }

    override fun visibleTree(baseDir: String): List<FileTreeEntryItem> {
        val norm = validateBaseDir(baseDir)
        val all = handle.visibleTree().map { it.toDomain() }
        if (norm.isEmpty()) return all
        val filtered = all.filter { it.path.startsWith("$norm/") }
        if (filtered.isNotEmpty()) return filtered
        return synchronized(lock) { subtreeEntriesLocked(norm) }
    }

    override fun cacheFilePreview(
        path: String,
        content: String,
        isBinary: Boolean,
        totalBytes: Long,
    ): FilePreviewMetaItem {
        val m = handle.cacheFilePreview(path, content, isBinary, totalBytes.coerceAtLeast(0L).toULong())
        return FilePreviewMetaItem(
            path = m.path,
            totalBytes = m.totalBytes.toLong(),
            totalLines = m.totalLines.toInt(),
            isBinary = m.isBinary,
            truncated = m.truncated,
        )
    }

    override fun sliceFileLines(path: String, startLine: Int, endLine: Int): FileLineSliceItem? {
        require(startLine >= 1 && endLine >= 1) { "Line numbers must be >= 1 (got $startLine..$endLine)" }
        return try {
            val s = handle.sliceFileLines(path, startLine.toUInt(), endLine.toUInt())
            FileLineSliceItem(
                path = s.path,
                startLine = s.startLine.toInt(),
                endLine = s.endLine.toInt(),
                totalLines = s.totalLines.toInt(),
                isBinary = s.isBinary,
                hasMore = s.hasMore,
                lines = s.lines.map { FileLineItem(it.lineNumber.toInt(), it.text) },
            )
        } catch (_: MvpDomainException.NotFound) {
            null
        }
    }

    override fun invalidatePath(path: String): Boolean {
        val norm = validateBaseDir(path)
        val hit = handle.invalidatePath(norm)
        synchronized(lock) {
            if (norm.isEmpty()) {
                entriesByDir.clear()
                expandedDirs.clear()
            } else {
                entriesByDir.remove(norm)
                expandedDirs.remove(norm)
                entriesByDir.keys.removeAll { it.startsWith("$norm/") }
                expandedDirs.removeAll { it.startsWith("$norm/") }
            }
        }
        return hit
    }

    override fun clear() {
        handle.clear()
        synchronized(lock) {
            entriesByDir.clear()
            expandedDirs.clear()
        }
    }

    override fun snapshot(baseDir: String): FilesSnapshot {
        val norm = validateBaseDir(baseDir)
        val snap = handle.snapshot()
        val all = snap.visibleEntries.map { it.toDomain() }
        val entries = if (norm.isEmpty()) {
            all
        } else {
            val filtered = all.filter { it.path.startsWith("$norm/") }
            filtered.ifEmpty { synchronized(lock) { subtreeEntriesLocked(norm) } }
        }
        return FilesSnapshot(
            revision = snap.revision.toLong(),
            cachedDirectoryCount = snap.cachedDirectoryCount.toInt(),
            cachedPreviewCount = snap.cachedPreviewCount.toInt(),
            visibleEntries = entries,
        )
    }
}

private class DirectTerminalStoreAdapter(private val handle: TerminalStoreHandle) : RustTerminalStoreAdapter {
    private val lock = Any()
    private val outputLinesBySession = ConcurrentHashMap<String, List<TerminalOutputLine>>()

    private fun FfiTerminalSession.toDomain(): TerminalSessionItem {
        val lines = outputLinesBySession[sessionId].orEmpty()
        val cap = metadata.scrollbackLimit.toLong().coerceIn(1L, Int.MAX_VALUE.toLong()).toInt()
        val bounded = if (lines.size > cap) lines.takeLast(cap) else lines
        return TerminalSessionItem(
            sessionId = sessionId,
            environmentId = environmentId,
            threadId = threadId,
            cwd = cwd,
            status = TerminalStatus.valueOf(status.name),
            exitCode = exitCode,
            dimensions = TerminalDimensions(dimensions.cols.toInt(), dimensions.rows.toInt()),
            metadata = TerminalMetadata(
                title = metadata.title,
                scrollbackLines = maxOf(metadata.scrollbackLines.toLong().coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), bounded.size),
                scrollbackLimit = cap,
                altScreen = metadata.altScreen,
                bellCount = metadata.bellCount.toLong(),
                lastOutputAtMs = metadata.lastOutputAtMs?.toLong(),
            ),
            reconnectGeneration = reconnectGeneration.toLong(),
            cursor = TerminalCursor(cursor.epoch.toLong(), cursor.byteOffset.toLong()),
            outputLines = bounded,
        )
    }

    private fun TerminalDimensions.toNative() = FfiTerminalDimensions(
        cols = cols.coerceIn(20, 500).toUShort(),
        rows = rows.coerceIn(5, 200).toUShort(),
    )

    override fun upsertSession(input: RustTerminalSessionInput): TerminalSessionItem =
        handle.upsertSession(
            FfiTerminalSessionInput(
                sessionId = input.sessionId,
                environmentId = input.environmentId,
                threadId = input.threadId,
                cwd = input.cwd,
                title = input.title,
                dimensions = input.dimensions.toNative(),
                status = FfiTerminalStatus.valueOf(input.status.name),
                reconnectGeneration = input.reconnectGeneration.coerceAtLeast(0L).toULong(),
                scrollbackLimit = input.scrollbackLimit?.coerceAtLeast(1)?.toUInt(),
            ),
        ).toDomain()

    override fun upsertItem(item: TerminalSessionItem): TerminalSessionItem = synchronized(lock) {
        val cap = maxOf(1, item.metadata.scrollbackLimit)
        val upserted = handle.upsertSession(
            FfiTerminalSessionInput(
                sessionId = item.sessionId,
                environmentId = item.environmentId,
                threadId = item.threadId,
                cwd = item.cwd,
                title = item.metadata.title,
                dimensions = item.dimensions.toNative(),
                status = FfiTerminalStatus.valueOf(item.status.name),
                reconnectGeneration = item.reconnectGeneration.coerceAtLeast(0L).toULong(),
                scrollbackLimit = cap.toUInt(),
            ),
        )
        if (item.status == TerminalStatus.EXITED && item.exitCode != null) {
            runCatching {
                handle.markExited(
                    item.sessionId,
                    item.reconnectGeneration.coerceAtLeast(0L).toULong(),
                    item.exitCode,
                )
            }
        }
        outputLinesBySession[item.sessionId] = item.outputLines.takeLast(cap)
        runCatching { handle.session(item.sessionId) }.getOrDefault(upserted).toDomain()
    }

    override fun setActiveSession(sessionId: String?): String? = handle.setActiveSession(sessionId)

    override fun requestResize(sessionId: String, dimensions: TerminalDimensions, nowMs: Long): RustTerminalResizeOutcome =
        try {
            when (val res = handle.requestResize(sessionId, dimensions.toNative(), nowMs.coerceAtLeast(0L).toULong())) {
                is FfiTerminalResizeOutcome.Unchanged -> RustTerminalResizeOutcome.Unchanged
                is FfiTerminalResizeOutcome.Cancelled -> RustTerminalResizeOutcome.Cancelled
                is FfiTerminalResizeOutcome.Debounced -> RustTerminalResizeOutcome.Debounced(res.flushAtMs.toLong())
            }
        } catch (_: MvpDomainException.SessionClosed) {
            RustTerminalResizeOutcome.Unchanged
        } catch (_: MvpDomainException.NotFound) {
            RustTerminalResizeOutcome.Unchanged
        }

    override fun nextResizeDeadlineMs(): Long? = handle.nextResizeDeadlineMs()?.toLong()

    override fun flushDueResizes(nowMs: Long): List<RustTerminalResizeCommit> =
        handle.flushDueResizes(nowMs.coerceAtLeast(0L).toULong()).map { c ->
            RustTerminalResizeCommit(
                sessionId = c.sessionId,
                dimensions = TerminalDimensions(c.dimensions.cols.toInt(), c.dimensions.rows.toInt()),
                reconnectGeneration = c.reconnectGeneration.toLong(),
            )
        }

    override fun beginReconnect(sessionId: String, newGeneration: Long): Long =
        handle.beginReconnect(sessionId, newGeneration.coerceAtLeast(0L).toULong()).toLong()

    override fun completeReconnect(
        sessionId: String,
        generation: Long,
        cursorEpoch: Long,
        cursorByteOffset: Long,
    ): TerminalSessionItem = handle.completeReconnect(
        sessionId = sessionId,
        generation = generation.coerceAtLeast(0L).toULong(),
        cursor = FfiTerminalCursor(
            epoch = cursorEpoch.coerceAtLeast(0L).toULong(),
            byteOffset = cursorByteOffset.coerceAtLeast(0L).toULong(),
        ),
    ).toDomain()

    override fun closeSession(sessionId: String): Boolean = handle.closeSession(sessionId)

    override fun removeSession(sessionId: String): Boolean = synchronized(lock) {
        outputLinesBySession.remove(sessionId)
        handle.removeSession(sessionId)
    }

    override fun listSessions(): List<TerminalSessionItem> = handle.listSessions().map { it.toDomain() }

    override fun session(sessionId: String): TerminalSessionItem? =
        try { handle.session(sessionId).toDomain() } catch (_: MvpDomainException.NotFound) { null }

    override fun snapshot(): TerminalSnapshot {
        val s = handle.snapshot()
        return TerminalSnapshot(
            revision = s.revision.toLong(),
            activeSessionId = s.activeSessionId,
            resizeDebounceMs = s.resizeDebounceMs.toLong(),
            sessions = s.sessions.map { it.toDomain() },
        )
    }

    override fun clear() = synchronized(lock) {
        outputLinesBySession.clear()
        for (s in handle.listSessions()) {
            handle.removeSession(s.sessionId)
        }
    }
}

private class DirectLiveViewStoreAdapter(private val handle: LiveViewStoreHandle) : RustLiveViewStoreAdapter {
    private fun FfiPrivacyCurtainState.toDomain(): RustPrivacyCurtainState = when (this) {
        is FfiPrivacyCurtainState.Clear -> RustPrivacyCurtainState.Clear
        is FfiPrivacyCurtainState.Engaged -> RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.valueOf(reason.name))
    }

    private fun RustPrivacyCurtainState.toNative(): FfiPrivacyCurtainState = when (this) {
        RustPrivacyCurtainState.Clear -> FfiPrivacyCurtainState.Clear
        is RustPrivacyCurtainState.Engaged -> FfiPrivacyCurtainState.Engaged(FfiPrivacyCurtainReason.valueOf(reason.name))
    }

    private fun FfiControlLease.toDomain() = RustControlLease(
        holder = RustControlLeaseHolder.valueOf(holder.name),
        leaseId = leaseId,
        grantedAtMs = grantedAtMs.toLong(),
        expiresAtMs = expiresAtMs.toLong(),
    )

    private fun RustControlLease.toNative() = FfiControlLease(
        holder = FfiControlLeaseHolder.valueOf(holder.name),
        leaseId = leaseId,
        grantedAtMs = grantedAtMs.coerceAtLeast(0L).toULong(),
        expiresAtMs = expiresAtMs.coerceAtLeast(0L).toULong(),
    )

    private fun FfiLiveViewTelemetry.toDomain() = RustLiveViewTelemetry(
        frameWidth = frameWidth.toInt(),
        frameHeight = frameHeight.toInt(),
        viewportWidth = viewportWidth.toInt(),
        viewportHeight = viewportHeight.toInt(),
        lastFrameSeq = lastFrameSeq.toLong(),
        framesReceived = framesReceived.toLong(),
        framesDropped = framesDropped.toLong(),
        lastFrameAtMs = lastFrameAtMs.toLong(),
        frameRedacted = frameRedacted,
    )

    private fun FfiLiveViewSession.toDomain() = RustLiveViewSession(
        sessionId = sessionId,
        environmentId = environmentId,
        targetKind = RustLiveViewTargetKind.valueOf(targetKind.name),
        targetId = targetId,
        status = RustLiveViewSessionStatus.valueOf(status.name),
        accessMode = RustLiveViewAccessMode.valueOf(accessMode.name),
        privacyCurtain = privacyCurtain.toDomain(),
        controlLease = controlLease.toDomain(),
        telemetry = telemetry.toDomain(),
    )

    private fun RustLiveViewInputAction.toNative(): FfiLiveViewInputAction = when (this) {
        is RustLiveViewInputAction.Tap -> FfiLiveViewInputAction.Tap(x, y)
        is RustLiveViewInputAction.PointerMove -> FfiLiveViewInputAction.PointerMove(x, y)
        is RustLiveViewInputAction.PointerDown ->
            FfiLiveViewInputAction.PointerDown(x, y, FfiLiveViewPointerButton.valueOf(button.name))
        is RustLiveViewInputAction.PointerUp ->
            FfiLiveViewInputAction.PointerUp(x, y, FfiLiveViewPointerButton.valueOf(button.name))
        is RustLiveViewInputAction.Scroll -> FfiLiveViewInputAction.Scroll(x, y, deltaX, deltaY)
        is RustLiveViewInputAction.Swipe ->
            FfiLiveViewInputAction.Swipe(startX, startY, endX, endY, durationMs.coerceAtLeast(0).toUInt())
        is RustLiveViewInputAction.TextInput -> FfiLiveViewInputAction.TextInput(text)
        is RustLiveViewInputAction.KeyPress -> FfiLiveViewInputAction.KeyPress(key, down)
        is RustLiveViewInputAction.HistoryNavigate -> FfiLiveViewInputAction.HistoryNavigate(back)
    }

    private fun FfiLiveViewInputAction.toDomain(): RustLiveViewInputAction = when (this) {
        is FfiLiveViewInputAction.Tap -> RustLiveViewInputAction.Tap(x, y)
        is FfiLiveViewInputAction.PointerMove -> RustLiveViewInputAction.PointerMove(x, y)
        is FfiLiveViewInputAction.PointerDown ->
            RustLiveViewInputAction.PointerDown(x, y, RustLiveViewPointerButton.valueOf(button.name))
        is FfiLiveViewInputAction.PointerUp ->
            RustLiveViewInputAction.PointerUp(x, y, RustLiveViewPointerButton.valueOf(button.name))
        is FfiLiveViewInputAction.Scroll -> RustLiveViewInputAction.Scroll(x, y, deltaX, deltaY)
        is FfiLiveViewInputAction.Swipe ->
            RustLiveViewInputAction.Swipe(startX, startY, endX, endY, durationMs.toInt())
        is FfiLiveViewInputAction.TextInput -> RustLiveViewInputAction.TextInput(text)
        is FfiLiveViewInputAction.KeyPress -> RustLiveViewInputAction.KeyPress(key, down)
        is FfiLiveViewInputAction.HistoryNavigate -> RustLiveViewInputAction.HistoryNavigate(back)
    }

    override fun openSession(
        sessionId: String,
        targetKind: RustLiveViewTargetKind,
        targetId: String,
        accessMode: RustLiveViewAccessMode,
    ): RustLiveViewSession = handle.openSession(
        sessionId = sessionId,
        targetKind = FfiLiveViewTargetKind.valueOf(targetKind.name),
        targetId = targetId,
        accessMode = FfiLiveViewAccessMode.valueOf(accessMode.name),
    ).toDomain()

    override fun session(sessionId: String): RustLiveViewSession? = handle.session(sessionId)?.toDomain()
    override fun sessions(): List<RustLiveViewSession> = handle.sessions().map { it.toDomain() }

    override fun setSessionStatus(sessionId: String, status: RustLiveViewSessionStatus) =
        handle.setSessionStatus(sessionId, FfiLiveViewSessionStatus.valueOf(status.name))

    override fun setAccessMode(sessionId: String, mode: RustLiveViewAccessMode) =
        handle.setAccessMode(sessionId, FfiLiveViewAccessMode.valueOf(mode.name))

    override fun setPrivacyCurtain(sessionId: String, state: RustPrivacyCurtainState) =
        handle.setPrivacyCurtain(sessionId, state.toNative())

    override fun ingestFrameTelemetry(
        sessionId: String,
        frame: RustLiveViewFrameTelemetryInput,
    ): RustLiveViewTelemetry = handle.ingestFrameTelemetry(
        sessionId = sessionId,
        frame = FfiLiveViewFrameTelemetryInput(
            seq = frame.frameSeq.coerceAtLeast(0L).toULong(),
            frameWidth = frame.frameWidth.coerceAtLeast(0).toUInt(),
            frameHeight = frame.frameHeight.coerceAtLeast(0).toUInt(),
            viewportWidth = frame.viewportWidth.coerceAtLeast(0).toUInt(),
            viewportHeight = frame.viewportHeight.coerceAtLeast(0).toUInt(),
            capturedAtMs = frame.receivedAtMs.coerceAtLeast(0L).toULong(),
            ageMs = 0UL,
            curtainEngaged = frame.frameRedacted,
            curtainReason = if (frame.frameRedacted) FfiPrivacyCurtainReason.UNKNOWN else null,
        ),
    ).toDomain()

    override fun applyControlLease(sessionId: String, lease: RustControlLease) =
        handle.applyControlLease(sessionId, lease.toNative())

    override fun prepareInputAction(
        sessionId: String,
        action: RustLiveViewInputAction,
        nowMs: Long,
    ): RustValidatedLiveViewInput {
        val v = handle.prepareInputAction(sessionId, action.toNative(), nowMs.coerceAtLeast(0L).toULong())
        return RustValidatedLiveViewInput(v.sessionId, v.clampedAction.toDomain(), v.wasClamped)
    }

    override fun closeSession(sessionId: String): Boolean = handle.closeSession(sessionId)
}
