package ai.trygoat.bridge.access

import android.view.accessibility.AccessibilityNodeInfo
import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.code
import ai.trygoat.bridge.control.Origin
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

private const val FOCUS = AccessibilityNodeInfo.ACTION_FOCUS
private const val CLICK = AccessibilityNodeInfo.ACTION_CLICK

/** The real service on a field that does not take the focus, so that it is clicked instead. */
@RunWith(RobolectricTestRunner::class)
class TypingFocusTest {
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val asked = CopyOnWriteArrayList<Int>()
    private val clicked = CountDownLatch(1)
    private val focusing = CountDownLatch(1)
    private val stuck = CountDownLatch(1)

    @After
    fun letGo() = stuck.countDown()

    private fun Rig.typeInto(onFocus: () -> Unit) {
        val info = AccessibilityNodeInfo()
        shadowOf(info).setOnPerformActionListener { action, _ ->
            asked += action
            if (action == FOCUS) onFocus()
            if (action == CLICK) clicked.countDown()
            action != FOCUS
        }
        device.focused = FakeNode(isEditable = true)
        device.onEnterText = { text, deadline, beforeCommit ->
            service.enterText(AndroidUiNode(info), text, submit = false, allowPassword = false, deadline, beforeCommit)
        }
    }

    @Test
    fun aFieldThatRefusesTheFocusIsClicked() = runTest {
        val rig = Rig()
        rig.typeInto {}
        rig.call("type", "text" to "hello")
        assertEquals(listOf(FOCUS, CLICK), asked.take(2))
    }

    @Test
    fun aPauseWhileTheFieldIsAskedForTheFocusStopsTheClick() = runTest {
        val rig = Rig()
        rig.typeInto { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", rig.call("type", "text" to "hello").code)
        assertEquals(listOf(FOCUS), asked.toList())
    }

    @Test
    fun aConnectionThatEndsWhileTheFieldIsAskedForTheFocusStopsTheClick() = runBlocking {
        // The clock of this pass stands still, so only the end of the connection can stop it.
        val rig = Rig(passes = BoundedPass())
        rig.typeInto {
            focusing.countDown()
            stuck.await(PATIENCE_S, TimeUnit.SECONDS)
        }
        val call = launch(Dispatchers.IO) { rig.call("type", "text" to "hello") }
        assertTrue(withContext(Dispatchers.IO) { focusing.await(PATIENCE_S, TimeUnit.SECONDS) })
        call.cancelAndJoin()
        letGo()
        assertFalse(clicked.await(500, TimeUnit.MILLISECONDS))
        assertEquals(listOf(FOCUS), asked.toList())
    }

    private companion object {
        const val PATIENCE_S = 30L
    }
}
