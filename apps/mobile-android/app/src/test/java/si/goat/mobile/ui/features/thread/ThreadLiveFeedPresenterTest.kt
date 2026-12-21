package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow

class ThreadLiveFeedPresenterTest {
    private val prompt = ThreadFeedSourceEntry.Message(
        ThreadFeedMessage(
            ThreadFeedItem("prompt", ThreadMessageKind.USER, "You", "Hello", "now"),
            "run",
            createdAt = 0,
        ),
    )

    private fun activity(id: String, lifecycle: ThreadFeedLifecycle) = ThreadFeedSourceEntry.Activity(
        ThreadFeedActivity(
            id, 1, "run", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
            lifecycle = lifecycle, action = ThreadFeedToolAction.COMMAND,
            label = "Ran $id", liveLabel = "Running $id",
        ),
    )

    private fun rows(vararg entries: ThreadFeedSourceEntry): List<ThreadFeedRow> =
        ThreadFeedPresenter.rows(
            ThreadFeedSource(
                entries.toList(), ThreadFeedRun("run", ThreadFeedRunStatus.RUNNING, startedAt = 0),
                activeWorkStartedAt = 0,
            ),
            ThreadFeedDisclosure(),
        )

    @Test fun workingFollowsPromptAndLiveActivityReplacesThinking() {
        val rows = rows(prompt, activity("first", ThreadFeedLifecycle.COMPLETED),
            activity("second", ThreadFeedLifecycle.IN_PROGRESS))
        assertTrue(rows[0] is ThreadFeedRow.Message)
        assertTrue(rows[1] is ThreadFeedRow.Working)
        val group = rows[2] as ThreadFeedRow.WorkGroup
        assertEquals("Running second", group.summary)
        assertTrue(group.live)
        assertFalse(rows.any { it is ThreadFeedRow.Thinking })
    }

    @Test fun thinkingFollowsPromptWhenNoOutputHasArrived() {
        val rows = rows(prompt)
        assertEquals(3, rows.size)
        assertTrue(rows[0] is ThreadFeedRow.Message)
        assertTrue(rows[1] is ThreadFeedRow.Working)
        assertTrue(rows[2] is ThreadFeedRow.Thinking)
    }

    @Test fun failedRunSplitsAdjacentWorkIntoIndividualRows() {
        val entries = listOf(
            prompt,
            activity("first", ThreadFeedLifecycle.COMPLETED),
            activity("second", ThreadFeedLifecycle.FAILED),
        )
        val source = ThreadFeedSource(entries, ThreadFeedRun("run", ThreadFeedRunStatus.FAILED, completedAt = 3))
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertEquals(2, rows.filterIsInstance<ThreadFeedRow.WorkRow>().size)
        assertFalse(rows.any { it is ThreadFeedRow.WorkGroup })
    }

    @Test fun loneWorkAndGroupKeepTheSameKey() {
        val first = activity("first", ThreadFeedLifecycle.COMPLETED)
        val second = activity("second", ThreadFeedLifecycle.IN_PROGRESS)
        val lone = rows(prompt, first).filterIsInstance<ThreadFeedRow.WorkRow>().single()
        val grouped = rows(prompt, first, second).filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals(lone.key, grouped.key)
    }

    @Test fun openingAGroupListsItsItemsBelowTheHeader() {
        val reply = ThreadFeedSourceEntry.Message(ThreadFeedMessage(
            ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now"), "run", createdAt = 4,
        ))
        val source = ThreadFeedSource(
            listOf(prompt, activity("first", ThreadFeedLifecycle.COMPLETED),
                activity("second", ThreadFeedLifecycle.COMPLETED), reply),
            ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, startedAt = 0, completedAt = 4),
        )
        val disclosure = ThreadFeedDisclosure(folds = setOf("run"), groups = setOf("work-group:first"))
        val result = ThreadFeedPresenter.rows(source, disclosure)
        assertTrue(result.filterIsInstance<ThreadFeedRow.WorkGroup>().single().expanded)
        assertEquals(listOf("first", "second"), result.filterIsInstance<ThreadFeedRow.WorkRow>().map { it.activity.id })
    }

    @Test fun providerErrorIsSeparateAndUsesUsageLimitTone() {
        val error = ThreadFeedSourceEntry.Activity(
            ThreadFeedActivity(
                "error", 3, "run", kind = ThreadFeedItemKind.ERROR,
                lifecycle = ThreadFeedLifecycle.FAILED, label = "Quota reached", isUsageLimit = true,
            ),
        )
        val source = ThreadFeedSource(listOf(prompt, activity("first", ThreadFeedLifecycle.COMPLETED), error))
        val result = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        val row = result.filterIsInstance<ThreadFeedRow.ErrorRow>().single()
        assertEquals("Quota reached", row.message)
        assertTrue(row.usageLimit)
    }

    @Test fun subagentsShowHeaderAndStatusCounts() {
        fun agent(id: String, status: ThreadFeedSubagentStatus) = ThreadFeedSourceEntry.Activity(
            ThreadFeedActivity(
                id, 1, "run", kind = ThreadFeedItemKind.SUBAGENT, lifecycle = ThreadFeedLifecycle.COMPLETED,
                label = id, subagent = ThreadFeedSubagent(id, id, status, status.name),
            ),
        )
        val source = ThreadFeedSource(listOf(
            prompt, agent("a", ThreadFeedSubagentStatus.RUNNING), agent("b", ThreadFeedSubagentStatus.COMPLETED),
        ))
        val row = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure()).filterIsInstance<ThreadFeedRow.Subagents>()
            .single()
        assertEquals("2 subagents", row.header)
        assertEquals(1, row.statusCounts[ThreadFeedSubagentStatus.RUNNING])
        assertEquals(1, row.statusCounts[ThreadFeedSubagentStatus.COMPLETED])
    }

    @Test fun failedToolMarksGroupWithoutSplittingSettledRun() {
        val failed = ThreadFeedSourceEntry.Activity(
            ThreadFeedActivity(
                "failure", 2, "run", kind = ThreadFeedItemKind.DYNAMIC_TOOL,
                lifecycle = ThreadFeedLifecycle.FAILED, label = "Failed", indicatesFailure = true,
            ),
        )
        val source = ThreadFeedSource(
            listOf(prompt, activity("first", ThreadFeedLifecycle.COMPLETED), failed),
            ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, completedAt = 3),
        )
        val row = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure(folds = setOf("run")))
            .filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertTrue(row.hasFailure)
        val expanded = ThreadFeedDisclosure(folds = setOf("run"), groups = setOf("work-group:first"))
        val failedRow = ThreadFeedPresenter.rows(source, expanded).filterIsInstance<ThreadFeedRow.WorkRow>()
            .single { it.activity.id == "failure" }
        assertTrue(failedRow.failed)
    }

    @Test fun liveThoughtShowsFirstLineAboveGroup() {
        val thought = ThreadFeedSourceEntry.Activity(
            ThreadFeedActivity(
                "thought", 2, "run", kind = ThreadFeedItemKind.REASONING,
                lifecycle = ThreadFeedLifecycle.IN_PROGRESS, label = "Thought",
                detail = "**Checking the rules**\nMore detail", isStreaming = true,
            ),
        )
        val row = rows(prompt, activity("first", ThreadFeedLifecycle.COMPLETED), thought)
            .filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals("Thinking", row.summary)
        assertEquals("Checking the rules", row.thoughtPreview)
    }

    @Test fun turnDiffStatRidesOnFoldInsteadOfReply() {
        val checkpoint = ThreadFeedCheckpoint("run", 2, 6, 2)
        val reply = ThreadFeedMessage(
            ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now"),
            "run", createdAt = 3, checkpoint = checkpoint,
        )
        val source = ThreadFeedSource(
            listOf(prompt, activity("first", ThreadFeedLifecycle.COMPLETED), ThreadFeedSourceEntry.Message(reply)),
            ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, startedAt = 0, completedAt = 3),
        )
        val result = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertEquals(checkpoint, result.filterIsInstance<ThreadFeedRow.RunFold>().single().checkpoint)
        assertEquals(null, result.filterIsInstance<ThreadFeedRow.Message>().last().message.checkpoint)
    }

    @Test fun pendingMessageRetriesOnlyExhaustedAttachmentUploads() {
        val pending = OutboxMessageItem(
            "pending", "thread", "hello", status = OutboxStatus.FAILED,
            errorReason = "Attachment upload failed. Retry to send this message.",
        )
        val source = ThreadFeedSource(emptyList(), outbox = listOf(pending))
        val row = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
            .filterIsInstance<ThreadFeedRow.PendingMessage>()
            .single()
        assertTrue(row.canRetry)
        assertTrue(row.canCancel)
        val other = source.copy(outbox = listOf(pending.copy(errorReason = "Other failure")))
        assertFalse(
            ThreadFeedPresenter.rows(other, ThreadFeedDisclosure())
                .filterIsInstance<ThreadFeedRow.PendingMessage>().single().canRetry,
        )
    }

    @Test fun readerRequiresSettledCompletedLongAssistantReply() {
        val message = ThreadFeedMessage(
            ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "x".repeat(800), "now"),
            "run", createdAt = 2,
        )
        fun presented(reply: ThreadFeedMessage, status: ThreadFeedRunStatus): ThreadFeedRow.Message {
            val source = ThreadFeedSource(
                listOf(prompt, ThreadFeedSourceEntry.Message(reply)),
                ThreadFeedRun("run", status, completedAt = 4),
            )
            return ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
                .filterIsInstance<ThreadFeedRow.Message>().last()
        }
        assertTrue(presented(message, ThreadFeedRunStatus.COMPLETED).canRead)
        assertFalse(presented(message, ThreadFeedRunStatus.FAILED).canRead)
        val failed = message.copy(lifecycle = ThreadFeedLifecycle.FAILED)
        val short = message.copy(item = message.item.copy(body = "short"))
        assertFalse(presented(failed, ThreadFeedRunStatus.COMPLETED).canRead)
        assertFalse(presented(short, ThreadFeedRunStatus.COMPLETED).canRead)
    }

    @Test fun readerUsesAllVisibleAssistantSegments() {
        fun reply(id: String, body: String) = ThreadFeedSourceEntry.Message(
            ThreadFeedMessage(
                ThreadFeedItem(id, ThreadMessageKind.ASSISTANT, "Bot", body, "now"), "run", createdAt = 2,
            ),
        )
        val source = ThreadFeedSource(
            listOf(prompt, reply("first", "a".repeat(400)), reply("second", "b".repeat(400))),
            ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, completedAt = 4),
        )
        val terminal = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
            .filterIsInstance<ThreadFeedRow.Message>().last()
        assertTrue(terminal.canRead)
        assertEquals(802, terminal.responseText.length)
    }

    @Test fun presenting200ItemsIsBounded() {
        val entries = listOf(prompt) + (0 until 200).map { activity("item-$it", ThreadFeedLifecycle.COMPLETED) }
        val source = ThreadFeedSource(entries, ThreadFeedRun("run", ThreadFeedRunStatus.COMPLETED, completedAt = 4))
        val start = System.nanoTime()
        val disclosure = ThreadFeedDisclosure(folds = setOf("run"), groups = setOf("work-group:item-0"))
        val result = ThreadFeedPresenter.rows(source, disclosure)
        val elapsed = (System.nanoTime() - start) / 1_000_000.0
        println("THREAD_FEED_PRESENT_200_MS=$elapsed")
        assertEquals(200, result.filterIsInstance<ThreadFeedRow.WorkRow>().size)
        assertTrue("Presenting 200 items took $elapsed ms", elapsed < 1000)
    }
}
