package si.goat.mobile.features.pullrequests.sheets

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.ReviewDraft
import si.goat.mobile.features.prs.sheets.FileReviewDraftPersistence
import si.goat.mobile.features.prs.sheets.PullRequestReviewDraftHolder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PullRequestReviewDraftPersistenceTest {

    private lateinit var tempDir: File
    private lateinit var draftsFile: File

    @Before
    fun setUp() {
        PullRequestReviewDraftHolder.resetForTest()
        tempDir = Files.createTempDirectory("pr-drafts-test-").toFile()
        draftsFile = File(tempDir, FileReviewDraftPersistence.FILE_RELATIVE_PATH)
    }

    @After
    fun tearDown() {
        PullRequestReviewDraftHolder.resetForTest()
        tempDir.deleteRecursively()
    }

    @Test
    fun missingFileLoadsEmptyMap() {
        val persistence = FileReviewDraftPersistence(draftsFile)
        assertEquals(emptyMap<String, ReviewDraft>(), persistence.load())
    }

    @Test
    fun roundTripsAllPositionsAndOptionalFieldsAtomically() {
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537, host = "github.com")
        val key = PullRequestReviewDraftStore.key(target)
        val comments = listOf(
            PendingReviewComment(
                id = "c-added",
                path = "src/Added.kt",
                position = PullRequestReviewPosition.Added(newLine = 42),
                body = "Looks good on line 42",
                headSha = "sha-1",
                code = "+val x = 1",
            ),
            PendingReviewComment(
                id = "c-deleted",
                path = "src/Deleted.kt",
                oldPath = "src/OldDeleted.kt",
                position = PullRequestReviewPosition.Deleted(oldLine = 7),
                body = "Why remove this?",
                headSha = "sha-1",
                code = "-val old = 0",
            ),
            PendingReviewComment(
                id = "c-context",
                path = "src/Context.kt",
                position = PullRequestReviewPosition.Context(oldLine = 10, newLine = 12, side = PullRequestDiffSide.LEFT),
                startPosition = PullRequestReviewPosition.Context(oldLine = 8, newLine = 10, side = PullRequestDiffSide.RIGHT),
                body = "Range comment with 한국어",
                headSha = "sha-1",
                code = " val keep = true",
            ),
        )
        val draft = ReviewDraft(summary = "Overall LGTM", comment = "Quick note", comments = comments)

        val persistence = FileReviewDraftPersistence(draftsFile)
        assertTrue(persistence.save(mapOf(key to draft, "empty-key" to ReviewDraft.EMPTY)))
        assertTrue(draftsFile.exists())
        val leftoverTemp = draftsFile.parentFile?.listFiles { f -> f.name.endsWith(".tmp") }.orEmpty()
        assertEquals(0, leftoverTemp.size)

        val loaded = persistence.load()
        assertNotNull(loaded)
        assertEquals(setOf(key), loaded!!.keys)
        assertEquals(draft, loaded[key])
    }

    @Test
    fun corruptJsonOrWrongVersionReturnsNull() {
        draftsFile.parentFile?.mkdirs()
        draftsFile.writeText("{not valid json")
        val persistence = FileReviewDraftPersistence(draftsFile)
        assertNull(persistence.load())

        draftsFile.writeText("""{"version": 2, "drafts": {}}""")
        assertNull(persistence.load())
    }

    @Test
    fun holderReturnsSingleLoadedStorePerProcess() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val targetFile = File(context.filesDir, FileReviewDraftPersistence.FILE_RELATIVE_PATH)
        targetFile.delete()

        val first = PullRequestReviewDraftHolder.get(context)
        val second = PullRequestReviewDraftHolder.get(context)
        assertSame(first, second)
        assertTrue(first.state.value.ready)

        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        first.update(target) { it.copy(summary = "Persisted across restart") }
        assertTrue(first.flush())
        assertTrue(targetFile.exists())

        PullRequestReviewDraftHolder.resetForTest()
        val reloaded = PullRequestReviewDraftHolder.get(context)
        assertEquals("Persisted across restart", reloaded.draft(target).summary)
        targetFile.delete()
    }

    @Test
    fun saveToUnwritablePathReturnsFalseWithoutThrowing() {
        // Pointing draftsFile inside a regular file prevents mkdirs/temp file creation.
        val blocker = File(tempDir, "blocker").apply { writeText("x") }
        val persistence = FileReviewDraftPersistence(File(blocker, "drafts.json"))
        assertFalse(persistence.save(mapOf("k" to ReviewDraft(summary = "a"))))
    }
}
