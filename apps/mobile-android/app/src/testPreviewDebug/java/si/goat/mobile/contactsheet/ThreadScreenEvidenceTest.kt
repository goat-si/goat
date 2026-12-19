package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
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
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadFeedSourceEntry

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadScreenEvidenceTest {
    @Test fun pendingQuestionReplacesComposerInBothThemes() {
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
            val activityController = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val activity = activityController.get()
            try {
                runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
                val ui = ComposeWindowDriver()
                ui.settle()
                ui.click("M3-B Android 4-screen interactive MVP")
                ui.assertShows("Fill in the pending answers")
                ui.assertAbsent("Message GOAT 2")
                val metrics = Resources.getSystem().displayMetrics
                fun capture(name: String) = ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
                    File("build/outputs/thread-evidence/$name-${theme.name.lowercase()}.png"))
                capture("pending-question")
                ui.click("Collapse user input")
                ui.assertShows("Expand user input")
                ui.assertAbsent("Message GOAT 2")
                capture("pending-question-collapsed")
                ui.click("Expand user input, 1 question")
                ui.click("Dismiss without answering")
                ui.assertShows("Message GOAT 2")
                capture("pending-approval")
                ui.assertShows("The provider stopped unexpectedly.")
                capture("running-turn-provider-error")
                ui.click("Read")
                ui.assertShows("The initial Android verification is complete.")
                capture("reader")
                ui.click("Close")
                ui.click("Decline")
                ui.scrollUntilShows("Worked for")
                capture("turn-collapsed")
                ui.clickContaining("Worked for")
                ui.assertShows("A check failed")
                ui.assertShows("2 subagents")
                capture("failed-tool-subagents")
                ui.clickContaining("2 subagents")
                ui.scrollFeedBy(-120f)
                capture("subagent-group")
                ui.scrollUntilShows("Ran 1 command")
                ui.clickContaining("Ran 1 command")
                ui.scrollFeedBy(500f)
                capture("turn-expanded")
                (activity.activeCoreClient as PreviewGoatCoreClient).setOfflineMode(true)
                ui.click("Scroll to end")
                ui.setText("Message GOAT 2", "Queued while offline")
                ui.click("Queue message")
                ui.click("Dismiss")
                ui.scrollFeedBy(-600f)
                ui.assertShows("Queued while offline")
                capture("pending-unsent")
                val preview = activity.activeCoreClient as PreviewGoatCoreClient
                val snapshot = preview.observeThread("thread-m3b").value!!
                preview.updatePreviewSnapshot(snapshot.copy(
                    isStreaming = false,
                    items = snapshot.items.filterNot { it.id == "msg-6" },
                    feed = snapshot.feed!!.copy(entries = snapshot.feed.entries.filterNot {
                        it is ThreadFeedSourceEntry.Message && it.message.item.id == "msg-6"
                    }),
                    outbox = emptyList(),
                ))
                ui.settle()
                ui.scrollFeedBy(-600f)
                ui.assertShows("Thinking")
                ui.assertShows("Working for")
                capture("running-thinking")
            } finally {
                activityController.pause().stop().destroy()
            }
        }
    }
}
