package si.goat.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.tab.BotPinMenu
import si.goat.mobile.features.bots.tab.BotPinOffer

/** A finger held on a bot of the Bots tab. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BotPinTouchTest {
    private val felt = mutableListOf<HapticFeedbackType>()
    private var opened = 0
    private var pinned = 0

    private fun screen(canOpen: Boolean) = Beta33TouchScreen {
        val recorder = object : HapticFeedback { override fun performHapticFeedback(hapticFeedbackType: HapticFeedbackType) { felt += hapticFeedbackType } }
        CompositionLocalProvider(LocalHapticFeedback provides recorder) {
            Column { BotPinMenu(BotPinOffer(pins = true), true, { opened++; Unit }.takeIf { canOpen }, { pinned++ }) { Text("Helper", it) } }
        }
    }

    @Test fun aHeldBotIsFeltOnceAndShowsItsMenu() {
        for (canOpen in listOf(true, false)) {
            felt.clear(); pinned = 0
            val screen = screen(canOpen)
            try {
                screen.longPress(screen.placeOf("Helper"))
                assertEquals("canOpen=$canOpen", listOf(HapticFeedbackType.LongPress), felt)
                assertTrue(screen.has("Pin"))
                assertEquals("A long press is not a tap", 0, opened)
                screen.click("Pin")
                assertEquals(1, pinned)
                assertFalse(screen.has("Pin"))
            } finally { screen.close() }
        }
    }

    @Test fun aTapOpensTheBot() {
        val screen = screen(canOpen = true)
        try {
            screen.tap(screen.placeOf("Helper"))
            assertEquals(1, opened)
            assertFalse(screen.has("Pin"))
            assertEquals(emptyList<HapticFeedbackType>(), felt)
        } finally { screen.close() }
    }
}
