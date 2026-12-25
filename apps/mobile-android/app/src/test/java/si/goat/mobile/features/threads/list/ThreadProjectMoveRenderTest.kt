package si.goat.mobile.features.threads.list

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/** The Move to project dialog on a real window. THREAD_MOVE_RENDER_DIR=<folder> writes it as PNGs. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h820dp-xhdpi")
class ThreadProjectMoveRenderTest {
    private val projects = listOf(
        NewTaskProject("studio", "goat", "goat", "/Users/me/Developer/goat"),
        NewTaskProject("studio", "website", "Website", "/Users/me/Developer/website"),
        NewTaskProject("studio", "notes", "Release notes", "/Users/me/Documents/release-notes"),
    )

    private fun render(
        name: String,
        dark: Boolean,
        blockedReason: String? = null,
        move: ThreadProjectMoveState = ThreadProjectMoveState(),
        onPick: (String?) -> Unit = {},
        use: (ComposeTestScreen) -> Unit = {},
    ) = ComposeTestScreen {
        GoatNativeTheme(darkTheme = dark) {
            Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.navSurface) {
                ThreadProjectMoveDialog("Sort the release notes", projects, "goat", blockedReason, null, move, onDismiss = {}, onPick = onPick)
            }
        }
    }.use { screen ->
        screen.settle()
        use(screen)
        val folder = System.getenv("THREAD_MOVE_RENDER_DIR")?.takeIf { it.isNotBlank() } ?: return@use
        val views = windows()
        val bitmap = Bitmap.createBitmap(views.first().width, views.first().height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        views.first().draw(canvas)
        canvas.drawColor(android.graphics.Color.argb(82, 0, 0, 0))
        views.last().let { dialog ->
            canvas.translate((bitmap.width - dialog.width) / 2f, (bitmap.height - dialog.height) / 2f)
            dialog.draw(canvas)
        }
        File(folder).mkdirs()
        File(folder, "android-move-to-project-$name-${if (dark) "dark" else "light"}.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Suppress("UNCHECKED_CAST")
    private fun windows(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        return (global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>).filter { it.isShown && it.width > 0 }
    }

    @Test
    fun thePickedProjectIsSentAndNoProjectIsNull() {
        val picked = mutableListOf<String?>()
        for (dark in listOf(false, true)) render("list", dark, onPick = { picked += it }) { screen ->
            screen.tap("Website")
            screen.tap("No project")
        }
        assertEquals(listOf("website", null, "website", null), picked)
    }

    @Test
    @Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h820dp-xhdpi")
    fun theDialogReadsKorean() {
        for (dark in listOf(false, true)) render("list-ko", dark) { it.awaitText("프로젝트로 이동") }
    }

    @Test
    fun aRunningThreadSaysWhyItStaysAndARefusalStaysOnScreen() {
        val words = "This fork would lose the history it started with. Leave it in its folder, or start a new thread in the project."
        for (dark in listOf(false, true)) {
            render("running", dark, blockedReason = ThreadProjectMove.BLOCKED_RUNNING) { it.awaitText(ThreadProjectMove.BLOCKED_RUNNING) }
            render("refused", dark, move = ThreadProjectMoveState(error = words)) { it.awaitText(words) }
        }
    }
}
