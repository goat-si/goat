package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test

class BotRosterActionTest {
    @Test fun newBotTapChecksCatalogBeforePairingAndAvailability() {
        assertEquals(NewBotAction.NoOp, newBotAction(true, false, null))
        assertEquals(NewBotAction.Pair, newBotAction(false, false, "offline"))
        assertEquals(NewBotAction.Alert("offline"), newBotAction(false, true, "offline"))
        assertEquals(NewBotAction.OpenSheet, newBotAction(false, true, null))
    }

    @Test fun memberWithoutSessionReportsErrorButMainAndHealthyMembersOpen() {
        val member = BotRosterEntry("bot-1", "Helper")
        assertEquals(BotTapAction.Alert("Helper", "Disconnected"), botTapAction(member, "Disconnected", "machine-1"))
        assertEquals(BotTapAction.Open("bot-1", "machine-1"), botTapAction(member, null, "machine-1"))
        assertEquals(BotTapAction.Open(null, null), botTapAction(member.copy(isMain = true), "Disconnected", "machine-1"))
        assertEquals(BotTapAction.Open("bot-1", null), botTapAction(member.copy(hasSession = true), "Disconnected", "machine-1"))
    }
}
