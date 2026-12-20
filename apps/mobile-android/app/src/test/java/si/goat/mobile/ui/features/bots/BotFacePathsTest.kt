package si.goat.mobile.ui.features.bots

import org.junit.Assert.*
import androidx.compose.ui.graphics.Color
import org.junit.Test
import si.goat.mobile.features.bots.tab.RosterPathOp
import si.goat.mobile.features.bots.tab.RosterSvgPath
import si.goat.mobile.features.bots.tab.botAvatarArt
import si.goat.mobile.features.bots.tab.botFaceShapes

class BotFacePathsTest {
    @Test fun workingAndNeedsYouUseTheirOwnEyeShapes() {
        val idle = botAvatarArt("bean", Color.Black, Color.White)
        val working = botAvatarArt("bean", Color.Black, Color.White, working = true)
        val waiting = botAvatarArt("bean", Color.Black, Color.White, needsYou = true)
        assertNotEquals(idle.paths, working.paths)
        assertNotEquals(idle.paths, waiting.paths)
    }
    @Test fun everyRnPresetHasACompleteDrawablePath() {
        assertEquals(16, botFaceShapes.size)
        botFaceShapes.forEach { (name, shape) ->
            val path = RosterSvgPath.parse(shape.path)
            assertNotNull(name, path)
            assertTrue(name, path!!.last() is RosterPathOp.Close)
        }
    }
}
