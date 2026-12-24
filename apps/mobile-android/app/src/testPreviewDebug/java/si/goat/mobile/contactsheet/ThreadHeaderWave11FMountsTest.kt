package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.material3.Text
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Verifies Wave 11F mounts in [ThreadDetailScreen] (per N5-201 devlog table) in its own Robolectric JVM:
 * - ConversationFindBar receives threadId, historySearchClient, and onOpenHistoryHit so Search history appears.
 * - Header overflow exposes Board when boardClient + chrome.board exist and opens ThreadBoardSheet.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderWave11FMountsTest {

    private val ui = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun configureChoreographer() {
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun threadDetailMountsWave11FHistorySearchAndBoardSheetWhenClientsProvided() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Thread) { Text("Member thread") } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    ThreadDetailScreen(
                        threadId = "thread-m3b",
                        coreClient = client,
                        onNavigateBack = {},
                        routeEnvironmentId = "host-mac-lan",
                    )
                }
            }
        }
        ui.settle()

        // Find in thread exposes Search history when historySearchClient is attached.
        ui.click("Thread actions")
        ui.click("Find in thread")
        ui.assertShows("Search history")
        ui.click("Close find")

        // Header overflow exposes Board and opens ThreadBoardSheet when boardClient + chrome.board exist.
        ui.click("Thread actions")
        ui.assertShows("Board")
        ui.click("Board")
        ui.assertShows("Quick steer")
        ui.assertShows("Manage live work")

        controller.pause().stop().destroy()
    }
}
