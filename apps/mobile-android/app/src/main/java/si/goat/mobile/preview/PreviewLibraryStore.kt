package si.goat.mobile.preview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.library.BotNote
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.LibraryProject
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus

/** Seeded Library and memory data for preview sessions. */
internal class PreviewLibraryStore : GoatLibraryClient, GoatMemoryClient {
    override val libraryProjects: StateFlow<List<LibraryProject>> = MutableStateFlow(listOf(
        LibraryProject("host-mac-lan", "goat2", "goat2", "/work/goat2", 4),
        LibraryProject("host-mac-lan", "notes", "notes", "/work/notes", 1),
        LibraryProject("host-cc03-ts", "backend", "backend", "/work/backend", 3),
    ))
    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> = MutableStateFlow(mapOf("host-mac-lan" to LibraryPhoneCapabilities(supportsBotLibrary = true, supportsBotNotes = true, supportsHostMemory = true), "host-cc03-ts" to LibraryPhoneCapabilities(supportsHostMemory = true)))

    private val memoryFiles = listOf(
        MemoryFile("people/alice.md", 42, title = "Alice", summary = "Project notes"),
        MemoryFile("people/bob.md", 31, hasConflict = true),
        MemoryFile("projects/goat2.md", 27, title = "GOAT 2"),
        MemoryFile("read-error.md", 20),
    )
    override suspend fun memoryStatus(environmentId: String) = MemoryStatus(memoryFiles.size, 1, true)
    override suspend fun memoryListFiles(environmentId: String) = memoryFiles
    override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument {
        if (path == "read-error.md") error("Could not read memory file.")
        val file = memoryFiles.firstOrNull { it.path == path } ?: error("Memory file was not found.")
        return MemoryDocument(path, "# ${file.title ?: path}\n\n- Saved memory for this machine.", file.bytes)
    }
    override suspend fun listBotNotes(environmentId: String) = BotNotes(listOf(BotNote(0, "Remember the project context.")))

}
