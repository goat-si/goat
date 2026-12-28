package ai.trygoat.bridge.notify

import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.code
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.preferences
import ai.trygoat.bridge.result
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class NotificationActionsTest {
    private val rig = Rig().apply { notifications.offer() }

    private suspend fun offered(session: String = "s1"): JSONObject? = rig.call("notifications_list", session = session).result
        .getJSONArray("notifications").getJSONObject(0).optJSONArray("actions")?.getJSONObject(0)

    private suspend fun key(session: String = "s1") = offered(session)!!.getString("actionKey")
    private suspend fun press(key: String, session: String = "s1") = rig.call("notification_action", "actionKey" to key, session = session)

    @Test
    fun aKeyWorksOnce() = runTest {
        val offer = offered()!!
        assertEquals("Mark as read", offer.getString("title"))
        assertEquals(1, offer.getInt("index"))
        val key = offer.getString("actionKey")
        assertTrue("32 random bytes", key.matches(Regex("[A-Za-z0-9_-]{43}")))
        val answer = press(key).result
        assertEquals("sent", answer.getString("status"))
        assertEquals("updated", answer.getString("ack"))
        val again = press(key)
        assertEquals("stale_snapshot", again.code)
        assertFalse(again.getJSONObject("error").getBoolean("retryable"))
        assertEquals(listOf(1), rig.notifications.pressed)
    }

    @Test
    fun aKeyOfAnotherSessionIsRefusedAndGone() = runTest {
        val key = key("s1")
        assertEquals("stale_snapshot", press(key, "s2").code)
        assertEquals("stale_snapshot", press(key, "s1").code)
        val next = key("s1")
        rig.dispatcher.endSession("s1")
        assertEquals("the connection ended", "stale_snapshot", press(next, "s1").code)
        assertTrue(rig.notifications.pressed.isEmpty())
    }

    @Test
    fun anAppProtectedAfterTheListTakesNoAction() = runTest {
        val key = key()
        rig.protected = setOf("com.example.chat")
        assertEquals("sensitive_app_blocked", press(key).code)
        rig.protected = emptySet()
        assertEquals("the key is used up", "stale_snapshot", press(key).code)
        assertTrue(rig.notifications.pressed.isEmpty())
    }

    @Test
    fun aPressedActionIsNotOfferedAgainForTheSameContent() = runTest {
        for (result in listOf(ActionResult.Sent(ReplyAck.NONE), ActionResult.Unknown)) {
            rig.notifications.offer("content of $result")
            rig.notifications.actionResult = result
            val lost = press(key()).result
            assertEquals("nobody knows whether the app got it", "ambiguous", lost.getString("status"))
            assertNull("also not after the connection came back", offered("s2"))
        }
        rig.notifications.offer("new content")
        assertNotNull(offered("s2"))
    }

    @Test
    fun twoKeysOfOneActionSendItOnce() = runTest {
        val first = key("s1")
        val second = key("s2")
        assertNotEquals(first, second)
        assertTrue(press(first, "s1").getBoolean("ok"))
        assertEquals("stale_snapshot", press(second, "s2").code)
        assertEquals(1, rig.notifications.pressed.size)
        rig.notifications.offer("next")
        val older = key("s1")
        key("s1")
        assertEquals("a new list replaces the key", "stale_snapshot", press(older).code)
    }

    @Test
    fun anActionThatDidNotGoOutIsOfferedAgainWithAnotherKey() = runTest {
        rig.notifications.actionResult = ActionResult.Changed
        val key = key()
        assertEquals("conversation_changed", press(key).code)
        assertEquals("stale_snapshot", press(key).code)
        assertNotEquals(key, key())
    }

    @Test
    fun aPauseEndsAllKeysAlsoInTheLastMoment() = runTest {
        val key = key()
        rig.control.pause(Origin.PERSON)
        assertEquals("paused", press(key).code)
        rig.control.resume(Origin.PERSON)
        assertEquals("stale_snapshot", press(key).code)
        rig.notifications.onReserved = { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", press(key()).code)
        assertTrue(rig.notifications.pressed.isEmpty())
    }

    private val hashes = KeyedHash(ByteArray(32) { 1 })
    private fun target(key: String, content: String = "c") = ActionTarget("s", key, "com.example.chat", 0, content)

    @Test
    fun theMarkOutlivesTheProcessAndHoldsNoPlainKey() {
        val store = preferences("spent")
        val live = setOf("a")
        assertEquals(SpentActions.Reserved.YES, SpentActions(store, hashes).reserve(target("a"), live))
        val restarted = SpentActions(store, hashes)
        assertTrue(restarted.isSpent(target("a")))
        assertEquals(SpentActions.Reserved.SPENT, restarted.reserve(target("a"), live))
        assertFalse(store.all.values.joinToString().contains("com.example"))
        restarted.release(target("a"))
        assertFalse(restarted.isSpent(target("a")))
    }

    @Test
    fun aFullStoreForgetsOnlyNotificationsThatAreGone() {
        val spent = SpentActions(preferences("full"), hashes, limit = 3)
        val live = setOf("a", "b", "c", "d")
        for (key in listOf("a", "b", "c")) assertEquals(SpentActions.Reserved.YES, spent.reserve(target(key), live))
        assertEquals("nothing may be forgotten", SpentActions.Reserved.NOT_SAVED, spent.reserve(target("d"), live))
        assertEquals("Android does not say what is there", SpentActions.Reserved.NOT_SAVED, spent.reserve(target("d"), emptySet()))
        assertEquals(SpentActions.Reserved.YES, spent.reserve(target("d"), live - "b"))
        assertTrue(spent.isSpent(target("a")) && spent.isSpent(target("c")))
        assertFalse(spent.isSpent(target("b")))
    }
}
