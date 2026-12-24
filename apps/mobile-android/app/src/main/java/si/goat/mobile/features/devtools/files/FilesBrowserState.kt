package si.goat.mobile.features.devtools.files

import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot

sealed interface FilesBrowserLoadState {
    data object Idle : FilesBrowserLoadState
    data object Loading : FilesBrowserLoadState
    data class Loaded(val snapshot: FilesSnapshot) : FilesBrowserLoadState
    data class Failed(val message: String) : FilesBrowserLoadState
}

sealed interface FilePreviewLoadState {
    data object Idle : FilePreviewLoadState
    data object Loading : FilePreviewLoadState
    data class Loaded(val result: FilePreviewResult) : FilePreviewLoadState
    data class Failed(val message: String) : FilePreviewLoadState
}

data class FileBreadcrumbItem(
    val path: String,
    val title: String,
) {
    companion object {
        fun breadcrumbs(directoryPath: String): List<FileBreadcrumbItem> {
            val result = mutableListOf(FileBreadcrumbItem("", "Workspace"))
            val parts = directoryPath.split("/").filter { it.isNotEmpty() }
            var current = ""
            for (part in parts) {
                current = if (current.isEmpty()) part else "$current/$part"
                result.add(FileBreadcrumbItem(current, part))
            }
            return result
        }
    }
}

data class FilesBrowserUiState(
    val currentDirectoryPath: String = "",
    val searchQuery: String = "",
    val selectedFilePath: String? = null,
    val highlightedLine: Int? = null,
    val treeState: FilesBrowserLoadState = FilesBrowserLoadState.Idle,
    val previewState: FilePreviewLoadState = FilePreviewLoadState.Idle,
    val richMediaState: WorkspaceRichMediaState = WorkspaceRichMediaState.Idle,
    /** All the host sent of the open text file; the preview pages through it. */
    val fileText: WorkspaceFileText? = null,
    /** The open file as it can be edited, or null when it cannot. */
    val fileRevision: WorkspaceFileRevision? = null,
    /** Null while the find bar is closed. */
    val find: FileFindState? = null,
    val searchResults: List<FileSearchMatchItem> = emptyList(),
    val isSearching: Boolean = false,
    val isRefreshing: Boolean = false,
    val isCreatingFolder: Boolean = false,
    val pendingScrollToPreview: Boolean = false,
    val actionErrorMessage: String? = null,
) {
    val snapshot: FilesSnapshot?
        get() = (treeState as? FilesBrowserLoadState.Loaded)?.snapshot

    val breadcrumbs: List<FileBreadcrumbItem>
        get() = FileBreadcrumbItem.breadcrumbs(currentDirectoryPath)

    val scopedEntries: List<FileTreeEntryItem>
        get() {
            val entries = snapshot?.visibleEntries ?: return emptyList()
            if (currentDirectoryPath.isEmpty()) return entries
            val prefix = "$currentDirectoryPath/"
            return entries.filter { it.path.startsWith(prefix) }
        }

    val isSearchActive: Boolean
        get() = searchQuery.trim().isNotEmpty()
}

fun formatByteSize(bytes: Long): String = when {
    bytes >= 1_048_576L -> String.format("%.1f MB", bytes / 1_048_576.0)
    bytes >= 1_024L -> String.format("%.1f KB", bytes / 1_024.0)
    else -> "$bytes B"
}

/** Fail-closed workspace path validator mirroring iOS `WorkspacePathValidator`. */
object WorkspacePathValidator {
    fun validateRelativePath(path: String, allowEmpty: Boolean): String? {
        if (path.isEmpty()) return if (allowEmpty) null else "Path cannot be empty."
        if (path.contains('\u0000') || path.contains('\\') || path.startsWith("/") || path.split("/").contains("..")) {
            return "Invalid workspace path '$path': traversal rejected."
        }
        return null
    }
}
