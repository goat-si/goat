package si.goat.mobile.ui.features.bots

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.bots.tab.RosterPathOp
import si.goat.mobile.features.bots.tab.RosterSvgPath
import si.goat.mobile.features.bots.tab.botFaceShapes

class BotFacePathsTest {
    @Test fun everyRnPresetHasACompleteDrawablePath() {
        assertEquals(16, botFaceShapes.size)
        botFaceShapes.forEach { (name, shape) ->
            val path = RosterSvgPath.parse(shape.path)
            assertNotNull(name, path)
            assertTrue(name, path!!.last() is RosterPathOp.Close)
        }
    }
}
