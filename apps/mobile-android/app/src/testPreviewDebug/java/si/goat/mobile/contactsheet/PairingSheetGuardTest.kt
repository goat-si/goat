package si.goat.mobile.contactsheet

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * RN `beforeRemove` (usePairingLifecycleGuards.ts:276-322): closing the pairing sheet by its scrim while a Pen
 * pairing runs asks "Cancel pairing?" and keeps the sheet, like Back does.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PairingSheetGuardTest {
    @Test
    fun closingThePairingSheetDuringAPairingAsksFirstAndKeepsTheSheet() {
        val scene = PairingSheetScene()
        scene.navigator.navigate(GoatRoute.ConnectionsNew())
        scene.ui.settle()
        // RN's settings AppBar labels Back "Navigate up" (AndroidScreenHeader.tsx:212).
        scene.ui.assertShows("Navigate up")
        scene.startPairing()

        scene.ui.click("Close sheet")
        scene.ui.assertShows("Cancel pairing?")
        assertEquals(GoatRouteName.ConnectionsNew, scene.navigator.stack.lastOrNull()?.route?.name)

        scene.ui.click("Cancel pairing")
        scene.ui.settle()
        assertEquals(null, scene.navigator.stack.lastOrNull())
        scene.close()
    }
}
