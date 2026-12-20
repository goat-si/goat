package si.goat.mobile.preview

import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryFile
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.bots.GoatBotLibraryClient

/** Demo data for RN features/goat-bot/MobileBotLibrary.tsx:41-67. */
internal class PreviewBotLibraryStore : GoatBotLibraryClient {
    override suspend fun listBotLibraryFiles(environmentId: String) = BotLibraryListing(listOf(
        BotLibraryFile("reports/release.md", 42, System.currentTimeMillis()),
        BotLibraryFile("notes/overview.txt", 30, System.currentTimeMillis() - 86_400_000L),
    ))

    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent {
        require(listBotLibraryFiles(environmentId).files.any { it.relativePath == relativePath })
        return BotLibraryContent("text/plain", "Preview file: $relativePath".toByteArray())
    }
}
