package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.preview.PreviewGoatCoreClient

/** RN features/workspace/InboxTabScreen.tsx:812-1330: capture the Inbox inside its shell. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class InboxContactSheetTest {
    @OptIn(ExperimentalComposeUiApi::class)
    private fun scrollBody(ui: ComposeWindowDriver, distance: Float) {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        val action = ui.rootViews().asReversed().flatMap(::owners).flatMap { owner ->
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstNotNullOfOrNull { node ->
            if (node.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null)
                node.config.getOrNull(SemanticsActions.ScrollBy)?.action else null
        } ?: error("Inbox body scroll action missing")
        check(action(0f, distance))
        ui.settle()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun scrollFilters(ui: ComposeWindowDriver) {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        val action = ui.rootViews().asReversed().flatMap(::owners).flatMap { owner ->
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstNotNullOfOrNull { node ->
            if (node.config.getOrNull(SemanticsProperties.HorizontalScrollAxisRange) != null)
                node.config.getOrNull(SemanticsActions.ScrollBy)?.action else null
        } ?: error("Inbox filter scroll action missing")
        check(action(400f, 0f))
        ui.settle()
    }

    @Test fun renderQueueStatesInBothThemes() {
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
            val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val activity = controller.get()
            val client = activity.activeCoreClient as PreviewGoatCoreClient
            runBlocking { client.updateAppTheme(theme) }
            val initial = client.inboxQueue.value
            val fleet = FleetSelectionStore(FleetPreferences(activity.getSharedPreferences("goat.fleet.ui", 0)))
            fleet.select(null)
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("Inbox, 5 waiting")
            fun shot(name: String) {
                ui.settle()
                val metrics = Resources.getSystem().displayMetrics
                val bitmap = Bitmap.createBitmap(metrics.widthPixels, metrics.heightPixels, Bitmap.Config.ARGB_8888)
                val canvas = Canvas(bitmap)
                canvas.drawColor(Color.BLACK)
                val location = IntArray(2)
                ui.rootViews().forEach { root ->
                    root.getLocationOnScreen(location)
                    canvas.save(); canvas.translate(location[0].toFloat(), location[1].toFloat())
                    root.draw(canvas); canvas.restore()
                }
                ui.writePng(bitmap, File("build/outputs/a2-inbox/$name-${theme.name.lowercase()}.png"))
            }
            ui.click("Run release checks, Approval")
            ui.assertShows("Run the release verification command.")
            shot("grouped-expanded")
            ui.click("Focus")
            ui.assertShows("1 of 5")
            shot("focus")
            ui.click("Grouped")
            ui.click("Allow once")
            ui.assertShows("Approved · Undo")
            shot("staged-approved")
            ui.click("Undo Run release checks")
            ui.click("Choose release settings, Question")
            ui.click("Preview")
            ui.click("Yes")
            scrollBody(ui, 120f)
            shot("question-draft")
            ui.click("Review the build, Handoff")
            scrollBody(ui, 500f)
            ui.assertShows("Review the build before continuing.")
            shot("handoff")
            scrollBody(ui, -1_000f)
            ui.click("Questions")
            ui.assertShows("Choose release settings")
            scrollFilters(ui)
            shot("kind-filter")
            fleet.select("host-cloud-pen")
            ui.assertShows("No matching requests")
            shot("filtered-empty")
            fleet.select(null)
            client.setPreviewInboxQueue(InboxQueueSnapshot())
            ui.assertShows("Nothing needs you")
            shot("empty")
            client.setPreviewInboxQueue(InboxQueueSnapshot(isLoading = true))
            ui.assertShows("Loading requests…")
            shot("loading")
            client.setPreviewInboxQueue(initial)
            controller.pause().stop().destroy()
        }
    }
}
