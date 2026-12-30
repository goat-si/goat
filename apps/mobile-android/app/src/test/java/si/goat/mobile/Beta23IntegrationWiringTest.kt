package si.goat.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver

/** A message that waits for the running turn shows once. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta23integration"])
class Beta23IntegrationWiringTest : Beta22ThreadSteerSyncHarness() {
    private fun waiting(id: String) = JSONObject(
        """{"seq":9,"type":"input.accepted","inputId":"$id","mode":"followup","from":{"kind":"user"},"text":"Then run the tests"}""",
    )

    /** The log line that accepts a message also makes a feed item. While it waits for the running turn, only its queue row shows. */
    @Test
    fun aMessageThatWaitsForTheRunningTurnShowsOnce() {
        val first = ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "First", "now", runId = "r0", createdAtEpochMs = 1)
        val same = ThreadFeedItem("m2", ThreadMessageKind.USER, "You", "Then run the tests", "now", runId = "r0", createdAtEpochMs = 2)
        val accepted = ThreadFeedItem("inp_wait", ThreadMessageKind.USER, "You", "Then run the tests", "now", createdAtEpochMs = 3)
        fun rows() = ThreadFeedPresenter.rows(
            ThreadFeedSourceResolver.resolve(snapshot(streaming = true).copy(items = listOf(accepted, same, first), outbox = ServerQueueAndHoldStore.serverQueuedFor(key))),
            ThreadFeedDisclosure(),
        )
        fun sent() = rows().filterIsInstance<ThreadFeedRow.Message>().map { it.message.item.id }
        fun queued() = rows().filterIsInstance<ThreadFeedRow.PendingMessage>().map { it.item.id }

        ServerQueueAndHoldStore.applyLiveLine(key, waiting("inp_wait"))
        assertEquals("An earlier message with the same words stays", listOf("m1", "m2"), sent())
        assertEquals(listOf("inp_wait"), queued())

        ServerQueueAndHoldStore.applyLiveLine(key, JSONObject("""{"seq":10,"type":"run.started","runId":"r1","inputIds":["inp_wait"]}"""))
        assertEquals("Its turn began, so it is a message now", listOf("m1", "m2", "inp_wait"), sent())
        assertFalse("inp_wait" in queued())
    }
}
