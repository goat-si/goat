package si.goat.mobile.contactsheet

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.Gravity
import android.view.WindowManager
import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import android.content.res.Resources
import androidx.test.core.app.ApplicationProvider
import androidx.lifecycle.ViewModelProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatShellViewModel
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
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.preview.PreviewGoatCoreClient

/** RN features/workspace/BotsTabScreen.tsx:763-976: render the debug demo through its shell. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BotsContactSheetTest {
    @OptIn(ExperimentalComposeUiApi::class)
    private fun scroll(ui: ComposeWindowDriver, amount: Float) {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        val action = ui.rootViews().asReversed().flatMap(::owners).flatMap { owner ->
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstNotNullOfOrNull { it.config.getOrNull(SemanticsActions.ScrollBy)?.action }
            ?: error("Roster scroll action missing")
        check(action(0f, amount))
        ui.settle()
    }

    /** Robolectric reports y=0 for centered dialog windows; apply their own gravity to place them. */
    private fun renderShell(ui: ComposeWindowDriver, width: Int, height: Int): Bitmap {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val location = IntArray(2)
        ui.rootViews().forEach { root ->
            val params = root.layoutParams as? WindowManager.LayoutParams
            if (params != null && params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND != 0) {
                canvas.drawColor(Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            root.getLocationOnScreen(location)
            val centered = params != null && params.gravity and Gravity.VERTICAL_GRAVITY_MASK == Gravity.CENTER_VERTICAL && root.height < height
            val y = if (centered && location[1] == 0) (height - root.height) / 2 else location[1]
            canvas.save(); canvas.translate(location[0].toFloat(), y.toFloat()); root.draw(canvas); canvas.restore()
        }
        return bitmap
    }

    @Test fun lastRosterRowClearsFloatingControlAtBottom() {
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
            val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val activity = controller.get()
            val client = activity.activeCoreClient as PreviewGoatCoreClient
            runBlocking { client.updateAppTheme(theme) }
            val workspace = client.workspace.value
            val roster = client.botRoster.value
            client.setPreviewBotRoster(roster.copy(entries = roster.entries.map {
                when (it.id) {
                    "bot-3" -> it.copy(latestAnswer = "**HEARTBEAT_OK**", purpose = "Checks for updates")
                    "bot-4" -> it.copy(latestAnswer = "The build passed.")
                    else -> it
                }
            }))
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("Bots")
            ui.settle()
            val metrics = Resources.getSystem().displayMetrics
            fun shot(name: String) {
                ui.settle()
                ui.writePng(renderShell(ui, metrics.widthPixels, metrics.heightPixels),
                    File("build/outputs/a2-bots/${name}-${theme.name.lowercase()}.png"))
            }
            ui.assertShows("Android Release Bot")
            ui.assertShows("Checks for updates")
            ui.assertShows("The build passed.")
            shot("populated")
            ui.click("Open Android Release Bot, needs you")
            val route = ViewModelProvider(activity)[GoatShellViewModel::class.java].navigation.stack.single().route
            assertEquals(GoatRoute.GoatBot("bot-android", "host-mac-lan"), route)
            assertTrue(route !is GoatRoute.Thread)
            ui.assertShows("New chat")
            shot("open-goatbot")
            activity.onBackPressedDispatcher.onBackPressed()
            ui.settle()
            ui.assertShows("Android Release Bot")
            ui.click("Show more (2)")
            ui.assertShows("Show less")
            scroll(ui, 100_000f)
            shot("expanded")
            val bounds = AdaptiveTestSupport(ui)
            val pin = bounds.boundsDp("Pin Bot 8")
            val row = bounds.boundsDp("Open Bot 8. Member bot")
            val floatingControl = bounds.boundsDp("Message GOAT")
            assertTrue("Last row bottom ${row.bottom}, pin bottom ${pin.bottom}; floating control top ${floatingControl.top}",
                maxOf(row.bottom, pin.bottom) <= floatingControl.top)
            scroll(ui, -100_000f)
            client.setPreviewBotRoster(roster.copy(entries = roster.entries.take(1)))
            ui.assertShows("Main assistant")
            shot("only")
            client.setPreviewBotRoster(roster.copy(entries = emptyList(), phase = BotRosterPhase.PENDING, reading = true))
            ui.assertShows("Syncing your bots and recent activity.")
            shot("pending")
            client.setPreviewBotRoster(roster.copy(entries = emptyList(), connected = false))
            ui.assertShows("Unavailable while Mac Studio (Office) is offline")
            shot("offline")
            client.setPreviewBotRoster(roster.copy(entries = emptyList()))
            ui.assertShows("No bots available yet.")
            shot("empty")
            client.setPreviewWorkspace(workspace.copy(hosts = emptyList()))
            client.setPreviewBotRoster(roster.copy(entries = emptyList(), environmentId = null))
            ui.assertShows("Pair your GOAT machine")
            shot("pair")
            client.setPreviewWorkspace(workspace)
            client.setPreviewBotRoster(roster)
            ui.settle()
            ui.click("All machines, 3 of 3 connected")
            ui.assertShows("Machines")
            shot("fleet-sheet")
            ui.click("Close")
            ui.click("New bot")
            ui.assertShows("Avatar")
            shot("new-sheet")
            ui.click("Generate with AI")
            ui.assertShows("Describe the bot face")
            shot("new-sheet-ai")
            ui.click("Generate")
            ui.assertShows("Apply as bot face")
            ui.click("Apply as bot face")
            ui.click("Upload")
            ui.assertShows("Choose image")
            ui.assertShows("Frame")
            shot("new-sheet-upload")
            ui.click("Face")
            scroll(ui, 100_000f)
            ui.click("More")
            ui.assertShows("Model")
            shot("new-sheet-model")
            ui.click("Cancel")
            client.setPreviewBotRoster(roster.copy(canCreate = false))
            ui.settle()
            ui.click("New bot")
            ui.assertShows("You don't have permission to add bots on Mac Studio (Office)")
            shot("new-alert")
            controller.pause().stop().destroy()
        }
    }
}
