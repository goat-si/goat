package expo.modules.goatterminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalRenderSchedulerTest {
  private var requested = 0
  private var cancelled = 0
  private val scheduler = TerminalRenderScheduler({ requested += 1 }, { cancelled += 1 })

  @Test fun rendersManyOutputChunksOnceInTheNextFrame() {
    scheduler.setVisible(true)
    repeat(50) { scheduler.invalidate() }
    assertEquals(1, requested)
    assertTrue(scheduler.onFrame())
    assertFalse(scheduler.onFrame())
    scheduler.invalidate()
    assertEquals(2, requested)
  }

  @Test fun skipsRenderingWhileHiddenAndRendersOnceOnReturn() {
    scheduler.invalidate()
    assertEquals(0, requested)
    scheduler.setVisible(true)
    assertEquals(1, requested)
    scheduler.invalidate()
    scheduler.setVisible(false)
    assertEquals(1, cancelled)
    repeat(20) { scheduler.invalidate() }
    assertEquals(1, requested)
    // A frame that was already in flight when the view hid draws nothing.
    assertFalse(scheduler.onFrame())
    scheduler.setVisible(true)
    assertEquals(2, requested)
    assertTrue(scheduler.onFrame())
  }

  @Test fun aSynchronousRenderLeavesNothingForTheFrame() {
    scheduler.setVisible(true)
    scheduler.invalidate()
    scheduler.rendered()
    assertFalse(scheduler.onFrame())
  }

  @Test fun showingAgainWithNothingNewRequestsNoFrame() {
    scheduler.setVisible(true)
    scheduler.invalidate()
    assertTrue(scheduler.onFrame())
    scheduler.setVisible(false)
    scheduler.setVisible(true)
    assertEquals(1, requested)
    assertEquals(0, cancelled)
  }
}
