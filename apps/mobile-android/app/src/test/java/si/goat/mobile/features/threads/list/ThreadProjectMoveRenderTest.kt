package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/** The Move to project dialog interaction and error-retention tests. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h820dp-xhdpi")
class ThreadProjectMoveRenderTest {
    private val projects = listOf(
        NewTaskProject("studio", "goat", "goat", "/Users/me/Developer/goat"),
        NewTaskProject("studio", "website", "Website", "/Users/me/Developer/website"),
        NewTaskProject("studio", "notes", "Release notes", "/Users/me/Documents/release-notes"),
    )

    private fun showDialog(
        blockedReason: String? = null,
        move: ThreadProjectMoveState = ThreadProjectMoveState(),
        onPick: (String?) -> Unit = {},
        use: (ComposeTestScreen) -> Unit = {},
    ) = ComposeTestScreen {
        GoatNativeTheme(darkTheme = false) {
            Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.navSurface) {
                ThreadProjectMoveDialog("Sort the release notes", projects, "goat", blockedReason, null, move, onDismiss = {}, onPick = onPick)
            }
        }
    }.use { screen ->
        screen.settle()
        use(screen)
    }

    @Test
    fun thePickedProjectIsSentAndNoProjectIsNull() {
        val picked = mutableListOf<String?>()
        showDialog(onPick = { picked += it }) { screen ->
            screen.tap("Website")
            screen.tap("No project")
        }
        assertEquals(listOf("website", null), picked)
    }

    @Test
    fun aRunningThreadSaysWhyItStaysAndARefusalStaysOnScreen() {
        val words = "This fork would lose the history it started with. Leave it in its folder, or start a new thread in the project."
        showDialog(blockedReason = ThreadProjectMove.BLOCKED_RUNNING) { it.awaitText(ThreadProjectMove.BLOCKED_RUNNING) }
        showDialog(move = ThreadProjectMoveState(error = words)) { it.awaitText(words) }
    }
}
