package si.goat.mobile.features.bots.face

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsPolicy
import si.goat.mobile.features.threads.LiveThreadCardParser

/** From thread cards to what the shared state function is asked, and when it is asked again. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotFaceStatesTest {
    private val at = "2026-12-23T10:00:00.000Z"
    private val atMs = java.time.Instant.parse(at).toEpochMilli()

    private fun card(id: String, status: String, vararg fields: Pair<String, Any?>): ThreadSummary {
        val json = JSONObject().put("id", id).put("title", id).put("status", status).put("botId", "bot").put("updatedAt", at)
        fields.forEach { (key, value) -> json.put(key, value) }
        return checkNotNull(LiveThreadCardParser.parseThreadCard("env", "Mac", emptyMap(), json, atMs)).first
    }

    private fun shell(card: ThreadSummary) = checkNotNull(botFaceInput(card, emptyList(), 0).shell)

    @Test fun aCardGivesTheStatusWebShows() {
        assertEquals("idle", shell(card("a", "idle")).status)
        assertEquals("completed", shell(card("a", "idle", "latestAnswerExcerpt" to "Done")).status)
        assertEquals("failed", shell(card("a", "failed")).status)
        assertEquals("failed", shell(card("a", "running", "fenced" to JSONObject())).status)
        assertEquals("failed", shell(card("a", "queued", "workspace" to JSONObject().put("preparation", "failed"))).status)
        // The last run failed, but the thread answered since: web shows no failure for the outcome alone.
        assertEquals("completed", shell(card("a", "idle", "latestRunOutcome" to "failed", "latestAnswerExcerpt" to "Done")).status)
    }

    @Test fun aRunThatEndedHasItsTimeAndOneThatGoesOnHasNone() {
        val done = "2026-12-23T09:59:58.000Z"
        val ended = shell(card("a", "idle", "latestAnswerExcerpt" to "Done", "latestRunCompletedAt" to done))
        assertEquals(atMs - 2_000, ended.runCompletedAtMs)
        val running = shell(card("a", "running", "latestAnswerExcerpt" to "Before", "latestRunCompletedAt" to done))
        assertNull(running.runCompletedAtMs)
        assertEquals("running", running.runStatus)
    }

    @Test fun aQueuedMessageIsBeingReadAndARequestWaits() {
        val asked = "2026-12-23T09:59:30.000Z"
        assertEquals(atMs - 30_000, botFaceInput(card("a", "queued", "latestUserMessageAt" to asked), emptyList(), 0).unansweredSinceMs)
        val waiting = card("a", "needs_you", "needsYou" to JSONObject().put("kind", "question"))
        assertEquals(true, shell(waiting).asksPerson)
    }

    @Test fun aLiveEventThatStartsARunLeavesNoFailureBehind() {
        val failed = card("a", "failed")
        val started = LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(failed, true, null, atMs + 1_000, atMs + 1_000)
        assertEquals("running", shell(started).status)
        assertNull(shell(started).runCompletedAtMs)
    }

    @Test fun onlyThreadsTheChatStartedAreItsWorkers() {
        fun owned(id: String, status: String, key: String, owner: String, vararg more: Pair<String, Any?>) =
            card(id, status, key to JSONObject().put("threadId", owner).put("via", "delegate_task"), *more)
        val session = card("session", "idle")
        val threads = listOf(
            session,
            owned("child", "running", "parent", "session"),
            owned("delegate", "needs_you", "launchedBy", "session"),
            owned("other", "running", "parent", "another"),
            owned("archived", "failed", "parent", "session", "archivedAt" to at),
            card("tab", "failed"),
        )
        val workers = workersBySession(threads, setOf(session.id))[session.id].orEmpty()
        assertEquals(listOf("child", "delegate"), workers.map { it.title })
        assertEquals(BotFaceTasks(waiting = 1, active = 1), botFaceInput(session, workers, 0).tasks)
    }

    @Test fun aWorkerWhoseRunEndedIsNotActiveUntilTheNextCard() {
        val session = card("session", "idle")
        val running = card("child", "running", "parent" to JSONObject().put("threadId", "session").put("via", "delegate_task"))
        val ended = LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(running, false, null, atMs + 1_000, atMs + 1_000)
        fun tasks(worker: ThreadSummary) = botFaceInput(session, listOf(worker), 0).tasks
        assertEquals(BotFaceTasks(active = 1), tasks(running))
        assertEquals(BotFaceTasks(), tasks(ended))

        // An older failure does not show in between.
        val older = card("older", "failed", "parent" to JSONObject().put("threadId", "session").put("via", "delegate_task"))
        assertEquals(BotFaceTasks(), botFaceInput(session, listOf(older, ended), 0).tasks)
        assertEquals(BotFaceTaskOutcome.FAILED, botFaceInput(session, listOf(older), 0).tasks?.ended)
    }

    @Test fun anAnsweredRequestNoLongerWaitsBeforeTheNextCard() {
        val parent = "parent" to JSONObject().put("threadId", "session").put("via", "delegate_task")
        val asks = card("child", "needs_you", parent, "needsYou" to JSONObject().put("kind", "question"), "activeRunId" to "run")
        fun tasks(worker: ThreadSummary) = botFaceInput(card("session", "idle"), listOf(worker), 0).tasks
        assertEquals(BotFaceTasks(waiting = 1), tasks(asks))
        assertEquals(BotFaceTasks(active = 1), tasks(asks.copy(needsAttention = false)))
    }

    @Test fun aWorkerThatJustEndedKeepsItsBotAwake() {
        val old = card("session", "idle", "createdAt" to "2026-12-23T01:00:00.000Z")
        val running = card("child", "running", "parent" to JSONObject().put("threadId", "session").put("via", "delegate_task"))
        val ended = LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(running, false, null, atMs + 1_000, atMs + 1_000)
        assertEquals(atMs + 1_000, botFaceInput(old, listOf(ended), 0).shell?.createdAtMs)
    }

    @Test fun aFailureIsKnownByItsTime() {
        val shell = BotFaceShell("failed", runCompletedAtMs = 5)
        val tasks = BotFaceTasks(ended = BotFaceTaskOutcome.FAILED, endedAtMs = 9)
        assertEquals(5L, BotFaceInput(shell = shell).failedAtMs)
        assertEquals(9L, BotFaceInput(shell = shell, tasks = tasks).failedAtMs)
        assertNull(BotFaceInput(shell = shell.copy(status = "completed"), tasks = tasks.copy(ended = BotFaceTaskOutcome.COMPLETED)).failedAtMs)
    }

    @Test fun aWorkerOnAnotherComputerCounts() {
        val json = JSONObject().put("id", "remote").put("title", "remote").put("status", "failed").put("updatedAt", at)
            .put("launchedBy", JSONObject().put("threadId", "session").put("environmentId", "node-1").put("via", "delegate_task"))
        val remote = checkNotNull(
            LiveThreadCardParser.parseThreadCard("other", "Mini", emptyMap(), json, atMs, mapOf("node-1" to "env")),
        ).first
        val session = card("session", "idle")
        val workers = workersBySession(listOf(session, remote), setOf(session.id))[session.id].orEmpty()
        assertEquals(BotFaceTasks(ended = BotFaceTaskOutcome.FAILED, endedAtMs = atMs), botFaceInput(session, workers, 0).tasks)
    }

    private class Rules(val wakeAt: Long?) : BotFaceRules {
        val asked = ArrayList<Pair<Boolean, BotFaceTrack?>>()
        override fun advance(previous: BotFaceTrack?, input: BotFaceInput, isReading: Boolean, nowMs: Long): BotFaceTrack {
            asked += isReading to previous
            return BotFaceTrack(if (isReading) BotFaceState.READING else BotFaceState.WORKING, nowMs, wakeAt)
        }
        override fun readingUntil(messageAtMs: Long) = messageAtMs + 90_000
    }

    @Test fun theStateIsAskedAgainWhenReadingEndsOrAWindowDoes() {
        val rules = Rules(wakeAt = null)
        val states = BotFaceStates(rules)
        val input = BotFaceInput(unansweredSinceMs = 1_000)
        assertEquals(91_000L, states.read(input, 2_000))
        assertEquals(BotFaceState.READING, states.state)
        assertNull(states.read(input, 91_000))
        assertEquals(BotFaceState.WORKING, states.state)
        assertEquals("the last answer goes back in", BotFaceState.READING, rules.asked.last().second?.shown)
        assertEquals(5_000L, BotFaceStates(Rules(wakeAt = 5_000)).read(input, 2_000))
    }

    /** Runs where the shared library is there, which hosted unit tests are not. */
    @Test fun theSharedFunctionReachesAllEightStates() {
        assumeTrue(BotFaceLibrary.isLinked)
        val now = atMs
        fun shown(input: BotFaceInput, nowMs: Long = now) = BotFaceStates().also { it.read(input, nowMs) }.state
        val ended = BotFaceShell("completed", runCompletedAtMs = now - 1_000, createdAtMs = now - 60_000)
        val states = listOf(
            shown(BotFaceInput(shell = ended), now + 10_000),
            shown(BotFaceInput(unansweredSinceMs = now - 1_000)),
            shown(BotFaceInput(shell = BotFaceShell("running", runStatus = "running"))),
            shown(BotFaceInput(connecting = true)),
            shown(BotFaceInput(waitingCount = 1)),
            shown(BotFaceInput(shell = ended.copy(status = "failed"))),
            shown(BotFaceInput(shell = ended)),
            shown(BotFaceInput(shell = ended), now + 3 * 3_600_000),
        )
        assertEquals(BotFaceState.entries, states)
    }
}
