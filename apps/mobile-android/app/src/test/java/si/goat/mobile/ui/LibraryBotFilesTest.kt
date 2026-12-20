package si.goat.mobile.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.library.memory.BotLibraryFilter
import si.goat.mobile.features.library.memory.filterBotLibraryFiles
import si.goat.mobile.features.bots.BotLibraryFile

class LibraryBotFilesTest {
    @Test fun searchAndKindMatchPathsCaseInsensitively() {
        val files = listOf(BotLibraryFile("work/diagram.PNG", 200, 0), BotLibraryFile("work/report.md", 40, 0))
        assertEquals(listOf(files[0]), filterBotLibraryFiles(files, BotLibraryFilter.MEDIA, "DIAGRAM"))
        assertEquals(listOf(files[1]), filterBotLibraryFiles(files, BotLibraryFilter.FILES, "work"))
        assertEquals(files, filterBotLibraryFiles(files, BotLibraryFilter.ALL, ""))
    }
}
