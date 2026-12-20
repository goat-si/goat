package si.goat.mobile.ui.workspace

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.lifecycle.ViewModelProvider
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatBeforeRemove
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.pairing.flow.LocalQrApprovalLauncher
import si.goat.mobile.features.pairing.flow.QrApprovalLaunch
import si.goat.mobile.features.pairing.flow.QrApprovalLauncher
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorkspaceRootIntegrationTest {
    @Test
    fun pairingRouteReceivesApprovalLauncher() = withPairingRoute { launcher, _ ->
        assertNotNull(launcher)
        assertTrue(launcher!!.open("invalid") is QrApprovalLaunch.Rejected)
    }

    @Test
    @Config(qualifiers = "w1280dp-h900dp-land")
    fun tabletBackRespectsPairingGuard() = withPairingRoute { _, back ->
        back()
    }

    private fun withPairingRoute(check: (QrApprovalLauncher?, () -> Unit) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val core = PreviewGoatCoreClient()
            val state = GoatNavigationState()
            val holder = ViewModelProvider(activity)[WorkspaceTabViewModelsHolder::class.java]
            val navigator = holder.navigator(state, core, true)
            var launcher: QrApprovalLauncher? = null
            var attempts = 0
            navigator.registry.unregister(GoatRouteName.Pair)
            navigator.registry.register(GoatRouteName.Pair) {
                launcher = LocalQrApprovalLauncher.current
                GoatBeforeRemove { attempts++; true }
            }
            assertTrue(navigator.navigate(GoatRoute.Pair()))
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    GoatWorkspaceApp(coreClient = core, isPreviewDemoActive = true, navigation = state)
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(600))
            assertNotNull("The pairing sheet must have mounted before Back", launcher)
            assertTrue(navigator.stack.single().key in navigator.beforeRemoveGuards)
            check(launcher) {
                activity.onBackPressedDispatcher.onBackPressed()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(600))
                assertEquals(1, attempts)
                assertEquals(GoatRouteName.Pair, navigator.topRoute?.name)
            }
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @org.robolectric.annotation.Implements(android.app.Activity::class)
    class TaskActivityShadow : org.robolectric.shadows.ShadowActivity() {
        var backgrounded = false

        @org.robolectric.annotation.Implementation
        override fun moveTaskToBack(nonRoot: Boolean): Boolean {
            backgrounded = nonRoot
            return true
        }
    }

    @Test
    @Config(sdk = [30], shadows = [TaskActivityShadow::class])
    fun legacyRootBackBackgroundsTheTask() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.onBackPressedDispatcher.onBackPressed()
            assertFalse(activity.isFinishing)
            assertTrue((shadowOf(activity) as TaskActivityShadow).backgrounded)
        } finally {
            controller.pause().stop().destroy()
        }
    }
}
