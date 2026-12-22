package si.goat.mobile

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.OffsetMapping
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.composer.ComposerInlineToken
import si.goat.mobile.features.threads.composer.ComposerInlineTokenPalette
import si.goat.mobile.features.threads.composer.ComposerInlineTokenType
import si.goat.mobile.features.threads.composer.ComposerInlineTokenVisualTransformation
import si.goat.mobile.features.threads.composer.ComposerInlineTokens
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedRowContentType
import si.goat.mobile.features.threads.detail.buildInlineMarkdownPresentation
import si.goat.mobile.features.threads.detail.filterVisibleFeedRows
import si.goat.mobile.features.threads.detail.shouldRecoverFeedScrollAnchor
import si.goat.mobile.features.threads.detail.stableFeedRowContentType
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadsLiveStatusReconciler
import si.goat.mobile.features.threads.list.ThreadsLiveWorkingGuard
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.resolveRawStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import kotlin.math.max
import kotlin.math.min

/**
 * Beta .20 Live QA parity tests (9th lane: `goat2_android_b20_liveqa_working_tokens`):
 * 1. Composer inline `$skill` / `@mention` / `/command` highlighting + Hangul IME-safe
 *    `OffsetMapping.Identity` + user message bubble inline token highlighting.
 * 2. Live `Working` status parity (`preparing`, `starting`, `queued`, `waiting`, `activityRunStatus`,
 *    `pendingBackgroundTasks`, `activeBackgroundProcesses`, `startHold`, `providerWait`, `fenced`,
 *    stale `ThreadListItemMetadata` reconciliation, and stale list-merge protection).
 * 3. Thread feed `LazyColumn` anti-blanking / anti-culling guards (`filterVisibleFeedRows`,
 *    reflection-free `ThreadFeedRowContentType`, and `shouldRecoverFeedScrollAnchor`).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20LiveQaWorkingTokensTest {

    // -------------------------------------------------------------------------
    // 1. Composer & User-Bubble Inline $skill / @mention / /command Highlighting
    // -------------------------------------------------------------------------

    @Test
    fun junRepro_koreanPromptWithDollarCxcLoopHighlightsSkillWithIdentityOffsetMapping() {
        val prompt = "Neon \$cxc-loop 파견해서"
        val tokens = ComposerInlineTokens.collectComposerHighlightTokens(prompt)
        assertEquals(
            listOf(
                ComposerInlineToken(
                    type = ComposerInlineTokenType.SKILL,
                    value = "cxc-loop",
                    source = "\$cxc-loop",
                    start = 5,
                    end = 14,
                ),
            ),
            tokens,
        )

        val transformation = ComposerInlineTokenVisualTransformation(GoatTokens.DarkColors)
        val transformed = transformation.filter(AnnotatedString(prompt))
        assertEquals("Text must remain 1:1 identical for Hangul IME safety", prompt, transformed.text.text)
        assertEquals(OffsetMapping.Identity, transformed.offsetMapping)
        for (idx in 0..prompt.length) {
            assertEquals(idx, transformed.offsetMapping.originalToTransformed(idx))
            assertEquals(idx, transformed.offsetMapping.transformedToOriginal(idx))
        }
        val skillSpans = transformed.text.spanStyles.filter { it.start == 5 && it.end == 14 }
        assertEquals(1, skillSpans.size)
        assertEquals(ComposerInlineTokenPalette.DarkSkillForeground, skillSpans.single().item.color)
    }

    @Test
    fun collectComposerInlineTokens_matchesRnGroundTruthForSkillsMentionsCurrencyAndExclusions() {
        val mixed = "Use \$ui and inspect [Chat.tsx](src/Chat.tsx) with @AGENTS.md please"
        assertEquals(
            listOf(
                ComposerInlineToken(ComposerInlineTokenType.SKILL, "ui", "\$ui", 4, 7),
                ComposerInlineToken(ComposerInlineTokenType.MENTION, "src/Chat.tsx", "[Chat.tsx](src/Chat.tsx)", 20, 44),
                ComposerInlineToken(ComposerInlineTokenType.MENTION, "AGENTS.md", "@AGENTS.md", 50, 60),
            ),
            ComposerInlineTokens.collectComposerInlineTokens(mixed),
        )

        // Digit-prefixed skills & Unicode currency prefixes work.
        for (prefix in listOf("$", "€")) {
            val res = ComposerInlineTokens.collectComposerInlineTokens("Use ${prefix}2spec next")
            assertEquals(1, res.size)
            assertEquals(ComposerInlineTokenType.SKILL, res[0].type)
            assertEquals("2spec", res[0].value)
        }

        // Monetary amounts stay plain text.
        for (money in listOf(
            "I'll pay \$20 tomorrow",
            "Budget is \$1_000 total",
            "Budget is \$20k tomorrow",
            "Cost is \$100M total",
            "Limit is \$1e6 here",
        )) {
            assertEquals("Expected plain text for '$money'", emptyList<ComposerInlineToken>(), ComposerInlineTokens.collectComposerHighlightTokens(money))
        }

        // Scoped npm packages and decorator calls stay plain text, while quoted mentions decode cleanly.
        assertTrue(ComposerInlineTokens.collectComposerHighlightTokens("Install @expo/ui next").isEmpty())
        assertTrue(ComposerInlineTokens.collectComposerHighlightTokens("Install @scope/pkg/sub/path next").isEmpty())
        assertTrue(ComposerInlineTokens.collectComposerHighlightTokens("@namespace.foo(bar)\nclass Example {}").isEmpty())
        val quoted = ComposerInlineTokens.collectComposerHighlightTokens("""Inspect @"docs/My \"draft\".md" next""")
        assertEquals(1, quoted.size)
        assertEquals(ComposerInlineTokenType.MENTION, quoted[0].type)
        assertEquals("""docs/My "draft".md""", quoted[0].value)

        // Trailing confirmation parity: `collectComposerInlineTokens` skips trailing unless preserved;
        // `collectComposerHighlightTokens` highlights live trailing `$cxc-loop` and `@AGENTS.md`.
        assertTrue(ComposerInlineTokens.collectComposerInlineTokens("Use \$cxc-loop").isEmpty())
        val confirmed = ComposerInlineTokens.collectComposerInlineTokens("Use \$cxc-loop ")
        assertEquals(1, confirmed.size)
        assertEquals(
            confirmed,
            ComposerInlineTokens.collectComposerInlineTokens("Use \$cxc-loop", preserveTrailingFrom = confirmed),
        )
        assertEquals(1, ComposerInlineTokens.collectComposerHighlightTokens("Use \$cxc-loop").size)
        assertEquals(1, ComposerInlineTokens.collectComposerHighlightTokens("Check @AGENTS.md").size)
    }

    @Test
    fun slashCommandsMathAndCodeMaskingWorkWithoutFalsePositives() {
        val slashPrompt = "/plan review \$cxc-loop and @README.md"
        val tokens = ComposerInlineTokens.collectComposerHighlightTokens(slashPrompt)
        assertEquals(
            listOf(
                ComposerInlineTokenType.SLASH_COMMAND,
                ComposerInlineTokenType.SKILL,
                ComposerInlineTokenType.MENTION,
            ),
            tokens.map { it.type },
        )
        assertEquals("/plan", tokens[0].source)

        // Filesystem paths with nested slashes are never highlighted as slash commands.
        assertTrue(ComposerInlineTokens.collectComposerHighlightTokens("/usr/local/bin/goat").isEmpty())

        // TeX formulas and inline/fenced code suppress token highlighting, while $ inside file links still works.
        val texSource = """\[\text{use ${'$'}browser and @README.md here}\] then ${'$'}real-skill """
        assertEquals(listOf("\$real-skill"), ComposerInlineTokens.collectComposerHighlightTokens(texSource).map { it.source })

        val inlineCode = "Run `\$cxc-loop` then \$goat2"
        assertEquals(listOf("\$goat2"), ComposerInlineTokens.collectComposerHighlightTokens(inlineCode).map { it.source })

        val dollarFileLink = "fix [posts.\$postId.tsx](app/routes/posts.\$postId.tsx) please"
        val linkTokens = ComposerInlineTokens.collectComposerHighlightTokens(dollarFileLink)
        assertEquals(1, linkTokens.size)
        assertEquals(ComposerInlineTokenType.MENTION, linkTokens[0].type)
        assertEquals("app/routes/posts.\$postId.tsx", linkTokens[0].value)
    }

    @Test
    fun userMessageBubbleHighlightsInlineSkillAndMentionWhileSkippingInlineCode() {
        val body = "Neon \$cxc-loop 파견해서 @AGENTS.md 보고 `\$raw-code` 유지해줘"
        val userPres = buildInlineMarkdownPresentation(
            raw = body,
            colors = GoatTokens.DarkColors,
            highlightComposerTokens = true,
        )
        val skillStart = userPres.annotated.text.indexOf("\$cxc-loop")
        val mentionStart = userPres.annotated.text.indexOf("@AGENTS.md")
        val codeStart = userPres.annotated.text.indexOf("\$raw-code")
        assertTrue(userPres.annotated.spanStyles.any {
            it.start == skillStart && it.end == skillStart + "\$cxc-loop".length &&
                it.item.color == ComposerInlineTokenPalette.DarkSkillForeground
        })
        assertTrue(userPres.annotated.spanStyles.any {
            it.start == mentionStart && it.end == mentionStart + "@AGENTS.md".length &&
                it.item.color == ComposerInlineTokenPalette.DarkMentionForeground
        })
        assertFalse(
            "Inline code must not receive skill token color",
            userPres.annotated.spanStyles.any {
                it.start == codeStart && it.item.color == ComposerInlineTokenPalette.DarkSkillForeground
            },
        )

        // Assistant prose (highlightComposerTokens = false) remains untouched.
        val assistantPres = buildInlineMarkdownPresentation(
            raw = body,
            colors = GoatTokens.DarkColors,
            highlightComposerTokens = false,
        )
        assertFalse(
            assistantPres.annotated.spanStyles.any {
                it.item.color == ComposerInlineTokenPalette.DarkSkillForeground ||
                    it.item.color == ComposerInlineTokenPalette.DarkMentionForeground
            },
        )
    }

    @Test
    fun inlineTokenColorsMeetWcagAaContrastOnLightAndDarkComposerAndBubbleSurfaces() {
        fun contrastRatio(a: Color, b: Color): Double {
            val l1 = a.luminance().toDouble()
            val l2 = b.luminance().toDouble()
            return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
        }
        val lightSurfaces = listOf(GoatTokens.LightColors.card, GoatTokens.LightColors.groupedCard)
        val darkSurfaces = listOf(GoatTokens.DarkColors.card, GoatTokens.DarkColors.groupedCard)
        for (type in ComposerInlineTokenType.entries) {
            val lightFg = ComposerInlineTokenPalette.spanStyleFor(type, GoatTokens.LightColors).color
            val darkFg = ComposerInlineTokenPalette.spanStyleFor(type, GoatTokens.DarkColors).color
            for (surface in lightSurfaces) {
                val ratio = contrastRatio(lightFg, surface)
                assertTrue("Light $type contrast $ratio < 4.5 on $surface", ratio >= 4.5)
            }
            for (surface in darkSurfaces) {
                val ratio = contrastRatio(darkFg, surface)
                assertTrue("Dark $type contrast $ratio < 4.5 on $surface", ratio >= 4.5)
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2. Live Working Status Parity (Card Parser + Reconciler + ThreadsViewModel)
    // -------------------------------------------------------------------------

    @Test
    fun liveThreadCardParser_recognizesAllWorkingStatusesActivityRunStatusAndPendingBackgroundWork() {
        val nowMs = 1_750_000_000_000L
        for (status in listOf("preparing", "starting", "queued", "running", "working", "waiting")) {
            val card = JSONObject()
                .put("id", "thr_$status")
                .put("title", "Thread $status")
                .put("status", status)
            val parsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), card, nowMs)!!.first
            assertTrue("Expected isRunning=true for status=$status", parsed.isRunning)
            assertEquals("Expected WORKING for status=$status", ThreadListStatus.WORKING, parsed.threadStatus)
        }

        // `activityRunStatus` takes precedence over `status = "idle"`.
        val activityCard = JSONObject()
            .put("id", "thr_act")
            .put("title", "Activity Run")
            .put("status", "idle")
            .put("activityRunStatus", "preparing")
            .put("activityRunStartedAt", "2025-06-15T12:00:00Z")
        val activityParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), activityCard, nowMs)!!.first
        assertTrue(activityParsed.isRunning)
        assertEquals(ThreadListStatus.WORKING, activityParsed.threadStatus)
        assertNotNull(activityParsed.activeRunStartedAtMs)

        // `pendingBackgroundTasks` holding completion (subagent / background_task / awaited command) keeps thread WORKING.
        val bgSubagentCard = JSONObject()
            .put("id", "thr_bg_sub")
            .put("title", "Subagent Hold")
            .put("status", "idle")
            .put(
                "pendingBackgroundTasks",
                JSONArray().put(
                    JSONObject()
                        .put("taskId", "sub-1")
                        .put("kind", "subagent")
                        .put("startedAt", "2025-06-15T12:00:00Z"),
                ),
            )
        val bgSubagentParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), bgSubagentCard, nowMs)!!.first
        assertTrue(bgSubagentParsed.isRunning)
        assertEquals(ThreadListStatus.WORKING, bgSubagentParsed.threadStatus)
        assertNotNull(bgSubagentParsed.activeRunStartedAtMs)

        // Non-awaited background command does NOT hold completion (matches orchestrationV2PendingBackgroundWork.ts:87).
        val unawaitedCmdCard = JSONObject()
            .put("id", "thr_bg_cmd")
            .put("title", "Dev Server")
            .put("status", "idle")
            .put(
                "pendingBackgroundTasks",
                JSONArray().put(JSONObject().put("taskId", "cmd-1").put("kind", "command").put("awaited", false)),
            )
        val unawaitedCmdParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), unawaitedCmdCard, nowMs)!!.first
        assertFalse(unawaitedCmdParsed.isRunning)
        assertEquals(ThreadListStatus.READY, unawaitedCmdParsed.threadStatus)

        // `activeBackgroundProcesses` holds thread active while running.
        val activeProcCard = JSONObject()
            .put("id", "thr_bg_proc")
            .put("title", "Build Process")
            .put("status", "idle")
            .put(
                "activeBackgroundProcesses",
                JSONArray().put(
                    JSONObject()
                        .put("processId", "proc-1")
                        .put("label", "cargo test")
                        .put("mode", "completion")
                        .put("startedAt", "2025-06-15T12:00:00Z"),
                ),
            )
        val activeProcParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), activeProcCard, nowMs)!!.first
        assertTrue(activeProcParsed.isRunning)
        assertEquals(ThreadListStatus.WORKING, activeProcParsed.threadStatus)

        // `startHold` maps to WAITING (or FAILED when failed), `providerWait` maps to WAITING, `fenced` stops active state.
        val heldCard = JSONObject()
            .put("id", "thr_held")
            .put("status", "starting")
            .put("startHold", JSONObject().put("state", "waiting"))
        assertEquals(
            ThreadListStatus.WAITING,
            LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), heldCard, nowMs)!!.first.threadStatus,
        )
        val failedHoldCard = JSONObject()
            .put("id", "thr_held_fail")
            .put("status", "starting")
            .put("startHold", JSONObject().put("state", "failed"))
        assertEquals(
            ThreadListStatus.FAILED,
            LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), failedHoldCard, nowMs)!!.first.threadStatus,
        )
        val fencedCard = JSONObject()
            .put("id", "thr_fenced")
            .put("status", "running")
            .put("activeRunId", "run-1")
            .put("fenced", JSONObject().put("reason", "log_write_failed"))
        val fencedParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), fencedCard, nowMs)!!.first
        assertFalse(fencedParsed.isRunning)
        assertEquals(ThreadListStatus.READY, fencedParsed.threadStatus)
    }

    @Test
    fun staleReadyMetadataNeverShadowsLiveWorkingThreadInPriorityOrThreadsList() {
        val liveWorkingThread = ThreadSummary(
            id = "env-1::thr_live",
            title = "Active Live Thread",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "now",
            unreadCount = 0,
            needsAttention = false,
            isRunning = true,
            environmentId = "env-1",
            updatedEpochMs = 20_000L,
            activeRunStartedAtMs = 15_000L,
            threadStatus = ThreadListStatus.WORKING,
            workingDurationLabel = "5s",
        )
        // Mirrors `LiveGoatCoreClientCardsStore.updateCardFromThreadEvents`: card updated to WORKING
        // while `metadataByEnv` still holds stale `READY` metadata from initial load.
        val staleMeta = ThreadListItemMetadata(
            threadId = liveWorkingThread.id,
            environmentId = "env-1",
            status = ThreadListStatus.READY,
            hasActiveRun = false,
        )

        assertEquals(ThreadListStatus.WORKING, resolveRawStatus(liveWorkingThread, staleMeta))

        val partition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(liveWorkingThread),
                metadataByThreadId = mapOf(liveWorkingThread.id to staleMeta),
                nowEpochMs = 20_000L,
            ),
        )
        assertTrue(
            "Live working thread must appear under Priority header",
            partition.entries.any { it is ThreadListV2Entry.PriorityHeader },
        )
        val row = partition.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
        assertEquals(ThreadListStatus.WORKING, row.status)
        assertEquals(true, row.statusWord?.showsSpinner)
        assertEquals("5s", row.workingDurationLabel)

        // When live thread settles back to READY, stale WORKING metadata must NOT keep it stuck as WORKING.
        val settledThread = liveWorkingThread.copy(
            isRunning = false,
            threadStatus = ThreadListStatus.READY,
            activeRunStartedAtMs = null,
            workingDurationLabel = null,
        )
        val staleWorkingMeta = staleMeta.copy(status = ThreadListStatus.WORKING, hasActiveRun = true)
        assertEquals(ThreadListStatus.READY, resolveRawStatus(settledThread, staleWorkingMeta))
    }

    @Test
    fun threadsViewModel_staleListMergeNeverOverwritesActiveWorkingUntilNewerSnapshotArrives() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val workingThread = ThreadSummary(
                id = "env-1::thr_run",
                title = "Deploying Beta 20",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                unreadCount = 0,
                needsAttention = false,
                isRunning = true,
                environmentId = "env-1",
                updatedEpochMs = 50_000L,
                activeRunStartedAtMs = 45_000L,
                threadStatus = ThreadListStatus.WORKING,
                workingDurationLabel = "5s",
            )
            val staleMeta = ThreadListItemMetadata(
                threadId = workingThread.id,
                environmentId = "env-1",
                status = ThreadListStatus.READY,
            )
            val host = HostConnectionSummary(
                id = "env-1",
                name = "Mac Studio",
                routeKind = ConnectionRouteKind.DIRECT_LAN,
                endpointSummary = "192.168.1.10",
                isActive = true,
                isOnline = true,
            )
            val wsFlow = MutableStateFlow(
                WorkspaceSnapshot(
                    connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "LAN"),
                    activeEnvironmentName = "Mac Studio",
                    accountInitial = "J",
                    needsYouCount = 0,
                    bots = emptyList(),
                    threads = listOf(workingThread),
                    inboxItems = emptyList(),
                    librarySections = emptyList(),
                    hosts = listOf(host),
                ),
            )
            val metaFlow = MutableStateFlow(mapOf(workingThread.id to staleMeta))
            val client = object : GoatCoreClient by base, ThreadsListClient {
                override val workspace: StateFlow<WorkspaceSnapshot> = wsFlow
                override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metaFlow
                override val pendingThreadDrafts = MutableStateFlow<List<PendingThreadDraft>>(emptyList())
                override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) =
                    base.loadThreadsIndexPage(request)
                override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) =
                    CoreActionResult.Accepted
                override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) =
                    CoreActionResult.Accepted
                override suspend fun loadShellSummaryCounts() = base.loadShellSummaryCounts()
            }

            val vm = ThreadsViewModel(
                coreClient = client,
                scope = backgroundScope,
                clockEpochMs = { 55_000L },
                computeDispatcher = UnconfinedTestDispatcher(testScheduler),
                searchDebounceMs = 0L,
            )

            // 1. Live working thread immediately shows Working + Priority even with stale READY metadata.
            val row1 = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
            assertEquals(ThreadListStatus.WORKING, row1.status)
            assertTrue(vm.uiState.value.listItems.any { it is ThreadListV2Entry.PriorityHeader })

            // 2. Stale older list merge (`updatedEpochMs = 40_000 < 50_000`, `READY`) must NOT clobber Working!
            val staleOlderSnapshot = workingThread.copy(
                isRunning = false,
                threadStatus = ThreadListStatus.READY,
                updatedEpochMs = 40_000L,
                activeRunStartedAtMs = null,
                workingDurationLabel = null,
            )
            wsFlow.value = wsFlow.value.copy(threads = listOf(staleOlderSnapshot))
            val row2 = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
            assertEquals("Stale older snapshot must not overwrite active Working", ThreadListStatus.WORKING, row2.status)
            assertEquals(45_000L, row2.thread.activeRunStartedAtMs)

            // 3. Newer authoritative completion (`updatedEpochMs = 60_000 >= 50_000`, `READY`) clears Working cleanly.
            val finishedNewerSnapshot = workingThread.copy(
                isRunning = false,
                threadStatus = ThreadListStatus.READY,
                updatedEpochMs = 60_000L,
                activeRunStartedAtMs = null,
                workingDurationLabel = null,
            )
            wsFlow.value = wsFlow.value.copy(threads = listOf(finishedNewerSnapshot))
            val row3 = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
            assertEquals(ThreadListStatus.READY, row3.status)
        }

    // -------------------------------------------------------------------------
    // 3. Thread Feed LazyColumn Anti-Blanking / Anti-Culling Guards
    // -------------------------------------------------------------------------

    @Test
    fun filterVisibleFeedRowsAndContentTypesPreventZeroHeightGhostSlotsAndSlotThrash() {
        val userRow = ThreadFeedRow.Message(
            key = "message:u1",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Neon \$cxc-loop 파견해서", "1m"),
                runId = "run-1",
                createdAt = 1_000L,
            ),
            showsAssistantMeta = false,
        )
        val suppressedNoReply = ThreadFeedRow.Message(
            key = "message:a_suppressed",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("a_suppressed", ThreadMessageKind.ASSISTANT, "GOAT", "NO_REPLY", "1m"),
                runId = "run-1",
                createdAt = 1_100L,
            ),
            showsAssistantMeta = false,
        )
        val suppressedEmpty = ThreadFeedRow.Message(
            key = "message:a_empty",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("a_empty", ThreadMessageKind.ASSISTANT, "GOAT", "   ", "1m"),
                runId = "run-1",
                createdAt = 1_200L,
            ),
            showsAssistantMeta = false,
        )
        val streamingEmpty = ThreadFeedRow.Message(
            key = "message:a_stream",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("a_stream", ThreadMessageKind.ASSISTANT, "GOAT", "", "now", isStreaming = true),
                runId = "run-2",
                createdAt = 1_300L,
            ),
            showsAssistantMeta = false,
        )
        val assistantWithAttachment = ThreadFeedRow.Message(
            key = "message:a_att",
            message = ThreadFeedMessage(
                item = ThreadFeedItem(
                    id = "a_att",
                    kind = ThreadMessageKind.ASSISTANT,
                    authorLabel = "GOAT",
                    body = "",
                    timestampLabel = "now",
                    attachments = listOf(ComposerAttachment(id = "att-1", name = "shot.png", kind = AttachmentKind.IMAGE, sizeLabel = "12 KB")),
                ),
                runId = "run-2",
                createdAt = 1_400L,
            ),
            showsAssistantMeta = false,
        )
        val visibleAssistant = ThreadFeedRow.Message(
            key = "message:a1",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "GOAT", "Done!", "now"),
                runId = "run-2",
                createdAt = 1_500L,
            ),
            showsAssistantMeta = true,
        )
        val systemRow = ThreadFeedRow.Message(
            key = "message:s1",
            message = ThreadFeedMessage(
                item = ThreadFeedItem("s1", ThreadMessageKind.SYSTEM, "System", "Notice", "now"),
                runId = null,
                createdAt = 1_600L,
            ),
            showsAssistantMeta = false,
        )
        val pendingRow = ThreadFeedRow.PendingMessage(
            key = "pending:p1",
            item = OutboxMessageItem(
                id = "p1",
                threadId = "env-1::thr_1",
                text = "Queued",
                status = OutboxStatus.QUEUED,
                createdRelativeLabel = "now",
            ),
            waitReason = null,
            canRetry = false,
            canCancel = true,
        )
        val mcpRow = ThreadFeedRow.McpApp(key = "mcp-app:m1", itemId = "m1", revision = "1")

        val all = listOf(
            userRow,
            suppressedNoReply,
            suppressedEmpty,
            streamingEmpty,
            assistantWithAttachment,
            visibleAssistant,
            systemRow,
            pendingRow,
            mcpRow,
        )
        val filteredNoScope = filterVisibleFeedRows(all, hasRichScopeThreadId = false)
        assertEquals(
            listOf("message:u1", "message:a_stream", "message:a_att", "message:a1", "message:s1", "pending:p1"),
            filteredNoScope.map { it.key },
        )
        val filteredWithScope = filterVisibleFeedRows(all, hasRichScopeThreadId = true)
        assertTrue(filteredWithScope.any { it.key == "mcp-app:m1" })

        // Distinct reflection-free content types isolate assistant, system, and user subtrees.
        assertEquals(ThreadFeedRowContentType.USER_MESSAGE, stableFeedRowContentType(userRow))
        assertEquals(ThreadFeedRowContentType.USER_MESSAGE, stableFeedRowContentType(pendingRow))
        assertEquals(ThreadFeedRowContentType.ASSISTANT_MESSAGE, stableFeedRowContentType(visibleAssistant))
        assertEquals(ThreadFeedRowContentType.SYSTEM_MESSAGE, stableFeedRowContentType(systemRow))
        assertNotEquals(stableFeedRowContentType(visibleAssistant), stableFeedRowContentType(systemRow))
    }

    @Test
    fun shouldRecoverFeedScrollAnchorPreventsBlankOpenAndCullingWithoutYankingScrolledReader() {
        // 1. Opening a thread: 0 -> N rows immediately anchors at index 0.
        assertTrue(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 0,
                currentRowCount = 12,
                firstVisibleItemIndex = 0,
                totalItemsCount = 12,
                visibleItemsCount = 5,
                isScrollInProgress = false,
            ),
        )
        // 2. Culled/blank viewport (`totalItemsCount > 0 && visibleItemsCount == 0`) always recovers!
        assertTrue(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 12,
                currentRowCount = 12,
                firstVisibleItemIndex = 3,
                totalItemsCount = 12,
                visibleItemsCount = 0,
                isScrollInProgress = false,
            ),
        )
        // 3. Stranded index after rows shrink (`firstVisibleItemIndex >= currentRowCount`) always recovers!
        assertTrue(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 20,
                currentRowCount = 8,
                firstVisibleItemIndex = 10,
                totalItemsCount = 8,
                visibleItemsCount = 0,
                isScrollInProgress = false,
            ),
        )
        // 4. Pinned at bottom when a new tail row arrives keeps index 0 anchored instead of drifting offscreen.
        assertTrue(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 10,
                currentRowCount = 11,
                firstVisibleItemIndex = 1,
                totalItemsCount = 11,
                visibleItemsCount = 6,
                isScrollInProgress = false,
                wasPinnedToBottom = true,
                previousBottomKey = "message:u1",
                currentBottomKey = "message:a1",
            ),
        )
        // 5. Reader scrolled up reading older messages is NOT yanked back to bottom when a new row arrives.
        assertFalse(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 10,
                currentRowCount = 11,
                firstVisibleItemIndex = 6,
                totalItemsCount = 11,
                visibleItemsCount = 5,
                isScrollInProgress = false,
                wasPinnedToBottom = false,
                previousBottomKey = "message:u1",
                currentBottomKey = "message:a1",
            ),
        )
        // 6. Empty feed never triggers spurious scroll.
        assertFalse(
            shouldRecoverFeedScrollAnchor(
                previousRowCount = 0,
                currentRowCount = 0,
                firstVisibleItemIndex = 0,
                totalItemsCount = 0,
                visibleItemsCount = 0,
                isScrollInProgress = false,
            ),
        )
    }
}
