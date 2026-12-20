package si.goat.mobile.ui.workspace

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.io.File
import java.time.Duration
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InMemoryFleetKeyValueStore
import si.goat.mobile.core.McpAppDocument
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.mcpapp.McpAppWebViewController
import si.goat.mobile.features.mcpapp.McpAppWebViewHost
import si.goat.mobile.features.richcontent.livehtml.LiveVisualSafeAreaInsets
import si.goat.mobile.features.richcontent.livehtml.LiveVisualWebViewSurface
import si.goat.mobile.features.richcontent.livehtml.MobileHtmlRenderTheme
import si.goat.mobile.features.richcontent.media.LockedDownSvgView
import si.goat.mobile.features.settingssuite.SettingsActions
import si.goat.mobile.features.settingssuite.SettingsLegalScreen
import si.goat.mobile.features.settingssuite.SettingsTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.ui.adaptive.AdaptiveWorkspaceLayout
import si.goat.mobile.ui.adaptive.rememberAdaptiveWorkspaceController
import si.goat.mobile.ui.components.goatDropShadow
import si.goat.mobile.ui.components.goatGlassHighlight
import si.goat.mobile.ui.features.inbox.InboxViewMode
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTokens

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PerfCReactivityQuiesceTest {

    private class TestLifecycleOwner(initial: Lifecycle.State = Lifecycle.State.RESUMED) : LifecycleOwner {
        val registry = LifecycleRegistry(this).apply { currentState = initial }
        override val lifecycle: Lifecycle get() = registry
    }

    private class SpyWorkspaceCoreClient(
        private val delegate: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by delegate {
        val mutableWorkspace = MutableStateFlow(delegate.workspace.value)
        override val workspace: StateFlow<WorkspaceSnapshot> get() = mutableWorkspace

        fun bumpWorkspace(frame: Int) {
            val current = mutableWorkspace.value
            val updatedThreads = current.threads.mapIndexed { idx, thread ->
                if (idx == 0) thread.copy(updatedRelativeLabel = "${frame}s ago") else thread
            }
            mutableWorkspace.value = current.copy(threads = updatedThreads)
        }
    }

    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun workspaceShellDoesNotRecomposeThreadDetailOrOccludedHomeOnBackgroundFrames() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val core = SpyWorkspaceCoreClient()
            val navState = GoatNavigationState()
            val holder = ViewModelProvider(activity)[WorkspaceTabViewModelsHolder::class.java]
            val navigator = holder.navigator(navState, core, true)
            val detailRecompositions = AtomicInteger(0)

            navigator.registry.unregister(GoatRouteName.Thread)
            navigator.registry.register(GoatRouteName.Thread) {
                detailRecompositions.incrementAndGet()
                Box(Modifier.size(100.dp))
            }

            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    GoatWorkspaceApp(
                        coreClient = core,
                        isPreviewDemoActive = true,
                        navigation = navState,
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))

            // Navigate to ThreadDetail over Home.
            assertTrue(
                navigator.selectDetail(
                    GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("host-mac-lan", "thread-m3b"))),
                ),
            )
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
            val baselineDetailRecompositions = detailRecompositions.get()
            assertTrue("ThreadDetail must mount at least once", baselineDetailRecompositions >= 1)

            // Root WorkspaceContent must not collect workspace, threadsState, or inboxQueue.
            val shellSrc = readMobileSource("ui/workspace/WorkspaceShell.kt")
            val contentFn = shellSrc.substringAfter("private fun WorkspaceContent(").substringBefore("\n@Composable")
            assertFalse(
                "WorkspaceContent root must not collect coreClient.workspace",
                contentFn.contains("coreClient.workspace.collectAsState"),
            )
            assertFalse(
                "WorkspaceContent root must not collect tabs.threads.uiState",
                contentFn.contains("tabs.threads.uiState.collectAsState"),
            )
            assertFalse(
                "WorkspaceContent root must not collect inboxQueue",
                contentFn.contains("inboxQueue") && contentFn.contains("collectAsState"),
            )

            // Emit 10 background workspace frames (unrelated thread updates).
            repeat(10) { frame ->
                core.bumpWorkspace(frame + 1)
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            }

            assertEquals(
                "Root WorkspaceShell must not recompose ThreadDetail on background workspace frames",
                baselineDetailRecompositions,
                detailRecompositions.get(),
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun goatNavigationHostClampsOccludedHomeToCreatedAndRestoresOnPop() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val navState = GoatNavigationState()
            val registry = GoatDestinationRegistry().apply {
                register(GoatRouteName.Settings) { Box(Modifier.size(100.dp)) }
                register(GoatRouteName.Pair) { Box(Modifier.size(100.dp)) }
            }
            val navigator = GoatNavigator(navState, registry)
            val pulseFlow = MutableStateFlow(0)
            var homeOwner: LifecycleOwner? = null
            var lastCollectedPulse = -1

            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    GoatNavigationHost(navigator = navigator) {
                        homeOwner = LocalLifecycleOwner.current
                        val pulse by pulseFlow.collectAsStateWithLifecycle()
                        lastCollectedPulse = pulse
                        Box(Modifier.size(40.dp))
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))
            assertNotNull("home() must mount with a LocalLifecycleOwner", homeOwner)
            assertEquals(Lifecycle.State.RESUMED, homeOwner!!.lifecycle.currentState)
            pulseFlow.value = 1
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
            assertEquals(1, lastCollectedPulse)

            // Push opaque Card route -> home() must clamp to CREATED and stop collecting.
            assertTrue(navigator.navigate(GoatRoute.Settings))
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
            assertEquals(
                "Occluded home() under Card must clamp lifecycle to CREATED",
                Lifecycle.State.CREATED,
                homeOwner!!.lifecycle.currentState,
            )

            pulseFlow.value = 2
            pulseFlow.value = 3
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            assertEquals(
                "Occluded home() must not collect lifecycle-aware flows while clamped to CREATED",
                1,
                lastCollectedPulse,
            )

            // Pop Card -> home() must restore to RESUMED and observe latest value.
            assertTrue(navigator.goBack())
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
            assertEquals(Lifecycle.State.RESUMED, homeOwner!!.lifecycle.currentState)
            assertEquals(3, lastCollectedPulse)

            // FormSheet alone over Home does not occlude Home below STARTED.
            assertTrue(navigator.navigate(GoatRoute.Pair()))
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))
            assertEquals(Lifecycle.State.RESUMED, homeOwner!!.lifecycle.currentState)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w1280dp-h900dp-land")
    fun adaptiveSplitHostClampsOccludedSplitHomeDetailToCreatedAndRestoresOnPop() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val navState = GoatNavigationState()
            val registry = GoatDestinationRegistry().apply {
                register(GoatRouteName.Settings) { Box(Modifier.size(100.dp)) }
            }
            val navigator = GoatNavigator(navState, registry)
            navigator.selectTab(WorkspaceTab.INBOX)
            val pulseFlow = MutableStateFlow(0)
            var homeDetailOwner: LifecycleOwner? = null
            var lastCollectedPulse = -1

            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    val adaptiveController = rememberAdaptiveWorkspaceController()
                    AdaptiveWorkspaceLayout(
                        navigator = navigator,
                        controller = adaptiveController,
                        inboxBadgeCount = 0,
                        hubConnected = true,
                        onStartNewTask = null,
                        sidebar = { Box(Modifier.size(40.dp)) },
                        homeContent = {
                            homeDetailOwner = LocalLifecycleOwner.current
                            val pulse by pulseFlow.collectAsStateWithLifecycle()
                            lastCollectedPulse = pulse
                            Box(Modifier.size(40.dp))
                        },
                        compactContent = { Box(Modifier.size(40.dp)) },
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))
            assertNotNull("SplitHomeDetail must have mounted in tablet layout", homeDetailOwner)
            assertEquals(Lifecycle.State.RESUMED, homeDetailOwner!!.lifecycle.currentState)

            pulseFlow.value = 1
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
            assertEquals(1, lastCollectedPulse)

            // Push detail card over SplitHomeDetail -> must clamp to CREATED and pause collection.
            assertTrue(navigator.navigate(GoatRoute.Settings))
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
            assertEquals(
                "Occluded SplitHomeDetail must clamp lifecycle to CREATED",
                Lifecycle.State.CREATED,
                homeDetailOwner!!.lifecycle.currentState,
            )

            pulseFlow.value = 5
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            assertEquals(
                "Occluded SplitHomeDetail must not collect flows while clamped to CREATED",
                1,
                lastCollectedPulse,
            )

            // Pop detail card -> restores to RESUMED and observes latest value.
            assertTrue(navigator.goBack())
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
            assertEquals(Lifecycle.State.RESUMED, homeDetailOwner!!.lifecycle.currentState)
            assertEquals(5, lastCollectedPulse)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun inboxAndLibraryViewModelsAreLazyWhileSubscribedAndHolderIsLazy() = runTest(StandardTestDispatcher()) {
        val core = SpyWorkspaceCoreClient()
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val testDispatcher = StandardTestDispatcher(testScheduler)

        // 0. Default computeDispatcher must be Dispatchers.Default (off Main.immediate).
        val defaultInbox = InboxViewModel(coreClient = core, scope = backgroundScope)
        val defaultLibrary = LibraryViewModel(
            coreClient = core,
            cutoverStateFlow = cutover,
            onRetryCutover = {},
            scope = backgroundScope,
        )
        assertEquals(Dispatchers.Default, defaultInbox.computeDispatcher)
        assertEquals(Dispatchers.Default, defaultLibrary.computeDispatcher)

        // 1. Constructing InboxViewModel & LibraryViewModel with zero collectors must NOT eagerly subscribe.
        val inboxVm = InboxViewModel(
            coreClient = core,
            scope = backgroundScope,
            computeDispatcher = testDispatcher,
        )
        val libraryVm = LibraryViewModel(
            coreClient = core,
            cutoverStateFlow = cutover,
            onRetryCutover = {},
            scope = backgroundScope,
            computeDispatcher = testDispatcher,
        )
        runCurrent()
        assertEquals(
            "InboxViewModel and LibraryViewModel must not eagerly subscribe to coreClient.workspace",
            0,
            core.mutableWorkspace.subscriptionCount.value,
        )

        // 2. Subscribing starts upstream; cancelling + advancing past 5_000ms stops upstream.
        val inboxJob = launch { inboxVm.uiState.collect {} }
        val libraryJob = launch { libraryVm.uiState.collect {} }
        runCurrent()
        assertTrue(
            "Active collectors must subscribe upstream",
            core.mutableWorkspace.subscriptionCount.value >= 2,
        )

        inboxJob.cancel()
        libraryJob.cancel()
        runCurrent()
        // Within 5s grace window subscriptions are still warm; after 5_000ms they must drop to 0.
        advanceTimeBy(5_100)
        runCurrent()
        assertEquals(
            "WhileSubscribed(5_000) must unsubscribe upstream after 5s with no collectors",
            0,
            core.mutableWorkspace.subscriptionCount.value,
        )

        // 3. Mutate local/workspace state BEFORE first collect and AFTER 5s timeout: first emission must be fresh.
        val freshInbox = InboxViewModel(
            coreClient = core,
            scope = backgroundScope,
            computeDispatcher = testDispatcher,
        )
        val freshLibrary = LibraryViewModel(
            coreClient = core,
            cutoverStateFlow = cutover,
            onRetryCutover = {},
            isPreviewDemoActive = false,
            scope = backgroundScope,
            computeDispatcher = testDispatcher,
        )
        freshInbox.setViewMode(InboxViewMode.FOCUS)
        freshLibrary.setPreviewDemoActive(true)
        assertEquals(InboxViewMode.FOCUS, freshInbox.uiState.value.viewMode)
        assertTrue(freshLibrary.uiState.value.isPreviewDemoActive)

        val inboxFirstEmissions = mutableListOf<InboxViewMode>()
        val libraryFirstEmissions = mutableListOf<Boolean>()
        val freshInboxJob = launch { freshInbox.uiState.collect { inboxFirstEmissions += it.viewMode } }
        val freshLibraryJob = launch { freshLibrary.uiState.collect { libraryFirstEmissions += it.isPreviewDemoActive } }
        runCurrent()
        assertEquals(
            "First collected Inbox emission must be fresh without replaying stale construction-time state",
            InboxViewMode.FOCUS,
            inboxFirstEmissions.first(),
        )
        assertEquals(
            "First collected Library emission must be fresh without replaying stale construction-time state",
            true,
            libraryFirstEmissions.first(),
        )
        assertEquals(InboxViewMode.FOCUS, freshInbox.uiState.value.viewMode)
        assertTrue(freshLibrary.uiState.value.isPreviewDemoActive)

        freshInboxJob.cancel()
        freshLibraryJob.cancel()
        runCurrent()
        advanceTimeBy(5_100)
        runCurrent()

        // Mutate while unsubscribed past the 5s timeout -> re-subscribe must emit updated state immediately.
        freshInbox.setViewMode(InboxViewMode.GROUPED)
        freshLibrary.setPreviewDemoActive(false)
        val inboxResubEmissions = mutableListOf<InboxViewMode>()
        val libraryResubEmissions = mutableListOf<Boolean>()
        val resubInboxJob = launch { freshInbox.uiState.collect { inboxResubEmissions += it.viewMode } }
        val resubLibraryJob = launch { freshLibrary.uiState.collect { libraryResubEmissions += it.isPreviewDemoActive } }
        runCurrent()
        assertEquals(
            "Post-5s re-subscribe Inbox emission must not replay pre-stop stale state",
            InboxViewMode.GROUPED,
            inboxResubEmissions.first(),
        )
        assertEquals(
            "Post-5s re-subscribe Library emission must not replay pre-stop stale state",
            false,
            libraryResubEmissions.first(),
        )
        resubInboxJob.cancel()
        resubLibraryJob.cancel()

        // 4. WorkspaceTabViewModelsHolder must not eagerly instantiate/subscribe unvisited tab VMs.
        val holderCore = SpyWorkspaceCoreClient()
        val holder = WorkspaceTabViewModelsHolder()
        val navState = GoatNavigationState()
        val navigator = holder.navigator(navState, holderCore, demo = true)
        val storage = InMemoryFleetKeyValueStore()
        val fleet = FleetSelectionStore(storage)
        val models = holder.models(holderCore, cutover, isPreviewDemoActive = true, navigator, storage, fleet)
        assertFalse("ThreadsViewModel must be lazy until visited", models.isThreadsInitialized)
        assertFalse("InboxViewModel must be lazy until visited", models.isInboxInitialized)
        assertFalse("LibraryViewModel must be lazy until visited", models.isLibraryInitialized)
        assertEquals(
            "WorkspaceTabViewModelsHolder.models() must not eagerly subscribe unvisited tabs on launch",
            0,
            holderCore.mutableWorkspace.subscriptionCount.value,
        )
    }

    @Test
    fun webViewHostsWireOnPauseAndOnResumeToLifecycle() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val owner = TestLifecycleOwner(Lifecycle.State.RESUMED)
        try {
            val activity = controller.get()
            val mcpController = McpAppWebViewController()

            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                        Box(Modifier.size(200.dp)) {
                            McpAppWebViewHost(
                                document = McpAppDocument(
                                    frameUrl = "https://example.com/app",
                                    allow = "",
                                    server = "demo",
                                ),
                                secret = "secret-1",
                                frameDomains = listOf("example.com"),
                                controller = mcpController,
                                onRelayEvent = {},
                                onPageLoaded = {},
                                onLoadError = {},
                                onRenderProcessGone = {},
                            )
                            LiveVisualWebViewSurface(
                                html = "<div>hello</div>",
                                isFinal = true,
                                title = "Chart",
                                theme = MobileHtmlRenderTheme(
                                    appearance = "light",
                                    mode = "light",
                                    highContrast = false,
                                    reducedMotion = false,
                                    fontScale = 1f,
                                    safeAreaInsets = LiveVisualSafeAreaInsets(),
                                    variables = emptyMap(),
                                ),
                                fullscreen = false,
                                compact = false,
                                visible = true,
                            )
                            SettingsLegalScreen(
                                actions = SettingsActions(
                                    canOpen = { true },
                                    open = {},
                                    back = {},
                                ),
                                documentUrl = "https://goat.si/legal",
                            )
                            LockedDownSvgView(
                                svgXml = "<svg viewBox='0 0 10 10'><circle cx='5' cy='5' r='4'/></svg>",
                                contentDescriptionText = "badge",
                                modifier = Modifier.size(32.dp),
                            )
                        }
                    }
                }
            }
            // Do not advance Choreographer across infinite CircularProgressIndicator animations;
            // initial composition + AndroidView factory already ran synchronously in setContent().
            val webViews = findAllWebViews(activity.window.decorView)
            assertEquals("Expected all 4 WebView hosts to mount", 4, webViews.size)

            // Pause lifecycle -> all 4 WebViews must receive onPause().
            owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE)
            webViews.forEachIndexed { idx, view ->
                assertTrue(
                    "WebView #$idx (${view.javaClass.simpleName}) must call onPause() on ON_PAUSE",
                    shadowOf(view).wasOnPauseCalled(),
                )
            }

            // Resume lifecycle -> all 4 WebViews must receive onResume().
            owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
            webViews.forEachIndexed { idx, view ->
                assertTrue(
                    "WebView #$idx (${view.javaClass.simpleName}) must call onResume() on ON_RESUME",
                    shadowOf(view).wasOnResumeCalled(),
                )
            }
        } finally {
            owner.registry.currentState = Lifecycle.State.DESTROYED
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun liveVisualWebViewResumesCleanlyAfterMountingWhilePausedOrHidden() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val owner = TestLifecycleOwner(Lifecycle.State.CREATED)
        try {
            val activity = controller.get()
            val theme = MobileHtmlRenderTheme(
                appearance = "light",
                mode = "light",
                highContrast = false,
                reducedMotion = false,
                fontScale = 1f,
                safeAreaInsets = LiveVisualSafeAreaInsets(),
                variables = emptyMap(),
            )
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                        Box(Modifier.size(200.dp)) {
                            LiveVisualWebViewSurface(
                                html = "<div>chart-a</div>",
                                isFinal = true,
                                title = "Initially Paused",
                                theme = theme,
                                fullscreen = false,
                                compact = false,
                                visible = true,
                            )
                            LiveVisualWebViewSurface(
                                html = "<div>chart-b</div>",
                                isFinal = true,
                                title = "Initially Hidden",
                                theme = theme,
                                fullscreen = false,
                                compact = false,
                                visible = false,
                            )
                        }
                    }
                }
            }
            val webViews = findAllWebViews(activity.window.decorView)
            assertEquals("Expected 2 LiveVisual WebViews", 2, webViews.size)
            val initiallyPausedView = webViews[0]
            val initiallyHiddenView = webViews[1]

            // Both mounted under CREATED -> both must have called onPause() on mount.
            assertTrue(
                "LiveVisualWebViewSurface mounted while CREATED must call onPause()",
                shadowOf(initiallyPausedView).wasOnPauseCalled(),
            )
            assertTrue(
                "LiveVisualWebViewSurface mounted while visible=false must call onPause()",
                shadowOf(initiallyHiddenView).wasOnPauseCalled(),
            )

            // Transition CREATED -> RESUMED: visible=true WebView must resume, visible=false must stay paused.
            owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_START)
            owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
            assertTrue(
                "LiveVisualWebViewSurface mounted while CREATED must call onResume() on ON_RESUME",
                shadowOf(initiallyPausedView).wasOnResumeCalled(),
            )
            assertFalse(
                "LiveVisualWebViewSurface with visible=false must NOT resume on ON_RESUME",
                shadowOf(initiallyHiddenView).wasOnResumeCalled(),
            )
        } finally {
            owner.registry.currentState = Lifecycle.State.DESTROYED
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun goatFloatingSurfaceCachesOutlineAndPaintAcrossRedrawsWithDrawWithCache() {
        val floatingSrc = readMobileSource("ui/components/GoatFloatingSurface.kt")
        assertTrue(
            "goatDropShadow and goatGlassHighlight must use drawWithCache",
            floatingSrc.contains("drawWithCache"),
        )
        assertFalse(
            "goatDropShadow and goatGlassHighlight must not allocate per-frame inside drawBehind",
            floatingSrc.contains("drawBehind {"),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            var shadowOutlines = 0
            var highlightOutlines = 0
            val shadowShape = object : Shape {
                override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline {
                    shadowOutlines++
                    return RoundedCornerShape(20.dp).createOutline(size, layoutDirection, density)
                }
            }
            val highlightShape = object : Shape {
                override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline {
                    highlightOutlines++
                    return RoundedCornerShape(20.dp).createOutline(size, layoutDirection, density)
                }
            }
            var drawTick by mutableIntStateOf(0)

            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    // Force draw-only invalidation on parent while box size/shape stays constant.
                    val tick = drawTick
                    Box(
                        Modifier
                            .size(120.dp)
                            .goatDropShadow(
                                shape = shadowShape,
                                color = Color.Black.copy(alpha = 0.12f),
                                radius = 12.dp,
                                offsetY = 4.dp,
                            )
                            .goatGlassHighlight(GoatTokens.LightColors, highlightShape),
                    ) {
                        Box(Modifier.size((10 + tick % 2).dp))
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val initialShadowOutlines = shadowOutlines
            val initialHighlightOutlines = highlightOutlines

            // Force 5 full invalidates + draws at the exact same dimensions.
            repeat(5) { idx ->
                drawTick = idx + 1
                activity.window.decorView.invalidate()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            }

            assertEquals(
                "goatDropShadow must cache outline across redraws at unchanged size",
                initialShadowOutlines,
                shadowOutlines,
            )
            assertEquals(
                "goatGlassHighlight must cache outline across redraws at unchanged size",
                initialHighlightOutlines,
                highlightOutlines,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun nonOverlappingFeatureScreensUseCollectAsStateWithLifecycle() {
        val featuresRoot = resolveMobileMainDir("features")
        val excludedPerfFOwned = setOf("MediaStudioScreen.kt")
        val offending = mutableListOf<String>()
        featuresRoot.walkTopDown()
            .filter { it.isFile && it.extension == "kt" && it.name !in excludedPerfFOwned }
            .forEach { file ->
                val text = file.readText()
                if (Regex("""\.collectAsState\s*\(""").containsMatchIn(text)) {
                    offending += file.relativeTo(featuresRoot).path
                }
            }
        assertEquals(
            "All non-overlapping features/* screens must use collectAsStateWithLifecycle()",
            emptyList<String>(),
            offending.sorted(),
        )
    }

    private fun findAllWebViews(root: View): List<WebView> {
        val out = mutableListOf<WebView>()
        fun walk(view: View) {
            if (view is WebView) out += view
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(root)
        return out
    }

    private fun resolveMobileMainDir(subpath: String): File {
        val rel = "src/main/java/si/goat/mobile/$subpath"
        return listOf(File(rel), File("app/$rel"), File("apps/mobile-android/app/$rel"))
            .firstOrNull { it.exists() }
            ?: error("missing $rel")
    }

    private fun readMobileSource(relativeUnderMobile: String): String =
        resolveMobileMainDir(relativeUnderMobile).readText()
}
