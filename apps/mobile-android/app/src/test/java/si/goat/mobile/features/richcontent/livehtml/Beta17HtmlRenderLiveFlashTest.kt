package si.goat.mobile.features.richcontent.livehtml

import android.content.Context
import android.graphics.Color as AndroidColor
import android.webkit.WebView
import androidx.compose.ui.graphics.toArgb
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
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
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.WorkspaceRestoreMode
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
import si.goat.mobile.features.threads.detail.stableFeedRowContentType

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17HtmlRenderLiveFlashTest {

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
    fun detectsInlineHtmlRenderFromDirectAndGoatCallEnvelopesAndRejectsNonHtmlTools() {
        val directJson = """{"status":"ok","value":{"htmlRender":{"attachmentId":"att-1","title":"Sales KPI","height":360},"message":"Shown above"}}"""
        val directRef = ThreadHtmlRenderDetector.extractReferenceFromOutput(directJson)
        assertEquals(
            ThreadHtmlRenderReference(attachmentId = "att-1", title = "Sales KPI", heightDp = 360),
            directRef,
        )

        val mcpEnvelope = """{"content":[{"type":"text","text":"{\"status\":\"ok\",\"value\":{\"htmlRender\":{\"attachmentId\":\"att-2\",\"title\":\"Latency\",\"height\":280}}}"}]}"""
        val mcpRef = ThreadHtmlRenderDetector.extractReferenceFromOutput(mcpEnvelope)
        assertEquals(
            ThreadHtmlRenderReference(attachmentId = "att-2", title = "Latency", heightDp = 280),
            mcpRef,
        )

        val errorEnvelope = """{"isError":true,"htmlRender":{"attachmentId":"att-err","title":"Broken"}}"""
        assertNull(ThreadHtmlRenderDetector.extractReferenceFromOutput(errorEnvelope))

        assertTrue(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("html.render"))
        assertTrue(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("html_render"))
        assertTrue(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("mcp__goat__html_render"))
        assertTrue(ThreadHtmlRenderDetector.isWrapperToolName("goat_call"))
        assertTrue(ThreadHtmlRenderDetector.isWrapperToolName("mcp__goat__goat_call"))
        assertFalse(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("shell"))
        assertFalse(ThreadHtmlRenderDetector.isDirectHtmlRenderToolName("thread.list"))
    }

    @Test
    fun retainsHtmlRenderCardOutsideCollapsedRunFoldAndPreservesOrder() {
        // Items are newest-first (as delivered by LiveGoatCoreClientFeedParser)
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
            authorLabel = "html.render",
            body = "",
            timestampLabel = "1m",
            runId = "run-1",
            createdAtEpochMs = 2_000L,
            toolCall = ToolCallPayload(
                toolName = "html.render",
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

        // Default collapsed disclosure (run fold is NOT expanded)
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertTrue("Expected a collapsed RunFold row", rows.any { it is ThreadFeedRow.RunFold && !it.expanded })
        val htmlRows = rows.filterIsInstance<ThreadFeedRow.HtmlRender>()
        assertEquals("html.render card must stay visible even inside a collapsed RunFold", 1, htmlRows.size)
        val retained = htmlRows.single()
        assertEquals("html-render:tool-html-1", retained.key)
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
    fun resolvesOmittedOutputViaGetTurnItemFetchesAuthenticatedHtmlAndCachesAcrossRecycles() = runTest {
        ThreadHtmlRenderCache.clearForTests()
        var turnItemCalls = 0
        var attachmentCalls = 0
        var fetchedEnv: String? = null
        var fetchedThread: String? = null
        var fetchedAttachmentId: String? = null

        val hostDoc = """
            <!doctype html><html><head>
            <style id="goat-viz-theme">:root{--background:#fff;}</style>
            <style id="goat-viz-theme-overrides"></style>
            <style id="goat-viz-kit">@layer goat-host{}</style>
            <script>(function(){var s=window.__goatTakeBridgeSecret&&window.__goatTakeBridgeSecret();})();</script>
            <style>.metric{font-weight:700;}</style>
            </head><body><div class="metric">42%</div><script>window.__authorRan=true;</script></body></html>
        """.trimIndent()

        val fakeHost = object : FakeHtmlRenderHost() {
            override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> {
                turnItemCalls += 1
                val payload = JSONObject()
                    .put(
                        "turnItem",
                        JSONObject()
                            .put("id", itemId)
                            .put(
                                "outputMeta",
                                JSONObject().put(
                                    "htmlRender",
                                    JSONObject()
                                        .put("attachmentId", "att-remote-77")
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
                fetchedEnv = environmentId
                fetchedThread = threadId
                fetchedAttachmentId = attachmentId
                return HostCallResult.Success(
                    HostMediaPayload(
                        name = "chart.html",
                        mimeType = "text/html; charset=utf-8",
                        bytes = hostDoc.toByteArray(Charsets.UTF_8),
                    ),
                )
            }
        }

        val first = ThreadHtmlRenderAttachmentResolver.resolve(
            host = fakeHost,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = false,
        )
        assertTrue("Expected Ready resolution, got $first", first is ThreadHtmlRenderResolution.Ready)
        val ready = first as ThreadHtmlRenderResolution.Ready
        assertEquals("remote-node-macmini", fetchedEnv)
        assertEquals("thr_remote_99", fetchedThread)
        assertEquals("att-remote-77", fetchedAttachmentId)
        assertEquals("Remote Relay Chart", ready.title)
        assertEquals(310, ready.initialHeightDp)
        assertTrue("Author style must be preserved", ready.htmlFragment.contains(".metric{font-weight:700;}"))
        assertTrue("Author body must be preserved", ready.htmlFragment.contains("""<div class="metric">42%</div>"""))
        assertTrue("Author script must be preserved", ready.htmlFragment.contains("window.__authorRan=true;"))
        assertFalse("Host bootstrap theme style must be stripped", ready.htmlFragment.contains("goat-viz-theme"))
        assertFalse("Host bootstrap kit style must be stripped", ready.htmlFragment.contains("goat-viz-kit"))
        assertFalse("Host bootstrap script must be stripped", ready.htmlFragment.contains("__goatTakeBridgeSecret"))

        // Second call (e.g., LazyColumn scroll recycle) must hit cache with ZERO extra RPCs/fetches!
        val second = ThreadHtmlRenderAttachmentResolver.resolve(
            host = fakeHost,
            environmentId = "remote-node-macmini",
            threadId = "thr_remote_99",
            itemId = "item-html-77",
            runId = "run-9",
            inlineReference = null,
            fallbackTitle = "Chart",
            allowProbedNoRender = false,
        )
        assertEquals(ready, second)
        assertEquals(1, turnItemCalls)
        assertEquals(1, attachmentCalls)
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

            // Theme switch updates WebView canvas background cleanly without recreating WebView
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
        assertEquals(3, scripts.size) // theme + visibility + initial patch

        // Identical duplicate streaming update must NOT re-evaluate JS (zero DOM diff flicker)
        now += 200L
        controller.updateContent("<div>step 1</div>", isFinal = false)
        testScope.runCurrent()
        assertEquals("Duplicate non-final content must be a no-op", 3, scripts.size)

        // Streaming delta pushes via JS patch without incrementing generation (zero full reload)
        now += 200L
        controller.updateContent("<div>step 1 + step 2</div>", isFinal = false)
        assertEquals(4, scripts.size)
        assertTrue(scripts.last().contains("window.__goatVizPatch"))
        assertEquals(0, controller.generation)

        // Finalization flushes once; duplicate final call is suppressed
        controller.updateContent("<div>step 1 + step 2</div>", isFinal = true)
        assertEquals(5, scripts.size)
        controller.updateContent("<div>step 1 + step 2</div>", isFinal = true)
        assertEquals("Duplicate final content must be suppressed", 5, scripts.size)
        assertEquals(0, controller.generation)
    }

    @Test
    fun heightControllerCoalescesStreamingAndPreventsStaleReadyRegression() = runTest {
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
        // Before 250ms fires, ready arrives with a taller 384 stepped height -> commits 384
        controller.onReadyHeight(360.0, isFinal = false)
        assertEquals(listOf(384), committed)

        // Advancing past debounce must NOT regress height back down to stale 320!
        testScope.advanceTimeBy(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS + 50L)
        testScope.runCurrent()
        assertEquals(384, controller.currentHeight)
        assertEquals("Stale smaller pending height must not commit after ready", listOf(384), committed)

        // Finalizing to the exact same height (384) must not emit a redundant state commit
        controller.onMeasuredHeight(384.0, isFinal = true)
        assertEquals(listOf(384), committed)
    }

    @Test
    fun extractHtmlRenderVisualFragmentPreservesPlainFragmentsAndStripsOnlyBootstrap() {
        val plain = "<svg viewBox='0 0 100 100'><circle cx='50' cy='50' r='40'/></svg>"
        assertEquals(plain, extractHtmlRenderVisualFragment(plain))

        val docWithUserScript = """
            <!doctype html>
            <html class="dark"><head>
            <meta charset="utf-8">
            <style id="goat-theme">:root{--background:#000;}</style>
            <script>(function(){"use strict";var s=window.__goatTakeBridgeSecret;window.__goatVizPatch=function(){};})();</script>
            <style>.card-title{color:var(--foreground);}</style>
            </head><body><div id="goat-viz-root"><div class="card-title">Hello</div></div><script>console.log("ok")</script></body></html>
        """.trimIndent()
        val extracted = extractHtmlRenderVisualFragment(docWithUserScript)
        assertTrue(extracted.contains(".card-title{color:var(--foreground);}"))
        assertTrue(extracted.contains("""<div class="card-title">Hello</div>"""))
        assertTrue(extracted.contains("""console.log("ok")"""))
        assertFalse(extracted.contains("__goatTakeBridgeSecret"))
        assertFalse(extracted.contains("goat-theme"))
    }

    // -----------------------------------------------------------------------
    // 3. Optimistic-to-server photo replacement stability (zero white flash)
    // -----------------------------------------------------------------------

    @Test
    fun optimisticPhotoSendAndServerEchoShareStableRowKeyContentTypeAndDeduplicateOverlap() {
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
        val pendingKeyed = deduplicateStableFeedRowKeys(pendingRows)
        val pendingKey = pendingKeyed.single().first
        val pendingContentType = stableFeedRowContentType(pendingRows.single())

        // Now server echo arrives with the exact same uploaded attachment ID!
        val echoedUser = ThreadFeedItem(
            id = "msg_server_555",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "Check this screenshot",
            timestampLabel = "now",
            attachments = listOf(uploadedPhoto),
            createdAtEpochMs = 5_000L,
        )

        // Case A: Brief overlap window where BOTH server echo AND still-unacked outbox exist
        val overlapSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(echoedUser),
            isStreaming = false,
        ).copy(outbox = listOf(outboxItem))
        val overlapRows = ThreadFeedPresenter.rows(overlapSource, ThreadFeedDisclosure())
        assertEquals(
            "Echoed outbox photo message must be suppressed during overlap so the feed never renders a double bubble",
            1,
            overlapRows.size,
        )
        assertTrue(overlapRows.single() is ThreadFeedRow.Message)

        // Case B: After outbox is acked & removed, server Message row keeps the EXACT SAME key & contentType
        val settledSource = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(echoedUser),
            isStreaming = false,
        )
        val settledRows = ThreadFeedPresenter.rows(settledSource, ThreadFeedDisclosure())
        val settledKeyed = deduplicateStableFeedRowKeys(settledRows)
        val settledKey = settledKeyed.single().first
        val settledContentType = stableFeedRowContentType(settledRows.single())

        assertEquals(
            "Pending photo row and server-echoed photo row must share one stable LazyColumn key",
            pendingKey,
            settledKey,
        )
        assertEquals(
            "Pending photo row and server-echoed photo row must share one LazyColumn contentType",
            pendingContentType,
            settledContentType,
        )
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
