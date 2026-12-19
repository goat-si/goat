package si.goat.mobile.ui.features.library

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.LibraryProject

/** Segment order and search copy: RN features/workspace/LibraryTabScreen.tsx:132,335-385. */
enum class LibrarySegment(val title: String, val placeholder: String, val searchLabel: String) {
    FILES("Files", "Filter projects by name or path", "Search projects"),
    MEMORY("Memory", "Filter memory files", "Search memory"),
    // RN LibraryTabScreen.tsx:383-385: mount Artifacts when #6585 reaches trunk.
}

/** RN features/workspace/LibraryTabScreen.tsx:132-135,281-287. */
data class LibrarySearchSnapshot(val segment: LibrarySegment = LibrarySegment.MEMORY, val searchOpen: Boolean = false, val query: String = "")

class LibrarySearchState {
    private val mutable = MutableStateFlow(LibrarySearchSnapshot())
    val snapshot = mutable.asStateFlow()
    var segment: LibrarySegment
        get() = mutable.value.segment
        set(value) { mutable.update { it.copy(segment = value) } }
    val searchOpen get() = mutable.value.searchOpen
    var query: String
        get() = mutable.value.query
        set(value) { mutable.update { it.copy(query = value) } }
    val placeholder get() = segment.placeholder
    fun toggleSearch() { mutable.update { it.copy(searchOpen = !it.searchOpen, query = if (it.searchOpen) "" else it.query) } }
}

/** RN features/workspace/LibraryTabScreen.tsx:219-230. */
fun filterLibraryProjects(projects: List<LibraryProject>, query: String): List<LibraryProject> {
    val normalized = query.trim()
    return projects.filter { it.projectName.contains(normalized, true) || it.workspaceRoot.contains(normalized, true) }
}

enum class FilesEmptyState { PAIR, REMOTE, EMPTY, NO_MATCH }

/** RN features/workspace/LibraryTabScreen.tsx:580-624. */
fun libraryFilesEmptyState(active: Boolean, remote: Boolean, projectCount: Int, query: String): FilesEmptyState = when {
    projectCount > 0 && query.isNotBlank() -> FilesEmptyState.NO_MATCH
    active -> FilesEmptyState.EMPTY
    remote -> FilesEmptyState.REMOTE
    else -> FilesEmptyState.PAIR
}
