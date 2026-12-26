package si.goat.mobile.features.threads.detail

import java.io.File
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.remotebrowser.AutomationActivity
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Android parity with iOS (owner 2026-12-26): browser tabs, devices, computer use, background work and a run that ignores Stop share
 * ONE status pill above the composer. Emergency stop is one tap at its end; the sheet behind it inspects and controls each part.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ThreadActivityPillTest {
    private val resources get() = RuntimeEnvironment.getApplication().resources
    private val work = ThreadRunningWork(background = listOf(ThreadBackgroundTask("job-1", "pnpm test", isSubagent = false)))
    private val line = ThreadStatusLineState(goal = null, isWorking = true, work = work)
    private val tab = Wave11FBrowserTab("tab-1", machine = "Studio")

    private fun shown(content: @Composable () -> Unit, check: (Beta22TestScreen) -> Unit) {
        val navigator = GoatNavigator(
            GoatNavigationState(),
            GoatDestinationRegistry().apply {
                register(GoatRouteName.ThreadBrowserPreview) {}
                register(GoatRouteName.ThreadDevicePreview) {}
            },
        )
        val screen = Beta22TestScreen { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { Column { content() } } } }
        try {
            screen.settle()
            check(screen)
        } finally {
            screen.close()
        }
    }

    private fun Beta22TestScreen.pillCount() = sizesOf("thread_status_line").size

    @Test
    fun browserComputerUseAndBackgroundWorkShareOnePillWithAOneTapEmergencyStop() {
        var opened = 0
        var stops = 0
        var lineStops = 0
        val activity = ThreadLiveActivity(computerUse = ThreadComputerUse.Active(), browserTabs = listOf(tab))
        shown({ ThreadStatusLine(line, isStopping = false, canStop = true, onOpen = { opened++ }, onStop = { lineStops++ }, activity = activity, onEmergencyStop = { stops++ }) }) { screen ->
            assertEquals("One pill for everything", 1, screen.pillCount())
            val text = screen.texts().single { it.contains(resources.getString(R.string.w11f_remote_computer_use_active)) }
            assertTrue("The pill names the work: $text", text.contains("pnpm test") || text.contains(resources.getString(R.string.b26_line_work_count, 1)))
            assertTrue("The pill counts the tab: $text", text.contains(resources.getQuantityString(R.plurals.b40_pill_tabs_open, 1, 1)))
            assertTrue("Emergency stop sits at the pill's end", screen.hasTag("thread_status_line_emergency_stop"))
            assertFalse("The line's own Stop gives way to it", screen.hasTag("thread_status_line_stop"))
            screen.clickTag("thread_status_line_emergency_stop")
            assertEquals("One tap stops computer use, with nothing to confirm", 1, stops)
            assertEquals("Stop does not open the sheet", 0, opened)
            assertEquals(0, lineStops)
            screen.click(text)
            assertEquals("The pill opens the sheet", 1, opened)
        }
    }

    @Test
    fun withoutComputerUseThePillKeepsTheStopOfTheWork() {
        var lineStops = 0
        shown({ ThreadStatusLine(line, isStopping = false, canStop = true, onOpen = {}, onStop = { lineStops++ }, activity = ThreadLiveActivity(browserTabs = listOf(tab), deviceCount = 2)) }) { screen ->
            assertEquals(1, screen.pillCount())
            val text = screen.texts().single { it.contains(resources.getQuantityString(R.plurals.b40_pill_devices, 2, 2)) }
            assertTrue(text, text.contains(resources.getQuantityString(R.plurals.b40_pill_tabs_open, 1, 1)))
            assertFalse(screen.hasTag("thread_status_line_emergency_stop"))
            screen.clickTag("thread_status_line_stop")
            assertEquals(1, lineStops)
        }
    }

    @Test
    fun aRunThatIgnoresStopOffersForceStopOnThePillItself() {
        var forced = 0
        val activity = ThreadLiveActivity(forceStop = ThreadForceStop.OFFERED)
        shown({ ThreadStatusLine(ThreadStatusLineState(null, true, ThreadRunningWork()), false, true, {}, {}, activity = activity, onForceStop = { forced++ }) }) { screen ->
            assertEquals(1, screen.pillCount())
            assertTrue(screen.has(resources.getString(R.string.b40_pill_not_responding)))
            screen.clickTag("thread_status_line_force_stop")
            assertEquals("Force stop is one tap on the pill", 1, forced)
        }
    }

    @Test
    fun thePillHidesWithNothingToSayAndNamesWhatNeedsThePersonFirst() {
        assertFalse(ThreadLiveActivity().isShown)
        val texts = threadPillTexts(line, ThreadLiveActivity(ThreadComputerUse.Active(target = "browser"), listOf(tab), forceStop = ThreadForceStop.OFFERED), resources)
        val longest = texts.first()
        val order = listOf(
            resources.getString(R.string.b40_pill_not_responding),
            resources.getString(R.string.b26_live_controls_browser),
            resources.getQuantityString(R.plurals.b40_pill_tabs_open, 1, 1),
        ).map { longest.indexOf(it) }
        assertTrue("Every part is there in order: $longest", order.all { it >= 0 } && order == order.sorted())
        assertTrue("Shorter forms keep the parts that need the person: $texts", texts.all { it.startsWith(resources.getString(R.string.b40_pill_not_responding)) })
        // Without a run that ignores Stop, the shortest form leaves "computer use" to the icon and the Emergency stop beside it.
        val quiet = threadPillTexts(line, ThreadLiveActivity(ThreadComputerUse.Active(), listOf(tab)), resources)
        assertTrue(quiet.first(), quiet.first().startsWith(resources.getString(R.string.w11f_remote_computer_use_active)))
        assertFalse(quiet.last(), quiet.last().contains(resources.getString(R.string.w11f_remote_computer_use_active)))
        assertTrue(quiet.last(), quiet.last().contains(resources.getQuantityString(R.plurals.b40_pill_tabs_open, 1, 1)))
    }

    @Test
    fun theSheetShowsTheAppsStopsComputerUseAndOpensAndClosesEachTab() {
        val events = mutableListOf<String>()
        val controls = ThreadLiveActivityControls(
            activity = ThreadLiveActivity(ThreadComputerUse.Active(apps = listOf("Safari")), listOf(tab, Wave11FBrowserTab("tab-2")), deviceCount = 1),
            onEmergencyStop = { events += "stop" }, onForceStop = { events += "force" },
            onOpenTab = { events += "open $it" }, onCloseTab = { events += "close $it" }, onOpenDevices = { events += "devices" },
        )
        shown({ ThreadLiveActivitySections(controls, canOperate = true, onLeave = { events += "leave" }) }) { screen ->
            assertTrue(screen.has(resources.getString(R.string.b40_sheet_allowed_apps, "Safari")))
            screen.clickTag("thread_work_emergency_stop")
            // Closing a tab ends the page on its computer, so the sheet asks first, like the live view.
            val ask = resources.getString(R.string.hb_browser_close_tab_title)
            screen.click(resources.getString(R.string.b40_sheet_close_tab, 2))
            assertTrue("${screen.texts()}", screen.has(ask))
            assertEquals("asking closes nothing", listOf("stop"), events)
            screen.click(resources.getString(R.string.action_cancel))
            assertFalse(screen.has(ask))
            assertEquals("cancel closes nothing", listOf("stop"), events)
            screen.click(resources.getString(R.string.b40_sheet_close_tab, 2))
            screen.click(resources.getString(R.string.b21_a14_close_tab))
            assertFalse(screen.has(ask))
            screen.click(resources.getString(R.string.b40_sheet_tab, 1))
            screen.click(resources.getQuantityString(R.plurals.b40_pill_devices, 1, 1))
            assertEquals(listOf("stop", "close tab-2", "leave", "open tab-1", "leave", "devices"), events)
        }
    }

    @Test
    fun aPersonWhoMayNotOperateTheThreadCannotCloseATabFromTheSheet() {
        val closed = mutableListOf<String>()
        val controls = ThreadLiveActivityControls(
            activity = ThreadLiveActivity(ThreadComputerUse.Idle, listOf(tab), deviceCount = 0),
            onEmergencyStop = {}, onForceStop = {}, onOpenTab = {}, onCloseTab = { closed += it }, onOpenDevices = null,
        )
        shown({ ThreadLiveActivitySections(controls, canOperate = false, onLeave = {}) }) { screen ->
            screen.click(resources.getString(R.string.b40_sheet_close_tab, 1))
            assertFalse(screen.has(resources.getString(R.string.hb_browser_close_tab_title)))
            assertTrue(closed.isEmpty())
        }
    }

    /** The thread's live services: one tab, computer use running in the automation feed, and a stop that is recorded. */
    private class LiveThread : Wave11FThreadServices {
        val stops = mutableListOf<String>()
        override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> = MutableStateFlow(listOf(Wave11FBrowserTab("tab-1")))
        override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> =
            MutableStateFlow(listOf(AutomationFeedEntry(listOf(AutomationActivity(status = "running", computerUse = true)))))
        override val computerUseStop = ComputerUseStopClient { environmentId, _, _, reason -> stops += "$environmentId: $reason" }
        override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> = MutableStateFlow(null)
        override val historySearch: HistorySearchClient? = null
        override val voiceTranscriber: VoiceTranscriber? = null
    }

    @Test
    fun theThreadsLiveServicesReachThePillAndOneTapStopsComputerUseOnTheComputer() {
        val thread = LiveThread()
        val surfaces = Wave11FThreadSurfaces(Wave11FServices(thread = thread), "env-1", "thr-1")
        val problems = mutableListOf<String>()
        var state by mutableStateOf(ThreadUiState(isStreaming = true))
        shown({
            val live = rememberThreadLiveActivity(surfaces, PreviewGoatCoreClient(), "env-1::thr-1", state, onForceStop = {}, onProblem = { problems += it })
            ThreadStatusLine(
                ThreadStatusLineState(null, false, ThreadRunningWork()), false, canStop = true, onOpen = {}, onStop = {},
                activity = live.activity, onEmergencyStop = live.onEmergencyStop,
            )
        }) { screen ->
            assertEquals(1, screen.pillCount())
            val text = screen.texts().single { it.contains(resources.getString(R.string.w11f_remote_computer_use_active)) }
            assertTrue(text, text.contains(resources.getQuantityString(R.plurals.b40_pill_tabs_open, 1, 1)))
            screen.clickTag("thread_status_line_emergency_stop")
            val stopped = resources.getString(R.string.w11f_remote_computer_use_stopped)
            screen.settleUntil { thread.stops.isNotEmpty() && screen.texts().any { it.contains(stopped) } }
            assertEquals(listOf("env-1: Emergency stop requested from mobile"), thread.stops)
            assertTrue("The pill says computer use is stopped: " + screen.texts(), screen.texts().any { it.contains(stopped) })
            assertFalse("Nothing left to stop", screen.hasTag("thread_status_line_emergency_stop"))

            // A computer reached through a hub never says it resumed: the end of the run ends the notice, and computer use in
            // the next run offers Emergency stop again.
            state = ThreadUiState(isStreaming = false)
            screen.settle()
            assertFalse("The run ended: " + screen.texts(), screen.texts().any { it.contains(stopped) })
            state = ThreadUiState(isStreaming = true)
            screen.settle()
            assertTrue("The next run can be stopped again", screen.hasTag("thread_status_line_emergency_stop"))
            screen.clickTag("thread_status_line_emergency_stop")
            screen.settleUntil { thread.stops.size == 2 }
            assertEquals(2, thread.stops.size)
            assertEquals(emptyList<String>(), problems)
        }
    }

    @Test
    fun aStopHoldsUntilTheRunEndsAnotherCallRunsOrTheComputerResumes() {
        val mark = ComputerUseStopMark(runId = "run-1", newestUse = "use-1")
        assertTrue(mark.stillHolds(isRunning = true, runId = "run-1", newestUse = "use-1", hostStopped = null))
        assertTrue(mark.stillHolds(isRunning = true, runId = "run-1", newestUse = "use-1", hostStopped = true))
        assertFalse("The run ended", mark.stillHolds(isRunning = false, runId = "run-1", newestUse = "use-1", hostStopped = null))
        assertFalse("Another run", mark.stillHolds(isRunning = true, runId = "run-2", newestUse = "use-1", hostStopped = null))
        assertFalse("A later call runs", mark.stillHolds(isRunning = true, runId = "run-1", newestUse = "use-2", hostStopped = null))
        assertFalse("Resumed on the computer", mark.stillHolds(isRunning = true, runId = "run-1", newestUse = "use-1", hostStopped = false))
    }

    /** The other stop controls are gone, so the pill is the only one. */
    @Test
    fun noOtherComputerUseStopOrPreviewChipIsMountedAroundTheComposer() {
        val root = listOf(File("src/main/java"), File("app/src/main/java"), File("apps/mobile-android/app/src/main/java")).first { it.isDirectory }
        val detail = root.resolve("si/goat/mobile/features/threads/detail")
        val screen = detail.resolve("ThreadDetailScreen.kt").readText()
        val section = detail.resolve("ThreadComposerSection.kt").readText()
        for (gone in listOf("Wave11FAutomationStripSlot", "visiblePreviewChips", "Wave11FPreviewChipsBar")) assertFalse("$gone in ThreadDetailScreen", gone in screen)
        assertFalse("A second computer use card above the composer", "ThreadComputerUseGrantSlot" in section)
        assertTrue("The pill reads the thread's live surfaces", "surfaces = wave11f" in section)
    }
}
