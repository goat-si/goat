package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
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
import si.goat.mobile.MainActivity
import si.goat.mobile.core.*

/** RN features/workspace/InboxTabScreen.tsx:812-1330: capture the Inbox inside its shell. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class InboxContactSheetTest {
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
            ui.click("Inbox")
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
            ui.click("Questions")
            ui.assertShows("Choose release settings")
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
