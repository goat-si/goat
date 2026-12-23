package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.NewTaskContextRecordsBridge
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotPendingDraftBridge
import si.goat.mobile.features.bots.chat.GoatBotSendContextBridge
import si.goat.mobile.features.bots.chat.GoatBotTriggerBot
import si.goat.mobile.features.bots.chat.GoatBotTriggerEngine
import si.goat.mobile.features.bots.chat.GoatBotTriggerMachine
import si.goat.mobile.features.bots.chat.GoatBotTriggerSkill
import si.goat.mobile.features.bots.chat.GoatBotTriggerSources
import si.goat.mobile.features.bots.chat.GoatBotTriggerThread
import si.goat.mobile.features.bots.chat.GoatBotTypedAddress
import si.goat.mobile.features.bots.chat.buildBotSendContextRecords
import si.goat.mobile.features.bots.chat.resolveSyncBotAddressRoster
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.BotNote
import si.goat.mobile.features.library.memory.BotNoteHeldBackReason
import si.goat.mobile.features.library.memory.computeBotNotesHeldBack
import si.goat.mobile.features.library.memory.formatBotMemoryChangeDraft
import si.goat.mobile.features.library.memory.formatBotMemoryForgetDraft
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadGoalMenuState
import si.goat.mobile.features.threads.detail.ThreadMessageActionKind
import si.goat.mobile.features.threads.detail.ThreadMessageActionsResolver
import si.goat.mobile.features.threads.detail.ThreadMessageBranchDispatcher
import si.goat.mobile.features.threads.detail.ThreadSiblingBranchOption
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.clearProjectScriptsCacheForTest
import si.goat.mobile.features.threads.detail.headerProjection
import si.goat.mobile.features.threads.detail.loadThreadProjectScriptsCached
import si.goat.mobile.features.threads.detail.menuItemIconForTest
import si.goat.mobile.features.threads.detail.parseAllProjectScriptsFromGoatJson
import si.goat.mobile.features.threads.detail.resolveDefaultGoalMenuActions
import si.goat.mobile.features.threads.detail.resolveThreadRouteHeaderModel
import si.goat.mobile.features.threads.newtask.NewTaskTriggerSupport
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Behavioral & contract verification suite for Android Beta .19 Wave-5B (`AND-19-W5B`):
 * - W5-P0-9: New Task Composer Parity ($, @, /, dictation, expanded model chip, contextRecords/<goat_context>,
 *            explicit cwd + fleet machine routing on workspace_search_entries / CUA / skills)
 * - W5-P1-1: Bot Chat Composer Parity ($, @, /, @bot "To <bot>" chip, sync roster lookup, GoatBotSendContextBridge)
 * - W5-P1-4: Thread Header Overflow & Actions (no GOAT 1 channel.followThread RPCs, goal state gating,
 *            workspace_read_file scripts without caching transient failures, liveTerminalCount, icons, resolvedOnOpenThread)
 * - W5-P1-5: Normal Thread Message Action Sheet (Copy, Copy Markdown, Select, Share, Quote, Edit & Resend,
 *            sibling-branch Switch branch, Fork, Compact & fork via ThreadExtendedActionsClient)
 * - W5-P1-7: MemoryDetails.kt Ask to change/forget wiring (versioned PendingDraftBridge) + safe dead-view preservation.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19NewTaskBotMenusW5BTest {

    private data class RecordedRpc(
        val environmentId: String?,
        val method: String,
        val params: JSONObject,
        val clientRequestId: String?,
    )

    private class RecordingRpcCoreClient(
        workspaceSnapshot: WorkspaceSnapshot,
        private val delegate: GoatCoreClient = PreviewGoatCoreClient(),
        private val rpcHandler: (RecordedRpc) -> CoreValueResult<String> = { CoreValueResult.Success("{}") },
    ) : GoatCoreClient by delegate, LiveViewHostRpc {
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(workspaceSnapshot)
        val rpcCalls = mutableListOf<RecordedRpc>()

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            val call = RecordedRpc(environmentId, method, params, clientRequestId)
            rpcCalls += call
            return rpcHandler(call)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun readMainSource(relativePath: String): String {
        val candidates = listOf(
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("src/main/java/si/goat/mobile/$relativePath"),
        )
        val file = candidates.firstOrNull { it.exists() }
            ?: error("Could not find main source $relativePath from ${File(".").absolutePath}")
        return file.readText()
    }

    private fun sampleWorkspace(
        hosts: List<HostConnectionSummary> = listOf(
            HostConnectionSummary(
                id = "env-hub",
                name = "Mac Studio",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "pen://studio",
                isActive = true,
                isOnline = true,
            ),
            HostConnectionSummary(
                id = "linux-node-1",
                name = "Linux Box",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "fleet://linux",
                isActive = false,
                isOnline = true,
            ),
        ),
        bots: List<BotSummary> = listOf(
            BotSummary(
                id = "bot-main",
                name = "GOAT Bot",
                environmentName = "Mac Studio",
                status = BotRunStatus.ONLINE,
                statusDetail = "Ready",
                activeThreadCount = 1,
                sessionThreadId = "t-bot-main",
            ),
            BotSummary(
                id = "bot-shuffle",
                name = "셔플",
                environmentName = "Mac Studio",
                status = BotRunStatus.ONLINE,
                statusDetail = "Ready",
                activeThreadCount = 0,
                roleSummary = "Daily news",
                sessionThreadId = "t-bot-shuffle",
            ),
        ),
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Connected("env-hub", "Mac Studio", "Pen Relay"),
        activeEnvironmentName = "Mac Studio",
        accountInitial = "J",
        needsYouCount = 0,
        bots = bots,
        threads = listOf(
            ThreadSummary(
                id = "env-hub::t-1",
                title = "Main Thread",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = "env-hub",
                workspaceRoot = "/repo/goat",
                threadCwd = "/repo/goat",
                canOpenTerminal = true,
            ),
        ),
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = hosts,
    )

    // ---- W5-P0-9: New Task Composer Parity ----

    @Test
    fun w5p09_capabilityExpansionPlacesPrBeforeGoatContextAndPrunesDeletedStagedRecords() {
        NewTaskContextRecordsBridge.clearForTest()
        NewTaskContextRecordsBridge.stage(
            "req-pr-order",
            listOf(
                NewTaskContextWireRecord.App("app_safari", "com.apple.Safari", "Safari"),
                NewTaskContextWireRecord.App("app_deleted", "com.apple.Notes", "Notes"),
                NewTaskContextWireRecord.Thread(
                    mentionId = "thr_kept",
                    threadId = "thread-kept",
                    title = "Kept",
                    machineNodeId = "mac-studio-1",
                    machineName = "Mac Studio",
                ),
                NewTaskContextWireRecord.Thread(
                    mentionId = "thr_deleted",
                    threadId = "thread-deleted",
                    title = "Deleted",
                ),
            ),
        )

        val (effectiveText, contextRecords) = NewTaskContextWireCodec.prepareStartThreadTextAndContext(
            requestKey = "req-pr-order",
            rawText = "Use @browser in @Safari and see [Kept](goat-thread://v1/thread-kept), ignore `@phone`",
            pullRequestReference = "https://github.com/goat-si/goat/pull/42",
            appendPullRequestReference = true,
        )

        // PR reference MUST appear BEFORE <goat_context version="1"> so extractCapabilityContextForDisplay works.
        val prIndex = effectiveText.indexOf("PR: https://github.com/goat-si/goat/pull/42")
        val ctxOpenIndex = effectiveText.indexOf("<goat_context version=\"1\">")
        val ctxCloseIndex = effectiveText.indexOf("</goat_context>")
        assertTrue("Expected PR line", prIndex > 0)
        assertTrue("Expected <goat_context> after PR line", ctxOpenIndex > prIndex)
        assertTrue("Expected closing </goat_context> at end", ctxCloseIndex > ctxOpenIndex)
        assertTrue(effectiveText.endsWith("</goat_context>"))
        assertTrue(effectiveText.contains("[Capability: Browser; ref=capability_browser]"))
        assertTrue("Inline code @phone must remain untouched", effectiveText.contains("`@phone`"))
        assertFalse(effectiveText.contains("capability_phone"))

        // Deleted @Notes and deleted thread-deleted MUST be pruned; only Safari + thread-kept remain.
        assertEquals(2, contextRecords.length())
        assertEquals("app", contextRecords.getJSONObject(0).getString("kind"))
        assertEquals("com.apple.Safari", contextRecords.getJSONObject(0).getString("appBundleId"))
        assertEquals("thread", contextRecords.getJSONObject(1).getString("kind"))
        assertEquals("thread-kept", contextRecords.getJSONObject(1).getString("threadId"))
        assertEquals("mac-studio-1", contextRecords.getJSONObject(1).getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun w5p09_machineIdValidationAndSurrogateSafeCodePointTruncationMatchRustContracts() {
        // Rust machine::valid_id: ^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$
        assertTrue(NewTaskContextWireCodec.isValidMachineNodeId("mac-studio_01.local"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId("env:colon"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId("user@host"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId("path/slash"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId(".leading-dot"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId("-leading-dash"))
        assertFalse(NewTaskContextWireCodec.isValidMachineNodeId("a".repeat(257)))

        // Invalid machineNodeId is stripped rather than causing Rust frame rejection.
        val encoded = NewTaskContextWireCodec.encodeContextRecordsJson(
            listOf(
                NewTaskContextWireRecord.Thread(
                    mentionId = "thr_bad_node",
                    threadId = "t-1",
                    title = "🚀".repeat(210), // 210 emoji code points = 420 UTF-16 units
                    machineNodeId = "bad:node/id",
                    machineName = "Bad Node",
                ),
            ),
        )
        assertEquals(1, encoded.length())
        val rec = encoded.getJSONObject(0)
        assertFalse("Invalid machineNodeId must be omitted", rec.has("machine"))
        val title = rec.getString("title")
        assertEquals(200, title.codePointCount(0, title.length))
        assertFalse("Must never end on an unpaired high surrogate", Character.isHighSurrogate(title.last()))

        // Cap enforcement at MAX_COMPOSER_CONTEXT_RECORDS = 32.
        val overCap = (1..40).map { idx ->
            NewTaskContextWireRecord.Thread(mentionId = "thr_$idx", threadId = "t-$idx", title = "T $idx")
        }
        assertEquals(32, NewTaskContextWireCodec.encodeContextRecordsJson(overCap).length())
    }

    @Test
    fun w5p09_fileSearchAndFleetCuaRpcsSendExplicitCwdUploadEnvAndMachineRef() = runTest {
        val client = RecordingRpcCoreClient(
            workspaceSnapshot = sampleWorkspace(),
            rpcHandler = { call ->
                when (call.method) {
                    "workspace_search_entries" -> CoreValueResult.Success(
                        """{"workspaceSearchEntries":{"entries":[{"path":"src/Main.kt","kind":"file"},{"path":"README.md","kind":"file"}],"truncated":false}}""",
                    )
                    "computer_use_permissions" -> CoreValueResult.Success(
                        """{"computerUsePermissions":{"state":"missing","nextStep":"Grant screen recording"}}""",
                    )
                    "list_desktop_apps" -> CoreValueResult.Success(
                        """{"desktopApps":{"apps":[{"name":"Safari","bundleId":"com.apple.Safari"}]}}""",
                    )
                    else -> CoreValueResult.Success("{}")
                }
            },
        )

        // Blank or "." draftCwd skips RPC cleanly.
        assertTrue(NewTaskTriggerSupport.searchWorkspaceEntries(client, "env-hub", "env-hub", false, null, "Main").isEmpty())
        assertTrue(NewTaskTriggerSupport.searchWorkspaceEntries(client, "env-hub", "env-hub", false, ".", "Main").isEmpty())
        assertEquals(0, client.rpcCalls.size)

        // Fleet remote target routes through uploadEnvironmentId ("env-hub") with explicit cwd + machine.nodeId.
        val files = NewTaskTriggerSupport.searchWorkspaceEntries(
            coreClient = client,
            environmentId = "linux-node-1",
            uploadEnvironmentId = "env-hub",
            isFleetTarget = true,
            draftCwd = "/srv/project",
            query = "Main",
        )
        assertEquals(listOf("src/Main.kt", "README.md"), files)
        val searchCall = client.rpcCalls.single()
        assertEquals("env-hub", searchCall.environmentId)
        assertEquals("workspace_search_entries", searchCall.method)
        assertEquals("/srv/project", searchCall.params.getJSONObject("input").getString("cwd"))
        assertEquals("Main", searchCall.params.getJSONObject("input").getString("query"))
        assertEquals("linux-node-1", searchCall.params.getJSONObject("machine").getString("nodeId"))

        // CUA permissions route via uploadEnvironmentId + machine ref.
        val reason = NewTaskTriggerSupport.fetchComputerUseUnavailableReason(
            coreClient = client,
            environmentId = "linux-node-1",
            uploadEnvironmentId = "env-hub",
            isFleetTarget = true,
        )
        assertEquals("Grant screen recording", reason)
        assertEquals("env-hub", client.rpcCalls[1].environmentId)
        assertEquals("linux-node-1", client.rpcCalls[1].params.getJSONObject("machine").getString("nodeId"))

        // list_desktop_apps is local-host-only (closed Rust frame without `machine`): fleet skips RPC cleanly.
        val fleetApps = NewTaskTriggerSupport.fetchDesktopApps(
            coreClient = client,
            environmentId = "linux-node-1",
            uploadEnvironmentId = "env-hub",
            isFleetTarget = true,
        )
        assertTrue(fleetApps.isEmpty())
        assertEquals(2, client.rpcCalls.size)

        // Local host calls list_desktop_apps with NO `machine` field.
        val localApps = NewTaskTriggerSupport.fetchDesktopApps(
            coreClient = client,
            environmentId = "env-hub",
            uploadEnvironmentId = "env-hub",
            isFleetTarget = false,
        )
        assertEquals(1, localApps.size)
        assertEquals("com.apple.Safari", localApps.single().bundleId)
        assertEquals("env-hub", client.rpcCalls[2].environmentId)
        assertEquals("list_desktop_apps", client.rpcCalls[2].method)
        assertFalse(client.rpcCalls[2].params.has("machine"))
    }

    @Test
    fun w5p09_newTaskTriggerSupportHandlesDollarAtSlashAndCurrencyGuard() {
        assertNull(NewTaskTriggerSupport.detectTrigger("Costs \$100 today", 10))
        assertNull(NewTaskTriggerSupport.detectTrigger("```\n\$goat", 9))

        val skillTrigger = NewTaskTriggerSupport.detectTrigger("Run \$go", 7)!!
        assertEquals(ComposerTriggerKind.SKILL, skillTrigger.kind)
        val skillPopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = skillTrigger,
            skills = listOf(
                NewTaskTriggerSupport.SkillCandidate("goat2", "GOAT 2 dev skill"),
                NewTaskTriggerSupport.SkillCandidate("commit", "Git commit helper"),
            ),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )!!
        assertEquals(listOf("\$goat2"), skillPopover.sections.flatMap { it.rows }.map { it.title })

        val atPopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = NewTaskTriggerSupport.detectTrigger("@", 1)!!,
            skills = emptyList(),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = "Accessibility permission required",
            offersPlanMode = false,
        )!!
        assertEquals(listOf("Capabilities", "Categories"), atPopover.sections.map { it.title })
        assertTrue(atPopover.sections[0].rows.first { it.id == "capability:computer" }.inactive)
        assertEquals(listOf("@skill:", "@app:", "@file:", "@thread:"), atPopover.sections[1].rows.mapNotNull { it.trailingHint })

        val fileRow = NewTaskTriggerSupport.buildPopoverState(
            trigger = NewTaskTriggerSupport.detectTrigger("@file:Main", 10)!!,
            skills = emptyList(),
            files = listOf("app/src/MainActivity.kt"),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )!!.sections.single().rows.single()
        assertEquals("[MainActivity.kt](app/src/MainActivity.kt)", fileRow.insertText)

        val slashTitles = NewTaskTriggerSupport.buildPopoverState(
            trigger = NewTaskTriggerSupport.detectTrigger("/", 1)!!,
            skills = listOf(NewTaskTriggerSupport.SkillCandidate("goat2", "GOAT 2 dev")),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )!!.sections.flatMap { it.rows }.map { it.title }
        assertTrue("/model" in slashTitles)
        assertTrue("/skill:goat2" in slashTitles)
    }

    // ---- W5-P1-1: Bot Chat Composer Parity ----

    @Test
    fun w5p11_botTriggersSyncRosterAndSendContextBridgePreserveBotRoutingAndAttachments() {
        val client = RecordingRpcCoreClient(sampleWorkspace())
        // Even with empty async triggerSources, synchronous workspace roster resolves pasted Korean '@셔플'.
        val (syncBots, syncMachines) = resolveSyncBotAddressRoster(client, GoatBotTriggerSources(currentBotId = "bot-main"))
        val typedPasted = GoatBotTriggerEngine.readTypedBotAddress("@셔플 오늘 요약해줘", syncBots, "bot-main", syncMachines)
        assertTrue(typedPasted is GoatBotTypedAddress.Bot)
        val matched = typedPasted as GoatBotTypedAddress.Bot
        assertEquals("bot-shuffle", matched.target.botId)
        assertEquals("오늘 요약해줘", matched.text)

        val unknownBot = GoatBotTriggerEngine.readTypedBotAddress("@ghost hello", syncBots, "bot-main", syncMachines)
        assertTrue(unknownBot is GoatBotTypedAddress.Unknown)
        assertEquals("@ghost", (unknownBot as GoatBotTypedAddress.Unknown).handle)

        // '#' does NOT trigger in bot chat; '$100' currency does NOT trigger.
        assertNull(GoatBotTriggerEngine.detect("#123", 4))
        assertNull(GoatBotTriggerEngine.detect("Price \$100", 10))
        assertEquals("셔플", GoatBotTriggerEngine.formatAtHandle("셔플", "bot-shuffle"))
        assertEquals("Mac-Studio", GoatBotTriggerEngine.formatAtHandle("Mac Studio", "env"))

        val sources = GoatBotTriggerSources(
            skills = listOf(GoatBotTriggerSkill("research", "Deep web research")),
            bots = syncBots,
            currentBotId = "bot-main",
            machines = syncMachines,
            threads = listOf(GoatBotTriggerThread("env-hub", "t-99", "Fix Android composer", 5_000L, null)),
            providerCommands = listOf(
                ProviderSlashCommand("compact", "Compact session"),
                ProviderSlashCommand("plan", "Plan mode"),
                ProviderSlashCommand("summarize", "Summarize conversation"),
            ),
        )
        val atSections = GoatBotTriggerEngine.buildSections(GoatBotTriggerEngine.detect("@", 1)!!, sources, canOpenModel = true, canClear = true)
        assertEquals("Bots", atSections.first().title)
        assertEquals("bot:bot-shuffle", atSections.first().rows.first().id)

        val slashRows = GoatBotTriggerEngine.buildSections(GoatBotTriggerEngine.detect("/", 1)!!, sources, canOpenModel = true, canClear = true)
            .flatMap { it.rows }.map { it.title }
        assertTrue("/clear" in slashRows)
        assertTrue("/model" in slashRows)
        assertTrue("/summarize" in slashRows)
        assertFalse("/plan" in slashRows)
        assertFalse("/compact" in slashRows)

        val botContext = buildBotSendContextRecords(
            targetBot = GoatBotComposerTarget("bot-shuffle", "셔플"),
            text = "Check [Fix Android composer](goat-thread://v1/t-99)",
        )
        assertEquals(2, botContext.length())
        assertEquals("bot", botContext.getJSONObject(0).getString("kind"))
        assertEquals("bot-shuffle", botContext.getJSONObject(0).getString("botId"))
        assertEquals("thread", botContext.getJSONObject(1).getString("kind"))
        assertEquals("t-99", botContext.getJSONObject(1).getString("threadId"))

        // GoatBotSendContextBridge normalizes host-scoped thread IDs ("env-hub::t-bot-main" -> "t-bot-main")
        // so LiveGoatBotFullService.sendMessageInternal always consumes contextRecords with expectedPoolOwner & attachments.
        GoatBotSendContextBridge.clearForTest()
        GoatBotSendContextBridge.stage("env-hub", "env-hub::t-bot-main", botContext, overrideText = "오늘 요약해줘")
        val taken = GoatBotSendContextBridge.take("env-hub", "t-bot-main")
        assertNotNull(taken)
        assertEquals(2, taken!!.contextRecords.length())
        assertEquals("오늘 요약해줘", taken.overrideText)
        assertNull(GoatBotSendContextBridge.take("env-hub", "t-bot-main"))
    }

    // ---- W5-P1-4: Thread Header Overflow & Actions ----

    @Test
    fun w5p14_projectScriptsUsesWorkspaceReadFileAndNeverCachesTransientFailures() = runTest {
        clearProjectScriptsCacheForTest()
        var failNext = true
        val client = RecordingRpcCoreClient(
            workspaceSnapshot = sampleWorkspace(),
            rpcHandler = { call ->
                if (failNext) {
                    failNext = false
                    CoreValueResult.Failure("Host temporarily offline")
                } else {
                    CoreValueResult.Success(
                        JSONObject().put(
                            "workspaceFile",
                            JSONObject()
                                .put("exists", true)
                                .put(
                                    "contents",
                                    """
                                    {
                                      "scripts": [
                                        {"id": "dev", "name": "Dev Server", "command": "pnpm dev"},
                                        {"name": "Setup", "command": "pnpm i", "runOnWorktreeCreate": true},
                                        {"id": "check", "name": "Typecheck", "command": "pnpm typecheck", "runAsCheck": true}
                                      ]
                                    }
                                    """.trimIndent(),
                                ),
                        ).toString(),
                    )
                }
            },
        )

        // First call fails transiently -> returns empty AND does NOT poison cache.
        val first = loadThreadProjectScriptsCached(client, "env-hub::t-1", "env-hub", "/repo/goat", nowMs = 1_000L)
        assertTrue(first.isEmpty())
        assertEquals(1, client.rpcCalls.size)
        assertEquals("workspace_read_file", client.rpcCalls[0].method)
        assertEquals("goat.json", client.rpcCalls[0].params.getString("relativePath"))
        assertTrue(client.rpcCalls[0].params.getBoolean("allowMissing"))

        // Second call within TTL retries and succeeds!
        val second = loadThreadProjectScriptsCached(client, "env-hub::t-1", "env-hub", "/repo/goat", nowMs = 2_000L)
        assertEquals(3, second.size)
        assertEquals("dev", second[0].id)
        assertEquals("goat-file-setup", second[1].id)
        assertEquals("Setup (setup)", second[1].label)
        assertEquals("Typecheck (check)", second[2].label)
        assertEquals(2, client.rpcCalls.size)

        // Third call within 60s TTL hits cache (no extra RPC).
        val third = loadThreadProjectScriptsCached(client, "env-hub::t-1", "env-hub", "/repo/goat", nowMs = 3_000L)
        assertEquals(3, third.size)
        assertEquals(2, client.rpcCalls.size)
    }

    @Test
    fun w5p14_headerGatesGoalStateOmitsFakeFollowAndDuplicateSearchHistoryAndResolvesIcons() {
        // Goal actions strictly gate on active/paused state (NONE hides all 3).
        val dispatched = mutableListOf<GoalControlAction>()
        val noneActions = resolveDefaultGoalMenuActions(true, ThreadGoalMenuState.NONE) { dispatched += it }
        assertNull(noneActions.onPauseGoal)
        assertNull(noneActions.onResumeGoal)
        assertNull(noneActions.onClearGoal)

        val activeActions = resolveDefaultGoalMenuActions(true, ThreadGoalMenuState.ACTIVE) { dispatched += it }
        assertNotNull(activeActions.onPauseGoal)
        assertNull(activeActions.onResumeGoal)
        assertNotNull(activeActions.onClearGoal)
        activeActions.onPauseGoal!!.invoke()
        assertEquals(listOf(GoalControlAction.PAUSE), dispatched)

        val pausedActions = resolveDefaultGoalMenuActions(true, ThreadGoalMenuState.PAUSED) { dispatched += it }
        assertNull(pausedActions.onPauseGoal)
        assertNotNull(pausedActions.onResumeGoal)
        assertNotNull(pausedActions.onClearGoal)
        pausedActions.onResumeGoal!!.invoke()
        pausedActions.onClearGoal!!.invoke()
        assertEquals(listOf(GoalControlAction.PAUSE, GoalControlAction.RESUME, GoalControlAction.CLEAR), dispatched)

        val ref = GoatThreadRef("env-hub", "t-1")
        val ws = sampleWorkspace()
        val scripts = parseAllProjectScriptsFromGoatJson("""{"scripts":[{"id":"dev","name":"Dev","command":"pnpm dev"}]}""")
        val chrome = headerProjection(
            ref = ref,
            state = ThreadUiState(title = "Main Thread", hasSnapshot = true, localWorkspaceAvailable = true),
            workspace = ws,
            projectScripts = scripts,
            liveTerminalCount = 2,
        )
        assertEquals(2, chrome.liveTerminalCount)

        // Default model omits follow/stop-following (no fake GOAT 1 RPCs), omits duplicate search-history, and hides goal actions when NONE.
        val defaultModel = resolveThreadRouteHeaderModel(
            ref = ref,
            state = ThreadUiState(title = "Main Thread", hasSnapshot = true, localWorkspaceAvailable = true),
            workspace = ws,
            loading = false,
            projectScripts = scripts,
            liveTerminalCount = 2,
            routes = ThreadChromeDestinations(runProjectScript = {}, openTerminal = {}),
            onOpenFind = {},
        )
        val defaultIds = defaultModel.menuItems.map { it.id }
        assertTrue("find-in-thread" in defaultIds)
        assertTrue("project-script:dev" in defaultIds)
        assertFalse("search-history" in defaultIds)
        assertFalse("bot-follow" in defaultIds)
        assertFalse("bot-stop-following" in defaultIds)
        assertFalse("goal-pause" in defaultIds)
        assertFalse("goal-resume" in defaultIds)
        assertFalse("goal-clear" in defaultIds)

        val termAction = defaultModel.directActions.first { it.id == "terminal" }
        assertTrue(termAction.selected)
        assertEquals("Open terminal (2 running)", termAction.accessibilityLabel)

        // All header menu items resolve non-null icons.
        listOf(
            "search-history" to "Search history",
            "restore-workspace" to "Restore workspace",
            "goal-pause" to "Pause goal",
            "goal-resume" to "Resume goal",
            "goal-clear" to "Clear goal",
            "resume-queue" to "Resume queue",
            "revert-checkpoint" to "Revert last checkpoint",
        ).forEach { (id, title) ->
            assertNotNull("Expected icon for $id", menuItemIconForTest(id, title))
        }

        // No GOAT 1 channel.followThread / channel.stopFollowingThread anywhere in thread header code.
        val headerActionsSrc = readMainSource("features/threads/detail/ThreadDetailHeaderActions.kt")
        val routeHeaderSrc = readMainSource("features/threads/detail/ThreadRouteHeader.kt")
        assertFalse(headerActionsSrc.contains("channel.followThread"))
        assertFalse(routeHeaderSrc.contains("channel.followThread"))
        assertFalse(headerActionsSrc.contains("channel.stopFollowingThread"))

        // ThreadDetailScreen passes resolvedOnOpenThread (never raw onOpenThread).
        val detailSrc = readMainSource("features/threads/detail/ThreadDetailScreen.kt")
        val screenBody = detailSrc.substringBefore("private fun ThreadFeedPane(")
        assertFalse(screenBody.contains("onOpenThread = onOpenThread"))
    }

    // ---- W5-P1-5: Normal Thread Message Action Sheet ----

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    @Test
    fun w5p15_messageActionSheetDispatchesBranchRpcsAndGatesSwitchBranchOnSiblingHeads() = runTest {
        val rewound = mutableListOf<Triple<String, String, String?>>()
        val switched = mutableListOf<Pair<String, String>>()
        val forked = mutableListOf<String>()
        val opened = mutableListOf<String>()
        val feedback = mutableListOf<String>()

        val extendedClient = object : GoatCoreClient by PreviewGoatCoreClient(), ThreadExtendedActionsClient {
            override suspend fun rewindThreadBranch(
                threadId: String,
                targetRunId: String,
                newText: String?,
                clientRequestId: String?,
            ): CoreActionResult {
                rewound += Triple(threadId, targetRunId, newText)
                return CoreActionResult.Accepted
            }

            override suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult {
                switched += threadId to targetRunId
                return CoreActionResult.Accepted
            }

            override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> {
                forked += threadId
                return CoreActionResult.Accepted to "env-hub::t-compacted"
            }
        }

        val dispatcher = ThreadMessageBranchDispatcher(
            coreClient = extendedClient,
            threadKey = "env-hub::t-1",
            scope = this,
            onOpenThread = { opened += it },
            onFeedback = { feedback += it },
        )
        assertTrue(dispatcher.isAvailable)
        dispatcher.editAndResend("run-1", "Updated prompt")
        dispatcher.switchBranch("run-sibling-2")
        dispatcher.preCompactFork()
        advanceUntilIdle()

        assertEquals(listOf(Triple("env-hub::t-1", "run-1", "Updated prompt")), rewound)
        assertEquals(listOf("env-hub::t-1" to "run-sibling-2"), switched)
        assertEquals(listOf("env-hub::t-1"), forked)
        assertEquals(listOf("env-hub::t-compacted"), opened)
        assertTrue(feedback.isEmpty())

        // SWITCH_BRANCH is hidden unless a non-active sibling branch exists.
        val userItem = ThreadFeedItem("u-1", ThreadMessageKind.USER, "You", "**Bold** prompt", "12:00", runId = "run-1")
        val noSibling = ThreadMessageActionsResolver.actionsForUserMessage(
            item = userItem,
            canOperate = true,
            canEditAndResend = true,
            canSwitchBranch = false,
            canQuote = true,
        )
        assertFalse(ThreadMessageActionKind.SWITCH_BRANCH in noSibling)
        assertTrue(ThreadMessageActionKind.EDIT_AND_RESEND in noSibling)

        val siblingList = listOf(
            ThreadSiblingBranchOption("run-1", "Branch 1", isActive = true),
            ThreadSiblingBranchOption("run-sibling-2", "Branch 2", isActive = false),
        )
        val withSibling = ThreadMessageActionsResolver.actionsForUserMessage(
            item = userItem,
            canOperate = true,
            canEditAndResend = true,
            canSwitchBranch = siblingList.any { !it.isActive },
            canQuote = true,
        )
        assertTrue(ThreadMessageActionKind.SWITCH_BRANCH in withSibling)
        assertEquals("Bold prompt", ThreadMessageActionsResolver.plainTextForCopy("**Bold** prompt"))

        // Message rows must NOT use combinedClickable(onClick = {}) (no spurious tap ripples / TalkBack clicks).
        val rowsSrc = readMainSource("features/threads/detail/ThreadMessageRows.kt")
        assertFalse(rowsSrc.contains("combinedClickable"))
    }

    // ---- W5-P1-7: MemoryDetails.kt + Safe Dead-View Audit ----

    @Test
    fun w5p17_memoryDetailsVersionedDraftBridgePreservesOccupiedDraftsAndKeepsSubagentView() {
        val note = BotNote(index = 0, date = "2026-12-20", text = "Always reply in Korean")
        assertEquals("Please forget this note: \"Always reply in Korean\"", formatBotMemoryForgetDraft(note))
        assertEquals(
            "Please change this note: \"Always reply in Korean\" to: \"Reply in English\"",
            formatBotMemoryChangeDraft(note, "  Reply in English  "),
        )
        assertNull(formatBotMemoryChangeDraft(note, "   "))
        assertNull(formatBotMemoryChangeDraft(note, "Always reply in Korean"))

        val dupNotes = listOf(
            BotNote(index = 0, date = "2026-12-20", text = "Use dark mode"),
            BotNote(index = 1, date = "2026-12-21", text = "Use   dark  mode"),
            BotNote(index = 2, date = "2026-12-21", text = "Unique note"),
        )
        assertEquals(BotNoteHeldBackReason.ALIKE, computeBotNotesHeldBack(dupNotes, false)[0])
        assertNull(computeBotNotesHeldBack(dupNotes, false)[2])
        assertEquals(BotNoteHeldBackReason.TRUNCATED, computeBotNotesHeldBack(dupNotes, true)[2])

        // Versioned bridge bumps version, preserves draft when peeked (e.g. composer occupied), and consumes only on match.
        GoatBotPendingDraftBridge.clearForTest()
        assertEquals(0L, GoatBotPendingDraftBridge.version.value)
        GoatBotPendingDraftBridge.stage("env-hub", "Please forget this note: \"Always reply in Korean\"")
        assertEquals(1L, GoatBotPendingDraftBridge.version.value)
        val peeked = GoatBotPendingDraftBridge.peek("env-hub")
        assertEquals("Please forget this note: \"Always reply in Korean\"", peeked)
        // Still staged if composer was occupied and declined to consume it.
        assertEquals(peeked, GoatBotPendingDraftBridge.peek("env-hub"))
        assertFalse(GoatBotPendingDraftBridge.consumeIfMatches("env-hub", "different text"))
        assertTrue(GoatBotPendingDraftBridge.consumeIfMatches("env-hub", peeked!!))
        assertNull(GoatBotPendingDraftBridge.peek("env-hub"))

        val memorySrc = readMainSource("features/library/memory/MemoryDetails.kt")
        assertFalse(memorySrc.contains("onClick = {}, enabled = false"))

        val subagentView = listOf(
            File("app/src/main/java/si/goat/mobile/features/threads/detail/ThreadSubagentGroupView.kt"),
            File("src/main/java/si/goat/mobile/features/threads/detail/ThreadSubagentGroupView.kt"),
        ).firstOrNull { it.exists() }
        assertNotNull("ThreadSubagentGroupView.kt must NOT be deleted (owned by AND-19-SubagentVsSubthread)", subagentView)
    }
}
