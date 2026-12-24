package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE

/** What the phone asks a computer for when it connects, and what stays on screen afterwards. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CardsFirstRequestTest {
    private fun JSONObject.can(vararg names: String) = put("capabilities", JSONArray(names.toList()))
    private fun Beta26Computer.cardRequests() = bridge.sentSubscriptions.filter { it.environmentId == ENV && it.topic == "subscribe_cards" }
    private fun Beta26Computer.pages() = cardRequests().map { JSONObject(it.paramsJson ?: "{}").optJSONObject("projectPage") }
    private fun Beta26Computer.mainSubId() = client.runtime.rpcCoordinator.subscriptionIdForScope(ENV, "ws:cards:$ENV")
    private fun card(id: String, seq: Long = 1) = JSONObject().put("id", id).put("title", id).put("status", "idle").put("appliedSeq", seq)
    private fun Beta26Computer.shown() = client.workspace.value.threads.map { it.title }.toSet()
    private fun Beta26Computer.sendCards(subId: String?, vararg cards: JSONObject) =
        emit(JSONObject().put("type", "cards_changed").put("subId", subId).put("cards", JSONArray(cards.toList())))
    private fun Beta26Computer.caughtUp(subId: String?, vararg remotes: String) = emit(
        JSONObject().put("type", "cards_caught_up").put("subId", subId).put(
            "cursor",
            JSONObject().put("epoch", "e").put("cardSeq", 9)
                .put("remotes", JSONArray(remotes.map { JSONObject().put("nodeId", it).put("epoch", "r").put("cardSeq", 4) })),
        ),
    )

    @Test
    fun anOlderComputerIsNeverAskedForAFieldItDoesNotKnow() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        assertEquals(1, computer.cardRequests().size)
        assertEquals(setOf("kind", "sort"), computer.pages().single()!!.keys().asSequence().toSet())
    }

    @Test
    fun nothingOptionalIsAskedBeforeHelloAndTheListIsAskedAgainWhenHelloBringsMore() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this) { can("launch_pages/1", "launch_pages/2") }
        val pages = computer.pages()
        assertEquals(2, pages.size)
        assertFalse(pages.first()!!.has("launchChildren"))
        assertTrue(pages.last()!!.getBoolean("launchChildren") && pages.last()!!.getBoolean("crossMachineLaunchChildren"))
        computer.hello { can("launch_pages/1", "launch_pages/2") }
        assertEquals("the same hello changes nothing", 2, computer.pages().size)
    }

    @Test
    fun aComputerThatSendsOnlyActiveThreadsIsAskedForItsWholeListAfterEveryConnection() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this) { can("zero_idle_bootstrap/1", "launch_pages/1") }
        val page = computer.pages().last()!!
        assertEquals(mapOf("kind" to "initial", "zeroIdleChildren" to true, "initialBudget" to 35), page.keys().asSequence().associateWith(page::get))
        computer.caughtUp(computer.mainSubId())
        computer.client.runtime.refreshCardsAndBotsInPlace(ENV)
        assertNull(computer.cardRequests().last().cursor)
        assertTrue(computer.pages().last()!!.getBoolean("zeroIdleChildren"))
    }

    private fun TestScope.withFinishedThread(): Beta26Computer {
        val computer = Beta26Computer.start(this) { can("zero_idle_bootstrap/1") }
        val sub = computer.mainSubId()
        computer.sendCards(sub, card("finished"), card("open"), card("active"))
        computer.caughtUp(sub)
        assertEquals(setOf("finished", "open", "active"), computer.shown())
        return computer
    }

    @Test
    fun threadsTheNewListLeavesOutDisappearButTheOneOnScreenStays() = runTest(UnconfinedTestDispatcher()) {
        val computer = withFinishedThread()
        computer.client.runtime.setActiveThreadPresence(ENV, "open")
        computer.client.runtime.refreshCardsAndBotsInPlace(ENV)
        val sub = computer.mainSubId()
        computer.sendCards(sub, card("active"))
        assertTrue("nothing goes before the answer is complete", "finished" in computer.shown())
        computer.caughtUp(sub)
        assertEquals(setOf("open", "active"), computer.shown())
        computer.sendCards(sub, card("finished"))
        assertTrue("it comes back when the computer sends it again", "finished" in computer.shown())
    }

    @Test
    fun aLinkedMachineThatIsSlowKeepsItsThreadsUntilItsPartIsComplete() = runTest(UnconfinedTestDispatcher()) {
        fun linked(id: String) = card(id).put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini"))
        val computer = Beta26Computer.start(this) { can("zero_idle_bootstrap/1") }
        computer.sendCards(computer.mainSubId(), card("finished"), linked("linked-old"), linked("linked-active"))
        computer.caughtUp(computer.mainSubId(), REMOTE)
        computer.client.runtime.refreshCardsAndBotsInPlace(ENV)
        val sub = computer.mainSubId()
        computer.caughtUp(sub)
        assertEquals(setOf("linked-old", "linked-active"), computer.shown())
        computer.sendCards(sub, linked("linked-active"))
        computer.caughtUp(sub, REMOTE)
        assertEquals(setOf("linked-active"), computer.shown())
        val forgotten = computer.bridge.ingestedRawFrames.map(::JSONObject).filter { it.getString("type") == "card_removed" }
        assertEquals("They leave the saved list too", listOf("finished" to null, "linked-old" to REMOTE), forgotten.map { it.getString("threadId") to it.optJSONObject("machine")?.getString("nodeId") })
    }

    @Test
    fun theEndOfAnOlderRequestRemovesNothing() = runTest(UnconfinedTestDispatcher()) {
        val computer = withFinishedThread()
        computer.client.runtime.refreshCardsAndBotsInPlace(ENV)
        computer.caughtUp("the-request-before")
        assertEquals(setOf("finished", "open", "active"), computer.shown())
    }
}
