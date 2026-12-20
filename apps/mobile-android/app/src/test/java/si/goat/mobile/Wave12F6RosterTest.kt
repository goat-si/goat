package si.goat.mobile

import org.junit.Test
import org.junit.Assert.*
import si.goat.mobile.preview.PreviewFixtures
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.bots.chat.*
import si.goat.mobile.navigation.GoatRoute

class Wave12F6RosterTest {
    @Test fun unboundChatUsesActualSessionOnRosterMachineOnly() {
        val bot = PreviewFixtures.initialBots.first().copy(sessionThreadId = "thr_7")
        assertEquals("host-mac-lan::thr_7", bot.scopedSessionId)
        assertFalse(bot.chatAvailable(UnboundGoatCoreClient()))
        assertTrue(bot.chatAvailable(PreviewGoatCoreClient()))
        assertNull(bot.copy(sessionThreadId = "other::thr_7").scopedSessionId)
        assertNull(bot.copy(rosterEnvironmentId = null).scopedSessionId)
    }
}
