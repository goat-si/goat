package si.goat.mobile.features.threads.attach

import java.io.File
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotAttachmentStrip
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.features.threads.composer.ThreadDraftAttachmentStrip

/**
 * A tap on a draft picture or video opens it full screen, and only the corner Remove badge removes it, in every composer.
 * Taps are real touch events, so hit testing (and the minimum touch size Compose adds) decides what takes them.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ComposerAttachmentTapTargetsTest {
    private val photo = ComposerAttachment("p1", "shot.png", AttachmentKind.IMAGE, "80 KB", uriString = "content://test/shot.png", mimeType = "image/png")
    private val video = ComposerAttachment("v1", "clip.mp4", AttachmentKind.FILE, "2 MB", uriString = "content://test/clip.mp4", mimeType = "video/mp4")

    private fun shown(content: @androidx.compose.runtime.Composable () -> Unit, check: (Beta22TestScreen) -> Unit) {
        val screen = Beta22TestScreen { GoatNativeTheme { Column { content() } } }
        try {
            screen.settle()
            check(screen)
        } finally {
            screen.close()
        }
    }

    private fun dialogs() = ShadowDialog.getShownDialogs().count { it.isShowing }

    /** The tile of [name], in pixels of the window. */
    private fun Beta22TestScreen.tile(name: String): Rect = windowBoundsOf("Open $name")

    @Test
    fun aTapOnThePictureOpensItAndOnlyTheCornerBadgeRemovesIt() {
        for (attachment in listOf(photo, video)) {
            val opened = mutableListOf<String>()
            val removed = mutableListOf<String>()
            shown({ ComposerAttachmentStrip(listOf(attachment), onRemove = { removed += it }, onOpen = { opened += it.id }) }) { screen ->
                val tile = screen.tile(attachment.name)
                val dp = screen.density
                assertEquals("${attachment.name} is a 72 dp tile", 72f, tile.width / dp, 0.5f)
                // The middle, and a finger a little up and to the right of it, toward the badge.
                screen.tapAt(tile.center.x, tile.center.y)
                screen.tapAt(tile.center.x + 8 * dp, tile.center.y - 8 * dp)
                screen.tapAt(tile.center.x + 10 * dp, tile.center.y - 2 * dp)
                assertEquals("${attachment.name}: every tap on the picture opens it", List(3) { attachment.id }, opened)
                assertEquals("${attachment.name}: no tap on the picture removes it", emptyList<String>(), removed)
                // The drawn x: a 22 dp circle 4 dp in from the top and end.
                screen.tapAt(tile.right - 15 * dp, tile.top + 15 * dp)
                assertEquals("${attachment.name}: the x removes it", listOf(attachment.id), removed)
                assertEquals("${attachment.name}: the x does not open it", 3, opened.size)
            }
        }
    }

    @Test
    fun theRemoveTargetStaysInTheCornerAwayFromTheMiddleOfThePicture() {
        for (attachment in listOf(photo, video)) {
            shown({ ComposerAttachmentStrip(listOf(attachment), onRemove = {}, onOpen = {}) }) { screen ->
                val tile = screen.tile(attachment.name)
                val dp = screen.density
                val touch = screen.touchBoundsOf("Remove ${attachment.name}")
                // A finger pad (16 dp) on the middle of the picture never reaches the remove target.
                val middle = Rect(tile.center - Offset(8 * dp, 8 * dp), tile.center + Offset(8 * dp, 8 * dp))
                assertFalse("${attachment.name}: remove target $touch reaches the middle $middle", touch.overlaps(middle))
                assertTrue("${attachment.name}: remove target $touch sits in the top end corner of $tile", touch.right >= tile.right - 1 && touch.top <= tile.top + 1)
                assertTrue("${attachment.name}: the drawn x (26 dp with its inset) fits the target", touch.width >= 26 * dp && touch.height >= 26 * dp)
            }
        }
    }

    @Test
    fun theThreadComposerOpensAPictureFullScreenAndKeepsTheDraft() {
        val removed = mutableListOf<String>()
        shown({ ThreadDraftAttachmentStrip(listOf(photo, video), onRemove = { removed += it }) }) { screen ->
            val before = dialogs()
            val tile = screen.tile(photo.name)
            screen.tapAt(tile.center.x, tile.center.y)
            assertEquals("The picture opens over the composer", before + 1, dialogs())
            assertEquals(emptyList<String>(), removed)
        }
    }

    @Test
    fun theBotComposerOpensAPictureFullScreen() {
        val removed = mutableListOf<String>()
        val draft = GoatBotDraftAttachment("b1", "bot.png", "image/png", 1_024, uriString = "content://test/bot.png")
        shown({ GoatBotAttachmentStrip(listOf(draft), onRemove = { removed += it }) }) { screen ->
            val before = dialogs()
            val tile = screen.tile("bot.png")
            screen.tapAt(tile.center.x, tile.center.y)
            assertEquals("The picture opens over the bot composer", before + 1, dialogs())
            assertEquals(emptyList<String>(), removed)
            screen.tapAt(tile.right - 15 * screen.density, tile.top + 15 * screen.density)
        }
    }

    @Test
    fun aQuestionAnswerOpensAPictureFullScreen() {
        val removed = mutableListOf<String>()
        shown({
            QuestionAttachments(
                askId = "ask", questionId = "q", allowCustomAnswer = true, environmentId = "env", attachments = listOf(photo),
                otherQuestionsAttachmentCount = 0, disabled = false, hostCalls = PreviewComposerAttachHostCalls(),
                onAttachmentsAdded = { 0 }, onRemoveAttachment = { removed += it },
            )
        }) { screen ->
            val before = dialogs()
            val tile = screen.tile(photo.name)
            screen.tapAt(tile.center.x, tile.center.y)
            assertEquals("The picture opens over the answer", before + 1, dialogs())
            assertEquals(emptyList<String>(), removed)
        }
    }

    /** A new composer that draws the strip without a way to open its tiles fails here. */
    @Test
    fun everyComposerStripPassesAWayToOpenItsTiles() {
        val root = listOf(File("src/main/java"), File("app/src/main/java"), File("apps/mobile-android/app/src/main/java")).first { it.isDirectory }
        val calls = root.walkTopDown().filter { it.extension == "kt" }.flatMap { file ->
            val text = file.readText()
            Regex("""(?<![\w.])(?<!fun )ComposerAttachmentStrip\(""").findAll(text).map { match ->
                var depth = 0
                var end = match.range.last
                while (end < text.length) {
                    when (text[end]) { '(' -> depth++; ')' -> if (--depth == 0) break }
                    end++
                }
                file.name to text.substring(match.range.first, end + 1)
            }
        }.toList()
        assertTrue("Found the strip's callers: ${calls.map { it.first }}", calls.size >= 6)
        val withoutOpen = calls.filterNot { (_, call) -> Regex("""\bonOpen\s*=""").containsMatchIn(call) }.map { it.first }
        assertEquals("Composers whose attachment tiles cannot be opened", emptyList<String>(), withoutOpen)
    }
}
