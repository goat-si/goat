package si.goat.mobile

import android.content.res.Configuration
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.fittingLabelStyle

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = android.app.Application::class)
class LargestTextLabelsTest {
    private val style = TextStyle(fontSize = 11.sp, lineHeight = 14.sp)

    private fun measured(fontScale: Float): Pair<TextStyle, Float> {
        var fitted = style
        var share = 0f
        val screen = Beta25TestScreen {
            CompositionLocalProvider(LocalDensity provides Density(LocalContext.current.createConfigurationContext(Configuration().apply { this.fontScale = fontScale; densityDpi = 540 }))) {
                fitted = fittingLabelStyle(listOf("Bots", "Threads", "Notifications"), style, 66.dp)
                share = rememberTextMeasurer().measure("Notifications", fitted, maxLines = 1, softWrap = false).size.width / (66 * 3.375f)
                Box(Modifier.width(66.dp))
            }
        }
        screen.close()
        return fitted to share
    }

    @Test
    fun theLongestNameFitsAtTheLargestText() {
        val (fitted, share) = measured(2f)
        assertTrue("$share", share <= 1f)
        assertTrue(fitted.fontSize.value < style.fontSize.value)
    }

    @Test
    fun namesThatFitKeepTheirSize() {
        assertEquals(style, measured(.8f).first)
    }
}
