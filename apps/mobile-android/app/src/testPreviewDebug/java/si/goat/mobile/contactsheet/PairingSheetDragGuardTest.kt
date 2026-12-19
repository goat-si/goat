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
 * RN `beforeRemove` for a drag: dragging the pairing sheet down while a Pen pairing runs asks "Cancel pairing?"
 * and keeps the sheet; after "Keep waiting" the next drag asks again. The interrupted-animation cases are in
 * GoatSheetDismissalTest, where the cancellation can be timed.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PairingSheetDragGuardTest {
    @Test
    fun draggingThePairingSheetAwayDuringAPairingAsksEachTime() {
        val scene = PairingSheetScene()
        scene.navigator.navigate(GoatRoute.ConnectionsNew())
        scene.ui.settle()
        scene.startPairing()

        scene.dragDown(fromFraction = 0.55f)
        scene.ui.assertShows("Cancel pairing?")
        assertEquals(GoatRouteName.ConnectionsNew, scene.navigator.stack.lastOrNull()?.route?.name)

        scene.ui.click("Keep waiting")
        scene.ui.settle()
        scene.dragDown(fromFraction = 0.55f)
        scene.ui.assertShows("Cancel pairing?")
        assertEquals(GoatRouteName.ConnectionsNew, scene.navigator.stack.lastOrNull()?.route?.name)
        scene.close()
    }
}
