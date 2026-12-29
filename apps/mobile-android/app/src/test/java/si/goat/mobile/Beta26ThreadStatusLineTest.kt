package si.goat.mobile

import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.detail.ThreadBackgroundTask
import si.goat.mobile.features.threads.detail.ThreadCompletedGoals
import si.goat.mobile.features.threads.detail.ThreadGoal
import si.goat.mobile.features.threads.detail.ThreadLineStop
import si.goat.mobile.features.threads.detail.ThreadOperationsController
import si.goat.mobile.features.threads.detail.ThreadRunningWork
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .26, Part 4: one line for the goal and the running work. P4-1 to P4-7 are the names of the audit. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26line"])
class Beta26ThreadStatusLineTest : Beta23BranchingHarness() {
    private val goal = ThreadGoal("Ship the beta", "active", tokensUsed = 12_000, tokenBudget = 50_000, timeUsedSeconds = 3_900, checks = 2)

    private fun agent(id: String, status: SubagentStatus = SubagentStatus.RUNNING) =
        SubagentEntry(id = id, label = "Agent $id", runId = "r1", status = status, startedAtMs = 1, updatedAtMs = 1, childThreadId = "child-$id")
    private fun childKey(id: String) = HostScopedThreadId.format(env, "child-$id")
    private val command = ThreadBackgroundTask("p1", "npm run dev", isSubagent = false)

    @After
    fun forgetGoals() = ThreadCompletedGoals.clearForTests()

    @Test
    fun aFinishedGoalGoesWithTheNextMessage() {
        val done = goal.copy(status = "complete")
        assertTrue(ThreadCompletedGoals.stillShows("t", done, "m1"))
        assertTrue(ThreadCompletedGoals.stillShows("t", done, "m1"))
        assertFalse(ThreadCompletedGoals.stillShows("t", done, "m2"))
    }

    // ---- P4-1: Stop ends the work beside the turn, never the turn ----

    @Test
    fun p41_whatStopEnds() {
        fun stop(agents: List<SubagentEntry>, tasks: List<ThreadBackgroundTask>) = ThreadRunningWork.of(env, agents, tasks).stop
        assertEquals(ThreadLineStop.NONE, stop(emptyList(), emptyList()))
        assertEquals(ThreadLineStop.AGENTS, stop(listOf(agent("a")), emptyList()))
        assertEquals(ThreadLineStop.BACKGROUND, stop(emptyList(), listOf(command)))
        assertEquals(ThreadLineStop.CHOOSE, stop(listOf(agent("a")), listOf(command)))
    }

    private inner class StopClient(isStreaming: Boolean, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, LiveViewHostRpc {
        val stopped = CopyOnWriteArrayList<String>()
        val rpcs = CopyOnWriteArrayList<Pair<String, JSONObject>>()
        var refuse: String? = null
        var onStop: (String) -> Unit = {}
        val thread = MutableStateFlow(load(branchedLines(), streaming = isStreaming))
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = thread
        override suspend fun stopThreadRun(threadId: String): CoreActionResult {
            stopped += threadId
            onStop(threadId)
            return if (threadId == refuse) CoreActionResult.Rejected("Busy") else CoreActionResult.Accepted
        }
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            rpcs += method to params
            return CoreValueResult.Success("{}")
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun operations(isStreaming: Boolean, block: suspend kotlinx.coroutines.test.TestScope.(StopClient, ThreadOperationsController, List<String>) -> Unit) =
        runTest(UnconfinedTestDispatcher()) {
            val client = StopClient(isStreaming)
            val said = mutableListOf<String>()
            block(client, ThreadOperationsController(client, key, GoatThreadRef(env, rawThread), backgroundScope, said::add), said)
        }

    @Test
    fun p41_stoppingAgentsLeavesTheTurnAlone() = operations(isStreaming = true) { client, operations, _ ->
        operations.stopAgents(listOf(agent("a"), agent("b", SubagentStatus.COMPLETED)))
        runCurrent()
        assertEquals("Only the running agent, and not this thread", listOf(childKey("a")), client.stopped.toList())
        operations.stopAgents(listOf(agent("a")))
        runCurrent()
        assertEquals("A second tap sends nothing", 1, client.stopped.size)
    }

    @Test
    fun p41_stoppingBackgroundWorkLeavesTheTurnAlone() = operations(isStreaming = true) { client, operations, _ ->
        operations.stopBackgroundWork(listOf(ThreadBackgroundTask("t1", "Tests", isSubagent = true, childThreadKey = childKey("a")), command))
        runCurrent()
        assertEquals("A running turn would end with a stop of this thread", listOf(childKey("a")), client.stopped.toList())
    }

    @Test
    fun p41_anIdleThreadStopsItsCommandsToo() = operations(isStreaming = false) { client, operations, _ ->
        operations.stopBackgroundWork(listOf(command))
        runCurrent()
        assertEquals(listOf(key), client.stopped.toList())
    }

    @Test
    fun p41_aTurnThatAStoppedChildWakesGoesOn() = operations(isStreaming = false) { client, operations, _ ->
        val turnWhenStopped = mutableMapOf<String, Boolean>()
        client.onStop = { stopped ->
            turnWhenStopped[stopped] = client.thread.value.isStreaming
            if (stopped == childKey("a")) client.thread.value = client.thread.value.copy(isStreaming = true)
        }
        operations.stopBackgroundWork(listOf(ThreadBackgroundTask("t1", "Tests", isSubagent = true, childThreadKey = childKey("a")), command))
        runCurrent()
        assertEquals("The thread is asked while it is idle", mapOf(key to false, childKey("a") to false), turnWhenStopped)
    }

    @Test
    fun p41_oneChildCanStopWithoutTheCommands() = operations(isStreaming = false) { client, operations, _ ->
        operations.stopBackgroundWork(listOf(ThreadBackgroundTask("t1", "Tests", isSubagent = true, childThreadKey = childKey("a"))), endsCommands = false)
        runCurrent()
        assertEquals(listOf(childKey("a")), client.stopped.toList())
    }

    @Test
    fun p41_anAgentThatRefusesIsNamedAndCanBeStoppedAgain() = operations(isStreaming = true) { client, operations, said ->
        client.refuse = childKey("a")
        operations.stopAgents(listOf(agent("a")))
        runCurrent()
        assertTrue("$said", said.single().contains("Agent a"))
        assertTrue(operations.pending.value.stoppingAgentIds.isEmpty())
    }

    // ---- P4-2: Clear asks first ----

    @Test
    fun p42_clearWaitsForAnAnswer() = operations(isStreaming = false) { client, operations, _ ->
        operations.askToClearGoal()
        runCurrent()
        assertTrue(operations.asksToClearGoal.value)
        assertTrue("Nothing is cleared yet", client.rpcs.none { it.first == "goal_control" })
        operations.keepGoal()
        assertFalse(operations.asksToClearGoal.value)
        operations.controlGoal(GoalControlAction.CLEAR)
        runCurrent()
        assertEquals("clear", client.rpcs.single { it.first == "goal_control" }.second.getString("action"))
    }
}
