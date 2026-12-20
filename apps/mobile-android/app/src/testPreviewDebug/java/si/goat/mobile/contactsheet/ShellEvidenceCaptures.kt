package si.goat.mobile.contactsheet

import android.content.res.Resources
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.robolectric.android.controller.ActivityController
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.DockComposer
import si.goat.mobile.navigation.WorkspaceMuseDock
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Headless captures for the shell pull request that the contact sheet cannot take from the app: the dock's
 * three composer states (a component render, since the app hides each composer until its screen registers)
 * and the open thread after an activity recreation. Light and Dark. Images land in build/outputs/a1-shell/.
 */
internal class ShellEvidenceCaptures(
    private val ui: ComposeWindowDriver,
    private val launch: (String?) -> ActivityController<MainActivity>,
    private val removeWindowsExcept: (View?) -> Unit,
) {
    private val outputDir = File("build/outputs/a1-shell")

    fun captureAll() {
        outputDir.deleteRecursively()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            dockComposerStates(theme)
            threadAfterRecreation(theme)
        }
        assertTrue(outputDir.listFiles().orEmpty().size == 4)
    }

    private fun shot(name: String) {
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "$name.png"))
    }

    private fun dockComposerStates(theme: AppThemeMode) {
        val controller = launch(null)
        controller.get().setContent {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
                    Column(
                        modifier = Modifier.align(Alignment.Center).fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(28.dp),
                    ) {
                        WorkspaceMuseDock(WorkspaceTab.BOTS, 2, DockComposer.MESSAGE_GOAT, {}, {})
                        WorkspaceMuseDock(WorkspaceTab.THREADS, 2, DockComposer.NEW_THREAD, {}, {})
                        WorkspaceMuseDock(WorkspaceTab.THREADS, 2, DockComposer.NEW_TERMINAL, {}, {})
                        WorkspaceMuseDock(WorkspaceTab.INBOX, 2, null, {}, {})
                    }
                }
            }
        }
        ui.settle()
        shot("headless-a1-dock-composer-states-${theme.name.lowercase()}")
        controller.pause().stop().destroy()
        removeWindowsExcept(null)
    }

    private fun threadAfterRecreation(theme: AppThemeMode) {
        val controller = launch(null)
        runBlocking { controller.get().activeCoreClient.updateAppTheme(theme) }
        ui.settle()
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        controller.recreate()
        removeWindowsExcept(controller.get().window.decorView)
        ui.settle()
        ui.assertShows("Open Files")
        shot("headless-a1-thread-after-recreation-${theme.name.lowercase()}")
        controller.pause().stop().destroy()
        removeWindowsExcept(null)
    }
}
