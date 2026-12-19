package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test

class BotAvatarChoiceTest {
    @Test fun legacyShapesAndPicturesMatchTheRnAvatarRules() {
        assertEquals(BotAvatarChoice.Shape("goat"), botAvatarChoice(BotRosterEntry("main", "GOAT", isMain = true, avatar = "circle")))
        assertEquals(BotAvatarChoice.Shape("bean"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "bean")))
        assertEquals(BotAvatarChoice.Picture("🐐"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "🐐")))
        assertEquals(BotAvatarChoice.Picture("H"), botAvatarChoice(BotRosterEntry("a", "Helper", avatar = "")))
    }
}
