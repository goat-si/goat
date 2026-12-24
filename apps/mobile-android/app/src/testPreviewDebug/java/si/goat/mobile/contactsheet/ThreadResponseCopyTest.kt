package si.goat.mobile.contactsheet

import android.content.ClipboardManager
import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class ThreadResponseCopyTest {
    @Test fun copyResponseIncludesAllVisibleSegments() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        try {
            val ui = ComposeWindowDriver()
            ui.settle()
            ui.click("Threads")
            ui.click("M3-B Android 4-screen interactive MVP")
            val client = activity.activeCoreClient as PreviewGoatCoreClient
            val snapshot = client.observeThread("thread-m3b").value!!
            val first = ThreadFeedItem("first", ThreadMessageKind.ASSISTANT, "Assistant", "First segment", "now")
            val last = ThreadFeedItem("last", ThreadMessageKind.ASSISTANT, "Assistant", "Last segment", "now")
            val feed = ThreadFeedSource(
                listOf(first, last).mapIndexed { index, item ->
                    ThreadFeedSourceEntry.Message(ThreadFeedMessage(
                        item, "run", phase = ThreadFeedAnswerPhase.FINAL_ANSWER, createdAt = index.toLong(),
                    ))
                },
                latestRun = ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, completedAt = 2),
            )
            client.updatePreviewSnapshot(snapshot.copy(
                items = listOf(last, first), feed = feed, isStreaming = false,
                pendingApprovals = emptyList(), pendingUserInputs = emptyList(), outbox = emptyList(),
            ))
            ui.settle()
            ui.scrollUntilShows("Copy response")
            ui.click("Copy response")
            val clipboard = activity.getSystemService(ClipboardManager::class.java)
            assertEquals("First segment\n\nLast segment", clipboard.primaryClip!!.getItemAt(0).text.toString())
        } finally {
            controller.pause().stop().destroy()
        }
    }
}
