package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedActivityGroup
import si.goat.mobile.features.threads.detail.ThreadFeedGroupedEntry
import si.goat.mobile.features.threads.detail.deriveRunFolds
import si.goat.mobile.features.threads.detail.steerIntentBadge

class PromotedSteerFoldTest {
    @Test fun promotedSteerBadgeIncludesUnreadState() {
        val intent = ThreadFeedInputIntent.PROMOTED_QUEUED_TO_STEER
        assertEquals("Steer", steerIntentBadge(intent, false))
        assertEquals("Steer · waiting to be read", steerIntentBadge(intent, true))
        assertNull(steerIntentBadge(ThreadFeedInputIntent.NORMAL, true))
    }

    @Test fun promotedSteerStartsAContinuedFold() {
        fun work(id: String, at: Long): ThreadFeedGroupedEntry {
            val activity = ThreadFeedActivity(
                id, at, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                lifecycle = ThreadFeedLifecycle.COMPLETED, label = id,
            )
            return ThreadFeedGroupedEntry.Group(ThreadFeedActivityGroup(id, at, "r", listOf(activity)))
        }
        val steer = ThreadFeedMessage(
            ThreadFeedItem("steer", ThreadMessageKind.USER, "You", "Change", "now"),
            "r", intent = ThreadFeedInputIntent.valueOf("PROMOTED_QUEUED_TO_STEER"), createdAt = 2000,
        )
        val reply = ThreadFeedMessage(
            ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now"), "r", createdAt = 5000,
        )
        val entries = listOf(
            work("first", 1000), ThreadFeedGroupedEntry.Message(steer), work("later", 3000),
            ThreadFeedGroupedEntry.Message(reply),
        )
        assertEquals("r:steer:steer", deriveRunFolds(entries, null, false).getValue("later").runId)
    }
}
