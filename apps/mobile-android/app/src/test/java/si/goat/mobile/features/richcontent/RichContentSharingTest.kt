package si.goat.mobile.features.richcontent

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test

class RichContentSharingTest {
    private val root: File = Files.createTempDirectory("shares").toFile()

    @After
    fun removeFolders() {
        root.deleteRecursively()
    }

    private fun share(name: String, modifiedAtMs: Long): File =
        File(root, name).apply { mkdirs(); setLastModified(modifiedAtMs) }

    @Test
    fun aRecentShareStaysReadableWhenTheNextShareStarts() {
        val now = 10_000_000L
        val first = share("first", now - 5_000)
        assertEquals(emptyList<File>(), RichContentSharing.staleShareFolders(listOf(first), now))
    }

    @Test
    fun sharesOlderThanTheKeepTimeAreRemoved() {
        val now = 10_000_000L
        val old = share("old", now - RichContentSharing.SHARE_KEEP_MS - 1_000)
        val recent = share("recent", now - 1_000)
        assertEquals(listOf(old), RichContentSharing.staleShareFolders(listOf(old, recent), now))
    }

    @Test
    fun onlyTheNewestSharesAreKeptWithRoomForTheNewOne() {
        val now = 10_000_000L
        val folders = (0 until RichContentSharing.SHARE_KEEP_COUNT + 2).map { share("s$it", now - 1_000L * (it + 1)) }
        val stale = RichContentSharing.staleShareFolders(folders.shuffled(java.util.Random(7)), now)
        assertEquals(folders.drop(RichContentSharing.SHARE_KEEP_COUNT - 1).map { it.name }.toSet(), stale.map { it.name }.toSet())
    }

    @Test
    fun aLongKoreanNameFitsOnTheDiskAndKeepsItsExtension() {
        for (name in listOf("가".repeat(90) + ".docx", java.text.Normalizer.normalize("서약서".repeat(30), java.text.Normalizer.Form.NFD) + ".hwp")) {
            val safe = RichContentSharing.safeFileName(name)
            assertEquals(true, safe.toByteArray().size <= 255)
            assertEquals(name.substringAfterLast('.'), safe.substringAfterLast('.'))
        }
        assertEquals("3. 팀 서약서_작성본.hwp", RichContentSharing.safeFileName("3. 팀 서약서_작성본.hwp"))
    }
}
