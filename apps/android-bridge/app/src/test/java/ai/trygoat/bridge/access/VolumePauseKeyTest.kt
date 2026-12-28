package ai.trygoat.bridge.access

import android.view.KeyEvent
import ai.trygoat.bridge.MemoryControlStore
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VolumePauseKeyTest {
    private val control = BridgeControlState(MemoryControlStore()) { 0 }
    private var wanted = true
    private val key = VolumePauseKey(control) { wanted }
    private fun down(repeat: Int = 0) = key.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, down = true, repeat = repeat)
    private fun up() = key.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, down = false, repeat = 0)

    @Test
    fun onePressPausesAsThePersonAndIsUsedUpToItsEnd() {
        val before = control.snapshot().pauseEpoch
        assertTrue(down())
        assertEquals(PausedBy.PERSON, control.snapshot().pausedBy)
        assertEquals("a touch that is under way has to end", before + 1, control.snapshot().pauseEpoch)
        assertTrue(down(repeat = 1))
        assertTrue(up())
    }

    @Test
    fun afterThePauseTheKeyChangesTheVolumeAndNeverResumes() {
        down()
        up()
        assertFalse(down())
        assertFalse(down(repeat = 1))
        assertFalse(up())
        assertEquals(PausedBy.PERSON, control.snapshot().pausedBy)
    }

    @Test
    fun aPauseByTheHostBecomesOneTheHostCannotLift() {
        control.pause(Origin.HOST)
        assertTrue(down())
        assertFalse(control.resume(Origin.HOST))
    }

    @Test
    fun aLostReleaseDoesNotSwallowTheNextPress() {
        down()
        control.resume(Origin.PERSON)
        assertTrue(down())
        assertEquals(PausedBy.PERSON, control.snapshot().pausedBy)
    }

    @Test
    fun otherKeysAndAnUnwantedOrRevokedPausePass() {
        assertFalse(key.onKey(KeyEvent.KEYCODE_VOLUME_UP, down = true, repeat = 0))
        wanted = false
        assertFalse(down())
        assertFalse(up())
        wanted = true
        control.revoke(Origin.PERSON)
        assertFalse(down())
        assertEquals(PausedBy.NOBODY, control.snapshot().pausedBy)
    }
}
