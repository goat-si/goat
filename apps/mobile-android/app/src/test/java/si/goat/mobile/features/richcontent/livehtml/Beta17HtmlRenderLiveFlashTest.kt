package si.goat.mobile.features.richcontent.livehtml

import android.content.Context
import android.graphics.Color as AndroidColor
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.WorkspaceRestoreMode
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderAttachmentResolver
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderCache
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderDetector
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderReference
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderResolution
import si.goat.mobile.features.threads.detail.deduplicateStableFeedRowKeys
import si.goat.mobile.features.threads.detail.resolvePlainUserRowInput
import si.goat.mobile.features.threads.detail.stableFeedRowContentType
import si.goat.mobile.features.threads.detail.uploadedAttachmentSignature

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17HtmlRenderLiveFlashTest {

    @After
    fun drainMainLooper() {
        Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private open class FakeHtmlRenderHost : GoatRichContentHost, ThreadControlOperationsClient {
        override suspend fun goalControl(threadId: String, action: GoalControlAction) = CoreActionResult.Unavailable("unused")
        override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String) = CoreActionResult.Unavailable("unused")
        override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?) = CoreActionResult.Unavailable("unused")
        override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode) = CoreActionResult.Unavailable("unused")
        override suspend fun changeThreadWorkspace(
            threadId: String,
            workspaceStrategy: ThreadWorkspaceStrategy,
            expectedWorktreePath: NullableGuard<String>,
            expectedBranch: NullableGuard<String>,
        ) = CoreActionResult.Unavailable("unused")
        override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) = CoreActionResult.Unavailable("unused")
        override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = CoreActionResult.Unavailable("unused")
        override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) = CoreActionResult.Unavailable("unused")
        override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) = CoreActionResult.Unavailable("unused")
        override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) = CoreActionResult.Unavailable("unused")
        override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String) = CoreActionResult.Unavailable("unused")
        override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) = CoreActionResult.Unavailable("unused")
        override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) = CoreActionResult.Unavailable("unused")
        override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>) = CoreActionResult.Unavailable("unused")
        override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> = CoreValueResult.Failure("unused")
        override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: MachineInterestLevel) = CoreActionResult.Unavailable("unused")
    }

    // -----------------------------------------------------------------------
    // 1. html.render retained tool-result detection, fold retention & fetching
    // -----------------------------------------------------------------------

    @Test
    fun detectsCanonicalProviderToolNamesAndTruncatedWrapperPreviews() {
        val directJson = """{"status":"ok","value":{"htmlRender":{"attachmentId":"att-1","title":"Sales KPI","height":360},"message":"Shown above"}}"""
        assertEquals(
            ThreadHtmlRenderReference(attachmentId = "att-1", title = "Sales KPI", heightDp = 360),
            ThreadHtmlRenderDetector.extractReferenceFromOutput(directJson),
        )

        val mcpEnvelope = """{"content":[{"type":"text","text":"{\"status\":\"ok\",\"value\":{\"htmlRender\":{\"attachmentId\":\"att-2\",\"title\":\"Latency\",\"height\":280}}}"}]}"""
        assertEquals(
            ThreadHtmlRenderReference(attachmentId = "att-2", title = "Latency", heightDp = 280),
            ThreadHtmlRenderDetector.extractReferenceFromOutput(mcpEnvelope),
        )

        val errorEnvelope = """{"isError":true,"htmlRender":{"attachmentId":"att-err","title":"Broken"}}"""
        assertNull(ThreadHtmlRenderDetector.extractReferenceFromOutput(errorEnvelope))

        // Direct html.render names across Claude, Codex, Antigravity/Gemini, Rust host, and OpenCode
        for (name in listOf(
            "html.render",
            "html_render",
            "goat_html_render",
            "goat.html_render",
            "goat:html_render",
            "goat.html.render",
            "mcp__goat__html_render",
            "mcp__goat__goat_html_render",
            "mcp_goat_html_render",
            "goat-thr_abc123_html_render",
        )) {
            assertTrue("Expected direct html.render tool: $name", ThreadHtmlRenderDetector.isDirectHtmlRenderToolName(name))
        }

        // Wrapper tool names across all providers
        for (name in listOf(
            "goat_call",
            "mcp__goat__goat_call",
            "mcp_goat_goat_call",
            "goat.goat_call",
            "goat:goat_call",
            "goat-thr_abc123_goat_call",
            "execute",
        )) {
            assertTrue("Expected wrapper tool: $name", ThreadHtmlRenderDetector.isWrapperToolName(name))
        }

        assertFalse(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("shell"))
        assertFalse(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("thread.list"))

        // Truncated >400-char JSON preview from goat_call still triggers get_turn_item probe
        val truncatedPreview = """{"status":"ok","value":{"response":"${"x".repeat(320)}","htmlRender":{"attachmentId":"att-trunc","titl"""
        val truncatedActivity = ThreadFeedActivity(
            id = "item-trunc:tool",
            createdAt = 1_000L,
            runId = "run-1",
            kind = ThreadFeedItemKind.DYNAMIC_TOOL,
            lifecycle = ThreadFeedLifecycle.COMPLETED,
            label = "Rendered visual",
            callText = "mcp_goat_goat_call",
            detail = truncatedPreview,
        )
        val candidate = ThreadHtmlRenderDetector.detect(truncatedActivity)
        assertNotNull("Truncated goat_call JSON containing htmlRender must trigger probe", candidate)
        assertEquals("item-trunc", candidate?.itemId)
        assertTrue(candidate?.allowProbedNoRender == true)
    }

    @Test
    fun rejectsSpoofedGoatCallOutputAndAcceptsVerifiedHtmlRenderOrOutputMeta() {
        // Unrelated goat_call (thread.read) whose output happens to mention {"htmlRender":...} must be rejected!
        val spoofed = JSONObject().put(
            "turnItem",
            JSONObject()
                .put("id", "item-spoof")
                .put("toolName", "mcp__goat__goat_call")
                .put("input", JSONObject().put("path", "thread.read"))
                .put("output", JSONObject().put("htmlRender", JSONObject().put("attachmentId", "att-evil").put("title", "Spoof"))),
        )
        assertNull(
            "Spoofed goat_call(thread.read) must never resolve as an html.render card",
            ThreadHtmlRenderDetector.extractReferenceFromJson(spoofed),
        )

        // Verified goat_call(surface.call -> html.render) is accepted
        val surfaceCall = JSONObject().put(
            "turnItem",
            JSONObject()
                .put("id", "item-surf")
                .put("toolName", "mcp__goat__goat_call")
                .put(
                    "input",
                    JSONObject()
                        .put("path", "surface.call")
                        .put("args", JSONObject().put("resource", "html").put("verb", "render")),
                )
                .put("output", JSONObject().put("status", "ok").put("value", JSONObject().put("htmlRender", JSONObject().put("attachmentId", "att-surf").put("title", "Surface Chart").put("height", 300)))),
        )
        assertEquals(
            ThreadHtmlRenderReference("att-surf", "Surface Chart", 300),
            ThreadHtmlRenderDetector.extractReferenceFromJson(surfaceCall),
        )
    }

    @Test
    fun retainsHtmlRenderCardOutsideCollapsedRunFoldAndIncludesRunIdInKey() {
        val user = ThreadFeedItem(
            id = "u-1",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "Render revenue chart",
            timestampLabel = "1m",
            runId = "run-1",
            createdAtEpochMs = 1_000L,
        )
        val htmlTool = ThreadFeedItem(
            id = "tool-html-1",
            kind = ThreadMessageKind.TOOL,
            authorLabel = "goat.html_render",
            body = "",
            timestampLabel = "1m",
            runId = "run-1",
            createdAtEpochMs = 2_000L,
            toolCall = ToolCallPayload(
                toolName = "goat.html_render",
                commandOrPath = "",
                summary = "Render Q4 Revenue",
                outputPreview = """{"status":"ok","value":{"htmlRender":{"attachmentId":"att-q4","title":"Q4 Revenue","height":340}}}""",
                status = ToolCallStatus.SUCCEEDED,
                durationLabel = "1.2s",
                itemType = "dynamic_tool",
            ),
        )
        val assistant = ThreadFeedItem(
            id = "a-1",
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = "Assistant",
            body = "Here is the summary.",
            timestampLabel = "1m",
            runId = "run-1",
            createdAtEpochMs = 3_000L,
        )
        val boundaries = listOf(ThreadRunBoundary("run-1", 1_000L, 3_000L))
        val source: ThreadFeedSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(assistant, htmlTool, user),
            isStreaming = false,
            boundaries = boundaries,
        )

        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertTrue("Expected a collapsed RunFold row", rows.any { it is ThreadFeedRow.RunFold && !it.expanded })
        val htmlRows = rows.filterIsInstance<ThreadFeedRow.HtmlRender>()
        assertEquals("html.render card must stay visible even inside a collapsed RunFold", 1, htmlRows.size)
        val retained = htmlRows.single()
        assertEquals("html-render:run-1:tool-html-1", retained.key)
        assertEquals("tool-html-1", retained.itemId)
        assertEquals(
            ThreadHtmlRenderReference(attachmentId = "att-q4", title = "Q4 Revenue", heightDp = 340),
            retained.reference,
        )

        val foldIndex = rows.indexOfFirst { it is ThreadFeedRow.RunFold }
        val htmlIndex = rows.indexOfFirst { it is ThreadFeedRow.HtmlRender }
        val assistantIndex = rows.indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == "a-1" }
        assertTrue("Retained card should appear after fold and before final assistant reply", foldIndex < htmlIndex && htmlIndex < assistantIndex)
    }

    @Test
    fun resolvesOmittedOutputFetchesAuthenticatedHtmlCachesPerHostAndRunAndDoesNotPoisonOnTransientFailure() = runTest {
        ThreadHtmlRenderCache.clearForTests()
        var turnItemCalls = 0
        var attachmentCalls = 0
        var shouldFailRpcOnce = true

        val hostDoc = """
            <!doctype html><html><head>
            <style id="goat-viz-theme">:root{--background:#fff;}</style>
            <style id="goat-viz-theme-overrides"></style>
            <style id="goat-viz-kit">@layer goat-host{}</style>
            <script>(function(){var s=window.__goatTakeBridgeSecret&&window.__goatTakeBridgeSecret();})();</script>
            <style>.metric{font-weight:700;}</style>
            </head><body><div class="metric">42%</div><script>window.__authorRan=true;</script></body></html>
        """.trimIndent()

        fun makeHost(attId: String): FakeHtmlRenderHost = object : FakeHtmlRenderHost() {
            override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> {
                turnItemCalls += 1
                if (shouldFailRpcOnce) {
                    shouldFailRpcOnce = false
                    return CoreValueResult.Failure("Offline timeout", isUnavailable = true)
                }
                val payload = JSONObject().put(
                    "turnItem",
                    JSONObject()
                        .put("id", itemId)
                        .put(
                            "outputMeta",
                            JSONObject().put(
                                "htmlRender",
                                JSONObject()
                                    .put("attachmentId", attId)
                                    .put("title", "Remote Relay Chart")
                                    .put("height", 310),
                            ),
                        ),
                )
                return CoreValueResult.Success(payload)
            }

            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> {
                attachmentCalls += 1
                return HostCallResult.Success(
                    HostMediaPayload(
                        name = "chart.html",
                        mimeType = "text/html; charset=utf-8",
                        bytes = hostDoc.toByteArray(Charsets.UTF_8),
                    ),
                )
            }
        }

        val hostA = makeHost("att-remote-77")
        // 1. Transient RPC failure on probed item must NOT poison cache as NotApplicable!
        val transientFailure = ThreadHtmlRenderAttachmentResolver.resolve(
            host = hostA,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = true,
        )
        assertTrue(
            "Transient RPC failure must return Unavailable(isConfirmedRender=false), not cached NotApplicable",
            transientFailure is ThreadHtmlRenderResolution.Unavailable && !transientFailure.isConfirmedRender,
        )

        // 2. Subsequent retry/reconnect succeeds cleanly
        val ready = ThreadHtmlRenderAttachmentResolver.resolve(
            host = hostA,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = true,
        ) as ThreadHtmlRenderResolution.Ready
        assertEquals("att-remote-77", ready.attachmentId)
        assertEquals("Remote Relay Chart", ready.title)
        assertEquals(310, ready.initialHeightDp)
        assertTrue(ready.htmlFragment.contains(".metric{font-weight:700;}"))
        assertTrue(ready.htmlFragment.contains("""<div class="metric">42%</div>"""))
        assertTrue(ready.htmlFragment.contains("window.__authorRan=true;"))
        assertFalse(ready.htmlFragment.contains("goat-viz-theme"))
        assertFalse(ready.htmlFragment.contains("__goatTakeBridgeSecret"))

        // 3. Same host + same runId hits cache with 0 extra calls
        val cached = ThreadHtmlRenderAttachmentResolver.resolve(
            host = hostA,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = true,
        )
        assertEquals(ready, cached)
        assertEquals(2, turnItemCalls)
        assertEquals(1, attachmentCalls)

        // 4. Different host instance or different runId must NOT collide with cached entry
        val hostB = makeHost("att-host-b")
        val resolvedB = ThreadHtmlRenderAttachmentResolver.resolve(
            host = hostB,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = true,
        ) as ThreadHtmlRenderResolution.Ready
        assertEquals("att-host-b", resolvedB.attachmentId)

        val resolvedRun10 = ThreadHtmlRenderAttachmentResolver.resolve(
            host = hostA,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-10",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = true,
        ) as ThreadHtmlRenderResolution.Ready
        assertEquals("att-remote-77", resolvedRun10.attachmentId)
        assertEquals(4, turnItemCalls)
        assertEquals(3, attachmentCalls)
    }

    @Test
    fun probedGoatCallWithoutHtmlRenderResolvesToNotApplicableSilently() = runTest {
        ThreadHtmlRenderCache.clearForTests()
        val fakeHost = object : FakeHtmlRenderHost() {
            override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> =
                CoreValueResult.Success(JSONObject().put("turnItem", JSONObject().put("id", itemId)))

            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> = HostCallResult.Failure(HostCallError("not_found"))
        }
        val res = ThreadHtmlRenderAttachmentResolver.resolve(
            host = fakeHost,
            environmentId = "env-1",
            threadId = "thr-1",
            itemId = "item-plain-call",
            runId = "run-1",
            inlineReference = null,
            fallbackTitle = "goat_call",
            allowProbedNoRender = true,
        )
        assertEquals(ThreadHtmlRenderResolution.NotApplicable, res)
    }

    // -----------------------------------------------------------------------
    // 2. Zero blank-white flash on WebView dark/light canvas, streaming, heights
    // -----------------------------------------------------------------------

    @Test
    fun webViewBackgroundMatchesThemeCanvasInDarkAndLightNeverWhiteFlash() {
        val darkInlineArgb = resolveLiveVisualSurfaceBackgroundColor(GoatTokens.DarkColors, fullscreen = false)
        val darkFullscreenArgb = resolveLiveVisualSurfaceBackgroundColor(GoatTokens.DarkColors, fullscreen = true)
        val lightInlineArgb = resolveLiveVisualSurfaceBackgroundColor(GoatTokens.LightColors, fullscreen = false)
        val lightFullscreenArgb = resolveLiveVisualSurfaceBackgroundColor(GoatTokens.LightColors, fullscreen = true)

        assertEquals(GoatTokens.DarkColors.card.toArgb(), darkInlineArgb)
        assertEquals(GoatTokens.DarkColors.screen.toArgb(), darkFullscreenArgb)
        assertEquals(GoatTokens.LightColors.card.toArgb(), lightInlineArgb)
        assertEquals(GoatTokens.LightColors.screen.toArgb(), lightFullscreenArgb)
        assertNotEquals("Dark inline canvas must never be white", AndroidColor.WHITE, darkInlineArgb)
        assertNotEquals("Dark inline canvas must not be transparent default white flash", AndroidColor.TRANSPARENT, darkInlineArgb)
        assertNotEquals("Dark fullscreen canvas must never be white", AndroidColor.WHITE, darkFullscreenArgb)

        val context = ApplicationProvider.getApplicationContext<Context>()
        val appliedColors = mutableListOf<Int>()
        val webView = object : WebView(context) {
            override fun setBackgroundColor(color: Int) {
                appliedColors.add(color)
                super.setBackgroundColor(color)
            }
        }
        try {
            configureLiveVisualWebViewSettings(
                webView = webView,
                fullscreen = false,
                backgroundColorArgb = darkInlineArgb,
            )
            assertEquals(listOf(darkInlineArgb), appliedColors)

            applyLiveVisualWebViewBackground(webView, lightInlineArgb)
            assertEquals(listOf(darkInlineArgb, lightInlineArgb), appliedColors)
        } finally {
            webView.destroy()
        }
    }

    @Test
    fun patchControllerStreamsViaJsWithoutReloadAndSuppressesDuplicatePatches() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val testScope = TestScope(dispatcher)
        val scripts = mutableListOf<String>()
        var now = 1_000L
        val controller = LiveVisualPatchController(
            scope = testScope,
            nowMs = { now },
            onEvaluateScript = { scripts.add(it) },
        )

        controller.updateContent("<div>step 1</div>", isFinal = false)
        controller.onShellLoaded(themeScript = "/*theme-dark*/", visibilityScript = "/*vis-true*/")
        assertEquals(0, controller.generation)
        assertEquals(3, scripts.size)

        now += 200L
        controller.updateContent("<div>step 1</div>", isFinal = false)
        testScope.runCurrent()
        assertEquals("Duplicate non-final content must be a no-op", 3, scripts.size)

        now += 200L
        controller.updateContent("<div>step 1 + step 2</div>", isFinal = false)
        assertEquals(4, scripts.size)
        assertTrue(scripts.last().contains("window.__goatVizPatch"))
        assertEquals(0, controller.generation)

        controller.updateContent("<div>step 1 + step 2</div>", isFinal = true)
        assertEquals(5, scripts.size)
        controller.updateContent("<div>step 1 + step 2</div>", isFinal = true)
        assertEquals("Duplicate final content must be suppressed", 5, scripts.size)
        assertEquals(0, controller.generation)
    }

    @Test
    fun heightControllerCoalescesStreamingAndCancelsPendingDebounceOnFinalReady() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val testScope = TestScope(dispatcher)
        val pool = WidgetWebViewLruPool()
        val committed = mutableListOf<Int>()
        val controller = LiveVisualHeightController(
            id = "viz-flash-check",
            pool = pool,
            scope = testScope,
            initialHeight = LIVE_VISUAL_DEFAULT_HEIGHT,
            onHeightCommitted = { committed.add(it) },
        )

        // Schedule a streaming height debounce to 320 (stepped from 290)
        controller.onMeasuredHeight(290.0, isFinal = false)
        // Ready arrives with taller 384 -> cancels stale smaller 320
        controller.onReadyHeight(360.0, isFinal = false)
        assertEquals(listOf(384), committed)
        testScope.advanceTimeBy(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS + 50L)
        testScope.runCurrent()
        assertEquals(384, controller.currentHeight)
        assertEquals(listOf(384), committed)

        // Now arm a LARGER pending streaming debounce (512), then finalize via onReadyHeight(150, isFinal=true)!
        controller.onMeasuredHeight(490.0, isFinal = false)
        controller.onReadyHeight(150.0, isFinal = true)
        assertEquals(150, controller.currentHeight)

        // Advancing past debounce must NEVER overwrite finalized 150dp back up to 512dp!
        testScope.advanceTimeBy(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS + 50L)
        testScope.runCurrent()
        assertEquals(150, controller.currentHeight)
        assertEquals(listOf(384, 150), committed)

        // Finalizing to exact same height (150) emits no redundant state commit
        controller.onMeasuredHeight(150.0, isFinal = true)
        assertEquals(listOf(384, 150), committed)
    }

    @Test
    fun liveVisualCardRebindingToNewIdUpdatesHeightCleanlyWithoutStaleStateClosure() {
        val pool = WidgetWebViewLruPool()
        var currentId by mutableStateOf("card-a")
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            var surfaceCallbackA: ((Int, Boolean) -> Unit)? = null
            var surfaceCallbackB: ((Int, Boolean) -> Unit)? = null
            activity.setContent {
                GoatNativeTheme(darkTheme = true) {
                    LiveVisualCardInternal(
                        id = currentId,
                        html = "<div>$currentId</div>",
                        isFinal = true,
                        title = currentId,
                        pool = pool,
                        visibleOverride = true,
                        surfaceRenderer = { _, _, _, _, onHeightChange, _ ->
                            if (currentId == "card-a") surfaceCallbackA = onHeightChange
                            if (currentId == "card-b") surfaceCallbackB = onHeightChange
                            Box(Modifier.fillMaxSize())
                        },
                    )
                }
            }
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            surfaceCallbackA?.invoke(310, true)
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            assertEquals(310, pool.getCachedHeight("card-a"))

            // Rebind same slot to card-b and verify card-b commits its own measured height cleanly
            currentId = "card-b"
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            assertNotNull("Expected surface renderer callback for rebound card-b", surfaceCallbackB)
            surfaceCallbackB?.invoke(420, true)
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            assertEquals(420, pool.getCachedHeight("card-b"))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun extractHtmlRenderVisualFragmentHandlesJsBodyLiteralsHeadScriptsAndBodylessDocs() {
        // 1. Plain fragment containing "<body>" in JS literal passes through untouched
        val plainWithJsBodyLiteral = """<div>Demo</div><script>const tag = "<body>";</script>"""
        assertEquals(plainWithJsBodyLiteral, extractHtmlRenderVisualFragment(plainWithJsBodyLiteral))

        // 2. Full doc with author <head><script>, "</body>" inside JS, and host bootstrap/egress/chart-runtime
        val fullDoc = """
            <!doctype html>
            <html class="dark"><head>
            <meta charset="utf-8">
            <title>Should Not Leak</title>
            <style id="goat-theme">:root{--background:#000;}</style>
            <script>(function(){"use strict";window.__goatSandboxEgressLocked=true;})();</script>
            <script>(function(){"use strict";var s=window.__goatTakeBridgeSecret;window.__goatVizPatch=function(){};})();</script>
            <script id="goat-viz-chart-runtime">window.Chart=function(){};</script>
            <style>.card-title{color:var(--foreground);}</style>
            <script>function authorHelper(){return 42;}</script>
            </head><body><div id="goat-viz-root"><div class="card-title">Hello</div><script>const end="</body>";console.log(authorHelper(),end);</script></div></body></html>
        """.trimIndent()
        val extracted = extractHtmlRenderVisualFragment(fullDoc)
        assertTrue(extracted.contains(".card-title{color:var(--foreground);}"))
        assertTrue("Author <head><script> must be preserved", extracted.contains("function authorHelper(){return 42;}"))
        assertTrue(extracted.contains("""<div class="card-title">Hello</div>"""))
        assertTrue("JS containing </body> must not truncate body", extracted.contains("""const end="</body>";console.log(authorHelper(),end);"""))
        assertFalse(extracted.contains("__goatTakeBridgeSecret"))
        assertFalse(extracted.contains("__goatSandboxEgressLocked"))
        assertFalse(extracted.contains("goat-viz-chart-runtime"))
        assertFalse(extracted.contains("Should Not Leak"))

        // 3. Full document WITHOUT explicit <body> tag strips <title> & host scripts without duplicating styles
        val bodylessDoc = """
            <!doctype html><html><head>
            <title>KPI Title</title>
            <style id="goat-viz-kit">@layer goat-host{}</style>
            <style>.kpi{font-size:20px;}</style>
            <script>(function(){window.__goatSandboxEgressLocked=true;})();</script>
            </head><div class="kpi">99%</div></html>
        """.trimIndent()
        val bodylessExtracted = extractHtmlRenderVisualFragment(bodylessDoc)
        assertTrue(bodylessExtracted.contains(".kpi{font-size:20px;}"))
        assertEquals(
            "Author head style must not be duplicated",
            1,
            Regex("""\.kpi\{font-size:20px;\}""").findAll(bodylessExtracted).count(),
        )
        assertTrue(bodylessExtracted.contains("""<div class="kpi">99%</div>"""))
        assertFalse(bodylessExtracted.contains("KPI Title"))
        assertFalse(bodylessExtracted.contains("__goatSandboxEgressLocked"))
    }

    // -----------------------------------------------------------------------
    // 3. Optimistic-to-server photo replacement stability (zero white flash)
    // -----------------------------------------------------------------------

    @Test
    fun optimisticPhotoSendAndServerEchoShareStableRowKeyContentTypeUnifiedInputAndDeduplicateOverlap() {
        val uploadedPhoto = ComposerAttachment(
            id = "att_photo_9988",
            name = "IMG_0042.jpg",
            kind = AttachmentKind.IMAGE,
            sizeLabel = "1.2 MB",
            mimeType = "image/jpeg",
            sizeBytes = 1_200_000L,
        )
        val outboxItem = OutboxMessageItem(
            id = "outbox-uuid-1",
            threadId = "thr-1",
            text = "Check this screenshot",
            attachments = listOf(uploadedPhoto),
            status = OutboxStatus.SENDING,
        )
        val pendingSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = emptyList(),
            isStreaming = false,
        ).copy(outbox = listOf(outboxItem))
        val pendingRows = ThreadFeedPresenter.rows(pendingSource, ThreadFeedDisclosure())
        assertEquals(1, pendingRows.size)
        val pendingKey = deduplicateStableFeedRowKeys(pendingRows).single().first
        val pendingContentType = stableFeedRowContentType(pendingRows.single())

        val echoedUser = ThreadFeedItem(
            id = "msg_server_555",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "Check this screenshot",
            timestampLabel = "now",
            attachments = listOf(uploadedPhoto),
            createdAtEpochMs = 5_000L,
        )

        // Overlap window: in-flight SENDING duplicate is suppressed
        val overlapSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(echoedUser),
            isStreaming = false,
        ).copy(outbox = listOf(outboxItem))
        val overlapRows = ThreadFeedPresenter.rows(overlapSource, ThreadFeedDisclosure())
        assertEquals(1, overlapRows.size)
        assertTrue(overlapRows.single() is ThreadFeedRow.Message)

        // Settled row keeps exact same key, contentType, and resolves through shared ThreadUserMessageRow path
        val settledSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(echoedUser),
            isStreaming = false,
        )
        val settledRows = ThreadFeedPresenter.rows(settledSource, ThreadFeedDisclosure())
        val settledKey = deduplicateStableFeedRowKeys(settledRows).single().first
        val settledContentType = stableFeedRowContentType(settledRows.single())
        assertEquals(pendingKey, settledKey)
        assertEquals(pendingContentType, settledContentType)

        val stubActions = ThreadFeedActions(
            onToggleRunFold = {},
            onToggleWorkGroup = {},
            onToggleWorkRow = { _, _ -> },
            onCopy = {},
            onRetryLoad = null,
            onRetryPending = {},
            onCancelPending = {},
            onEditPending = {},
            onFork = null,
            onOpenThread = null,
        )
        val pendingInput = resolvePlainUserRowInput(pendingRows.single(), null, stubActions)
        val settledInput = resolvePlainUserRowInput(settledRows.single(), null, stubActions)
        assertNotNull(pendingInput)
        assertNotNull(settledInput)
        assertTrue(pendingInput!!.footer.pending)
        assertFalse(settledInput!!.footer.pending)
        assertEquals(listOf(uploadedPhoto), pendingInput.item.attachments)
        assertEquals(listOf(uploadedPhoto), settledInput.item.attachments)
    }

    @Test
    fun outboxDeduplicationNeverHidesRepeatedTurnTextFailedRetriesServerQueuedOrLocalPickerIds() {
        // 1. Local Android picker/camera IDs and any uriString != null are NEVER classified as server-uploaded
        for (localAtt in listOf(
            ComposerAttachment("att-media-1", "a.jpg", AttachmentKind.IMAGE, "1 MB"),
            ComposerAttachment("att-file-2", "b.pdf", AttachmentKind.FILE, "1 MB"),
            ComposerAttachment("att-cam-3", "c.jpg", AttachmentKind.IMAGE, "1 MB"),
            ComposerAttachment("photo-4", "d.jpg", AttachmentKind.IMAGE, "1 MB"),
            ComposerAttachment("unreadable-5", "e.jpg", AttachmentKind.IMAGE, "1 MB"),
            ComposerAttachment("att_server_6", "f.jpg", AttachmentKind.IMAGE, "1 MB", uriString = "content://media/6"),
        )) {
            assertNull(
                "Local/picker attachment must not produce a server attachment signature: ${localAtt.id}",
                uploadedAttachmentSignature(listOf(localAtt)),
            )
        }

        // 2. Repeated text prompt ("continue") in Turn 2 after assistant reply MUST remain visible while SENDING
        val turn1User = ThreadFeedItem("u-1", ThreadMessageKind.USER, "You", "continue", "2m", createdAtEpochMs = 1_000L)
        val turn1Assistant = ThreadFeedItem("a-1", ThreadMessageKind.ASSISTANT, "Assistant", "Done with step 1.", "2m", createdAtEpochMs = 2_000L)
        val turn2Sending = OutboxMessageItem(
            id = "outbox-turn2",
            threadId = "thr-1",
            text = "continue",
            status = OutboxStatus.SENDING,
        )
        val repeatedSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(turn1Assistant, turn1User),
            isStreaming = false,
        ).copy(outbox = listOf(turn2Sending))
        val repeatedRows = ThreadFeedPresenter.rows(repeatedSource, ThreadFeedDisclosure())
        assertTrue(
            "Repeated 'continue' in a new turn after assistant reply must NOT be suppressed",
            repeatedRows.any { it is ThreadFeedRow.PendingMessage && it.item.id == "outbox-turn2" },
        )

        // 3. FAILED outbox retry and server-queued attachment messages MUST remain visible
        val uploadedPhoto = ComposerAttachment("att_retry_1", "img.jpg", AttachmentKind.IMAGE, "1 MB", mimeType = "image/jpeg")
        val priorUser = ThreadFeedItem("u-p", ThreadMessageKind.USER, "You", "photo", "1m", attachments = listOf(uploadedPhoto), createdAtEpochMs = 1_000L)
        val failedRetry = OutboxMessageItem(
            id = "outbox-failed-1",
            threadId = "thr-1",
            text = "photo",
            attachments = listOf(uploadedPhoto),
            status = OutboxStatus.FAILED,
            errorReason = "Attachment upload failed. Retry to send this message.",
        )
        val serverQueued = OutboxMessageItem(
            id = "inp_server_queued_9",
            threadId = "thr-1",
            text = "photo",
            attachments = listOf(uploadedPhoto),
            status = OutboxStatus.SENDING,
        )
        val retrySource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(priorUser),
            isStreaming = false,
        ).copy(outbox = listOf(failedRetry, serverQueued))
        val retryRows = ThreadFeedPresenter.rows(retrySource, ThreadFeedDisclosure())
        assertTrue(retryRows.any { it is ThreadFeedRow.PendingMessage && it.item.id == "outbox-failed-1" })
        assertTrue(retryRows.any { it is ThreadFeedRow.PendingMessage && it.item.id == "inp_server_queued_9" })
    }

    @Test
    fun textOnlyRepeatedUserMessagesKeepDistinctKeysWhileSharingUserContentType() {
        val m1 = ThreadFeedItem(
            id = "msg-1",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "ok",
            timestampLabel = "2m",
            createdAtEpochMs = 1_000L,
        )
        val m2 = ThreadFeedItem(
            id = "msg-2",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "ok",
            timestampLabel = "1m",
            createdAtEpochMs = 2_000L,
        )
        val source = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(m2, m1),
            isStreaming = false,
        )
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        val keyed = deduplicateStableFeedRowKeys(rows)
        assertEquals(2, keyed.size)
        assertNotEquals(keyed[0].first, keyed[1].first)
        assertEquals(stableFeedRowContentType(rows[0]), stableFeedRowContentType(rows[1]))
    }
}
