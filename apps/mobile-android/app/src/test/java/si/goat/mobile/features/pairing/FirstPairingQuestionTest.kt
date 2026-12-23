package si.goat.mobile.features.pairing

import android.Manifest
import android.app.Application
import android.app.NotificationManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.pm.PackageManager
import android.os.Looper
import android.provider.Settings
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.push.RequestPairedPhonePermission
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.preview.PreviewGoatCoreClient

/** When Android asks about notifications after the first pairing: once, and not in the middle of the happy face. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FirstPairingQuestionTest {
    private object Host : PairingHost {
        override val connections = MutableStateFlow(PairingConnectionsSnapshot(loaded = true))
        override suspend fun listPenMachines() = CoreValueResult.Success(PenMachinesSnapshot(emptyList()))
        override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
            onView(PenPairingView.Code("482913"))
            delay(500)
            return PenPairingOutcome.Finished(PenPairingView.Paired("device", machineNodeId = "node-1"))
        }
    }

    private val workspace = PreviewGoatCoreClient().workspace.value
    private val client = object : GoatCoreClient by PreviewGoatCoreClient() {
        override val workspace = MutableStateFlow(this@FirstPairingQuestionTest.workspace.copy(connectionState = CoreConnectionState.Connecting("Mac Studio")))
    }

    private val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main + clock)
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java)
    private val main get() = shadowOf(Looper.getMainLooper())
    private lateinit var view: ComposeView
    private var nanos = 0L
    private var showsPage by mutableStateOf(true)

    @Before fun askingIsPossible() {
        val app = RuntimeEnvironment.getApplication() as Application
        shadowOf(app).denyPermissions(Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(app.getSystemService(NotificationManager::class.java)).setNotificationsEnabled(false)
    }

    private fun open() {
        controller.setup()
        shadowOf(controller.get().packageManager).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, true)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        view = ComposeView(controller.get()).apply {
            setParentCompositionContext(recomposer)
            setContent {
                RequestPairedPhonePermission(client)
                GoatNativeTheme {
                    if (showsPage) PairingRouteScreen(Host, PenChannel.RELEASE, PairingRouteParams(), isFormSheet = false, onClose = {})
                }
            }
        }
        controller.get().setContentView(view)
        pass(200)
    }

    /** Lets [ms] pass on the main thread, with a display frame every 20 ms. */
    private fun pass(ms: Int) = repeat(ms / 20) {
        nanos += 20_000_000
        Snapshot.sendApplyNotifications()
        main.idleFor(Duration.ofMillis(20))
        clock.sendFrame(nanos)
        main.idle()
        roots(view).forEach { it.measureAndLayoutForTest() }
    }

    @After fun close() {
        view.disposeComposition()
        scope.cancel()
        controller.pause().stop().destroy()
    }

    private fun roots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun nodes() = roots(view).flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    private fun hasFace() = nodes().any { it.config.getOrNull(SemanticsProperties.TestTag) == "first-connection-face" }

    private fun click(label: String) {
        val text = nodes().single { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } }
        val button = generateSequence(text) { it.parent }.first { SemanticsActions.OnClick in it.config }
        checkNotNull(button.config[SemanticsActions.OnClick].action).invoke()
    }

    private val question get() = shadowOf(controller.get()).lastRequestedPermission
    private val isAsked get() = question?.requestedPermissions?.contains(Manifest.permission.POST_NOTIFICATIONS) == true

    /** Whether the settings of the app were opened since the last call. */
    private fun opensSettings() = generateSequence { shadowOf(controller.get()).nextStartedActivity }.toList()
        .any { it.action == Settings.ACTION_APPLICATION_DETAILS_SETTINGS }

    /** Pairs the first machine. The phone is connected to it a moment before the page says so. */
    private fun pair() {
        controller.get().getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", FIRST_LINK))
        click("Paste pairing link")
        pass(300)
        client.workspace.value = workspace.copy(connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen"))
        pass(400)
        assertTrue("it is paired", nodes().any { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Machine paired" } })
    }

    @Test fun theQuestionWaitsForTheEndOfTheJoy() {
        open()
        assertTrue(hasFace())
        pair()
        pass(3_300)
        assertFalse("the face is still happy", isAsked)
        pass(1_000)
        assertTrue(isAsked)
    }

    @Test fun leavingThePageAsksAtOnce() {
        open()
        pair()
        assertFalse(isAsked)
        showsPage = false
        pass(100)
        assertTrue(isAsked)
    }

    @Test fun withoutAnimationsItAsksAtOnce() {
        Settings.Global.putFloat(RuntimeEnvironment.getApplication().contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
        open()
        assertTrue(hasFace())
        pair()
        assertTrue(isAsked)
    }

    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun withoutAFaceItAsksAtOnce() {
        open()
        assertFalse(hasFace())
        pair()
        assertTrue(isAsked)
    }

    @Test fun theButtonAsksAtOnceAndIsTheOnlyQuestion() {
        open()
        pair()
        click("Enable notifications")
        pass(100)
        assertTrue(isAsked)
        val asked = question
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(PackageManager.PERMISSION_DENIED))
        pass(5_000)
        assertSame("nobody is asked twice", asked, question)
        assertFalse("a refusal opens no settings", opensSettings())
        assertTrue("the button is still there", nodes().any { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Enable notifications" } })

        // Android no longer shows its question. Now the tap itself asks for the settings.
        click("Enable notifications")
        pass(100)
        assertSame(asked, question)
        assertTrue(opensSettings())
    }

    @Test fun aRefusalThatCanBeAskedAgainIsAskedAgainOnTheNextTap() {
        open()
        pair()
        click("Enable notifications")
        pass(100)
        val asked = question
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(PackageManager.PERMISSION_DENIED))
        shadowOf(controller.get().packageManager).setShouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS, true)
        pass(100)
        click("Enable notifications")
        pass(100)
        assertNotSame(asked, question)
        assertFalse(opensSettings())
    }

    @Test fun theWindowStaysProtectedUntilTheCodeIsOffTheDisplay() {
        fun isSecure() = controller.get().window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0
        fun showsCode() = nodes().any { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { "482" in it.text } }
        open()
        assertFalse(isSecure())
        controller.get().getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", FIRST_LINK))
        click("Paste pairing link")
        var isSeen = false
        for (step in 1..100) {
            pass(20)
            if (showsCode()) { isSeen = true; assertTrue(isSecure()) } else if (isSeen) break
        }
        assertTrue("the code was shown and is gone", isSeen && !showsCode())
        assertTrue("the last frame with the code can still be on the display", isSecure())
        pass(300)
        assertTrue(isSecure())
        pass(300)
        assertFalse(isSecure())
    }
}

private const val FIRST_LINK = "goat2://pair?pen=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"
