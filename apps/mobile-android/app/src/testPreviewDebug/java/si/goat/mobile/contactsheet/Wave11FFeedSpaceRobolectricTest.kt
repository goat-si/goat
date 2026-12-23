package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.liveview.overlay.Wave11FShowcase

/**
 * N5-201 / parity pass 12: the Wave 11F surfaces take no rows from the thread feed beyond RN's in-flow automation strip
 * (ThreadDetailScreen.tsx:1456-1467). The preview buttons float over the feed like RN's FloatingWorkingControl
 * (ThreadDetailScreen.tsx:1638-1647) and dictation sits in the composer's toolbar row (ThreadComposer.tsx:1150-1197),
 * so at 700 x 800 dp the demo thread's pending question keeps its Custom answer field on screen with every surface
 * shown, showcase dictation included.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave11FFeedSpaceRobolectricTest {
    private val support = AdaptiveTestSupport()

    @After
    fun closeWindows() {
        support.closeWindows()
        Wave11FShowcase.dictation = false
    }

    @Test
    fun everySurfaceLeavesTheQuestionOnScreenAt700x800() {
        Wave11FShowcase.dictation = true
        RuntimeEnvironment.setQualifiers("w700dp-h800dp-hdpi")
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activity = Robolectric.buildActivity(MainActivity::class.java, intent).setup().get()
        support.ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        support.ui.click("Threads")
        support.ui.click("M3-B Android 4-screen interactive MVP")
        support.ui.assertShows("Emergency stop")
        support.ui.assertShows("View device")
        support.ui.assertShows("Submit answers")
        support.focus("Or type a custom answer")
        support.ui.click("Dismiss without answering")
        support.ui.assertShows("Start dictation")
    }
}
