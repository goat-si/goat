package ai.trygoat.bridge.access

import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.code
import ai.trygoat.bridge.result
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Uses real threads: a call into another app that does not come back blocks its thread and ignores cancellation. */
@RunWith(RobolectricTestRunner::class)
class BoundedPassTest {
    private val stuck = CountDownLatch(1)
    private val started = CountDownLatch(1)

    @After
    fun letGo() = stuck.countDown()

    private fun hang() {
        started.countDown()
        stuck.await(PATIENCE_MS, TimeUnit.MILLISECONDS)
    }

    @Test
    fun aBlockedCallEndsWithATypedErrorAndDoesNotRunOn() = runBlocking {
        val after = CountDownLatch(1)
        val ended = CountDownLatch(1)
        val error = withTimeout(PATIENCE_MS) {
            runCatching {
                BoundedPass(nowMs = { System.nanoTime() / 1_000_000 }).run(200) { deadline ->
                    hang()
                    try {
                        deadline.check()
                        after.countDown()
                    } finally {
                        ended.countDown()
                    }
                }
            }.exceptionOrNull()
        }
        assertEquals(ErrorCode.DEADLINE_EXCEEDED, (error as BridgeException).code)
        assertTrue(error.retryable)
        assertEquals("the pass really started", 0, started.count)
        letGo()
        assertTrue(ended.await(PATIENCE_MS, TimeUnit.MILLISECONDS))
        assertEquals("a pass that was left behind stops at its next check", 1, after.count)
    }

    @Test
    fun aPassKeepsItsResultAlsoWhenThatIsNull() = runBlocking {
        assertNull(BoundedPass().run(PATIENCE_MS) { null })
        val refused = runCatching {
            BoundedPass().run(PATIENCE_MS) { throw BridgeException(ErrorCode.STALE_SNAPSHOT, "gone") }
        }.exceptionOrNull()
        assertEquals(ErrorCode.STALE_SNAPSHOT, (refused as BridgeException).code)
    }

    @Test
    fun everyOperationThatReadsTheScreenAnswersWhenAnAppHangs() = runBlocking {
        for ((op, params) in OPERATIONS) {
            val rig = Rig(passes = BoundedPass())
            rig.device.onRead = { hang() }
            val answer = withTimeout(PATIENCE_MS) { rig.call(op, *params) }
            assertEquals(op, "deadline_exceeded", answer.code)
            assertTrue(op, answer.getJSONObject("error").getBoolean("retryable"))
            assertTrue("$op: nothing was touched", rig.touches.isEmpty())
        }
    }

    @Test
    fun aFieldThatHangsWhileItIsPreparedTakesNoText() = runBlocking {
        val rig = Rig(passes = BoundedPass())
        val typed = CountDownLatch(1)
        rig.device.focused = FakeNode(isEditable = true, isFocused = true)
        rig.device.onBeforeCommit = { hang() }
        rig.device.onTyped = { typed.countDown() }
        val answer = withTimeout(PATIENCE_MS / 2) { rig.call("type", "text" to "hello") }
        assertEquals("deadline_exceeded", answer.code)
        letGo()
        assertFalse("the field that came back takes nothing", typed.await(500, TimeUnit.MILLISECONDS))
    }

    @Test
    fun aFieldThatComesBackAfterTheConnectionEndedTakesNoText() = runBlocking {
        // The clock of this pass stands still, so only the end of the connection can stop it.
        val rig = Rig(passes = BoundedPass())
        val typed = CountDownLatch(1)
        rig.device.focused = FakeNode(isEditable = true, isFocused = true)
        rig.device.onBeforeCommit = { hang() }
        rig.device.onTyped = { typed.countDown() }
        val call = launch(Dispatchers.IO) { rig.call("type", "text" to "hello") }
        assertTrue(withContext(Dispatchers.IO) { started.await(PATIENCE_MS, TimeUnit.MILLISECONDS) })
        call.cancelAndJoin()
        letGo()
        assertFalse(typed.await(500, TimeUnit.MILLISECONDS))
        assertNull(rig.control.use.msUntilIdle())
    }

    @Test
    fun healthStillAnswersAndNamesNoApp() = runBlocking {
        val rig = Rig(passes = BoundedPass())
        rig.device.onRead = { hang() }
        val health = withTimeout(PATIENCE_MS) { rig.call("health") }
        assertTrue(health.getBoolean("ok"))
        assertFalse(health.result.has("activePackage"))
        assertEquals("deadline_exceeded", health.result.getString("screenError"))
        assertFalse(Rig().call("health").result.has("screenError"))
    }

    @Test
    fun anAppThatWasOpenedIsNotReportedAsNotOpened() = runBlocking {
        val rig = Rig(passes = BoundedPass())
        rig.device.onRead = { hang() }
        val answer = withTimeout(PATIENCE_MS) { rig.call("open_app", "packageName" to "com.example.notes") }
        assertTrue(answer.toString(), answer.getBoolean("ok"))
        assertFalse(answer.result.has("activePackage"))
        assertTrue("open com.example.notes" in rig.device.log)
    }

    private companion object {
        const val PATIENCE_MS = 30_000L
        val OPERATIONS = listOf<Pair<String, Array<Pair<String, Any>>>>(
            "observe" to emptyArray(),
            "screenshot" to emptyArray(),
            "tap" to arrayOf("x" to 5, "y" to 900),
            "swipe" to arrayOf("x1" to 5, "y1" to 900, "x2" to 5, "y2" to 500, "durationMs" to 200),
            "type" to arrayOf("text" to "hello"),
            "press" to arrayOf("key" to "back"),
        )
    }
}
