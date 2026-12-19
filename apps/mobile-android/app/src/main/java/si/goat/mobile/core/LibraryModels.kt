package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** Project route context from RN features/workspace/LibraryTabScreen.tsx:550-566. */
data class LibraryProject(
    val environmentId: String,
    val projectId: String,
    val projectName: String,
    val workspaceRoot: String,
    val threadCount: Int,
)

/** Shared fleet selection from RN features/workspace/LibraryTabScreen.tsx:147-152. */
interface FleetSelectionSource {
    val selectedMachineId: StateFlow<String?>
    val selectionRevision: StateFlow<Long>
}

/** Project and phone capability data from RN features/workspace/LibraryTabScreen.tsx:204-228. */
interface GoatLibraryClient {
    val libraryProjects: StateFlow<List<LibraryProject>>
    val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>>
}

data class LibraryPhoneCapabilities(val supportsBotLibrary: Boolean = false, val supportsBotNotes: Boolean = false, val supportsHostMemory: Boolean? = null)
