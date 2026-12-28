package ai.trygoat.bridge.control

import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.access.BoundedPass
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.HomeScreen
import ai.trygoat.bridge.access.PassDeadline
import ai.trygoat.bridge.access.ScreenRead
import ai.trygoat.bridge.access.UiWindow
import ai.trygoat.bridge.access.WindowKind
import ai.trygoat.bridge.code
import ai.trygoat.bridge.rpc.TextResult
import ai.trygoat.bridge.window
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

private const val IDLE = RemoteUse.IDLE_MS
private const val LAUNCHER = "com.example.launcher"

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class IdleHomeReturnTest {
    private fun TestScope.rig(): Rig {
        val clock = { testScheduler.currentTime }
        val passes = BoundedPass(UnconfinedTestDispatcher(testScheduler), clock)
        val rig = Rig(passes = passes, clock = clock)
        IdleHomeReturn(rig.control.use, { rig.device.takeIf { rig.hasDevice } }, { rig.presence }, backgroundScope, passes).start()
        runCurrent()
        return rig
    }

    private suspend fun Rig.touch() {
        assertTrue(call("tap", "x" to 5, "y" to 500).getBoolean("ok"))
        device.log.clear()
    }

    private fun TestScope.pass(ms: Long) {
        advanceTimeBy(ms)
        runCurrent()
    }

    @Test
    fun fiveIdleMinutesEndOnTheHomeScreenBehindTheCover() = runTest {
        val rig = rig()
        var home = false
        rig.device.homeInFront = { home }
        rig.touch()
        pass(IDLE - 1)
        assertTrue(rig.device.log.isEmpty())
        pass(1)
        assertEquals("the cover comes first", listOf("cover true", "press home"), rig.device.log)
        pass(3000)
        assertTrue("it stays until Home is seen", rig.presence.isHeld)
        home = true
        pass(IdleHomeReturn.LOOK_EVERY_MS)
        assertTrue("one look can fall into the animation", rig.presence.isHeld)
        pass(IdleHomeReturn.LOOK_EVERY_MS)
        assertFalse(rig.presence.isHeld)
        assertEquals("cover false", rig.device.log.last())
        pass(3 * IDLE)
        assertEquals("once", 1, rig.device.log.count { it == "press home" })
    }

    @Test
    fun theCoverStaysWhenHomeDoesNotComeOrComesTooLate() = runTest {
        val failures = mapOf<String, Rig.() -> Unit>(
            "obscured" to { device.homeInFront = { false } },
            "flickers" to {
                var look = 0
                device.homeInFront = { look++ % 2 == 0 }
            },
            "the key is refused" to { device.takesKeys = false },
            "the screen cannot be read" to { device.homeInFront = { throw PassDeadline.exceeded() } },
            "reading breaks" to { device.homeInFront = { error("gone") } },
            "locked meanwhile" to { device.homeInFront = { true.also { device.locked = true } } },
        )
        for ((name, fail) in failures) {
            val rig = rig()
            rig.fail()
            rig.touch()
            pass(IDLE + IdleHomeReturn.HOME_LIMIT_MS + 1)
            assertTrue(name, "cover true" in rig.device.log)
            rig.device.locked = false
            rig.device.homeInFront = { true }
            pass(60_000)
            assertTrue("$name: a late Home lifts nothing", rig.presence.isHeld)
            rig.control.use.forget()
        }
    }

    @Test
    fun aHostThatTouchedNothingNeverSendsThePhoneHome() = runTest {
        val rig = rig()
        rig.call("observe")
        rig.call("notifications_list")
        assertEquals("invalid_params", rig.call("tap", "x" to 5000, "y" to 5).code)
        pass(2 * IDLE)
        assertFalse("press home" in rig.device.log)
    }

    @Test
    fun everyOperationOfTheHostStartsTheTimeAgain() = runTest {
        val rig = rig()
        rig.touch()
        pass(IDLE - 1)
        rig.call("notifications_list")
        pass(IDLE - 1)
        assertTrue(rig.device.log.isEmpty())
        pass(1)
        assertTrue("press home" in rig.device.log)
    }

    @Test
    fun thePersonEndsTheCountdown() = runTest {
        val signs = mapOf<String, (Rig) -> Unit>(
            "a touch" to { it.control.use.personActs() },
            "a lost connection" to { it.control.use.forget() },
            "a pause" to { it.control.pause(Origin.PERSON) },
        )
        for ((name, sign) in signs) {
            val rig = rig()
            rig.touch()
            pass(IDLE - 1)
            sign(rig)
            pass(2 * IDLE)
            assertTrue(name, rig.device.log.isEmpty())
        }
        val rig = rig()
        rig.touch()
        val touched = testScheduler.currentTime
        pass(100)
        rig.control.use.personTouched(touched)
        pass(IDLE)
        assertTrue("a touch from the time of the operation is the one of the host", "press home" in rig.device.log)
    }

    @Test
    fun whileThePhoneGoesHomeTheHostWaitsAndThePersonCanEndIt() = runTest {
        val rig = rig()
        rig.device.homeInFront = { false }
        rig.touch()
        pass(IDLE)
        val busy = rig.call("tap", "x" to 5, "y" to 500)
        assertEquals("busy", busy.code)
        assertTrue(busy.getJSONObject("error").getBoolean("retryable"))
        assertTrue(rig.call("health").getBoolean("ok"))
        rig.control.pause(Origin.PERSON)
        pass(IdleHomeReturn.LOOK_EVERY_MS)
        assertFalse("the person decides", rig.presence.isHeld)
        rig.control.resume(Origin.PERSON)
        assertTrue(rig.call("tap", "x" to 5, "y" to 500).getBoolean("ok"))
    }

    @Test
    fun aLockedPhoneWaitsAndWorkThatRunsIsNotInterrupted() = runTest {
        val rig = rig()
        rig.touch()
        rig.device.locked = true
        pass(2 * IDLE)
        assertTrue("nothing to hide behind the lock", rig.device.log.isEmpty())
        rig.device.locked = false
        pass(IdleHomeReturn.LOCKED_RECHECK_MS)
        assertTrue("press home" in rig.device.log)

        val long = rig()
        long.touch()
        val running = async { long.control.use.work { kotlinx.coroutines.delay(2 * IDLE) } }
        pass(2 * IDLE - 1)
        assertTrue(long.device.log.isEmpty())
        running.await()
        pass(IDLE)
        assertTrue("press home" in long.device.log)
    }

    @Test
    fun aTouchBeforeTheHomeKeyLeavesThePersonWhereTheyAre() = runTest {
        val rig = rig()
        rig.touch()
        rig.presence.onHold = { rig.control.use.personTouched(testScheduler.currentTime) }
        pass(2 * IDLE)
        assertEquals(listOf("cover true", "cover false"), rig.device.log)
    }

    @Test
    fun nothingIsPressedWhenTheGroundsAreGoneAndTheCoverStays() = runTest {
        val changes = mapOf<String, Rig.() -> Unit>(
            "the display did not confirm the cover" to { presence.isDrawn = false },
            "the service left" to { presence.onHold = { hasDevice = false } },
            "the phone was locked" to { presence.onHold = { device.locked = true } },
        )
        for ((name, change) in changes) {
            val rig = rig()
            rig.change()
            rig.touch()
            pass(2 * IDLE)
            assertEquals(name, listOf("cover true"), rig.device.log)
            assertTrue(name, rig.presence.isHeld)
        }
    }

    @Test
    fun aDarkDisplayWaits() = runTest {
        val rig = rig()
        rig.touch()
        rig.device.displayOff = true
        pass(2 * IDLE)
        assertTrue(rig.device.log.isEmpty())
        rig.device.displayOff = false
        pass(IdleHomeReturn.LOCKED_RECHECK_MS)
        assertTrue("press home" in rig.device.log)
    }

    @Test
    fun aPersonWhoTakesThePhoneDuringASwipeIsNotSentHome() = runTest {
        val drag = arrayOf<Pair<String, Any>>("x1" to 5, "y1" to 900, "x2" to 5, "y2" to 500, "durationMs" to 300)
        fun Rig.finger(atMs: Long) = control.use.personTouched(atMs)
        val overlap = rig()
        overlap.device.onTouch = {
            overlap.finger(testScheduler.currentTime)
            overlap.finger(testScheduler.currentTime)
        }
        assertTrue(overlap.call("swipe", *drag).getBoolean("ok"))
        val ended = rig()
        ended.device.onSwipe = { _, _ ->
            ended.finger(testScheduler.currentTime)
            false
        }
        assertEquals("Android ends the gesture for a real finger", "gesture_failed", ended.call("swipe", *drag).code)
        val late = rig()
        late.device.onTouch = { late.finger(testScheduler.currentTime) }
        val at = testScheduler.currentTime
        late.call("swipe", *drag)
        pass(100)
        late.finger(at)
        val alone = rig()
        alone.device.onTouch = { alone.finger(testScheduler.currentTime) }
        alone.call("swipe", *drag)
        pass(2 * IDLE)
        for ((name, rig) in mapOf("overlap" to overlap, "ended" to ended, "told late" to late)) {
            assertFalse(name, "press home" in rig.device.log)
        }
        assertTrue("one finger is the one of the host", "press home" in alone.device.log)
    }

    @Test
    fun whoeverEndsTheCountdownDuringAGestureKeepsItEnded() = runTest {
        val signs = mapOf<String, (Rig) -> Unit>(
            "the person" to { it.control.use.personActs() },
            "a pause and a resume" to {
                it.control.pause(Origin.PERSON)
                it.control.resume(Origin.PERSON)
            },
            "a lost connection" to { it.control.use.forget() },
        )
        val sentHome = signs.filterValues { sign ->
            val rig = rig()
            rig.device.onTouch = { sign(rig) }
            rig.call("tap", "x" to 5, "y" to 500)
            pass(2 * IDLE)
            "press home" in rig.device.log || rig.presence.isHeld
        }
        assertEquals("sent home although it was ended by", emptySet<String>(), sentHome.keys)
    }

    @Test
    fun aGestureThatAPauseStoppedBeforeItBeganStartsNoCountdown() = runTest {
        val rig = rig()
        val fence = rig.control.touchFence(0)
        rig.control.use.work {
            rig.control.pause(Origin.PERSON)
            rig.control.use.gesture(fence) { false }
        }
        assertNull(rig.control.use.msUntilIdle())
    }

    @Test
    fun aPersonWhoActsWhileTheHostTypesKeepsTheScreen() = runTest {
        val rig = rig()
        rig.device.focused = FakeNode(isEditable = true, isFocused = true)
        rig.device.onEnterText = { _, _, beforeCommit ->
            beforeCommit()
            rig.control.use.personActs()
            beforeCommit()
            TextResult("ime_commit", true)
        }
        assertTrue(rig.call("type", "text" to "hi", "submit" to true).getBoolean("ok"))
        pass(2 * IDLE)
        assertFalse("press home" in rig.device.log)
    }

    @Test
    fun aTouchDuringAnOperationThatTouchesNothingIsOneOfThePerson() = runTest {
        val rig = rig()
        rig.touch()
        pass(1000)
        rig.device.onRead = { rig.control.use.personTouched(testScheduler.currentTime) }
        rig.call("observe")
        rig.device.onRead = {}
        pass(2 * IDLE)
        assertFalse("press home" in rig.device.log)
        rig.device.onTouch = { rig.control.use.personTouched(testScheduler.currentTime) }
        rig.touch()
        pass(IDLE)
        assertTrue("the gesture itself is one of the host", "press home" in rig.device.log)
    }

    private fun shows(vararg windows: UiWindow, home: String? = LAUNCHER) =
        HomeScreen.isInFront(ScreenRead(SCREEN, windows.toList(), null), home, "ai.trygoat.bridge")

    @Test
    fun homeCountsOnlyWhenNothingLiesAboveIt() {
        val home = window(LAUNCHER)
        fun above(name: String?, kind: WindowKind, bounds: Bounds) = window(name, FakeNode(), kind, bounds, active = false, id = 9)
        val top = Bounds(0, 0, 1080, 90)
        val card = Bounds(100, 900, 700, 1400)
        assertTrue(shows(home))
        assertTrue("status bar", shows(above("com.android.systemui", WindowKind.SYSTEM, top), home))
        assertTrue("the bar of this app", shows(above("ai.trygoat.bridge", WindowKind.OTHER, card), home))
        assertTrue("a window with no area", shows(above("com.example.app", WindowKind.APPLICATION, Bounds(0, 0, 0, 0)), home))
        assertFalse("another app", shows(window("com.example.notes"), home))
        assertFalse("picture in picture", shows(above("com.example.video", WindowKind.APPLICATION, card), home))
        assertFalse("a bubble", shows(above("com.example.chat", WindowKind.SYSTEM, top), home))
        assertFalse("the shade", shows(above("com.android.systemui", WindowKind.SYSTEM, SCREEN.bounds), home))
        assertFalse("an overlay of another service", shows(above("com.example.reader", WindowKind.OTHER, card), home))
        assertFalse("a window nobody owns", shows(above(null, WindowKind.OTHER, card), home))
        assertFalse("a keyboard", shows(above("com.example.keyboard", WindowKind.INPUT_METHOD, card), home))
        assertFalse("split screen", shows(window(LAUNCHER, bounds = Bounds(0, 0, 1080, 1200))))
        assertFalse("not in front yet", shows(window(LAUNCHER, active = false)))
        assertFalse("no single launcher", shows(home, home = null))
        assertFalse(shows())
    }
}
