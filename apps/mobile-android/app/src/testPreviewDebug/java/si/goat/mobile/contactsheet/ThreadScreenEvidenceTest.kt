package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadFeedSourceEntry

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadScreenEvidenceTest {
    @Test fun tappingExpandedQuestionChevronCollapsesCard() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activityController = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        try {
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("M3-B Android 4-screen interactive MVP")
            ui.assertShows("Collapse user input")
            // The chevron is immediately left of Stop, separated by Stop's 8dp start padding.
            ui.tapOffsetFrom("Stop", dxDp = -24f, dyDp = 16f)
            ui.assertShows("Expand user input")
        } finally {
            activityController.pause().stop().destroy()
        }
    }

    @Test fun sendingFromEarlierHistoryScrollsToTheNewMessage() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activityController = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = activityController.get()
        try {
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("M3-B Android 4-screen interactive MVP")
            ui.click("Dismiss without answering")
            ui.click("Decline")
            (activity.activeCoreClient as PreviewGoatCoreClient).setOfflineMode(true)
            ui.scrollFeedBy(-600f)
            ui.assertShows("Scroll to end")
            ui.setText("Ask anything", "Sent from earlier history")
            ui.click("Queue message")
            ui.assertShows("Sent from earlier history")
            ui.assertAbsent("Scroll to end")
        } finally {
            activityController.pause().stop().destroy()
        }
    }

    @Test fun reachingTopLoadsEarlierHistory() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activityController = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = activityController.get()
        try {
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("M3-B Android 4-screen interactive MVP")
            ui.click("Dismiss without answering")
            ui.click("Decline")
            val client = activity.activeCoreClient as PreviewGoatCoreClient
            assertTrue(client.observeThread("thread-m3b").value!!.hasMoreHistory)
            repeat(20) { ui.scrollFeedBy(-400f) }
            assertFalse(client.observeThread("thread-m3b").value!!.hasMoreHistory)
        } finally {
            activityController.pause().stop().destroy()
        }
    }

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
                ui.assertShows("Decline with feedback")
                ui.assertAbsent("Message GOAT 2")
                val metrics = Resources.getSystem().displayMetrics
                fun capture(name: String) = ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
                    File("build/outputs/thread-evidence/$name-${theme.name.lowercase()}.png"))
                capture("pending-question")
                ui.click("Collapse user input")
                ui.assertShows("Expand user input")
                ui.assertShows("Decline with feedback")
                capture("pending-question-collapsed")
                ui.click("Expand user input, 1 question")
                ui.click("Dismiss without answering")
                ui.assertShows("Decline with feedback")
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
                ui.setText("Ask anything", "Queued while offline")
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
