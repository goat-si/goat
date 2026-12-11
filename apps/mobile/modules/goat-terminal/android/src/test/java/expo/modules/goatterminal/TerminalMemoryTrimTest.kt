package expo.modules.goatterminal

import org.junit.Assert.assertEquals
import org.junit.Test

class TerminalMemoryTrimTest {
  @Test fun dropsCachesWhenHiddenAndRetainedOutputUnderPressure() {
    assertEquals(TerminalTrimAction.NONE, terminalTrimAction(TerminalTrimLevel.RUNNING_MODERATE))
    assertEquals(TerminalTrimAction.RETAINED_OUTPUT, terminalTrimAction(TerminalTrimLevel.RUNNING_LOW))
    assertEquals(TerminalTrimAction.RETAINED_OUTPUT, terminalTrimAction(TerminalTrimLevel.RUNNING_CRITICAL))
    assertEquals(TerminalTrimAction.CACHES, terminalTrimAction(TerminalTrimLevel.UI_HIDDEN))
    assertEquals(TerminalTrimAction.CACHES, terminalTrimAction(TerminalTrimLevel.BACKGROUND))
    assertEquals(TerminalTrimAction.RETAINED_OUTPUT, terminalTrimAction(TerminalTrimLevel.MODERATE))
    assertEquals(TerminalTrimAction.RETAINED_OUTPUT, terminalTrimAction(TerminalTrimLevel.COMPLETE))
    assertEquals(TerminalTrimAction.NONE, terminalTrimAction(0))
  }
}
