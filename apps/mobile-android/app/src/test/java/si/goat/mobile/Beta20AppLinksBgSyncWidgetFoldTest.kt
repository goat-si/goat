package si.goat.mobile

import android.app.Notification
import android.app.NotificationManager
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.content.ComponentName
import android.content.Context
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.graphics.Rect
import android.widget.FrameLayout
import android.widget.ProgressBar
import androidx.compose.ui.Modifier
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import androidx.window.layout.FoldingFeature
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.BackgroundSyncOutcome
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatBackgroundSyncScheduler
import si.goat.mobile.app.GoatBackgroundSyncWorker
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.LiveVoiceForegroundService
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceController
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceInput
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.features.adaptive.FoldPosture
import si.goat.mobile.features.adaptive.FoldRect
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.features.adaptive.deriveAdaptiveWorkspacePanes
import si.goat.mobile.features.adaptive.foldPostureAware
import si.goat.mobile.features.adaptive.selectPrimaryFoldingFeature
import si.goat.mobile.features.adaptive.toWindowFold
import si.goat.mobile.features.adaptive.verticalFoldAvoidance
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.usage.widget.AGENT_ACTIVITY_RECENT_END_MS
import si.goat.mobile.features.usage.widget.AGENT_ACTIVITY_STALE_AFTER_MS
import si.goat.mobile.features.usage.widget.AgentActivityLiveUpdateNotifier
import si.goat.mobile.features.usage.widget.AgentActivityPhase
import si.goat.mobile.features.usage.widget.AgentActivityWidgetProvider
import si.goat.mobile.features.usage.widget.AgentActivityWidgetStore
import si.goat.mobile.features.usage.widget.buildAgentActivitySnapshot
import si.goat.mobile.features.usage.widget.buildWidgetTheme
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.open

/**
 * Contract & regression suite for AND-20-20B:
 * - U-P0-11: HTTPS App Links (`autoVerify="true"`) + safe allowlisted HTTPS parsing
 * - U-P0-14: Bounded periodic background sync worker + lifecycle driver scheduling
 * - U-P0-9: Agent Activity home-screen widget / Live Update notification + LiveVoice FGS
 * - U-P0-8 (Fold) & U-P2-3: Multi-window `launchMode` + foldable hinge posture awareness
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20AppLinksBgSyncWidgetFoldTest {

    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        // Quiesce GoatNativeApplication's lifecycleDriver daemon thread so tests never race onCreate() scheduling.
        (context.applicationContext as? GoatNativeApplication)?.lifecycleDriver?.let { appDriver ->
            appDriver.detach()
            appDriver.awaitIdleForTests()
        }
        GoatBackgroundSyncWorker.syncHandler = null
        GoatBackgroundSyncScheduler.cancelPeriodicSync(context)
        AgentActivityWidgetStore.clear(context)
    }

    @After
    fun tearDown() {
        GoatBackgroundSyncWorker.syncHandler = null
        GoatBackgroundSyncScheduler.cancelPeriodicSync(context)
        AgentActivityWidgetStore.clear(context)
    }

    private fun manifestText(): String {
        val candidates = listOf(
            File("src/main/AndroidManifest.xml"),
            File("app/src/main/AndroidManifest.xml"),
            File("apps/mobile-android/app/src/main/AndroidManifest.xml"),
        )
        return candidates.first { it.isFile }.readText()
    }

    // ---- U-P0-11: HTTPS App Links (`autoVerify="true"`) + Allowlisted Parser ----

    @Test
    fun u_p0_11_manifestDeclaresAutoVerifyHttpsAppLinksAndMultiWindowLaunchModeAndServices() {
        val xml = manifestText()
        assertTrue("Manifest must declare autoVerify=\"true\" HTTPS App Links filter", xml.contains("android:autoVerify=\"true\""))
        assertTrue("Manifest must allowlist app.goat.si", xml.contains("android:host=\"app.goat.si\""))
        assertTrue("Manifest must allowlist goat.si", xml.contains("android:host=\"goat.si\""))
        assertTrue("Manifest must allowlist trygoat.ai", xml.contains("android:host=\"trygoat.ai\""))
        assertTrue("Manifest must allowlist app.trygoat.ai", xml.contains("android:host=\"app.trygoat.ai\""))
        assertTrue("Manifest must route /media, /projects, /artifact, and /handoff App Links", xml.contains("android:pathPrefix=\"/media\"") && xml.contains("android:pathPrefix=\"/projects\"") && xml.contains("android:pathPrefix=\"/artifact\"") && xml.contains("android:pathPrefix=\"/handoff\""))
        assertFalse("Manifest must not declare dead /media-studio prefix", xml.contains("android:pathPrefix=\"/media-studio\""))
        assertTrue("Manifest must declare FOREGROUND_SERVICE permission", xml.contains("android.permission.FOREGROUND_SERVICE"))
        assertTrue("Manifest must declare FOREGROUND_SERVICE_MICROPHONE permission", xml.contains("android.permission.FOREGROUND_SERVICE_MICROPHONE"))
        assertTrue(
            "Manifest must declare LiveVoiceForegroundService with microphone FGS type",
            xml.contains("LiveVoiceForegroundService") && xml.contains("android:foregroundServiceType=\"microphone\""),
        )
        assertTrue("Manifest must register AgentActivityWidgetProvider", xml.contains("AgentActivityWidgetProvider"))
        assertTrue(
            "Manifest must register GoatBackgroundSyncWorker JobService",
            xml.contains("GoatBackgroundSyncWorker") && xml.contains("BIND_JOB_SERVICE"),
        )
        assertTrue("MainActivity must use singleTop instead of singleTask for multi-window support", xml.contains("android:launchMode=\"singleTop\""))
        assertTrue("MainActivity must declare resizeableActivity=\"true\"", xml.contains("android:resizeableActivity=\"true\""))

        val activityInfo = context.packageManager.getActivityInfo(
            ComponentName(context, MainActivity::class.java),
            PackageManager.GET_META_DATA,
        )
        assertEquals(ActivityInfo.LAUNCH_SINGLE_TOP, activityInfo.launchMode)
    }

    @Test
    fun u_p0_11_httpsAllowlistedAppLinksParseAndNavigateSafely() {
        // Custom-scheme 1-arg GoatDeepLink.parse stays custom-scheme-only (preserves GoatDeepLinkTest contract).
        assertNull(GoatDeepLink.parse("https://goat.si/inbox"))

        // Allowlisted HTTPS App Links parse cleanly across all 4 canonical hosts.
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-42")))),
            GoatDeepLink.parseHttpsAppLink("https://app.goat.si/threads/env-1/t-42"),
        )
        assertEquals(
            GoatDeepLink.Tab(WorkspaceTab.INBOX),
            GoatDeepLink.parseHttpsAppLink("https://goat.si/inbox"),
        )
        assertEquals(
            GoatDeepLink.Tab(WorkspaceTab.BOTS),
            GoatDeepLink.parseAppLink("https://trygoat.ai/bots"),
        )
        assertEquals(
            "${BuildConfig.APP_SCHEME}://settings/usage?tab=limits",
            GoatDeepLink.normalizeHttpsAppLink("https://app.trygoat.ai/settings/usage?tab=limits#section"),
        )
        // Encoded path/percent values in query parameters must remain allowed (P1-5).
        assertEquals(
            "${BuildConfig.APP_SCHEME}://new?cwd=%2FUsers%2Fjun%2Frepo&prompt=100%25",
            GoatDeepLink.normalizeHttpsAppLink("https://app.goat.si/new?cwd=%2FUsers%2Fjun%2Frepo&prompt=100%25"),
        )
        assertEquals(
            "${BuildConfig.APP_SCHEME}://threads/env-1/t-42",
            MainActivity.resolveIncomingDeepLinkUrl("https://app.goat.si/threads/env-1/t-42"),
        )
        assertNotNull(
            "Allowlisted HTTPS explicit notification URL must validate",
            GoatDeepLink.validateNotificationExplicitUrl("https://app.goat.si/threads/env-1/t-42"),
        )

        val registry = GoatDestinationRegistry().apply {
            GoatRouteName.entries.forEach { register(it) {} }
        }
        val nav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        assertTrue(nav.open("https://app.goat.si/threads/env-1/t-42"))
        assertEquals(listOf(GoatRouteName.Thread), nav.stack.map { it.route.name })
    }

    @Test
    fun u_p0_11_httpsAppLinkParserFailsClosedOnUntrustedHostsTraversalAndBlockedRoutes() {
        val rejected = listOf(
            "http://app.goat.si/inbox",
            "https://evil.example.com/inbox",
            "https://evil.goat.si/inbox",
            "https://goat.si.evil.com/inbox",
            "https://app.goat.si:8443/inbox",
            "https://user@app.goat.si/inbox",
            "https://user:pass@app.goat.si/inbox",
            "https://app.goat.si/threads/env-1/t-1/files/../secret",
            "https://app.goat.si/threads/./t-1",
            "https://app.goat.si/threads/env-1//t-1",
            "https://app.goat.si/notes/env-1/.",
            "https://app.goat.si/threads/env-1/t-1/files/%2e%2e/secret",
            "https://app.goat.si/threads/env-1/t-1/files/%252e/secret",
            "https://app.goat.si/threads/env-1%2ft-1",
            "https://app.goat.si/threads/env-1\\t-1",
            "https://app.goat.si/threads/env-1/t-1%00",
            "https://app.goat.si/threads/env-1/t-1%C2%85",
            "https://app.goat.si/new?prompt=bad%C2%85text",
            "https://app.goat.si/threads/env-1/t-1\n",
            "https://app.goat.si/approve/req-1",
            "https://app.goat.si/mesh-join?code=abc",
            "https://app.goat.si/web-login",
            "https://app.goat.si/oauth/callback?state=s",
            "https://app.goat.si/settings/auth",
            "https://app.goat.si/settings/waitlist",
            "https://goat.si/",
            "https://goat.si/pricing",
            "https://app.goat.si/" + "a".repeat(2050),
            "javascript:alert(1)",
        )
        for (url in rejected) {
            assertNull("Must fail closed for normalizeHttpsAppLink: $url", GoatDeepLink.normalizeHttpsAppLink(url))
            assertNull("Must fail closed for parseHttpsAppLink: $url", GoatDeepLink.parseHttpsAppLink(url))
            assertNull("Must fail closed for MainActivity.resolveIncomingDeepLinkUrl: $url", MainActivity.resolveIncomingDeepLinkUrl(url))
        }
    }

    // ---- U-P0-14: Bounded Periodic Background Sync Worker + Lifecycle Driver ----

    @Test
    fun u_p0_14_backgroundSyncSchedulerSchedulesBoundedPeriodicJobIdempotently() {
        assertFalse(GoatBackgroundSyncScheduler.isPeriodicSyncScheduled(context))
        assertTrue(
            GoatBackgroundSyncScheduler.schedulePeriodicSync(
                context = context,
                intervalMs = 1_000L, // Below Android's 15-minute minimum; must be clamped.
                flexMs = 500L,
                forceReschedule = true,
            ),
        )
        assertTrue(GoatBackgroundSyncScheduler.isPeriodicSyncScheduled(context))
        val scheduler = context.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler
        val pending = scheduler.getPendingJob(GoatBackgroundSyncScheduler.JOB_ID_PERIODIC_SYNC)
        assertNotNull(pending)
        assertEquals(JobInfo.NETWORK_TYPE_ANY, pending!!.networkType)
        assertTrue(
            "Periodic interval must be clamped to >= 15 minutes",
            pending.intervalMillis >= GoatBackgroundSyncScheduler.DEFAULT_PERIODIC_INTERVAL_MS,
        )

        // Calling again with same interval is idempotent and keeps job scheduled.
        assertTrue(GoatBackgroundSyncScheduler.schedulePeriodicSync(context))
        assertTrue(GoatBackgroundSyncScheduler.isPeriodicSyncScheduled(context))

        GoatBackgroundSyncScheduler.cancelPeriodicSync(context)
        assertFalse(GoatBackgroundSyncScheduler.isPeriodicSyncScheduled(context))
    }

    @Test
    fun u_p0_14_jobServiceDoesNotCallJobFinishedAfterOnStopJob() {
        val startedLatch = CountDownLatch(1)
        val finishedCalls = AtomicInteger(0)
        GoatBackgroundSyncWorker.syncHandler = { _, _ ->
            startedLatch.countDown()
            delay(5_000L)
            BackgroundSyncOutcome.SUCCESS
        }
        val controller = Robolectric.buildService(GoatBackgroundSyncWorker::class.java).create()
        val service = controller.get()
        service.jobFinishedCallback = { _, _ -> finishedCalls.incrementAndGet() }
        val params = org.robolectric.util.ReflectionHelpers.callConstructor(JobParameters::class.java)
        assertTrue(service.onStartJob(params))
        assertTrue("Sync coroutine should start promptly", startedLatch.await(2, TimeUnit.SECONDS))
        assertTrue("onStopJob must request reschedule for interrupted active run", service.onStopJob(params))
        controller.destroy()
        assertEquals("jobFinished() must NEVER be called after onStopJob/onDestroy", 0, finishedCalls.get())
    }

    @Test
    fun u_p0_14_backgroundSyncWorkerEnforcesExecutionDeadlineAndLifecycleDriverCooldown() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        GoatBackgroundSyncWorker.syncHandler = { _, _ -> BackgroundSyncOutcome.SUCCESS }
        assertEquals(
            BackgroundSyncOutcome.SUCCESS,
            GoatBackgroundSyncWorker.executeBoundedSync(context, deadlineMs = 500L, dispatcher = dispatcher),
        )

        GoatBackgroundSyncWorker.syncHandler = { _, _ ->
            delay(5_000L)
            BackgroundSyncOutcome.SUCCESS
        }
        assertEquals(
            BackgroundSyncOutcome.TIMED_OUT,
            GoatBackgroundSyncWorker.executeBoundedSync(context, deadlineMs = 150L, dispatcher = dispatcher),
        )

        // Lifecycle driver schedules once on attach, skips within cooldown on rapid ON_STOP, and reschedules after cooldown.
        var nowMs = 1_000_000L
        val scheduleCalls = AtomicInteger(0)
        val owner = TestLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(
            executor = Executor { it.run() },
            clockMs = { nowMs },
            backgroundSyncScheduler = {
                scheduleCalls.incrementAndGet()
                true
            },
            backgroundSyncCooldownMs = 60_000L,
        )
        driver.attach(context, owner)
        assertEquals("attach() must schedule periodic background sync once", 1, scheduleCalls.get())

        owner.handle(Lifecycle.Event.ON_START)
        owner.handle(Lifecycle.Event.ON_RESUME)
        nowMs += 10_000L // Within 60s cooldown
        owner.handle(Lifecycle.Event.ON_STOP)
        assertEquals("ON_STOP within cooldown must not reschedule redundantly", 1, scheduleCalls.get())

        owner.handle(Lifecycle.Event.ON_START)
        owner.handle(Lifecycle.Event.ON_RESUME)
        nowMs += 65_000L // Past 60s cooldown
        owner.handle(Lifecycle.Event.ON_STOP)
        assertEquals("ON_STOP past cooldown must refresh background sync schedule", 2, scheduleCalls.get())
        driver.detach()
    }

    // ---- U-P0-9: Agent Activity Widget, Live Update Notification, & LiveVoice FGS ----

    @Test
    fun u_p0_9_agentActivityWidgetRanksPhasesRendersRemoteViewsAndSyncsLiveUpdateNotification() {
        val nowMs = 1_800_000_000_000L
        val workspace = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-1", "Studio", "Pen", ConnectionRouteKind.PEN_RELAY),
            activeEnvironmentName = "Studio",
            accountInitial = "J",
            needsYouCount = 1,
            bots = emptyList(),
            threads = listOf(
                ThreadSummary(
                    id = "env-1::thr-run",
                    title = "Build Android Beta 20",
                    projectName = "goat",
                    environmentName = "Studio",
                    updatedRelativeLabel = "now",
                    isRunning = true,
                    environmentId = "env-1",
                    updatedEpochMs = nowMs - 10_000L,
                    threadStatus = ThreadListStatus.WORKING,
                ),
                ThreadSummary(
                    id = "env-1::thr-approve",
                    title = "Deploy release gate",
                    projectName = "goat",
                    environmentName = "Studio",
                    updatedRelativeLabel = "now",
                    needsAttention = true,
                    environmentId = "env-1",
                    updatedEpochMs = nowMs - 20_000L,
                    threadStatus = ThreadListStatus.APPROVAL,
                ),
                ThreadSummary(
                    id = "env-1::thr-archived",
                    title = "Old archived run",
                    projectName = "goat",
                    environmentName = "Studio",
                    updatedRelativeLabel = "2d",
                    isRunning = true,
                    isArchived = true,
                    environmentId = "env-1",
                    updatedEpochMs = nowMs - 5_000L,
                    threadStatus = ThreadListStatus.WORKING,
                ),
                ThreadSummary(
                    id = "env-1::thr-old-failed",
                    title = "Historical failure",
                    projectName = "goat",
                    environmentName = "Studio",
                    updatedRelativeLabel = "1d",
                    environmentId = "env-1",
                    updatedEpochMs = nowMs - AGENT_ACTIVITY_RECENT_END_MS - 60_000L,
                    threadStatus = ThreadListStatus.FAILED,
                ),
            ),
            inboxItems = listOf(
                InboxItem(
                    id = "req-1",
                    threadId = "thr-approve",
                    title = "Approve deploy",
                    summary = "Needs sign-off",
                    environmentName = "Studio",
                    kind = InboxItemKind.APPROVAL,
                    createdRelativeLabel = "now",
                    requiresAction = true,
                ),
            ),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary(
                    id = "env-1",
                    name = "Studio",
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = "wss://relay.goat.si",
                    isActive = true,
                    isOnline = true,
                ),
            ),
        )

        val widgetTheme = buildWidgetTheme(AppPreferences(), context, sdkInt = 34)
        val snapshot = buildAgentActivitySnapshot(workspace, nowEpochMs = nowMs, theme = widgetTheme)
        assertEquals(2, snapshot.activeCount)
        assertEquals(2, snapshot.activities.size)
        assertTrue("Historical failed thread must be excluded", snapshot.activities.none { it.threadId == "thr-old-failed" })
        assertEquals(AgentActivityPhase.WAITING_FOR_APPROVAL, snapshot.activities[0].phase)
        assertEquals("thr-approve", snapshot.activities[0].threadId)
        assertEquals(AgentActivityPhase.RUNNING, snapshot.activities[1].phase)
        assertTrue(snapshot.headline(nowMs).contains("2 active agents"))
        assertTrue(snapshot.headline(nowMs).contains("1 needs attention"))
        assertEquals("${BuildConfig.APP_SCHEME}://threads/env-1/thr-approve", snapshot.deepLinkUrl)

        // Historical failed threads must never surface when nowEpochMs = 0L either (P1-3).
        val zeroClockSnapshot = buildAgentActivitySnapshot(workspace, nowEpochMs = 0L)
        assertTrue(zeroClockSnapshot.activities.none { it.threadId == "thr-old-failed" })

        // JSON persistence round-trip preserves theme & projects stale expiry (P1-2).
        AgentActivityWidgetStore.saveSnapshot(context, snapshot)
        val restored = AgentActivityWidgetStore.loadSnapshot(context)
        assertNotNull(restored)
        assertEquals(2, restored!!.activities.size)
        assertEquals(widgetTheme, restored.theme)
        val staleNowMs = nowMs + AGENT_ACTIVITY_STALE_AFTER_MS + 1_000L
        val stale = restored.staleProjection(staleNowMs)
        assertEquals(0, stale.activeCount)
        assertTrue(stale.activities.all { it.phase == AgentActivityPhase.STALE })

        // RemoteViews inflation uses determinate ProgressBar (P2-3) & Live Update notification cancels when stale (P1-4).
        val views = AgentActivityWidgetProvider.buildRemoteViews(context, restored, nowEpochMs = nowMs)
        val inflated = views.apply(context, FrameLayout(context))
        assertNotNull(inflated)
        val normalBar = inflated.findViewById<ProgressBar>(R.id.widget_row_progress_normal)
        if (normalBar != null) {
            assertFalse("RemoteViews ProgressBar must not run indeterminate animation", normalBar.isIndeterminate)
        }

        val notifManager = context.getSystemService(NotificationManager::class.java)!!
        val liveNotif = AgentActivityLiveUpdateNotifier.buildNotification(context, snapshot, nowMs)
        assertEquals(Notification.VISIBILITY_PRIVATE, liveNotif.visibility)
        assertTrue((liveNotif.flags and Notification.FLAG_ONGOING_EVENT) != 0)
        assertEquals(Notification.CATEGORY_PROGRESS, liveNotif.category)
        assertNotNull(liveNotif.publicVersion)
        notifManager.notify(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID, liveNotif)
        assertNotNull(shadowOf(notifManager).getNotification(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID))
        // Background sync past stale deadline must cancel the ongoing notification (P1-4).
        GoatBackgroundSyncWorker.runDefaultBackgroundSync(context, nowEpochMs = staleNowMs)
        assertNull(
            "Stale ongoing Live Update notification must be cancelled on background refresh",
            shadowOf(notifManager).getNotification(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID),
        )

        // LiveVoiceForegroundService refuses start without RECORD_AUDIO and builds private FGS notification.
        assertFalse(LiveVoiceForegroundService.hasRecordAudioPermission(context))
        assertFalse(LiveVoiceForegroundService.start(context, "Voice session"))
        val voiceNotif = LiveVoiceForegroundService.buildNotification(context, "Live Voice with Studio")
        assertEquals(Notification.VISIBILITY_PRIVATE, voiceNotif.visibility)
        assertTrue((voiceNotif.flags and Notification.FLAG_ONGOING_EVENT) != 0)
        assertEquals(Notification.CATEGORY_CALL, voiceNotif.category)
        assertNotNull(voiceNotif.publicVersion)
    }

    // ---- U-P0-8 (Fold) & U-P2-3: Foldable Hinge Posture Awareness ----

    @Test
    fun u_p0_8_and_u_p2_3_foldObserverSanitizesDensityPrioritizesHingesAndPostureModifiersWork() {
        val flatFeature = FakeFoldingFeature(
            bounds = Rect(0, 0, 1000, 0),
            orientation = FoldingFeature.Orientation.VERTICAL,
            state = FoldingFeature.State.FLAT,
            isSeparating = false,
            occlusionType = FoldingFeature.OcclusionType.NONE,
        )
        val hingeFeature = FakeFoldingFeature(
            bounds = Rect(1200, 0, 1240, 1800),
            orientation = FoldingFeature.Orientation.VERTICAL,
            state = FoldingFeature.State.HALF_OPENED,
            isSeparating = true,
            occlusionType = FoldingFeature.OcclusionType.FULL,
        )
        val selected = selectPrimaryFoldingFeature(listOf(flatFeature, hingeFeature))
        assertEquals(hingeFeature, selected)

        // Invalid/zero density must not produce NaN/Infinity bounds.
        val safeFold = hingeFeature.toWindowFold(density = 0f)
        assertEquals(1200f, safeFold.bounds.x, 0f)
        assertEquals(40f, safeFold.bounds.width, 0f)
        assertEquals(FoldAxis.VERTICAL, safeFold.axis)
        assertTrue(safeFold.occluding)

        // AdaptiveWorkspaceController posture accessors & compact vertical fold avoidance modifier.
        val controller = AdaptiveWorkspaceController()
        assertEquals(FoldPosture.FLAT, controller.foldPosture)
        assertFalse(controller.isBookPosture)
        assertFalse(controller.isTabletopPosture)

        val compactBookPanes = deriveAdaptiveWorkspacePanes(
            AdaptiveWorkspaceInput(
                width = 560f,
                height = 720f,
                safeLeft = 0f,
                safeRight = 0f,
                safeTop = 24f,
                safeBottom = 16f,
                fold = WindowFold(FoldRect(270f, 0f, 20f, 720f), FoldAxis.VERTICAL, halfOpened = true, isSeparating = true, occluding = true),
                workspacePage = false,
                listPinned = true,
                sidebarPreferredVisible = true,
                composerEditing = false,
                softKeyboardVisible = false,
            ),
        )
        assertFalse(compactBookPanes.usesSplitView)
        assertEquals(FoldPosture.DUAL_SCREEN, compactBookPanes.posture)
        assertNotNull(compactBookPanes.separatingVerticalFold)
        assertTrue(Modifier.verticalFoldAvoidance(compactBookPanes.separatingVerticalFold, 560f) !== Modifier)
        assertTrue(Modifier.foldPostureAware(compactBookPanes, 560f) !== Modifier)
    }

    private class TestLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handle(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }

    private class FakeFoldingFeature(
        override val bounds: Rect,
        override val orientation: FoldingFeature.Orientation,
        override val state: FoldingFeature.State,
        override val isSeparating: Boolean,
        override val occlusionType: FoldingFeature.OcclusionType,
    ) : FoldingFeature
}
