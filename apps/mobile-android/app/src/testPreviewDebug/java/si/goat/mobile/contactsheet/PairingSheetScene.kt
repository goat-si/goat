package si.goat.mobile.contactsheet

import android.content.ClipData
import android.content.ClipboardManager
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import java.time.Duration
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme

internal const val SHEET_PEN_LINK = "goat2://pair?pen=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"

/** A host whose Pen pairing stops at the verification code. */
private class CodeHost : PairingHost {
    override val connections: StateFlow<PairingConnectionsSnapshot> = MutableStateFlow(PairingConnectionsSnapshot(loaded = true))

    override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
        onView(PenPairingView.Code("482913"))
        awaitCancellation()
    }

    override suspend fun listPenMachines() = CoreValueResult.Success(PenMachinesSnapshot(emptyList()))
}

/**
 * The pairing page as the ConnectionsNew form sheet inside A1's navigation host. One scene per test class:
 * Compose under Robolectric stops recomposing after the first scene of a JVM (build.gradle.kts contact sheet note).
 */
internal class PairingSheetScene {
    val navigator: GoatNavigator
    val activity: ComponentActivity
    val ui = ComposeWindowDriver()
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()

    init {
        val registry = GoatDestinationRegistry()
        val host = CodeHost()
        navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
        registry.register(GoatRouteName.ConnectionsNew) {
            PairingRouteScreen(host, PenChannel.RELEASE, PairingRouteParams(), isFormSheet = true, onClose = { navigator.goBack() })
        }
        activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = false) {
                GoatNavigationHost(navigator = navigator) { Box(Modifier.fillMaxSize()) }
            }
        }
        controller.start().resume().visible()
        ui.settle()
    }

    fun frames(count: Int) = repeat(count) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16)) }

    /** Pastes a Pen link, so a Pen pairing runs at its verification code. */
    fun startPairing() {
        activity.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", SHEET_PEN_LINK))
        ui.click("Paste pairing link")
        ui.assertShows("Verification code")
    }

    /** A finger drag down from [fromFraction] of the window height to its bottom edge, one frame per step. */
    fun dragDown(fromFraction: Float) {
        val toFraction = 0.998f
        val root = activity.window.decorView
        val x = root.width / 2f
        val fromY = root.height * fromFraction
        val toY = root.height * toFraction
        val start = SystemClock.uptimeMillis()
        fun send(action: Int, y: Float, at: Long) {
            val event = MotionEvent.obtain(start, at, action, x, y, 0)
            root.dispatchTouchEvent(event)
            event.recycle()
        }
        send(MotionEvent.ACTION_DOWN, fromY, start)
        val steps = 10
        for (step in 1..steps) {
            frames(1)
            send(MotionEvent.ACTION_MOVE, fromY + (toY - fromY) * step / steps, start + 16L * step)
        }
        send(MotionEvent.ACTION_UP, toY, start + 16L * (steps + 1))
    }

    fun close() = controller.pause().stop().destroy()
}
