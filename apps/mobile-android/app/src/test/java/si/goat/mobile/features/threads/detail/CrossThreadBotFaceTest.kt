package si.goat.mobile.features.threads.detail

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.face.BotFaceArbiter
import si.goat.mobile.features.bots.face.BotFaceLibrary
import si.goat.mobile.features.bots.tab.BotRosterAvatar

/** The bot in a card about a message between bots. Skipped in a build without the shared library, where no face moves. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class CrossThreadBotFaceTest {
    private val entry = BotRosterEntry("docs", "Docs", avatar = "bean")

    /** Whether a face has the motion of the screen while [content] is shown. */
    private fun moves(content: @Composable () -> Unit): Boolean {
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get()).apply {
            setParentCompositionContext(recomposer)
            setContent { GoatNativeTheme { content() } }
        }
        controller.get().setContentView(view)
        repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idle()
            clock.sendFrame((it + 1) * 16_666_667L)
            view.draw(Canvas(Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)))
        }
        return (BotFaceArbiter.screen.owner != null).also {
            scope.cancel()
            controller.pause().stop().destroy()
        }
    }

    @Test fun itStaysStill() {
        assumeTrue(BotFaceLibrary.isLinked)
        assertFalse(moves { CrossThreadBotFace(CrossThreadBot("docs", "Docs", entry), 34.dp) })
        assertTrue("the same face in a list moves", moves { BotRosterAvatar(entry, 34.dp, false, false) })
    }
}
