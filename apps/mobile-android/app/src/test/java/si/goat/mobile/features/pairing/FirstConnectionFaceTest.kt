package si.goat.mobile.features.pairing

import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.flow.PairingRouteUiState
import si.goat.mobile.features.pairing.flow.greeting
import si.goat.mobile.features.pairing.flow.isReachingComputer
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.SavedEnvironment

/** When GOAT's face greets the person on the pairing page, and that it never pushes a way to connect off the screen. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = PHONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FirstConnectionFaceTest {
    private class Host(
        environments: List<SavedEnvironment> = emptyList(),
        private val machines: CompletableDeferred<CoreValueResult<PenMachinesSnapshot>> = CompletableDeferred(found()),
    ) : PairingHost {
        override val connections: StateFlow<PairingConnectionsSnapshot> =
            MutableStateFlow(PairingConnectionsSnapshot(loaded = true, environments = environments))
        override suspend fun listPenMachines() = machines.await()
    }

    private val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java)
    private lateinit var view: ComposeView
    private var nanos = 0L

    private fun open(host: PairingHost, heightFraction: Float = 1f) {
        controller.setup()
        shadowOf(controller.get().packageManager).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, true)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        view = ComposeView(controller.get()).apply {
            setParentCompositionContext(recomposer)
            setContent {
                GoatNativeTheme {
                    Box(Modifier.fillMaxSize()) {
                        PairingRouteScreen(host, PenChannel.RELEASE, PairingRouteParams(), isFormSheet = heightFraction < 1f, onClose = {}, Modifier.fillMaxHeight(heightFraction))
                    }
                }
            }
        }
        controller.get().setContentView(view)
        settle()
    }

    private fun settle() = repeat(6) {
        nanos += 16_666_667
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idle()
        clock.sendFrame(nanos)
        shadowOf(Looper.getMainLooper()).idle()
        view.draw(Canvas(Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)))
    }

    @After fun close() {
        scope.cancel()
        controller.pause().stop().destroy()
    }

    private fun roots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun nodes(): List<SemanticsNode> = roots(view).flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    private fun face() = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "first-connection-face" }
    private fun text(text: String) = nodes().filter { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } }

    private fun assertEveryWayToConnectIsOnScreen() {
        for (label in listOf("Continue with Google", "Tap to scan", "Paste pairing link")) {
            val node = text(label).single()
            assertTrue("$label at ${node.boundsInRoot}", node.size.height > 0 && node.boundsInRoot.height >= node.size.height && node.boundsInRoot.bottom <= view.height)
        }
    }

    @Test fun aPhoneWithoutAMachineIsGreetedAboveTheTitle() {
        open(Host())
        val face = checkNotNull(face()) { "no face" }
        val title = text("Pair a machine").single()
        assertTrue(face.boundsInRoot.bottom < title.boundsInRoot.top)
        assertTrue("room to jump", face.boundsInRoot.top - 56 >= face.size.height * .15f)
        assertEveryWayToConnectIsOnScreen()
    }

    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun aSmallScreenKeepsTodaysPage() {
        open(Host())
        assertEquals(null, face())
        assertEquals(1, text("Pair a machine").size)
    }

    @Test fun largeTextKeepsTodaysPage() {
        RuntimeEnvironment.setFontScale(1.6f)
        open(Host())
        assertEquals(null, face())
    }

    @Test fun aHalfHeightSheetKeepsTodaysPage() {
        open(Host(), heightFraction = .55f)
        assertEquals(null, face())
    }

    @Test fun aPhoneWithAMachineKeepsTodaysPage() {
        open(Host(machines = CompletableDeferred(found(PenMachine("node-1", "MacBook Pro")))))
        assertEquals(null, face())
    }

    @Test fun theFaceWaitsUntilTheSavedMachinesAreKnown() {
        val machines = CompletableDeferred<CoreValueResult<PenMachinesSnapshot>>()
        open(Host(machines = machines))
        assertEquals(null, face())
        machines.complete(CoreValueResult.Failure("not now"))
        settle()
        assertEquals("a list that failed says nothing", null, face())
    }

    @Test fun theFaceComesWhenALateListIsEmpty() {
        val machines = CompletableDeferred<CoreValueResult<PenMachinesSnapshot>>()
        open(Host(machines = machines))
        machines.complete(found())
        settle()
        assertTrue(face() != null)
    }

    @Test fun noStepOfPairingFindsTheFaceAsleep() {
        fun face(state: PairingRouteUiState, isAwake: Boolean = false, hasCelebrated: Boolean = false) = state.greeting(isAwake, hasCelebrated)
        assertEquals(BotFaceState.SLEEPING, face(PairingRouteUiState()))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(), isAwake = true))
        // On a near network the code comes before the greeting is over.
        assertEquals(BotFaceState.CONNECTING, face(PairingRouteUiState(penView = PenPairingView.Dialling(false))))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Code("482913"))))
        assertEquals(BotFaceState.CONNECTING, face(PairingRouteUiState(penView = PenPairingView.Checking(0))))
        assertEquals(BotFaceState.FINISHED, face(PairingRouteUiState(penView = PenPairingView.Paired("device"))))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Paired("device")), hasCelebrated = true))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Refused("no"))))
    }

    @Test fun onlyTheStepsThatReachTheComputerWait() {
        val waits = listOf(PenPairingView.Dialling(false), PenPairingView.Requesting, PenPairingView.Checking(0))
        val answers = listOf(null, PenPairingView.Code("482913"), PenPairingView.Paired("device"), PenPairingView.Refused("no"))
        waits.forEach { assertTrue("$it", PairingRouteUiState(penView = it).isReachingComputer) }
        answers.forEach { assertFalse("$it", PairingRouteUiState(penView = it).isReachingComputer) }
        assertTrue(PairingRouteUiState(isSubmitting = true).isReachingComputer)
    }
}

private const val PHONE = "w411dp-h891dp-mdpi"

private fun found(vararg machines: PenMachine): CoreValueResult<PenMachinesSnapshot> = CoreValueResult.Success(PenMachinesSnapshot(machines.toList()))
