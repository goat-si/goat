package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.bots.BotAvatarChoice
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.botAvatarChoice
import si.goat.mobile.features.bots.botAvatarColor

class BotAvatarChoiceTest {
    @Test fun memberColorsRequireValidHexAndMainStaysNeutral() {
        assertEquals(0xff336699.toInt(), botAvatarColor(BotRosterEntry("a", "Helper", avatarColor = "#336699")))
        assertEquals(null, botAvatarColor(BotRosterEntry("a", "Helper", avatarColor = "red")))
        assertEquals(null, botAvatarColor(BotRosterEntry("main", "GOAT", isMain = true, avatarColor = "#336699")))
    }
    @Test fun legacyShapesAndPicturesMatchTheRnAvatarRules() {
        assertEquals(BotAvatarChoice.Shape("goat"), botAvatarChoice(BotRosterEntry("main", "GOAT", isMain = true, avatar = "circle")))
        assertEquals(BotAvatarChoice.Shape("bean"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "bean")))
        assertEquals(BotAvatarChoice.Picture("🐐"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "🐐")))
        assertEquals(BotAvatarChoice.Picture("H"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "")))
    }
}
