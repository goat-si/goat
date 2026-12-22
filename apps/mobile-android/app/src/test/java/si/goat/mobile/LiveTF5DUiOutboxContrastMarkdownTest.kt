package si.goat.mobile

import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.MediaBinaryPayload
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.features.notes.NoteDocumentItem
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.media.studio.prepareShareMediaFileUri
import si.goat.mobile.features.notes.NoteDelivery
import si.goat.mobile.features.notes.NoteEdit
import si.goat.mobile.features.notes.NoteMarkdownBlock
import si.goat.mobile.features.notes.NotesOutboxController
import si.goat.mobile.features.notes.NotesOutboxStorage
import si.goat.mobile.features.notes.parseNoteMarkdownBlocks
import si.goat.mobile.features.prs.activity.MarkdownBlock
import si.goat.mobile.features.prs.activity.parseMarkdownBlocks
import si.goat.mobile.features.prs.data.PullRequestStateTone
import si.goat.mobile.features.prs.ui.contrastRatio
import si.goat.mobile.features.prs.ui.pullRequestLabelBadgeColors
import si.goat.mobile.features.prs.ui.pullRequestReactionBadgeColors
import si.goat.mobile.features.prs.ui.pullRequestStateBadgeColors
import si.goat.mobile.designsystem.theme.GoatThemePalettes

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 34])
class LiveTF5DUiOutboxContrastMarkdownTest {

    // --- AND-P0-10: NotesOutboxController must NEVER permanently deadlock after cancellation or error ---

    @Test
    fun notesOutboxControllerRecoversAfterCancellationAndTransientStorageError() = runTest {
        val backing = mutableListOf<NoteOutboxRow>()
        var failNextSave = false
        val storage = object : NotesOutboxStorage {
            override suspend fun load(): List<NoteOutboxRow> = backing.toList()
            override suspend fun save(row: NoteOutboxRow) {
                if (failNextSave) {
                    failNextSave = false
                    throw IllegalStateException("Transient disk error")
                }
                backing.removeAll { it.environmentId == row.environmentId && it.path == row.path }
                backing.add(row)
            }

            override suspend fun remove(row: NoteOutboxRow) {
                backing.removeAll { it.environmentId == row.environmentId && it.path == row.path }
            }
        }
        val controller = NotesOutboxController(storage)
        controller.enqueue(
            NoteEdit("env-1", "plan.md", "Draft 1", NoteStatus.IDEA, "rev-1", 100L),
        )

        // 1. Cancel a flush mid-flight while send() is suspended
        val started = CompletableDeferred<Unit>()
        val neverFinishes = CompletableDeferred<NoteDelivery>()
        val job1 = launch(UnconfinedTestDispatcher(testScheduler)) {
            controller.flush(
                environmentId = "env-1",
                send = {
                    started.complete(Unit)
                    neverFinishes.await()
                },
                canSend = { true },
            )
        }
        started.await()
        job1.cancel(CancellationException("Network dropped / screen closed"))
        job1.join()

        // 2. Next flush must NOT deadlock or throw CancellationException; it must succeed!
        var deliveredCount = 0
        controller.flush(
            environmentId = "env-1",
            send = { req ->
                deliveredCount += 1
                NoteDelivery.Saved(
                    NoteDocumentItem(
                        path = req.path,
                        folder = null,
                        title = "Plan",
                        status = NoteStatus.IDEA,
                        revision = "rev-2",
                        updatedAt = "2026-12-20T00:00:00Z",
                        body = req.body,
                    ),
                )
            },
            canSend = { true },
        )
        assertEquals(1, deliveredCount)
        assertTrue("Outbox should be empty after recovery flush", controller.getSnapshot().isEmpty())

        // 3. Transient storage error during flush must also not permanently deadlock future flushes
        controller.enqueue(NoteEdit("env-1", "plan2.md", "Draft 2", NoteStatus.DOING, "rev-2", 200L))
        failNextSave = true
        runCatching {
            controller.flush(
                environmentId = "env-1",
                send = { NoteDelivery.Saved(NoteDocumentItem("plan2.md", null, "Plan 2", NoteStatus.DOING, revision = "rev-3", updatedAt = "", body = "Draft 2")) },
                canSend = { true },
            )
        }
        var secondDelivered = 0
        controller.flush(
            environmentId = "env-1",
            send = { req ->
                secondDelivered += 1
                NoteDelivery.Saved(NoteDocumentItem(req.path, null, "Plan 2", NoteStatus.DOING, revision = "rev-3", updatedAt = "", body = req.body))
            },
            canSend = { true },
        )
        assertEquals(1, secondDelivered)
        assertTrue(controller.getSnapshot().isEmpty())
    }

    // --- P0-16: WCAG 2.2 AA (>= 4.5:1) across ALL 6 dark + 6 light palettes ---

    @Test
    fun prBadgesMeetWcagAaAcrossAllSixDarkAndLightPalettes() {
        val labelHexSamples = listOf(
            null,
            Color(0xFF000000),
            Color(0xFFFFFFFF),
            Color(0xFFFBCA04),
            Color(0xFF3DDC84),
            Color(0xFFD73A4A),
            Color(0xFF6D28D9),
            Color(0xFF0E8A16),
            Color(0xFF1D76DB),
        )
        for (palette in GoatThemePalettes.all) {
            for (dark in listOf(true, false)) {
                val tokens = palette.tokens(dark)
                val themeLabel = "${palette.id.id}/${if (dark) "dark" else "light"}"

                // State pills (OPEN, MERGED, CLOSED, DRAFT)
                for (tone in PullRequestStateTone.entries) {
                    val badge = pullRequestStateBadgeColors(tokens, tone)
                    val ratio = contrastRatio(badge.foreground, badge.background)
                    assertTrue(
                        "$themeLabel state=$tone contrast=$ratio must be >= 4.5:1",
                        ratio >= 4.5,
                    )
                }

                // Label pills across extreme 24-bit label colors
                for (tint in labelHexSamples) {
                    val badge = pullRequestLabelBadgeColors(tokens, tint)
                    val ratio = contrastRatio(badge.foreground, badge.background)
                    assertTrue(
                        "$themeLabel label=$tint contrast=$ratio must be >= 4.5:1",
                        ratio >= 4.5,
                    )
                }

                // Reaction pills (selected & unselected)
                for (reacted in listOf(true, false)) {
                    val badge = pullRequestReactionBadgeColors(tokens, reacted)
                    val ratio = contrastRatio(badge.foreground, badge.background)
                    assertTrue(
                        "$themeLabel reaction=$reacted contrast=$ratio must be >= 4.5:1",
                        ratio >= 4.5,
                    )
                }
            }
        }
    }

    // --- P0-05: PR & Notes Markdown Table & Link Parity ---

    @Test
    fun prCommentsAndNotesMarkdownParseTablesCleanly() {
        val md = """
            Intro with [GOAT Docs](https://goat.si/docs) and https://example.com

            | Metric | Before | After |
            | --- | ---: | :---: |
            | Contrast | 3.7:1 | 6.2:1 |
            | Latency | 120ms | 45ms |
        """.trimIndent()

        val prBlocks = parseMarkdownBlocks(md)
        val prTable = prBlocks.filterIsInstance<MarkdownBlock.Table>().singleOrNull()
        assertNotNull("PR comment markdown must parse GFM table", prTable)
        assertEquals(listOf("Metric", "Before", "After"), prTable!!.headers)
        assertEquals(2, prTable.rows.size)

        val noteBlocks = parseNoteMarkdownBlocks(md)
        val noteTable = noteBlocks.filterIsInstance<NoteMarkdownBlock.Table>().singleOrNull()
        assertNotNull("Notes markdown must parse GFM table", noteTable)
        assertEquals(listOf("Metric", "Before", "After"), noteTable!!.headers)
        assertEquals(2, noteTable.rows.size)
    }

    // --- S8-09: shareMediaItem uses FileProvider cache (works on API 24-28 and no MediaStore pollution) ---

    @Test
    fun mediaSharePreparesFileProviderUriOnApi28AndApi34WithoutMediaStore() = runTest {
        resetFileProviderFolders()
        val context = RuntimeEnvironment.getApplication()
        val fakeHostCalls = object : MediaHostCalls {
            override suspend fun fetchMediaBytes(
                environmentId: String,
                urlPath: String,
            ): CoreValueResult<MediaBinaryPayload> = CoreValueResult.Success(
                MediaBinaryPayload(byteArrayOf(1, 2, 3, 4), "image/png"),
            )
        }
        val item = MediaLibraryItem(
            id = "m-1",
            kind = MediaKind.IMAGE,
            operation = MediaOperation.GENERATE_IMAGE,
            prompt = "test",
            provider = "openai",
            model = "gpt-image",
            createdAtMs = 1L,
            fileName = "poster.png",
            mimeType = "image/png",
            inputPath = "library/m-1.png",
            url = "/api/media-gen/file/m-1",
        )
        val prepared = prepareShareMediaFileUri(context, fakeHostCalls, "env-1", item)
        assertTrue("prepareShareMediaFileUri must succeed on SDK ${android.os.Build.VERSION.SDK_INT}: $prepared", prepared.isSuccess)
        val uri = prepared.getOrThrow().first
        assertEquals("content", uri.scheme)
        assertTrue("Must use FileProvider authority, not MediaStore", uri.authority?.endsWith(".richcontent.files") == true)
    }
}
