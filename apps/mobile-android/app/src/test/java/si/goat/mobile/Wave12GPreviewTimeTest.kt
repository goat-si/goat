package si.goat.mobile

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.PreviewWave12GAgent
import si.goat.mobile.features.agentawareness.SubagentStatus
import si.goat.mobile.features.agentawareness.ThreadAgentsPresentation

class Wave12GPreviewTimeTest {

    @Test
    fun previewRunningSubagentElapsedLabelIsShorterThanOneHourAndNearExpectedOffset() = runTest {
        val client = PreviewGoatCoreClient()
        val result = client.loadThreadAgentAwareness("thread-m3b")
        val snapshot = (result as CoreValueResult.Success).value

        val runningSubagent = snapshot.subagents.firstOrNull { it.status == SubagentStatus.RUNNING }
        assertNotNull("Expected a running subagent in preview snapshot", runningSubagent)
        runningSubagent!!

        val nowMs = System.currentTimeMillis()
        val elapsedLabel = ThreadAgentsPresentation.elapsedLabel(runningSubagent, nowMs)
        assertNotNull("Expected non-null elapsed label for running subagent", elapsedLabel)
        assertFalse(
            "Expected elapsed label shorter than one hour, got '$elapsedLabel'",
            elapsedLabel!!.contains("h"),
        )

        val startedAtMs = checkNotNull(runningSubagent.startedAtMs)
        val elapsedMs = nowMs - startedAtMs
        assertTrue(
            "Expected running subagent elapsed offset around 20s, got ${elapsedMs}ms ('$elapsedLabel')",
            elapsedMs in 15_000L..60_000L,
        )
    }

    @Test
    fun previewCompletedSubagentPreservesDurationAndRunStartIsRecent() = runTest {
        val client = PreviewGoatCoreClient()
        val result = client.loadThreadAgentAwareness("thread-m3b")
        val snapshot = (result as CoreValueResult.Success).value
        val nowMs = System.currentTimeMillis()

        val completedSubagent = snapshot.subagents.firstOrNull { it.status == SubagentStatus.COMPLETED }
        assertNotNull("Expected a completed subagent in preview snapshot", completedSubagent)
        completedSubagent!!
        assertEquals("7.5s", ThreadAgentsPresentation.elapsedLabel(completedSubagent, nowMs))

        val activeRun = snapshot.runs.firstOrNull { it.active }
        assertNotNull("Expected an active run in preview snapshot", activeRun)
        val runStartedAtMs = checkNotNull(activeRun!!.startedAtMs)
        val runAgeMs = nowMs - runStartedAtMs
        assertTrue(
            "Expected active run to have started around 42s ago, got ${runAgeMs}ms",
            runAgeMs in 35_000L..90_000L,
        )

        val runningSubagent = snapshot.subagents.first { it.status == SubagentStatus.RUNNING }
        assertTrue(
            "Expected Test runner to start before Code reviewer",
            checkNotNull(completedSubagent.startedAtMs) < checkNotNull(runningSubagent.startedAtMs),
        )
        assertTrue(
            "Expected active run to start before Test runner",
            runStartedAtMs <= checkNotNull(completedSubagent.startedAtMs),
        )
    }

    @Test
    fun previewWave12GAgentReadsClockPerSnapshotAndPreservesRelativeOffsets() = runTest {
        var fakeClock = 1_800_000_000_000L
        val agent = PreviewWave12GAgent(nowMs = { fakeClock })

        val first = (agent.loadThreadAgentAwareness("thread-m3b") as CoreValueResult.Success).value
        val firstReview = first.subagents.first { it.id == "subagent-review" }
        val firstTests = first.subagents.first { it.id == "subagent-tests" }

        assertEquals(fakeClock - 42_000L, first.runs.single().startedAtMs)
        assertEquals("20s", ThreadAgentsPresentation.elapsedLabel(firstReview, fakeClock))
        assertEquals("7.5s", ThreadAgentsPresentation.elapsedLabel(firstTests, fakeClock))

        fakeClock += 3_600_000L
        val second = (agent.loadThreadAgentAwareness("thread-m3b") as CoreValueResult.Success).value
        val secondReview = second.subagents.first { it.id == "subagent-review" }

        assertEquals(fakeClock - 42_000L, second.runs.single().startedAtMs)
        assertEquals("20s", ThreadAgentsPresentation.elapsedLabel(secondReview, fakeClock))
    }
}
