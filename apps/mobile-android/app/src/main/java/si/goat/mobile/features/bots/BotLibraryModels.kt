package si.goat.mobile.features.bots

/** RN features/goat-bot/MobileBotLibrary.tsx:41-67. */
data class BotLibraryFile(val relativePath: String, val size: Long, val modifiedAtMs: Long)
data class BotLibraryListing(val files: List<BotLibraryFile>, val truncated: Boolean = false)
data class BotLibraryContent(val mimeType: String, val bytes: ByteArray)

/** Optional channel methods listBotArtifacts and readBotArtifact. */
interface GoatBotLibraryClient {
    suspend fun listBotLibraryFiles(environmentId: String): BotLibraryListing
    suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent
}
