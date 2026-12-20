package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.rosterFailure
import si.goat.mobile.features.bots.rosterWaitExpired

class BotRosterDeadlineTest {
    @Test fun waitingTimesOutOnlyWhenNoReadIsInProgress() {
        assertFalse(rosterWaitExpired(elapsedMs = 2999, reading = false, connecting = false))
        assertTrue(rosterWaitExpired(elapsedMs = 3000, reading = false, connecting = false))
        assertFalse(rosterWaitExpired(elapsedMs = 90000, reading = true, connecting = false))
        assertFalse(rosterWaitExpired(elapsedMs = 44999, reading = false, connecting = true))
        assertTrue(rosterWaitExpired(elapsedMs = 45000, reading = false, connecting = true))
    }
    @Test fun refusalBeatsFailureAndTimeout() {
        val snapshot = BotRosterSnapshot(phase = BotRosterPhase.REFUSED, refusedBy = "Mac", error = "other")
        assertEquals("GOAT on Mac did not accept this device", rosterFailure(snapshot, true))
        assertEquals("Bots did not answer in time.", rosterFailure(BotRosterSnapshot(), true))
    }
}
