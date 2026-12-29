package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.platform.ComposeView
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.navigation.MarkThreadReadOnOpen
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Opening a thread marks it read once. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave2Batch2InboxRenderTest {
    private val clock = BroadcastFrameClock()
    private val ui = ComposeWindowDriver(clock)

    @Test
    fun p1_11_markThreadReadOnOpenCallsMarkReadOnce() {
        val delegate = PreviewGoatCoreClient()
        val markedReads = CopyOnWriteArrayList<Pair<String, Long>>()
        val trackingClient = object : GoatCoreClient by delegate, ThreadsListActionsClient by delegate {
            override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
                markedReads.add(threadId to visitedAtEpochMs)
                return CoreActionResult.Accepted
            }
        }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        controller.start().resume().visible()
        val view = ComposeView(controller.get()).apply { setParentCompositionContext(recomposer) }
        view.setContent {
            GoatNativeTheme(darkTheme = false) {
                MarkThreadReadOnOpen(
                    coreClient = trackingClient,
                    environmentId = "env-mac",
                    threadId = "thr-42",
                    nowEpochMs = { 1_735_000_000_000L },
                )
            }
        }
        controller.get().setContentView(view)
        ui.settle()
        assertEquals("Opening a thread must call markThreadRead once", 1, markedReads.size)
        assertEquals("thr-42", markedReads[0].first)
        assertEquals(1_735_000_000_000L, markedReads[0].second)
        scope.cancel()
        controller.pause().stop().destroy()
    }
}
