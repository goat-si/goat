package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedGroupedEntry
import si.goat.mobile.features.threads.detail.groupAdjacentActivities

class ThreadWorkLogGroupingTest {
    private fun activity(id: String, run: String = "r", attempt: String? = null) =
        ThreadFeedSourceEntry.Activity(ThreadFeedActivity(id, 0, run, attempt, ThreadFeedItemKind.COMMAND_EXECUTION, ThreadFeedLifecycle.COMPLETED, label = id))

    private fun message(id: String, text: String, attachments: List<ComposerAttachment> = emptyList()) =
        ThreadFeedSourceEntry.Message(ThreadFeedMessage(ThreadFeedItem(id, ThreadMessageKind.USER, "User", text, "now", attachments = attachments), "r", createdAt = 0))

    @Test fun adjacentWorkGroupsUntilRunOrAttemptChanges() {
        val result = groupAdjacentActivities(listOf(activity("a"), activity("b"), activity("c", attempt = "other"), activity("d", run = "other")))
        assertEquals(listOf(listOf("a", "b"), listOf("c"), listOf("d")), result.map { (it as ThreadFeedGroupedEntry.Group).group.activities.map { item -> item.id } })
    }

    @Test fun attachmentOnlyMessagesRemainAndSplitGroupsButEmptyMessagesDoNot() {
        val attachment = ComposerAttachment("f", "a.txt", AttachmentKind.FILE, "1 B")
        val result = groupAdjacentActivities(listOf(activity("a"), message("empty", "  "), activity("b"), message("attachment", "", listOf(attachment)), activity("c")))
        assertEquals(3, result.size)
        assertEquals(listOf("a", "b"), (result[0] as ThreadFeedGroupedEntry.Group).group.activities.map { it.id })
        assertEquals("attachment", (result[1] as ThreadFeedGroupedEntry.Message).message.item.id)
    }

    @Test fun prominentAndAnsweredQuestionsStandAlone() {
        val prominent = ThreadFeedActivity("p", 1, "r", kind = ThreadFeedItemKind.ERROR, lifecycle = ThreadFeedLifecycle.FAILED, label = "failed")
        val answered = ThreadFeedActivity("q", 2, "r", kind = ThreadFeedItemKind.USER_INPUT_REQUEST, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "question", questionAnswer = "yes")
        val result = groupAdjacentActivities(listOf(activity("a"), ThreadFeedSourceEntry.Activity(prominent), ThreadFeedSourceEntry.Activity(answered), activity("b")))
        assertEquals(listOf("a", "p", "q", "b"), result.map { (it as ThreadFeedGroupedEntry.Group).group.id })
    }

    @Test fun onlySuccessfulActiveOrCompletedDelegateSpawnsAreDropped() {
        val child = ThreadFeedSubagent("child", "Child", ThreadFeedSubagentStatus.RUNNING, "Running")
        fun spawn(id: String, lifecycle: ThreadFeedLifecycle, kind: ThreadFeedItemKind = ThreadFeedItemKind.DYNAMIC_TOOL) =
            ThreadFeedSourceEntry.Activity(ThreadFeedActivity(id, 0, "r", kind = kind, lifecycle = lifecycle, label = id, delegatedChildId = "child"))
        val agent = ThreadFeedSourceEntry.Activity(ThreadFeedActivity("agent", 0, "r", kind = ThreadFeedItemKind.SUBAGENT, lifecycle = ThreadFeedLifecycle.IN_PROGRESS, label = "agent", subagent = child))
        val result = groupAdjacentActivities(listOf(spawn("drop", ThreadFeedLifecycle.COMPLETED), spawn("failed", ThreadFeedLifecycle.FAILED), spawn("idle", ThreadFeedLifecycle.IDLE), spawn("other", ThreadFeedLifecycle.COMPLETED, ThreadFeedItemKind.COMMAND_EXECUTION), agent))
        val ids = result.flatMap { (it as ThreadFeedGroupedEntry.Group).group.activities.map { item -> item.id } }
        assertEquals(listOf("failed", "idle", "other", "agent"), ids)
    }

    @Test fun subagentsSplitOnProviderTurnAndFromNormalWork() {
        fun subagent(id: String, turn: String) = ThreadFeedSourceEntry.Activity(
            ThreadFeedActivity(
                id, 0, "r", kind = ThreadFeedItemKind.SUBAGENT, lifecycle = ThreadFeedLifecycle.COMPLETED,
                label = id, subagent = ThreadFeedSubagent(id, id, ThreadFeedSubagentStatus.COMPLETED, "Done", turn),
            ),
        )
        val groups = groupAdjacentActivities(listOf(
            subagent("a", "turn-1"), subagent("b", "turn-1"), subagent("c", "turn-2"), activity("d"),
        )).map { (it as ThreadFeedGroupedEntry.Group).group.activities.map(ThreadFeedActivity::id) }
        assertEquals(listOf(listOf("a", "b"), listOf("c"), listOf("d")), groups)
    }
}
