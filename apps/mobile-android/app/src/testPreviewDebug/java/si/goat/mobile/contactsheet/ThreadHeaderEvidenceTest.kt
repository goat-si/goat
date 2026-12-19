package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Search
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatMenuAction
import si.goat.mobile.ui.components.GoatMenuPanel
import si.goat.mobile.ui.features.thread.THREAD_ACTIONS_MENU_TITLE
import si.goat.mobile.ui.features.thread.ThreadChromeDestinations
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.threadActionsMenuItems
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Headless Light and Dark PNG evidence for [si.goat.mobile.ui.features.thread.ThreadHeaderBar]
 * launched through the real app shell ([MainActivity] with preview demo fixtures):
 * - `header-plain-{light,dark}.png`: plain thread header
 * - `header-menu-open-{light,dark}.png`: header with the "Thread actions" menu panel visible
 *   (Robolectric does not draw secondary `Popup` windows onto the canvas — see `GoatMenuTest.kt` —
 *   so after verifying the real `DropdownMenu` popup opens and dispatches in `MainActivity`, we
 *   render the same `GoatMenuPanel` chrome anchored below the overflow button over the screen)
 * - `header-find-open-{light,dark}.png`: header with `ConversationFindBar` open
 *
 * Output lands in `build/outputs/header-evidence/`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderEvidenceTest {

    private val outputDir = File("build/outputs/header-evidence")

    @Before
    fun configureChoreographer() {
        // Compose Popup polls withInfiniteAnimationFrameNanos via Choreographer.postFrameCallback;
        // a 16ms post-frame delay stops PausedLooper.idleFor from spinning infinitely in Robolectric.
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        clearWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    private fun clearWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ComposeWindowDriver().rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Test
    fun capturesThreadHeaderStatesInLightAndDark() {
        outputDir.deleteRecursively()
        val files = mutableListOf<File>()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            files += captureTheme(theme)
        }
        assertTrue(
            "Expected 6 non-empty PNGs, got ${files.map { "${it.name}=${it.length()}" }}",
            files.size == 6 && files.all { it.exists() && it.length() > 0 },
        )
    }

    private fun captureTheme(theme: AppThemeMode): List<File> {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
        val ui = ComposeWindowDriver()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()

        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        val captured = mutableListOf<File>()
        fun shot(name: String) {
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            captured += file
        }

        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        ui.assertShows("goat · Mac Studio (Office)")
        shot("header-plain")

        // Drive the real anchored DropdownMenu popup through the app shell.
        ui.click("Thread actions")
        ui.assertShows("Copy thread")
        ui.assertShows("Find in thread")

        ui.click("Find in thread")
        ui.assertShows("Close find")
        shot("header-find-open")

        controller.pause().stop().destroy()
        clearWindows()

        // Capture the open Thread actions menu panel anchored under the overflow button.
        captured += captureOpenMenuPanel(theme, suffix, metrics.widthPixels, metrics.heightPixels)
        return captured
    }

    private fun captureOpenMenuPanel(
        theme: AppThemeMode,
        suffix: String,
        widthPx: Int,
        heightPx: Int,
    ): File {
        val client = PreviewGoatCoreClient()
        val chrome = client.observeThreadChrome("thread-m3b").value
        val items = threadActionsMenuItems(
            chrome = chrome,
            destinations = ThreadChromeDestinations(copyThread = {}, openFind = {}),
        ).map { item ->
            GoatMenuAction(
                id = item.id,
                title = item.title,
                onClick = item.onClick,
                icon = if (item.id == "copy-thread") Icons.Rounded.ContentCopy else Icons.Rounded.Search,
                subtitle = item.subtitle,
            )
        }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val ui = ComposeWindowDriver()
        controller.get().setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                    val colors = GoatTheme.colors
                    val shape = RoundedCornerShape(14.dp)
                    Box(modifier = Modifier.fillMaxSize()) {
                        ThreadDetailScreen(
                            threadId = "thread-m3b",
                            coreClient = client,
                            onNavigateBack = {},
                            routeEnvironmentId = "host-mac-lan",
                            destinations = ThreadChromeDestinations(openGitOverview = {}),
                        )
                        Box(
                            modifier = Modifier
                                .align(Alignment.TopEnd)
                                .padding(top = GoatLayout.HeaderHeight + 4.dp, end = 16.dp)
                                .width(240.dp)
                                .shadow(8.dp, shape)
                                .background(colors.card, shape)
                                .border(GoatLayout.BorderWidth, colors.border, shape)
                                .padding(vertical = 8.dp),
                        ) {
                            GoatMenuPanel(
                                items = items,
                                onDismissRequest = {},
                                title = THREAD_ACTIONS_MENU_TITLE,
                            )
                        }
                    }
                }
            }
        }
        ui.settle()
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.settle()
        ui.assertShows("Thread actions")
        ui.assertShows("Copy thread")
        ui.assertShows("Find in thread")
        val file = File(outputDir, "header-menu-open-$suffix.png")
        ui.writePng(ui.render(widthPx, heightPx), file)
        controller.pause().stop().destroy()
        clearWindows()
        return file
    }
}
