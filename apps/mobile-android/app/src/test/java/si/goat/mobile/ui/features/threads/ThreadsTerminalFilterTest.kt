package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.list.TerminalRosterStatus
import si.goat.mobile.features.threads.list.classifyTerminal

class ThreadsTerminalFilterTest {
    @Test
    fun needsYouTakesPrecedenceOverExitedAndOtherStates() {
        assertEquals(TerminalRosterStatus.NEEDS_YOU, classifyTerminal(true, "error", "blocked"))
        assertEquals(TerminalRosterStatus.NEEDS_YOU, classifyTerminal(false, "running", "blocked"))
        assertEquals(TerminalRosterStatus.EXITED, classifyTerminal(false, "exited", null))
        assertEquals(TerminalRosterStatus.EXITED, classifyTerminal(false, "running", "error"))
        assertEquals(TerminalRosterStatus.RUNNING, classifyTerminal(false, "running", null))
    }
}
