package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.bots.BotCreateBlock
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotTapAction
import si.goat.mobile.features.bots.NewBotAction
import si.goat.mobile.features.bots.botTapAction
import si.goat.mobile.features.bots.generatedBotName
import si.goat.mobile.features.bots.newBotAction
import si.goat.mobile.features.bots.newBotUnavailable

class BotRosterActionTest {
    @Test fun newBotTapChecksCatalogBeforePairingAndAvailability() {
        assertEquals(NewBotAction.NoOp, newBotAction(true, false, null))
        assertEquals(NewBotAction.Pair, newBotAction(false, false, "offline"))
        assertEquals(NewBotAction.Alert("offline"), newBotAction(false, true, "offline"))
        assertEquals(NewBotAction.OpenSheet, newBotAction(false, true, null))
    }

    @Test fun unavailableReasonUsesRnPrecedence() {
        val ready = BotRosterSnapshot(phase = BotRosterPhase.READY, environmentId = "m", computerLabel = "Mac", connected = true, canCreate = true, supportsMembers = true)
        assertEquals(null, newBotUnavailable(ready))
        assertEquals("Syncing your bots and recent activity.", newBotUnavailable(ready.copy(phase = BotRosterPhase.PENDING, connected = false)))
        assertEquals("Unavailable until a computer with GOAT Bot connects", newBotUnavailable(ready.copy(environmentId = null)))
        assertEquals("Unavailable while Mac is offline", newBotUnavailable(ready.copy(connected = false)))
        assertEquals("Update GOAT on Mac to add bots", newBotUnavailable(ready.copy(supportsMembers = false)))
        assertEquals(null, newBotUnavailable(ready.copy(supportsMembers = false, membersUnknown = true)))
        assertEquals("You don't have permission to add bots on Mac", newBotUnavailable(ready.copy(canCreate = false)))
    }

    @Test fun aComputerThatHasNotAnsweredYetIsNeitherAllowedNorForbidden() {
        val waiting = BotRosterSnapshot(
            phase = BotRosterPhase.READY, environmentId = "m", computerLabel = "Mac", connected = true, supportsMembers = true, createBlock = BotCreateBlock.NOT_KNOWN,
        )
        val syncing = "Syncing your bots and recent activity."
        assertEquals(syncing, newBotUnavailable(waiting))
        assertEquals("still connecting is not offline", syncing, newBotUnavailable(waiting.copy(connected = false, connecting = true)))
        assertEquals("Unavailable while Mac is offline", newBotUnavailable(waiting.copy(connected = false)))
        assertEquals("You don't have permission to add bots on Mac", newBotUnavailable(waiting.copy(createBlock = BotCreateBlock.NO_PERMISSION)))
        assertEquals("Mac has no model for a new bot", newBotUnavailable(waiting.copy(createBlock = BotCreateBlock.NO_MODEL)))
        assertEquals(null, newBotUnavailable(waiting.copy(canCreate = true, createBlock = null)))
    }

    @Test fun generatedNamesFillFirstAvailableGap() {
        assertEquals("New bot", generatedBotName(emptyList()))
        assertEquals("New bot 2", generatedBotName(listOf("New bot", "New bot 3")))
        assertEquals("New bot 3", generatedBotName(listOf("New bot", "New bot 2")))
    }

    @Test fun memberWithoutSessionReportsErrorButMainAndHealthyMembersOpen() {
        val member = BotRosterEntry("bot-1", "Helper")
        assertEquals(BotTapAction.Alert("Helper", "Disconnected"), botTapAction(member, "Disconnected", "machine-1"))
        assertEquals(BotTapAction.Open("bot-1", "machine-1"), botTapAction(member, null, "machine-1"))
        assertEquals(BotTapAction.Open("bot-1", "machine-1"), botTapAction(member.copy(isMain = true), "Disconnected", "machine-1"))
        assertEquals(BotTapAction.Open("bot-1", "machine-1"), botTapAction(member.copy(hasSession = true), "Disconnected", "machine-1"))
    }
}
