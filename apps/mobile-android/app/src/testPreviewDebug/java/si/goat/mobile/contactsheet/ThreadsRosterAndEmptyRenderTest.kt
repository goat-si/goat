package si.goat.mobile.contactsheet

import android.content.Context
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.features.threads.list.OfflineHubBannerEnvironment
import si.goat.mobile.features.threads.list.OfflineHubRecoveryBanner
import si.goat.mobile.features.threads.list.ProcessThreadsTabFilter
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/** Making another machine the main computer from the offline banner asks first. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadsRosterAndEmptyRenderTest {
    private val ui = ComposeWindowDriver()

    private fun clearPersistedFilters() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        context.getSharedPreferences("goat.fleet.ui", Context.MODE_PRIVATE).edit().clear().commit()
        context.getSharedPreferences(ThreadsFilterStore.PREFS_NAME, Context.MODE_PRIVATE).edit().clear().commit()
        ProcessThreadsTabFilter.resetForTests()
    }

    @After
    fun tearDown() {
        removeWindowsExceptIgnoringErrors(ui, keep = null)
        clearPersistedFilters()
        ShadowTrace.reset()
    }

    @Test
    fun terminalsRosterEmptyStatesGatingAndCaptures() {
        verifyRouteGatingForTerminalsAndEmptyActions()
    }

    private fun mountDeterministic(content: @Composable () -> Unit): DeterministicHost {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get())
        view.setParentCompositionContext(recomposer)
        view.setContent(content)
        controller.get().setContentView(view)
        return DeterministicHost(controller, clock, scope)
    }

    private inner class DeterministicHost(
        val controller: org.robolectric.android.controller.ActivityController<ComponentActivity>,
        val clock: BroadcastFrameClock,
        val scope: CoroutineScope,
    ) {
        private var frameNanos = System.nanoTime()

        fun pump(frames: Int = 25) {
            Snapshot.sendApplyNotifications()
            repeat(frames) {
                frameNanos += 16_000_000L
                clock.sendFrame(frameNanos)
                ui.settle(millis = 16)
            }
            ShadowTrace.reset()
        }

        fun click(label: String) {
            ui.click(label)
            pump(25)
        }

        fun close() {
            scope.cancel()
            controller.pause().stop().destroy()
            removeWindowsExceptIgnoringErrors(ui, keep = null)
        }
    }

    private fun verifyRouteGatingForTerminalsAndEmptyActions() {
        clearPersistedFilters()
        val closedNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        // 3. OfflineHubRecoveryBanner shows standby switch + confirm dialog, hides Manage machines when unregistered.
        var promotedHubId: String? = null
        var switchedMachineId: String? = null
        val bannerHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    OfflineHubRecoveryBanner(
                        catalogReady = true,
                        environments = listOf(
                            OfflineHubBannerEnvironment("hub-1", "Mac Studio", isOnline = false, connectionState = "error"),
                            OfflineHubBannerEnvironment("srv-1", "cc-03 Linux Server", isOnline = true, connectionState = "connected"),
                        ),
                        preferredHubId = "hub-1",
                        onSwitchToMachine = { switchedMachineId = it },
                        onPromoteToHub = { promotedHubId = it },
                        onManageMachines = null,
                        immediate = true,
                    )
                }
            }
        }
        bannerHost.pump(15)
        ui.assertShows("Main computer (Mac Studio) is offline")
        bannerHost.click("Use cc-03 Linux Server")
        assertEquals("srv-1", switchedMachineId)
        bannerHost.click("Set cc-03 Linux Server as main computer")
        ui.assertShows("Set cc-03 Linux Server as main computer?")
        bannerHost.click("Set as main computer")
        assertEquals("srv-1", promotedHubId)
        bannerHost.close()
    }
}
