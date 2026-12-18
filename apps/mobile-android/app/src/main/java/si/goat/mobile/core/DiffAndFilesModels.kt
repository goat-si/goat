package si.goat.mobile.core

// Diff Viewer Models (1:1 mirror of iOS GoatCoreDiffAndFilesModels.swift & Rust M1-H1 diff_read)

enum class DiffScope(val label: String) {
    WORKING_TREE("Working Tree"),
    STAGED("Staged"),
    BRANCH_BASE("Branch Base"),
}

enum class DiffFileStatus(val shortCode: String) {
    ADDED("A"),
    MODIFIED("M"),
    DELETED("D"),
    RENAMED("R"),
    BINARY("B"),
}

enum class DiffLineKind {
    CONTEXT,
    ADDITION,
    DELETION,
    NO_NEWLINE,
}

data class DiffLineItem(
    val id: String,
    val kind: DiffLineKind,
    val oldLine: Int?,
    val newLine: Int?,
    val content: String,
)

data class DiffHunkItem(
    val id: String,
    val header: String,
    val heading: String? = null,
    val oldStart: Int,
    val oldCount: Int,
    val newStart: Int,
    val newCount: Int,
    val lines: List<DiffLineItem>,
)

data class DiffFileSummaryItem(
    val path: String,
    val oldPath: String? = null,
    val status: DiffFileStatus,
    val additions: Int,
    val deletions: Int,
    val isBinary: Boolean = false,
    val isTruncated: Boolean = false,
    val reviewed: Boolean = false,
    val syntaxHint: String = "text",
)

data class DiffFileDetail(
    val summary: DiffFileSummaryItem,
    val truncationReason: String? = null,
    val hunks: List<DiffHunkItem>,
)

data class DiffSnapshot(
    val scope: DiffScope,
    val revision: Long,
    val totalFiles: Int,
    val reviewedFiles: Int,
    val totalAdditions: Int,
    val totalDeletions: Int,
    val files: List<DiffFileSummaryItem>,
)

// Files Browser Models (1:1 mirror of iOS GoatCoreDiffAndFilesModels.swift & Rust M1-H1 files)

enum class FileEntryKind {
    FILE,
    DIRECTORY,
    SYMLINK,
}

data class FileTreeEntryItem(
    val path: String,
    val name: String,
    val kind: FileEntryKind,
    val depth: Int,
    val sizeBytes: Long? = null,
    val ignored: Boolean = false,
    val expanded: Boolean = false,
    val loaded: Boolean = true,
)

data class FilePreviewMetaItem(
    val path: String,
    val totalBytes: Long,
    val totalLines: Int,
    val isBinary: Boolean,
    val truncated: Boolean,
    val maxPreviewBytes: Long = 262_144L,
    val exceedsSizeLimit: Boolean = false,
)

data class FileLineItem(
    val lineNumber: Int,
    val text: String,
)

data class FileLineSliceItem(
    val path: String,
    val startLine: Int,
    val endLine: Int,
    val totalLines: Int,
    val isBinary: Boolean,
    val hasMore: Boolean,
    val lines: List<FileLineItem>,
)

data class FilePreviewResult(
    val meta: FilePreviewMetaItem,
    val slice: FileLineSliceItem?,
    val syntaxHint: String = "text",
) {
    /** Defense-in-depth fail-closed binary check (honors either meta or slice flag). */
    val isBinaryBlocked: Boolean
        get() = meta.isBinary || (slice?.isBinary == true)

    /** Defense-in-depth fail-closed size check (honors either explicit flag or byte ceiling). */
    val isOversizedBlocked: Boolean
        get() = meta.exceedsSizeLimit || meta.totalBytes > meta.maxPreviewBytes
}

data class FileSearchMatchItem(
    val path: String,
    val name: String,
    val kind: FileEntryKind,
    val score: Int,
)

data class FilesSnapshot(
    val revision: Long,
    val cachedDirectoryCount: Int,
    val cachedPreviewCount: Int,
    val visibleEntries: List<FileTreeEntryItem>,
)
