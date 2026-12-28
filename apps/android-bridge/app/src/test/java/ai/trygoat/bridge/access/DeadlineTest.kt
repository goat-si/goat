package ai.trygoat.bridge.access

import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.code
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.result
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import ai.trygoat.bridge.window
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import java.time.Duration
import org.robolectric.shadows.ShadowSystemClock

/** A clock that only the slow app moves, so nothing here depends on the speed of the machine. */
@RunWith(RobolectricTestRunner::class)
class DeadlineTest {
    private var nowMs = 0L
    private val passes = BoundedPass(Dispatchers.Unconfined) { nowMs }
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val over = PassDeadline(0) { 0 }

    private suspend fun codeOf(work: suspend () -> Unit): ErrorCode? =
        (runCatching { work() }.exceptionOrNull() as? BridgeException)?.code

    /** Every node names itself as its own child, twice, and each question takes 10 ms. */
    private fun endless(): FakeNode {
        lateinit var node: FakeNode
        node = FakeNode(text = "private words", kidsOf = {
            nowMs += 10
            listOf(node, node)
        })
        return node
    }

    @Test
    fun aTreeWithoutAnEndStopsAtItsBudget() = runTest {
        val extractor = ScreenTreeExtractor(ScreenPolicy(SensitivePackageGuard("ai.trygoat.bridge") { emptySet() }), ProtectedTextMatcher(ByteArray(32)))
        val read = ScreenRead(SCREEN, listOf(window("com.example.notes", endless())), null)
        assertEquals(ErrorCode.DEADLINE_EXCEEDED, codeOf { passes.run(150) { extractor.extract(read, it) } })
        assertTrue("it stopped at once: $nowMs", nowMs in 150..160)
        val answer = Rig(listOf(window("com.example.notes", endless())), passes).call("observe")
        assertEquals("deadline_exceeded", answer.code)
        for (private in listOf("private words", "com.example.notes", "Main")) assertFalse(private, answer.toString().contains(private))
    }

    @Test
    fun aWindowWithoutAnOwnerShowsNoTitleAndNoText() = runTest {
        val title = FakeNode(text = "Transfer to Kim", packageName = null, bounds = Bounds(0, 0, 1080, 90))
        val thin = window(null, title, WindowKind.SYSTEM, Bounds(0, 0, 1080, 100), active = false, id = 7)
        val seen = Rig(listOf(thin, window("com.example.notes", FakeNode(text = "Notes")))).call("observe").result
        assertFalse(seen.toString().contains("Transfer to Kim"))
        assertEquals("Notes", seen.getJSONArray("nodes").getJSONObject(0).getString("text"))
    }

    @Test
    fun anAnswerThatComesAfterItsDeadlineIsNotUsed() = runTest {
        val node = FakeNode(text = "OK", isClickable = true)
        val rig = Rig(listOf(window("com.example.notes", FakeNode(className = "Frame", kids = listOf(node)))), passes)
        assertTrue(rig.call("observe").getBoolean("ok"))
        node.onRefresh = { nowMs += 1500 }
        assertEquals("deadline_exceeded", rig.call("tap", "ref" to "@e1").code)
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun allPassesOfOneOperationShareItsEnd() = runTest {
        val node = FakeNode(text = "OK", isClickable = true)
        val rig = Rig(listOf(window("com.example.notes", FakeNode(className = "Frame", kids = listOf(node)))), passes)
        rig.call("observe")
        // Each step is inside its own budget: 3900 + 1400 + 3900 + 1400.
        rig.device.onRead = { nowMs += 3900 }
        node.onRefresh = { nowMs += 1400 }
        assertEquals("deadline_exceeded", rig.call("tap", "ref" to "@e1").code)
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun textThatMayBeOutIsNeverReportedAsNotSent() = runTest {
        val field = FakeNode(isEditable = true, isFocused = true)
        val slowBefore = Rig(passes = passes)
        slowBefore.device.focused = field
        slowBefore.device.onBeforeCommit = { nowMs += 6000 }
        val refused = slowBefore.call("type", "text" to "hi")
        assertEquals("deadline_exceeded", refused.code)
        assertTrue(refused.getJSONObject("error").getBoolean("retryable"))
        assertNull(slowBefore.device.typed)
        val slowAfter = Rig(passes = passes)
        slowAfter.device.focused = field
        slowAfter.device.onTyped = { nowMs += 6000 }
        val unknown = slowAfter.call("type", "text" to "hi")
        assertEquals("input_failed", unknown.code)
        assertFalse("the host must look first", unknown.getJSONObject("error").getBoolean("retryable"))
    }

    @Test
    fun theServiceAsksNobodyAfterTheDeadline() = runTest {
        assertEquals("the windows", ErrorCode.DEADLINE_EXCEEDED, codeOf { service.readScreen(false, over) })
        assertEquals("the focus", ErrorCode.DEADLINE_EXCEEDED, codeOf { service.focusedInput(over) })
        assertEquals("the home screen", ErrorCode.DEADLINE_EXCEEDED, codeOf { service.isHomeInFront(over) })
        val info = AccessibilityNodeInfo()
        val node = AndroidUiNode(info)
        assertEquals("one element", ErrorCode.DEADLINE_EXCEEDED, codeOf { node.refreshed(over) })
        val done = ArrayList<Int>()
        shadowOf(info).setOnPerformActionListener { action, _ -> done.add(action) }
        assertEquals("text", ErrorCode.DEADLINE_EXCEEDED, codeOf { service.enterText(node, "late", false, false, over) {} })
        assertFalse("no text went out", AccessibilityNodeInfo.ACTION_SET_TEXT in done)
    }

    @Test
    fun theDeadlineRunsOnTheClockThatAlsoCountsSleep() {
        val deadline = BoundedPass().deadline(150)
        assertEquals(SystemClock.elapsedRealtime() + 150, deadline.deadlineElapsedMs)
        ShadowSystemClock.advanceBy(Duration.ofMillis(150))
        assertEquals(ErrorCode.DEADLINE_EXCEEDED, (runCatching { deadline.check() }.exceptionOrNull() as? BridgeException)?.code)
        assertNull(runCatching { BoundedPass().deadline(1).check() }.exceptionOrNull())
    }
}
