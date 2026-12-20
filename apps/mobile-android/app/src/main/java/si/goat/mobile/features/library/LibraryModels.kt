package si.goat.mobile.features.library

import kotlinx.coroutines.flow.StateFlow

/** Project route context from RN features/workspace/LibraryTabScreen.tsx:550-566. */
data class LibraryProject(
    val environmentId: String,
    val projectId: String,
    val projectName: String,
    val workspaceRoot: String,
    val threadCount: Int,
)

/** Project and phone capability data from RN features/workspace/LibraryTabScreen.tsx:204-228. */
interface GoatLibraryClient {
    val libraryProjects: StateFlow<List<LibraryProject>>
    val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>>
}

/** Remote fleet entries from RN features/workspace/LibraryTabScreen.tsx:150-184. */
interface GoatRemoteMachinesSource {
    val remoteMachines: StateFlow<Map<String, String>>
}

data class LibraryPhoneCapabilities(val supportsBotLibrary: Boolean = false, val supportsBotNotes: Boolean = false, val supportsHostMemory: Boolean? = null)
