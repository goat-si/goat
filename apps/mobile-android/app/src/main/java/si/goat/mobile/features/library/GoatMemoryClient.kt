package si.goat.mobile.features.library

/** RN features/library/hostMemoryClient.ts:8-61. */
data class MemoryStatus(
    val fileCount: Int,
    val conflictCount: Int,
    val syncEnabled: Boolean,
    /** Where the computer keeps its memory (status_and_dream.rs `memoryRootPath`). Null for a computer that does not say. */
    val rootPath: String? = null,
)
data class MemoryFile(
    val path: String, val bytes: Long, val hasConflict: Boolean = false,
    val title: String? = null, val subtitle: String? = null, val summary: String? = null,
    val provenance: String? = null,
)
data class MemoryDocument(val path: String, val content: String, val bytes: Long)
data class BotNote(val index: Int, val text: String, val date: String? = null, val replaces: String? = null, val replacedBy: Int? = null, val sourceLabel: String? = null)
data class BotNotes(val notes: List<BotNote>, val truncated: Boolean = false)

/** RN features/library/hostMemoryClient.ts:103-134. */
class MemoryClientException(message: String, val code: String? = null, val reason: String? = null) : Exception(message)
class BotNotesException(val tag: String, val reason: String? = null) : Exception(tag)

/** RN features/library/hostMemoryClient.ts:136-230; features/goat-bot/MobileBotMemory.tsx:83-90. */
interface GoatMemoryClient {
    suspend fun memoryStatus(environmentId: String): MemoryStatus?
    suspend fun memoryListFiles(environmentId: String): List<MemoryFile>
    suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument
    suspend fun listBotNotes(environmentId: String): BotNotes
}
