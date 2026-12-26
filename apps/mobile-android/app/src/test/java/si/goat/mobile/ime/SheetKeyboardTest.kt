package si.goat.mobile.ime

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.semantics.semantics
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.features.settings.bot.connectapps.TestScreen
import si.goat.mobile.features.threads.list.ThreadProjectOption
import si.goat.mobile.features.threads.list.ThreadsProjectPickerSheet

/**
 * P0-21: a sheet with a field keeps the field, and the button that sends it, above the keyboard. Material3 1.3's sheet pads
 * its content by safeDrawing, keyboard included; a sheet that opens half way keeps its lower part below the screen anyway.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-xxhdpi")
class SheetKeyboardTest {
    private fun probe(name: String, button: String? = null, sheet: @Composable () -> Unit) {
        val screen = TestScreen { Box(Modifier.fillMaxSize().semantics { contentDescription = "Screen" }) { sheet() } }
        try {
            val bottom = screen.bounds("Screen").bottom
            val before = fields(screen)
            screen.keyboard(300)
            val after = fields(screen)
            val keyboardTop = bottom - 300f
            assertTrue("$name: a field before the keyboard", before.isNotEmpty())
            assertTrue("$name: its first field ends at ${after.first()}dp, the keyboard starts at ${keyboardTop}dp", after.first() <= keyboardTop + 0.5f)
            if (button != null) {
                val pressed = screen.bounds(button).bottom
                assertTrue("$name: $button ends at ${pressed}dp, the keyboard starts at ${keyboardTop}dp", pressed <= keyboardTop + 0.5f)
            }
        } finally {
            screen.close()
        }
    }

    private fun fields(screen: TestScreen) = screen.nodes().filter { it.config.getOrNull(SemanticsActions.SetText) != null }
        .sortedBy { it.boundsInWindow.top }.map { it.boundsInWindow.bottom / screen.density }

    @Test
    fun sheetsKeepTheirFieldAndButtonAboveTheKeyboard() {
        probe("new bot") { BotsNewBotSheet("Bot", "Mac", busy = false, error = null, onClose = {}, onCreate = { _, _, _ -> }) }
        probe("fleet") { FleetSwitcherSheet(listOf(FleetMachine("m1", "Mac", FleetStatus.ONLINE)), onClose = {}, onSelect = {}, onPair = null) }
        probe("projects") { ThreadsProjectPickerSheet((1..12).map { ThreadProjectOption("p$it", "Project $it") }, null, {}, {}) }
        probe("pr inline comment", "Comment") {
            si.goat.mobile.features.prs.review.PRInlineReviewContent(
                state = si.goat.mobile.features.prs.review.ReviewDecisionsUiState(
                    composerOpen = true,
                    target = si.goat.mobile.features.prs.review.ReviewCommentTarget(
                        "s", "Section", "src/a.kt", listOf(si.goat.mobile.features.prs.review.ReviewLine("r1", si.goat.mobile.features.prs.review.ReviewChange.ADD, null, 1, "val x = 1")), 0, 0,
                    ),
                ),
                onLongPressLine = { _, _ -> }, onTapLine = { _, _ -> }, onRevealFile = {}, onOpenComposer = {}, onDismissComposer = {},
                onCommentChange = {}, onSubmit = {}, onDismissAlert = {},
            )
        }
        probe("diff comment", "Comment") { si.goat.mobile.features.devtools.diff.ReviewAddCommentModalSheet(null, "", {}, {}, {}) }
        probe("bot profile", "Save") {
            si.goat.mobile.features.settings.bot.BotProfileEditorSheet(
                si.goat.mobile.features.settings.bot.BotProfileDraft("Bot"), null, null, {}, onSave = { si.goat.mobile.features.settings.M4CResult.Success(Unit) },
            )
        }
        probe("qr approval", "Approve with Biometrics") {
            val mesh = si.goat.mobile.features.library.projects.MeshInspect(
                "Laptop", "macOS", null, null, "a@b.c", "fp", Long.MAX_VALUE / 2, "r1", "m1", "acc", "n1", "h", "s", "n",
            )
            si.goat.mobile.features.library.projects.QrApprovalSheet(
                si.goat.mobile.features.library.projects.QrApprovalUiState(
                    phase = si.goat.mobile.features.library.projects.QrApprovalPhase.REVIEW,
                    payload = si.goat.mobile.features.library.projects.ApproveQrPayload.MeshJoin("c", "h", "m1", "n1", "r1", Long.MAX_VALUE / 2000),
                    mesh = mesh,
                ),
                onCodeChange = {}, onApprove = {}, onClose = {}, onRequestKeyBind = {}, onSelectHost = {},
            )
        }
    }
}



