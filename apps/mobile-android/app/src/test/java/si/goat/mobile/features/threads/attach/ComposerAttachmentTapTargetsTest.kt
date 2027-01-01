package si.goat.mobile.features.threads.attach

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.adaptive.palette.CommandPaletteItem
import si.goat.mobile.features.adaptive.palette.CommandPaletteItemKind
import si.goat.mobile.features.adaptive.palette.CommandPaletteResult
import si.goat.mobile.features.adaptive.palette.PaletteRow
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

    /** At twice the text size two lines need more than the 50 dp of a palette row and the 72 dp of a file tile. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun aFileTileAndAPaletteRowGrowWithTheTextSize() {
        val file = ComposerAttachment("f1", "report.pdf", AttachmentKind.FILE, "2 MB", uriString = "content://test/report.pdf", mimeType = "application/pdf")
        val item = CommandPaletteItem("k", CommandPaletteItemKind.ACTION, "Release checks", detail = "goat-mobile-demo", searchTerms = emptyList(), run = {})
        for (scale in listOf(1f, 2f)) {
            val removed = mutableListOf<String>()
            var row = 0
            shown({
                CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, scale)) {
                    ComposerAttachmentStrip(listOf(file), onRemove = { removed += it }, onOpen = {})
                    Box(Modifier.onSizeChanged { row = it.height }) { PaletteRow(CommandPaletteResult(item), selected = false, snippet = null, onClick = {}) }
                }
            }) { screen ->
                val tile = screen.tile(file.name)
                val heights = tile.height / screen.density to row / screen.density
                if (scale == 1f) {
                    assertEquals("file tile", 72f, heights.first, 0.5f)
                    assertEquals("palette row", 50f, heights.second, 0.5f)
                } else {
                    assertTrue("both grow: $heights", heights.first > 75f && heights.second > 60f)
                }
                screen.tapAt(tile.right - 15 * screen.density, tile.top + 15 * screen.density)
                assertEquals("the x stays in the corner at $scale", listOf(file.id), removed)
            }
        }
    }
}
