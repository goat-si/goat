package si.goat.mobile.ui.features.thread

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.DiffPayload
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver

class ThreadFeedSourceResolverTest {
    @Test fun mergingLatestMessageKeepsRunPhaseAndCheckpoint() {
        val item = ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now", isStreaming = true)
        val checkpoint = ThreadFeedCheckpoint("r", 1, 2, 1)
        val message = ThreadFeedMessage(item, "r", phase = ThreadFeedAnswerPhase.FINAL_ANSWER, createdAt = 1,
            checkpoint = checkpoint)
        val source = ThreadFeedSource(listOf(ThreadFeedSourceEntry.Message(message)))
        val committed = item.copy(isStreaming = false)
        val merged = ThreadFeedSourceResolver.resolve(source, listOf(committed), false)
        val actual = (merged.entries.single() as ThreadFeedSourceEntry.Message).message
        assertEquals(committed, actual.item)
        assertEquals("r", actual.runId)
        assertEquals(ThreadFeedAnswerPhase.FINAL_ANSWER, actual.phase)
        assertEquals(checkpoint, actual.checkpoint)
    }

    @Test fun legacyMessageToolsAndDiffBecomeWorkAndUnknownTimingHasNoDuration() {
        val prompt = ThreadFeedItem("u", ThreadMessageKind.USER, "You", "Run tests", "now")
        val answer = ThreadFeedItem(
            "a", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now",
            toolCall = ToolCallPayload("test", "test", "Done", "ok", ToolCallStatus.SUCCEEDED, "1s"),
            diff = DiffPayload("file.kt", 6, 2, listOf("-old", "+new")),
        )
        val source = ThreadFeedSourceResolver.resolve(null, listOf(answer, prompt), false)
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertEquals("Worked", rows.filterIsInstance<ThreadFeedRow.RunFold>().single().fold.label)
        val open = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure(folds = setOf("runless:u")))
        val group = open.filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals("Used 1 tool and changed 1 file", group.summary)
    }

    @Test fun legacyMessageKeepsBodyAndAttachmentsWithWork() {
        val attachment = ComposerAttachment("att", "patch.diff", AttachmentKind.DIFF, "4 KB")
        val item = ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "Bot", "Ran checks", "now",
            toolCall = ToolCallPayload("test", "test", "Done", "ok", ToolCallStatus.SUCCEEDED, "1s"),
            diff = DiffPayload("file.kt", 1, 1, listOf("-old", "+new")), attachments = listOf(attachment))
        val source = ThreadFeedSourceResolver.resolve(null, listOf(item), false)
        val message = source.entries.filterIsInstance<ThreadFeedSourceEntry.Message>().single().message.item
        assertEquals("Ran checks", message.body)
        assertEquals(listOf(attachment), message.attachments)
        assertEquals(2, source.entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().size)
    }

    @Test fun mergingEarlierHistoryKeepsItBeforeTheExistingFeed() {
        val old = ThreadFeedItem("old", ThreadMessageKind.USER, "You", "Earlier", "earlier")
        val current = ThreadFeedItem("new", ThreadMessageKind.USER, "You", "Current", "now")
        val feed = ThreadFeedSource(listOf(ThreadFeedSourceEntry.Message(
            ThreadFeedMessage(current, runId = "r", createdAt = 1),
        )))
        val resolved = ThreadFeedSourceResolver.resolve(feed, listOf(current, old), false)
        assertEquals(listOf("old", "new"), resolved.entries.map {
            (it as ThreadFeedSourceEntry.Message).message.item.id
        })
    }
}
