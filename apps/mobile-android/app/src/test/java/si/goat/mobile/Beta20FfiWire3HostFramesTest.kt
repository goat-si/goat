package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.ffi.RustActivityHandleStats
import si.goat.mobile.core.ffi.RustBackfillMachineRef
import si.goat.mobile.core.ffi.RustBotChatCleanViewDecision
import si.goat.mobile.core.ffi.RustBotChatCleanViewInput
import si.goat.mobile.core.ffi.RustBotChatItemKind
import si.goat.mobile.core.ffi.RustBotChatSuppressionReason
import si.goat.mobile.core.ffi.RustGateScriptOutputFrame
import si.goat.mobile.core.ffi.RustHistoryBackfillApplyResult
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustInternalDeliveryClassification
import si.goat.mobile.core.ffi.RustInternalDeliveryKind
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.ffi.RustRemoteReport
import si.goat.mobile.core.ffi.RustRemoteReportStatus
import si.goat.mobile.core.ffi.RustRemoteReportsMessage
import si.goat.mobile.core.ffi.RustReplayGap
import si.goat.mobile.core.ffi.RustSessionCoalesceDecision
import si.goat.mobile.core.ffi.RustSessionDeltaPacket
import si.goat.mobile.core.ffi.RustStrippedInternalEnvelope
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.ffi.RustThreadSessionMemoryEviction
import si.goat.mobile.core.ffi.RustThreadSessionStats
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.PromptSuggestionFrameStore
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import si.goat.mobile.features.richcontent.markdown.openRustStreamingMarkdownSessionOrNull
import si.goat.mobile.features.richcontent.markdown.parseRichMarkdownViaRustOrNull
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first & comprehensive proof suite for AND-20-FFI-Wire-3 + AND-19E:
 * - U-P0-7: 8 previously dropped live-sub HostFrames routed to Git/PR/Settings stores + 10 AND-only unhandled HostFrames.
 * - U-P1-5: 10 remaining live HostFrames routed cleanly (`thread_usage`, `prompt_suggestion`, `thread_groups`, `attention`, `history_backfill`, etc.).
 * - R-19C: Exhaustive 85-HostFrame router, internal delivery, and Bot Chat D3 clean-view wiring with headless `uniffiStub` parity.
 * - R-17B/C: Feed `projectThreadPageJson`, `ThreadSessionHandle` replayGap/backfill, Markdown Rust seam, and Board projector wiring.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20FfiWire3HostFramesTest {

    @Before
    fun setUp() {
        GitLiveSubscriptionStore.resetForTesting()
        PullRequestLiveSubscriptionStore.resetForTesting()
        SettingsLiveSubscriptionStore.resetForTesting()
        PromptSuggestionFrameStore.clearForTests()
        ThreadMessageParseCache.clearForTests()
        ThreadInternalDeliveryClassifier.resetTestOverrides()
        ThreadRemoteReportsParser.parseRemoteReportsOverride = null
        ThreadRemoteReportsParser.sanitizeAssistantTextOverride = null
        LiveGoatCoreClientFeedParser.projectThreadPageOverride = null
        MobileWireBoardProjector.routeBoardFrameOverride = null
    }

    @After
    fun tearDown() {
        GitLiveSubscriptionStore.resetForTesting()
        PullRequestLiveSubscriptionStore.resetForTesting()
        SettingsLiveSubscriptionStore.resetForTesting()
        PromptSuggestionFrameStore.clearForTests()
        ThreadMessageParseCache.clearForTests()
        ThreadInternalDeliveryClassifier.resetTestOverrides()
        ThreadRemoteReportsParser.parseRemoteReportsOverride = null
        ThreadRemoteReportsParser.sanitizeAssistantTextOverride = null
        LiveGoatCoreClientFeedParser.projectThreadPageOverride = null
        MobileWireBoardProjector.routeBoardFrameOverride = null
    }

    private fun newFrames(): Triple<
        LiveGoatCoreClientFrames,
        ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
        MutableStateFlow<WorkspaceSnapshot>,
        > {
        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-mac", "Mac", "Direct"),
                activeEnvironmentName = "Mac",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
            ),
        )
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val deltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
        val latestSeq = ConcurrentHashMap<String, Long>()
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            streamingDeltaFlows = deltaFlows,
            latestSeqByThread = latestSeq,
            defaultThreadSnapshot = { scopedId ->
                ThreadDetailSnapshot(
                    threadId = scopedId,
                    title = "Thread",
                    environmentName = "Mac",
                    modelLabel = "Model",
                    isStreaming = false,
                    items = emptyList(),
                )
            },
            isConnected = { true },
            clockMs = { 1_766_200_000_000L },
        )
        return Triple(frames, threadFlows, workspaceFlow)
    }

    @Test
    fun uP0_7_eightLiveSubHostFramesAreRoutedToGitPrAndSettingsStores() {
        val (frames, _, _) = newFrames()

        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"vcs_branch_changed","subId":"sub-branch-1","cwd":"/repo/goat","refName":"goat2_beta20","isRepo":true}""")
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"workspace_watching","subId":"sub-ws-1","directories":["/repo/goat"],"failed":[]}""")
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"workspace_changed","subId":"sub-ws-1","directories":["/repo/goat/src"],"overflow":false}""")

        val branch = GitLiveSubscriptionStore.branchesByCwd.value["/repo/goat"]
        assertNotNull("vcs_branch_changed must NOT be dropped", branch)
        assertEquals("goat2_beta20", branch?.refName)
        assertTrue(branch?.isRepo == true)
        assertEquals(listOf("/repo/goat"), GitLiveSubscriptionStore.workspaceWatchingBySubId.value["sub-ws-1"]?.directories)
        assertEquals(listOf("/repo/goat/src"), GitLiveSubscriptionStore.workspaceChangesBySubId.value["sub-ws-1"]?.directories)

        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"pull_request_refreshes","subId":"sub-pr-ref","epoch":42}""")
        frames.handleInboundFrame(
            "env-mac", "sock-1",
            """{"type":"pull_request_changed","subId":"sub-pr-1","detail":{"headSha":"abc123","summary":{"host":"github.com","repository":"goat-si/goat","number":7001,"state":"open","title":"Beta 20 FFI","headBranch":"b20","baseBranch":"goat2","isDraft":false}}}""",
        )

        assertEquals(42L, PullRequestLiveSubscriptionStore.refreshEpochByEnv.value["env-mac"])
        val prKey = PullRequestLiveSubscriptionStore.keyFor("github.com", "goat-si/goat", 7001)
        assertEquals("Beta 20 FFI", PullRequestLiveSubscriptionStore.changesByKey.value[prKey]?.title)

        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"fleet_usage","subId":"sub-fu","seq":1,"machines":[{"machine":{"nodeId":"node-a","name":"Mac Studio"},"state":"online","providers":[{"id":"codex"}]}]}""")
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"fleet_usage_delta","subId":"sub-fu","seq":2,"updated":[{"machine":{"nodeId":"node-b","name":"Linux Box"},"state":"online","providers":[]}],"removed":[]}""")
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"project_clones","subId":"sub-clones","clones":[{"cloneId":"cl-1","projectId":"p1","remoteUrl":"https://example/r.git","destinationPath":"/tmp/r","phase":"running","percent":55,"stalled":false,"sequence":3}]}""")

        val fleetUsage = SettingsLiveSubscriptionStore.fleetUsageByEnv.value["env-mac"]
        assertEquals("Mac Studio", fleetUsage?.get("node-a")?.name)
        assertEquals("Linux Box", fleetUsage?.get("node-b")?.name)
        assertEquals("cl-1", SettingsLiveSubscriptionStore.clonesByEnv.value["env-mac"]?.firstOrNull()?.cloneId)

        frames.clearEnvironment("env-mac")
        assertNull(PullRequestLiveSubscriptionStore.refreshEpochByEnv.value["env-mac"])
        assertNull(SettingsLiveSubscriptionStore.fleetUsageByEnv.value["env-mac"])
    }

    @Test
    fun uP0_7_and_uP1_5_remainingLiveHostFramesAreRoutedToStoresAndListeners() {
        val (frames, threadFlows, _) = newFrames()
        val receivedTerminalFrames = mutableListOf<String>()
        val receivedBrowserOwnerFrames = mutableListOf<String>()
        val receivedAttention = mutableListOf<String>()
        val receivedRemoteLiveView = mutableListOf<Boolean>()
        frames.onTerminalFrame = { _, obj -> receivedTerminalFrames += obj.optString("type") }
        frames.onAttentionFrame = { _, raw -> receivedAttention += raw }
        frames.registerBrowserTabOwnerListener { _, obj -> receivedBrowserOwnerFrames += obj.optString("type") }
        frames.registerLiveViewRemoteListener { _, state -> receivedRemoteLiveView += state.optBoolean("paused") }

        val parsesBefore = frames.inboundJsonParseCount.get()
        val liveFrames = listOf(
            """{"type":"vcs_status_changed","subId":"sub-vcs","cwd":"/repo/goat","revision":7,"updateKind":"local","status":{"clean":false}}""",
            """{"type":"git_action_progress","reqId":"req-git-1","cwd":"/repo/goat","action":"commit","event":{"phase":"running"}}""",
            """{"type":"proactive_changed","subId":"sub-pro","status":{"enabled":true}}""",
            """{"type":"bot_work_changed","subId":"sub-bw","botId":"bot-1","rows":[{"id":"w1","status":"running"}]}""",
            """{"type":"terminal_resume","subId":"sub-term","terminalId":"t-1","cursor":{"epoch":1,"position":99},"resumed":true}""",
            """{"type":"temporary_web_session_alert","alert":{"id":"tws-1","title":"Temp session"}}""",
            """{"type":"phones","subId":"sub-ph","phones":[{"phoneId":"ph-1","name":"Pixel"}]}""",
            """{"type":"browser_tab_owners_caught_up","subId":"sub-bt","threadId":"thr-1","ownerEpoch":"ep-1"}""",
            """{"type":"thread_find_matches","reqId":"req-find-1","threadId":"thr-1","matches":[{"seq":2}],"total":1,"scannedThroughSeq":12}""",
            """{"type":"history_backfill","reqId":"req-bf-1","threadId":"thr-1","lines":[{"seq":2,"type":"item.completed","item":{"id":"u2","type":"user_message","text":"Backfilled turn","createdBy":"user"}}],"hasMore":false}""",
            """{"type":"thread_usage","subId":"sub-tu","threadId":"thr-1","usage":{"inputTokens":1200,"outputTokens":400},"updatedAt":"2026-12-22T00:00:00Z"}""",
            """{"type":"prompt_suggestion","subId":"sub-ps","threadId":"thr-1","suggestion":{"text":"Run gradle unit tests","sourceRunId":"run-9","generatedAt":"2026-12-22T00:00:00Z"}}""",
            """{"type":"thread_groups","subId":"sub-tg","groups":[{"id":"grp-1","title":"Alpha"}],"nextCursor":"c1","hasMore":true}""",
            """{"type":"thread_groups","subId":"sub-tg","groups":[{"id":"grp-2","title":"Beta"}],"cursor":"c1","hasMore":false}""",
            """{"type":"attention","subId":"sub-att","events":[{"id":"att-1"}],"gap":{"from":1}}""",
            """{"type":"agent_cursor","subId":"sub-ac","threadId":"thr-1","snapshot":{"identity":{"targetId":"tab-1","generation":1,"sequence":2},"phase":"moving"}}""",
            """{"type":"appearance_updated","appearance":{"theme":"obsidian"}}""",
            """{"type":"keybindings_updated","rules":[{"command":"send","key":"Enter"}]}""",
            """{"type":"sign_in_changed","kind":"finished"}""",
            """{"type":"live_view_remote_changed","state":{"paused":true}}""",
            """{"type":"storage_cleanup_report","subId":"sub-sc","report":{"reclaimableBytes":4096}}""",
            """{"type":"storage_cleanup_run","subId":"sub-sc","run":{"runId":"run-sc-1","status":"running"}}""",
        )

        for (raw in liveFrames) frames.handleInboundFrame("env-mac", "sock-1", raw)

        assertEquals(parsesBefore + liveFrames.size.toLong(), frames.inboundJsonParseCount.get())
        assertEquals(7L, GitLiveSubscriptionStore.vcsStatusByCwd.value["/repo/goat"]?.revision)
        assertEquals("commit", GitLiveSubscriptionStore.gitActionProgressByReqId.value["req-git-1"]?.action)
        assertTrue(frames.proactiveStatusByEnv.value["env-mac"]?.optBoolean("enabled") == true)
        assertEquals(1, frames.botWorkByBotKey.value["env-mac::bot-1"]?.length())
        assertTrue("terminal_resume" in receivedTerminalFrames)
        assertNotNull(frames.terminalResumeFor("env-mac", "t-1"))
        assertEquals("tws-1", frames.temporaryWebSessionAlertsByEnv.value["env-mac"]?.optString("id"))
        assertEquals(1, SettingsLiveSubscriptionStore.phonesByEnv.value["env-mac"]?.length())
        assertTrue("browser_tab_owners_caught_up" in receivedBrowserOwnerFrames)
        assertEquals("ep-1", frames.browserTabOwnerEpochFor("env-mac::thr-1"))
        assertEquals(1, frames.threadFindMatchesByScopedId.value["env-mac::thr-1"]?.total)
        assertTrue(threadFlows["env-mac::thr-1"]?.value?.items.orEmpty().any { it.body == "Backfilled turn" })
        assertEquals(1200, frames.threadUsageByScopedId.value["env-mac::thr-1"]?.usageJson?.optInt("inputTokens"))
        assertEquals("Run gradle unit tests", PromptSuggestionFrameStore.get("env-mac", "thr-1")?.text)
        val groupsSnap = frames.threadGroupsByEnv.value["env-mac"]
        assertEquals(listOf("grp-1", "grp-2"), groupsSnap?.groups?.map { it.optString("id") })
        assertFalse(groupsSnap?.hasMore == true)
        assertEquals(1, receivedAttention.size)
        assertTrue(frames.attentionEventsByEnv.value["env-mac"]?.hasGap == true)
        assertEquals("moving", frames.agentCursorsByThread.value["env-mac::thr-1"]?.get("tab-1")?.optString("phase"))
        // Hidden agent cursor cleans up the target entry
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"agent_cursor","subId":"sub-ac","threadId":"thr-1","snapshot":{"identity":{"targetId":"tab-1","generation":1,"sequence":3},"phase":"hidden"}}""")
        assertNull(frames.agentCursorsByThread.value["env-mac::thr-1"])
        assertEquals("obsidian", SettingsLiveSubscriptionStore.appearanceByEnv.value["env-mac"]?.optString("theme"))
        assertEquals(1, SettingsLiveSubscriptionStore.keybindingsByEnv.value["env-mac"]?.length())
        assertEquals("finished", SettingsLiveSubscriptionStore.signInChangedByEnv.value["env-mac"])
        assertEquals(listOf(true), receivedRemoteLiveView)
        assertEquals(4096, SettingsLiveSubscriptionStore.storageCleanupReportByEnv.value["env-mac"]?.reportJson?.optInt("reclaimableBytes"))
        assertEquals("run-sc-1", SettingsLiveSubscriptionStore.storageCleanupRunByEnv.value["env-mac"]?.runJson?.optString("runId"))
    }

    @Test
    fun r19C_exhaustive85HostFrameRouterAndZeroParseFastSkip() {
        val wireTypes = LiveGoatCoreClientFrames.knownHostFrameWireTypes()
        assertEquals(85, wireTypes.size)
        assertEquals(85, wireTypes.toSet().size)

        val (frames, _, _) = newFrames()
        var routedCalls = 0
        frames.hostFrameRouterOverride = { raw ->
            routedCalls += 1
            RustNormalizedHostFrame(
                kindName = "THREAD_USAGE",
                domainName = "THREAD_META",
                wireType = "thread_usage",
                subId = "sub-rust",
                reqId = null,
                machineNodeId = "peer-linux",
                machineName = "Linux",
                threadId = "thr-r",
                itemId = null,
                botId = null,
                boardId = null,
                terminalId = null,
                cwd = null,
                sequence = null,
                epoch = null,
                ok = null,
                count = null,
                errorCode = null,
                errorMessage = null,
                hasReplayGap = false,
                requiresResync = false,
                rawJson = raw,
            )
        }

        // Fast skip for RPC/heartbeat frames triggers 0 JSON parses and 0 router calls
        val before = frames.inboundJsonParseCount.get()
        assertEquals("command_result", frames.handleInboundFrame("env-mac", "sock-1", """{"type":"command_result","reqId":"r1","ok":true}"""))
        assertEquals("pong", frames.handleInboundFrame("env-mac", "sock-1", """{"type":"pong","at":"2026-12-22T00:00:00Z"}"""))
        assertEquals(before, frames.inboundJsonParseCount.get())
        assertEquals(0, routedCalls)

        // Subscription frame routes via Rust R-19C and scopes to Rust machineNodeId
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"thread_usage","subId":"sub-rust","threadId":"thr-r","usage":{"inputTokens":500},"updatedAt":"2026-12-22T00:00:00Z"}""")
        assertEquals(1, routedCalls)
        assertEquals("THREAD_USAGE", frames.lastRoutedHostFrame.value?.kindName)
        assertEquals(500, frames.threadUsageByScopedId.value["peer-linux::thr-r"]?.usageJson?.optInt("inputTokens"))
    }

    @Test
    fun r19C_internalDeliveryAndBotChatD3CleanViewWorkInBothRustAndHeadlessModes() {
        // 1. Headless uniffiStub parity checks (Bot Chat D3 clean view)
        val recalledMem = ThreadFeedItem(
            id = "m1", kind = ThreadMessageKind.TOOL, authorLabel = "Memory", body = "Recalled 3 memories",
            timestampLabel = "now",
            toolCall = ToolCallPayload(
                toolName = "memory_recall", commandOrPath = "", summary = "Recalled 3 memories",
                outputPreview = "", status = ToolCallStatus.SUCCEEDED, durationLabel = "", itemType = "turn_memory",
            ),
        )
        assertTrue(LiveGoatCoreClientItemParser.evaluateBotChatCleanView(recalledMem, isBotChat = true).hidden)
        assertEquals(
            RustBotChatSuppressionReason.BOT_CHAT_RECALLED_MEMORY_HIDDEN,
            LiveGoatCoreClientItemParser.evaluateBotChatCleanView(recalledMem, isBotChat = true).reason,
        )
        assertFalse(LiveGoatCoreClientItemParser.evaluateBotChatCleanView(recalledMem, isBotChat = false).hidden)

        val noReply = ThreadFeedItem(id = "a1", kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant", body = "NO_REPLY", timestampLabel = "now")
        assertTrue(LiveGoatCoreClientItemParser.evaluateBotChatCleanView(noReply, isBotChat = true).hidden)
        assertEquals(
            RustBotChatSuppressionReason.SILENT_OR_NO_REPLY,
            LiveGoatCoreClientItemParser.evaluateBotChatCleanView(noReply, isBotChat = true).reason,
        )

        val decisionItem = ThreadFeedItem(id = "d1", kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = "Decision answered: Proceed", timestampLabel = "now")
        assertFalse(LiveGoatCoreClientItemParser.evaluateBotChatCleanView(decisionItem, isBotChat = true).hidden)

        // 2. Direct Rust FFI delegation via R-19C overrides
        ThreadRemoteReportsParser.parseRemoteReportsOverride = { _ ->
            RustRemoteReportsMessage(
                reports = listOf(RustRemoteReport("rr-rust", 1, "thr-9", "Mac", RustRemoteReportStatus.COMPLETED, "completed", true, "Rust body", "Rust body")),
                outside = "",
            )
        }
        ThreadMessageParseCache.clearForTests()
        val parsedRr = ThreadRemoteReportsParser.parse("<remote_reports>\nraw\n</remote_reports>")
        assertEquals("rr-rust", parsedRr?.reports?.firstOrNull()?.id)

        ThreadInternalDeliveryClassifier.classifyDeliveryOverride = { _ ->
            RustInternalDeliveryClassification(
                kind = RustInternalDeliveryKind.WATCHDOG, watchdogCode = "STALL_RUST", scheduledTaskId = null,
                senderLabel = "Watchdog", senderThreadId = null, senderMachine = null,
                summary = "Rust summary", body = "Rust body",
                gateScriptOutput = null, remoteReports = null, prWatch = null, boardWake = null,
            )
        }
        ThreadInternalDeliveryClassifier.stripEnvelopeOverride = { _ ->
            RustStrippedInternalEnvelope("Rust stripped", "Rust stripped body", "RustSender", "thr-s", "Mac")
        }
        ThreadInternalDeliveryClassifier.evaluateBotChatCleanViewOverride = { _ ->
            RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.BOT_CHAT_WORK_TRACE_HIDDEN, null, null)
        }
        ThreadMessageParseCache.clearForTests()
        val classified = ThreadInternalDeliveryClassifier.classify("[GOAT watchdog: STALL] check", isSystemRole = true)
        assertEquals(ThreadInternalDeliveryKind.WATCHDOG, classified?.kind)
        assertEquals("STALL_RUST", classified?.watchdogCode)
        assertEquals("RustSender", ThreadInternalDeliveryClassifier.stripEnvelope("[GOAT: ...] hi").senderLabel)
        assertEquals(
            RustBotChatSuppressionReason.BOT_CHAT_WORK_TRACE_HIDDEN,
            ThreadInternalDeliveryClassifier.evaluateBotChatCleanView(
                RustBotChatCleanViewInput(isBotChat = true, itemKind = RustBotChatItemKind.TOOL_CALL, text = "ls"),
            ).reason,
        )
    }

    @Test
    fun r17B_and_r17C_feedPageProjectionBackfillMarkdownAndBoardWireCorrectly() {
        // 1. R-17C Feed page projection delegates to Rust `projectThreadPageJson`
        var pageCalls = 0
        LiveGoatCoreClientFeedParser.projectThreadPageOverride = { _, _ ->
            pageCalls += 1
            """{"schemaVersion":1,"hasMore":true,"cursors":{"minSeq":10,"maxSeq":20,"oldestSeq":10},"metadata":{"hasOpenRun":true,"sawRunLifecycle":true,"runBoundaries":[{"runId":"run-rust","startedAtMs":1000,"finishedAtMs":null}]}}"""
        }
        val page = LiveGoatCoreClientFeedParser.parseThreadPage(
            """{"hasMore":false,"lines":[{"seq":12,"type":"item.completed","item":{"id":"m1","type":"user_message","text":"Hello","createdBy":"user"}}]}""",
        )
        assertEquals(1, pageCalls)
        assertTrue(page.hasMore)
        assertEquals(10L, page.oldestSeq)
        assertTrue(page.hasOpenRun)
        assertEquals("run-rust", page.runBoundaries.firstOrNull()?.runId)

        // 2. R-17B ThreadSessionHandle replayGap & history_backfill wiring
        val (frames, _, _) = newFrames()
        var caughtUpCalls = 0
        var backfillApplyCalls = 0
        var clearGapCalls = 0
        val fakeSession = object : RustThreadSessionBinding {
            override fun setActiveSurface(surface: NativeClientSurface) = Unit
            override fun openThreadSession(environmentId: String, threadId: String, nowMs: Long) = true
            override fun closeThreadSession(environmentId: String, threadId: String) = true
            override fun applyThreadCaughtUpJson(environmentId: String, caughtUpJson: String): RustThreadBackfillState {
                caughtUpCalls += 1
                return RustThreadBackfillState(environmentId, "thr-bf", "ep-1", 50L, RustReplayGap(10L, 40L, 30L, "ep-1", 50L), null, null, true)
            }
            override fun replayGapState(environmentId: String, threadId: String) =
                RustThreadBackfillState(environmentId, threadId, "ep-1", 50L, RustReplayGap(10L, 40L, 30L, "ep-1", 50L), null, null, true)
            override fun beginHistoryBackfill(environmentId: String, threadId: String, reqId: String, machine: RustBackfillMachineRef?, limit: Int, maxBytes: Int?) =
                RustHistoryBackfillCommand(reqId, threadId, machine, 10L, 40L, limit, maxBytes, "{}")
            override fun applyHistoryBackfillJson(environmentId: String, backfillJson: String): RustHistoryBackfillApplyResult {
                backfillApplyCalls += 1
                return RustHistoryBackfillApplyResult(true, "thr-bf", "bf-1", 1, false, null, null, false)
            }
            override fun failHistoryBackfill(environmentId: String, threadId: String, reqId: String, errorMessage: String) = true
            override fun reconcilePageReadWithReplayGap(environmentId: String, threadId: String, requestedBeforeSeq: Long?, lineSeqs: List<Long>, hasMore: Boolean, isInternal: Boolean) = null
            override fun noteThreadWindowEvicted(environmentId: String, threadId: String, oldestRetainedSeq: Long) = null
            override fun clearReplayGap(environmentId: String, threadId: String): Boolean { clearGapCalls += 1; return true }
            override fun routeHostFrameJson(environmentId: String, rawJson: String) = throw UnsupportedOperationException()
            override fun enqueueSessionDelta(environmentId: String, threadId: String, delta: String, nowMs: Long) = RustSessionCoalesceDecision(null, null, 16L)
            override fun flushDueSessionDeltas(nowMs: Long) = emptyList<RustSessionDeltaPacket>()
            override fun nextSessionFlushDeadlineMs(): Long? = null
            override fun evictSessionsOnMemoryWarning(keepActiveSurface: Boolean) = RustThreadSessionMemoryEviction(emptyList(), 0, 0L)
            override fun sessionStats() = RustThreadSessionStats(0, 0, 0, 0)
            override fun handleStats() = RustActivityHandleStats(0, 0, 0, 0, 0)
        }
        frames.setThreadSessionForTests(fakeSession)
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"thread_caught_up","subId":"s1","threadId":"thr-bf","cursor":{"epoch":"ep-1","seq":50},"replayGap":{"fromSeq":10,"toSeq":40,"omittedCount":30}}""")
        assertEquals(1, caughtUpCalls)
        assertNotNull(frames.replayGapState("env-mac", "thr-bf")?.replayGap)
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"history_backfill","reqId":"bf-1","threadId":"thr-bf","lines":[],"hasMore":false}""")
        assertEquals(1, backfillApplyCalls)
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"thread_reset","subId":"s1","threadId":"thr-bf","epoch":"ep-2"}""")
        assertEquals(1, clearGapCalls)

        // 3. Board projector integrates R-19C `routeHostFrameJson` for machine scoping & resync
        MobileWireBoardProjector.routeBoardFrameOverride = { raw ->
            RustNormalizedHostFrame(
                kindName = "BOARD_UPDATE", domainName = "BOARD", wireType = "board_update",
                subId = null, reqId = null, machineNodeId = "peer-node-9", machineName = "Peer",
                threadId = null, itemId = null, botId = null, boardId = "brd-rust-9", terminalId = null,
                cwd = null, sequence = null, epoch = null, ok = null, count = null, errorCode = "epoch_mismatch",
                errorMessage = "resync", hasReplayGap = false, requiresResync = true, rawJson = raw,
            )
        }
        assertNull(MobileWireBoardProjector.projectBoardUpdate("""{"type":"board_update","update":{}}""", expectedMachineNodeId = "other-node"))
        val resync = MobileWireBoardProjector.projectBoardUpdate("""{"type":"board_update","update":{"error":{"currentEpoch":"ep-9"}}}""", expectedMachineNodeId = "peer-node-9")
        assertTrue(resync is ProjectedBoardUpdate.Resync)
        assertEquals("brd-rust-9", resync?.boardId)
        assertEquals("ep-9", (resync as ProjectedBoardUpdate.Resync).currentEpoch)

        // 4. Markdown Rust seam preserves headless `uniffiStub` parity
        if (!DirectRichMarkdownUniFfi.IS_DIRECT_COMPILED) {
            assertNull(parseRichMarkdownViaRustOrNull("# Hello"))
            assertNull(openRustStreamingMarkdownSessionOrNull())
        }
    }

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    @Test
    fun cGateR1Regressions_backfillCorrelationAndUniffiDirectSanitizeAndGateParity() {
        // 1. P0-1: Unmatched history_backfill (`applied == false`) must NOT mutate threadFlows or complete waiters;
        //    matched `history_backfill` completes waiter with minSeq; matching `error` fails waiter fast.
        val (frames, threadFlows, _) = newFrames()
        val fakeSession = object : RustThreadSessionBinding {
            override fun setActiveSurface(surface: NativeClientSurface) = Unit
            override fun openThreadSession(environmentId: String, threadId: String, nowMs: Long) = true
            override fun closeThreadSession(environmentId: String, threadId: String) = true
            override fun applyThreadCaughtUpJson(environmentId: String, caughtUpJson: String) =
                RustThreadBackfillState(environmentId, "thr-bf2", "ep-1", 50L, RustReplayGap(10L, 40L, 30L, "ep-1", 50L), null, null, true)
            override fun replayGapState(environmentId: String, threadId: String) = null
            override fun beginHistoryBackfill(environmentId: String, threadId: String, reqId: String, machine: RustBackfillMachineRef?, limit: Int, maxBytes: Int?) =
                RustHistoryBackfillCommand(reqId, threadId, machine, 10L, 40L, limit, maxBytes, "{}")
            override fun applyHistoryBackfillJson(environmentId: String, backfillJson: String): RustHistoryBackfillApplyResult {
                val matched = backfillJson.contains("\"bf-match\"")
                return RustHistoryBackfillApplyResult(matched, "thr-bf2", if (matched) "bf-match" else "bf-stale", 1, false, null, null, false)
            }
            override fun failHistoryBackfill(environmentId: String, threadId: String, reqId: String, errorMessage: String) = true
            override fun reconcilePageReadWithReplayGap(environmentId: String, threadId: String, requestedBeforeSeq: Long?, lineSeqs: List<Long>, hasMore: Boolean, isInternal: Boolean) = null
            override fun noteThreadWindowEvicted(environmentId: String, threadId: String, oldestRetainedSeq: Long) = null
            override fun clearReplayGap(environmentId: String, threadId: String) = true
            override fun routeHostFrameJson(environmentId: String, rawJson: String) = throw UnsupportedOperationException()
            override fun enqueueSessionDelta(environmentId: String, threadId: String, delta: String, nowMs: Long) = RustSessionCoalesceDecision(null, null, 16L)
            override fun flushDueSessionDeltas(nowMs: Long) = emptyList<RustSessionDeltaPacket>()
            override fun nextSessionFlushDeadlineMs(): Long? = null
            override fun evictSessionsOnMemoryWarning(keepActiveSurface: Boolean) = RustThreadSessionMemoryEviction(emptyList(), 0, 0L)
            override fun sessionStats() = RustThreadSessionStats(0, 0, 0, 0)
            override fun handleStats() = RustActivityHandleStats(0, 0, 0, 0, 0)
        }
        frames.setThreadSessionForTests(fakeSession)
        val waiterMatch = frames.registerBackfillWaiter("bf-match")
        val waiterErr = frames.registerBackfillWaiter("bf-err")

        // Stale/unmatched frame is ignored completely
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"history_backfill","reqId":"bf-stale","threadId":"thr-bf2","lines":[{"seq":15,"type":"item.completed","item":{"id":"stale","type":"user_message","text":"Stale","createdBy":"user"}}],"hasMore":false}""")
        assertTrue(threadFlows["env-mac::thr-bf2"]?.value?.items.orEmpty().isEmpty())
        assertFalse(waiterMatch.isCompleted)

        // Matched frame applies lines and completes waiter with minSeq=12
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"history_backfill","reqId":"bf-match","threadId":"thr-bf2","lines":[{"seq":12,"type":"item.completed","item":{"id":"ok12","type":"user_message","text":"Fresh","createdBy":"user"}}],"hasMore":false}""")
        assertTrue(waiterMatch.isCompleted)
        assertEquals(12L, waiterMatch.getCompleted())
        assertTrue(threadFlows["env-mac::thr-bf2"]?.value?.items.orEmpty().any { it.body == "Fresh" })

        // Matching HostFrame::Error fails waiter immediately
        frames.handleInboundFrame("env-mac", "sock-1", """{"type":"error","reqId":"bf-err","code":"not_available","message":"unsupported"}""")
        assertTrue(waiterErr.isCompleted)
        assertNotNull(waiterErr.getCompletionExceptionOrNull())

        // 2. P1-2: uniffiDirect sanitizeLeakedProtocolTags strips stray </remote_reports> even when Rust returns input unchanged
        ThreadRemoteReportsParser.sanitizeAssistantTextOverride = { raw, _ -> raw }
        ThreadMessageParseCache.clearForTests()
        assertEquals("Clean answer", ThreadRemoteReportsParser.sanitizeLeakedProtocolTags("Clean answer\n</remote_reports>"))

        // 3. P1-3: uniffiDirect stripEnvelope strips [0-token gate woke] & [Triggered by schedule task:] and preserves gate body + cross-thread priority
        ThreadInternalDeliveryClassifier.stripEnvelopeOverride = { raw ->
            RustStrippedInternalEnvelope(raw.lineSequence().firstOrNull().orEmpty(), raw, null, null, null)
        }
        val strippedSchedule = ThreadInternalDeliveryClassifier.stripEnvelope("[0-token gate woke] [Triggered by schedule task: Nightly CI] Run checks")
        assertEquals("Nightly CI", strippedSchedule.senderLabel)
        assertEquals("Run checks", strippedSchedule.body)

        val crossWithGate = "[GOAT: the agent in GOAT thread \"thr-parent\" sent this message, not the user.]\n<gate-script-output-abc>\nstatus=ok\n</gate-script-output-abc>"
        ThreadInternalDeliveryClassifier.classifyDeliveryOverride = { _ ->
            RustInternalDeliveryClassification(
                kind = RustInternalDeliveryKind.AUTOMATION, watchdogCode = null, scheduledTaskId = null,
                senderLabel = null, senderThreadId = null, senderMachine = null,
                summary = "prompt", body = "prompt",
                gateScriptOutput = RustGateScriptOutputFrame("abc", "status=ok", "prompt"),
                remoteReports = null, prWatch = null, boardWake = null,
            )
        }
        ThreadMessageParseCache.clearForTests()
        assertEquals(
            ThreadInternalDeliveryKind.CROSS_THREAD,
            ThreadInternalDeliveryClassifier.classify(crossWithGate, isSystemRole = true)?.kind,
        )

        val pureGate = "[0-token gate woke]\n[Triggered by schedule task: Nightly]\nCheck build\n<gate-script-output-abc>\nstatus=ok\n</gate-script-output-abc>"
        ThreadMessageParseCache.clearForTests()
        val gatePres = ThreadInternalDeliveryClassifier.classify(pureGate, isSystemRole = true)
        assertEquals(ThreadInternalDeliveryKind.SYSTEM_NOTICE, gatePres?.kind)
        assertEquals("Nightly", gatePres?.senderLabel)
        assertTrue(gatePres?.body?.contains("status=ok") == true)

        // 4. Plain system text is never spuriously hidden in Bot Chat even when Rust override is active
        ThreadInternalDeliveryClassifier.isHiddenInBotChatOverride = { inp -> inp.createdBy == "system" }
        assertFalse(ThreadInternalDeliveryClassifier.isHiddenInBotChat("Plain system info", isSystemRole = true))
    }
}
