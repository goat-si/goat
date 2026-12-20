package si.goat.mobile.contactsheet

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations
import java.io.File

/** RN features/decisions/DecisionsRouteScreen.tsx:44-302. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DecisionsContactSheetTest {
    @OptIn(ExperimentalComposeUiApi::class)
    @Test fun renderDecisionsInBothThemes() {
        for (dark in listOf(false, true)) {
            val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
            val client = PreviewGoatCoreClient()
            val loaded = client.inboxQueue.value
            client.setPreviewInboxQueue(loaded.copy(isLoading = true))
            val registry = GoatDestinationRegistry().apply {
                registerWorkspaceDestinations(client, ThreadDraftStore(), true) { null }
            }
            val navigator = GoatNavigator(GoatNavigationState(), registry)
            controller.get().setContent {
                GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                    GoatNavigationHost(navigator) { }
                }
            }
            val ui = ComposeWindowDriver()
            ui.settle()
            check(navigator.navigate(GoatRoute.Decisions))
            ui.settle()
            ui.assertShows("Loading decisions…")
            fun owners(view: View): List<ViewRootForTest> = when (view) {
                is ViewRootForTest -> listOf(view)
                is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
                else -> emptyList()
            }
            val skeleton = ui.rootViews().flatMap(::owners).flatMap {
                it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }.first { it.config.getOrNull(SemanticsProperties.ProgressBarRangeInfo) != null }
            assertEquals(listOf("Loading decisions…"), skeleton.config.getOrNull(SemanticsProperties.ContentDescription))
            client.setPreviewInboxQueue(loaded)
            ui.settle()
            ui.assertShows("Pending questions, approvals and decisions from threads.")
            ui.assertShows("Run the release verification command.")
            ui.assertShows("Skip")
            val metrics = controller.get().resources.displayMetrics
            val bitmap = Bitmap.createBitmap(metrics.widthPixels, metrics.heightPixels, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bitmap)
            val location = IntArray(2)
            ui.rootViews().forEach { root ->
                root.getLocationOnScreen(location)
                canvas.save()
                canvas.translate(location[0].toFloat(), location[1].toFloat())
                root.draw(canvas)
                canvas.restore()
            }
            ui.writePng(bitmap, File("build/outputs/a2-inbox/decisions-${if (dark) "dark" else "light"}.png"))
            val beforeReorder = client.inboxQueue.value
            client.setPreviewInboxQueue(beforeReorder.copy(items = beforeReorder.items.drop(1) + beforeReorder.items.first()))
            ui.settle()
            ui.assertShows("Run the release verification command.")
            ui.click("Skip")
            ui.assertShows("Which channel?")
            ui.click("Preview")
            check(client.inboxQueue.value.items.any { it.id == "question" })
            controller.pause().stop().destroy()
        }
    }
}
