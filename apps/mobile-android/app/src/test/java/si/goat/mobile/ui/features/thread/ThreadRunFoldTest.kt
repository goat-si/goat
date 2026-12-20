package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedActivityGroup
import si.goat.mobile.features.threads.detail.ThreadFeedGroupedEntry
import si.goat.mobile.features.threads.detail.deriveRunFolds

class ThreadRunFoldTest {
    private fun work(kind: ThreadFeedItemKind = ThreadFeedItemKind.COMMAND_EXECUTION) = ThreadFeedGroupedEntry.Group(
        ThreadFeedActivityGroup("work", 1000, "r", listOf(ThreadFeedActivity("work", 1000, "r", kind = kind, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "work"))))
    private fun reply(streaming: Boolean = false) = ThreadFeedGroupedEntry.Message(ThreadFeedMessage(
        ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now", isStreaming = streaming), "r", createdAt = 5000))

    @Test fun settledRunFoldsWorkAndKeepsLastReply() {
        val run = ThreadFeedRun("r", ThreadFeedRunStatus.COMPLETED, startedAt = 0, completedAt = 5000)
        val folds = deriveRunFolds(listOf(work(), reply()), run, false)
        assertEquals("Worked for 5.0s", folds.getValue("work").label)
        assertEquals(setOf("work"), folds.getValue("work").hiddenEntryIds)
    }

    @Test fun activeFailedStreamingAndInterruptResultsNeverFold() {
        val entries = listOf(work(), reply())
        assertTrue(deriveRunFolds(entries, ThreadFeedRun("r", ThreadFeedRunStatus.RUNNING), false).isEmpty())
        assertTrue(deriveRunFolds(entries, ThreadFeedRun("r", ThreadFeedRunStatus.FAILED, completedAt = 1), false).isEmpty())
        assertTrue(deriveRunFolds(listOf(work(), reply(true)), null, false).isEmpty())
        assertTrue(deriveRunFolds(listOf(work(ThreadFeedItemKind.RUN_INTERRUPT_RESULT), reply()), null, false).isEmpty())
    }

    @Test fun stoppedStatusFoldsAndNothingHiddenDoesNot() {
        val run = ThreadFeedRun("r", ThreadFeedRunStatus.INTERRUPTED, startedAt = 0, completedAt = 5000)
        assertEquals("You stopped after 5.0s", deriveRunFolds(listOf(work(), reply()), run, false).getValue("work").label)
        assertFalse(deriveRunFolds(listOf(reply()), run, false).containsKey("reply"))
    }

    @Test fun finalAndCompletedSubstantiveRepliesRemainVisible() {
        fun early(id: String, phase: ThreadFeedAnswerPhase?, lifecycle: ThreadFeedLifecycle) = ThreadFeedGroupedEntry.Message(ThreadFeedMessage(
            ThreadFeedItem(id, ThreadMessageKind.ASSISTANT, "Bot", "# Substantive", "now"), "r", phase = phase, createdAt = 100, lifecycle = lifecycle))
        val entries = listOf(early("final", ThreadFeedAnswerPhase.FINAL_ANSWER, ThreadFeedLifecycle.COMPLETED), early("long", null, ThreadFeedLifecycle.COMPLETED), early("unfinished", null, ThreadFeedLifecycle.IN_PROGRESS), work(), reply())
        val hidden = deriveRunFolds(entries, null, false).values.single().hiddenEntryIds
        assertFalse("final" in hidden)
        assertFalse("long" in hidden)
        assertTrue("unfinished" in hidden)
    }

    @Test fun deferredWorkGetsEarlierWorkWhenItIsOutsideAFold() {
        val activity = ThreadFeedActivity("deferred", 0, null, kind = ThreadFeedItemKind.COMMAND_EXECUTION, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "deferred", deferredWork = true)
        val entry = ThreadFeedGroupedEntry.Group(ThreadFeedActivityGroup("deferred", 0, null, listOf(activity)))
        assertEquals("Earlier work", deriveRunFolds(listOf(entry), null, false).getValue("deferred").label)
    }

    @Test fun workAfterSteerUsesSeparateContinuedFold() {
        val steer = ThreadFeedGroupedEntry.Message(ThreadFeedMessage(ThreadFeedItem("steer", ThreadMessageKind.USER, "You", "Change", "now"), "r", intent = ThreadFeedInputIntent.STEER, createdAt = 2000))
        val laterActivity = ThreadFeedActivity("later", 3000, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "later")
        val later = ThreadFeedGroupedEntry.Group(ThreadFeedActivityGroup("later", 3000, "r", listOf(laterActivity)))
        val folds = deriveRunFolds(listOf(work(), steer, later, reply()), null, false)
        assertEquals("r:steer:steer", folds.getValue("later").runId)
        assertEquals("Continued for 3.0s", folds.getValue("later").label)
    }

    @Test fun assistantQuestionContextRemainsVisible() {
        val context = ThreadFeedGroupedEntry.Message(ThreadFeedMessage(
            ThreadFeedItem("context", ThreadMessageKind.ASSISTANT, "Bot", "Which option?", "now"),
            "r", createdAt = 2000,
        ))
        val question = ThreadFeedActivity(
            "question", 3000, "r", kind = ThreadFeedItemKind.USER_INPUT_REQUEST,
            lifecycle = ThreadFeedLifecycle.COMPLETED, label = "Question", questionAnswer = "yes",
        )
        val entry = ThreadFeedGroupedEntry.Group(ThreadFeedActivityGroup("question", 3000, "r", listOf(question)))
        val folds = deriveRunFolds(listOf(work(), context, entry, reply()), null, false)
        assertFalse(folds.values.any { "context" in it.hiddenEntryIds })
    }
}
