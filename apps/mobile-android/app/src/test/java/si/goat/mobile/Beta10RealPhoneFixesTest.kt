package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.LiveBotRoster
import si.goat.mobile.features.bots.newBotUnavailable
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.inboxVisibleKinds
import si.goat.mobile.features.threads.LiveInboxAndThreadsActions
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2LaunchChildState
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta10RealPhoneFixesTest {

    private fun mainSource(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(
            File(relative),
            File("app/$relative"),
            File("apps/mobile-android/app/$relative"),
        ).firstOrNull { it.isFile } ?: error("Missing source file: $relative")
        return file.readText()
    }

    private fun pairedHost(
        envId: String,
        label: String,
        nodeId: String = "pen-node-$envId",
        deviceId: String = "dev-$envId",
    ): PersistedPairedHost = PersistedPairedHost(
        environmentId = envId,
        label = label,
        nodeId = nodeId,
        remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        deviceId = deviceId,
        relays = listOf("wss://relay.example.test"),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    private fun makeRuntime(
        hosts: List<PersistedPairedHost> = emptyList(),
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        dispatcher: kotlinx.coroutines.CoroutineDispatcher = UnconfinedTestDispatcher(),
        clockMs: () -> Long = { 1_770_000_000_000L },
    ): LiveGoatCoreClientRuntime {
        val hostsById = hosts.associateBy { it.environmentId }
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = hosts.firstOrNull()?.label,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = hosts.mapIndexed { idx, h ->
                    HostConnectionSummary(
                        id = h.environmentId,
                        name = h.label,
                        routeKind = h.routeKind,
                        endpointSummary = "Relay",
                        isActive = idx == 0,
                        isOnline = false,
                    )
                },
            ),
        )
        return LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PreviewGoatCoreClient().pairingState.value),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { hostsById[it] },
            allHostsProvider = { hosts },
            ioDispatcher = dispatcher,
            clockMs = clockMs,
        )
    }

    // -------------------------------------------------------------------------
    // Bug 1: Inbox machine-filter canonicalization (paired localNodeId -> envId)
    // -------------------------------------------------------------------------

    @Test
    fun bug1_inboxCanonicalizesPairedHostLocalNodeIdAndPreservesFilterCounts() = runTest(UnconfinedTestDispatcher()) {
        val hostStudio = pairedHost(envId = "env-mac-studio", label = "Mac Studio", nodeId = "pen-studio-26")
        val hostMini = pairedHost(envId = "env-mac-mini", label = "Mac mini", nodeId = "pen-mini-26")
        val rt = makeRuntime(hosts = listOf(hostStudio, hostMini))
        rt.activeEnvironmentId = hostStudio.environmentId
        val actions = LiveGoatCoreClientActions(
            runtime = rt,
            bridge = rt.bridge,
            workspaceFlow = rt.workspaceFlow,
            threadFlows = rt.threadFlows,
            allHostsProvider = { listOf(hostStudio, hostMini) },
            clockMs = rt.clockMs,
        )
        val inboxSurface = LiveInboxAndThreadsActions(rt, actions)

        // Host announces its local mesh nodeId ("node-studio-uuid") in phone_hello
        val helloStudio = JSONObject()
            .put("type", "phone_hello")
            .put("environmentId", "node-studio-uuid")
            .put("label", "Mac Studio")
            .put("phoneId", "aaaaaaaaaaaaaaaaaaaaaaaaaa")
            .put("hello", JSONObject().put("nodeId", "node-studio-uuid"))
        rt.frames.handleInboundFrame("env-mac-studio", "sock-studio", helloStudio.toString())

        val helloMini = JSONObject()
            .put("type", "phone_hello")
            .put("environmentId", "node-mini-uuid")
            .put("label", "Mac mini")
            .put("phoneId", "aaaaaaaaaaaaaaaaaaaaaaaaaa")
            .put("hello", JSONObject().put("nodeId", "node-mini-uuid"))
        rt.frames.handleInboundFrame("env-mac-mini", "sock-mini", helloMini.toString())

        // Inbox frame arrives on env-mac-studio carrying machine.nodeId = "node-studio-uuid" (its own localNodeId!)
        // plus one relayed item for directly-paired peer "node-mini-uuid".
        val inboxFrame = JSONObject()
            .put("type", "inbox")
            .put(
                "items",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("id", "req-1")
                            .put("status", "open")
                            .put("kind", "approval")
                            .put("title", "Run cargo test")
                            .put("machine", JSONObject().put("nodeId", "node-studio-uuid").put("name", "Mac Studio"))
                            .put(
                                "pending",
                                JSONObject()
                                    .put("threadId", "thr-1")
                                    .put("requestId", "req-1")
                                    .put("approval", JSONObject().put("kind", "command").put("prompt", "cargo test")),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("id", "req-2")
                            .put("status", "open")
                            .put("kind", "question")
                            .put("title", "Pick deployment target")
                            .put("machine", JSONObject().put("nodeId", "node-studio-uuid").put("name", "Mac Studio"))
                            .put(
                                "pending",
                                JSONObject()
                                    .put("threadId", "thr-2")
                                    .put("requestId", "req-2")
                                    .put(
                                        "questions",
                                        JSONArray().put(JSONObject().put("id", "q1").put("question", "Which host?")),
                                    ),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("id", "req-3")
                            .put("status", "open")
                            .put("kind", "approval")
                            .put("title", "Push tag on Mac mini")
                            .put("machine", JSONObject().put("nodeId", "node-mini-uuid").put("name", "Mac mini"))
                            .put(
                                "pending",
                                JSONObject()
                                    .put("threadId", "thr-3")
                                    .put("requestId", "req-3")
                                    .put("approval", JSONObject().put("kind", "command").put("prompt", "git push")),
                            ),
                    ),
            )
        rt.frames.handleInboundFrame("env-mac-studio", "sock-studio", inboxFrame.toString())

        // 1. Meta for items on direct transport host MUST keep remoteMachineNodeId == null
        val meta1 = rt.frames.inboxResolutionMeta("req-1")
        assertNotNull(meta1)
        assertNull(
            "Direct transport host's own localNodeId must canonicalize to remoteMachineNodeId = null",
            meta1?.remoteMachineNodeId,
        )
        assertEquals(
            "Scoped threadId must use paired environmentId",
            HostScopedThreadId.format("env-mac-studio", "thr-1"),
            rt.workspaceFlow.value.inboxItems.first { it.id == "req-1" }.threadId,
        )

        // 2. Relayed item for another directly-paired host canonicalizes to that paired host's environmentId
        val meta3 = rt.frames.inboxResolutionMeta("req-3")
        assertNotNull(meta3)
        assertEquals("env-mac-mini", meta3?.remoteMachineNodeId)

        // 3. Selecting Mac Studio in InboxQueueState MUST match its 2 items (NEVER "No matching requests"!)
        val queueItems = inboxSurface.inboxQueue.value.items
        assertEquals(3, queueItems.size)
        val studioFiltered = InboxQueueState(
            items = queueItems,
            selectedMachineId = "env-mac-studio",
        ).filteredItems
        assertEquals(
            "Selecting Mac Studio pill must show its 2 canonicalized items",
            listOf("req-1", "req-2"),
            studioFiltered.map { it.id },
        )

        val miniFiltered = InboxQueueState(
            items = queueItems,
            selectedMachineId = "env-mac-mini",
        ).filteredItems
        assertEquals(
            "Selecting Mac mini pill must show its 1 canonicalized item",
            listOf("req-3"),
            miniFiltered.map { it.id },
        )

        // 4. Filter chips & counts match RN InboxTabScreen.tsx:740-768
        val visibleKinds = inboxVisibleKinds(queueItems)
        assertEquals(listOf(null, InboxQueueKind.APPROVAL, InboxQueueKind.QUESTION), visibleKinds)
        assertEquals(2, queueItems.count { it.kind == InboxQueueKind.APPROVAL })
        assertEquals(1, queueItems.count { it.kind == InboxQueueKind.QUESTION })

        // 5. Card parsing also canonicalizes the paired host's localNodeId -> paired environmentId
        val cardFrame = JSONObject()
            .put("type", "card_changed")
            .put(
                "card",
                JSONObject()
                    .put("id", "thr-relayed-mini")
                    .put("title", "Mini Card")
                    .put("machine", JSONObject().put("nodeId", "node-mini-uuid").put("name", "Mac mini")),
            )
        rt.frames.handleInboundFrame("env-mac-studio", "sock-studio", cardFrame.toString())
        rt.frames.flushCardsNow(forceIfDirtyOnly = false)
        val parsedCard = rt.workspaceFlow.value.threads.firstOrNull { it.title == "Mini Card" }
        assertNotNull(parsedCard)
        assertEquals("env-mac-mini", parsedCard?.environmentId)
    }

    // -------------------------------------------------------------------------
    // Bug 2a: Bounded subscribe_cards bootstrap + NEVER projectPage with cursor
    // -------------------------------------------------------------------------

    @Test
    fun bug2_subscribeCardsSendsInitialProjectPageOnlyWhenCursorIsNullAndStripsOnResume() =
        runTest(UnconfinedTestDispatcher()) {
            val host = pairedHost(envId = "env-hub", label = "Hub")
            val bridge = FakeNativeClientBridge()
            val rt = makeRuntime(hosts = listOf(host), bridge = bridge)
            rt.activeEnvironmentId = host.environmentId

            // 1. Fresh connect (cursor == null): MUST include projectPage { kind:"initial", sort:"settled", launchChildren:true }
            val attached1 = LiveGoatCoreClientRuntime.AttachedSocket("env-hub", "sock-1", 1L)
            rt.attachedSockets["env-hub"] = attached1
            rt.onHostConnected(attached1)

            val initialSub = bridge.sentSubscriptions.lastOrNull { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
            assertNotNull("Initial connect must send subscribe_cards", initialSub)
            assertNull("Initial bootstrap must have null cursor", initialSub!!.cursor)
            val initialParams = JSONObject(initialSub.paramsJson ?: "{}")
            assertTrue(initialParams.optBoolean("includeRemote", false))
            val projectPage = initialParams.optJSONObject("projectPage")
            assertNotNull(
                "Initial subscribe_cards (cursor == null) MUST send bounded projectPage",
                projectPage,
            )
            assertEquals("initial", projectPage!!.optString("kind"))
            assertEquals("settled", projectPage.optString("sort"))
            assertTrue(projectPage.optBoolean("launchChildren", false))

            // 2. Host sends cards_caught_up with saved cursor -> disconnect -> reconnect
            val caughtUp = JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-${initialSub.scopeId}")
                .put("cursor", JSONObject().put("local", 3113).put("remotes", JSONArray()))
            rt.frames.handleInboundFrame("env-hub", "sock-1", caughtUp.toString())
            rt.handleTerminalSocketClose("env-hub", "sock-1", 1L, 1006, null)

            bridge.sentSubscriptions.clear()
            val attached2 = LiveGoatCoreClientRuntime.AttachedSocket("env-hub", "sock-2", 2L)
            rt.attachedSockets["env-hub"] = attached2
            rt.onHostConnected(attached2)

            val resumedSub = bridge.sentSubscriptions.lastOrNull { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
            assertNotNull("Reconnect must replay subscribe_cards", resumedSub)
            assertNotNull("Reconnect must carry saved cursor", resumedSub!!.cursor)
            val resumedParams = JSONObject(resumedSub.paramsJson ?: "{}")
            assertTrue(resumedParams.optBoolean("includeRemote", false))
            assertFalse(
                "CRITICAL dispatch.rs:39: subscribe_cards MUST NEVER include projectPage when cursor/after is non-null",
                resumedParams.has("projectPage"),
            )

            // 3. After cards_reset clears cursor -> disconnect -> reconnect restores bounded projectPage
            val resetFrame = JSONObject()
                .put("type", "cards_reset")
                .put("subId", "sub-${resumedSub.scopeId}")
            rt.frames.handleInboundFrame("env-hub", "sock-2", resetFrame.toString())
            rt.handleTerminalSocketClose("env-hub", "sock-2", 2L, 1006, null)

            bridge.sentSubscriptions.clear()
            val attached3 = LiveGoatCoreClientRuntime.AttachedSocket("env-hub", "sock-3", 3L)
            rt.attachedSockets["env-hub"] = attached3
            rt.onHostConnected(attached3)

            val afterResetSub = bridge.sentSubscriptions.lastOrNull { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
            assertNotNull(afterResetSub)
            assertNull("Cursor must be null after cards_reset", afterResetSub!!.cursor)
            val afterResetParams = JSONObject(afterResetSub.paramsJson ?: "{}")
            assertNotNull(
                "After cards_reset clears cursor, subscribe_cards must again include initial projectPage",
                afterResetParams.optJSONObject("projectPage"),
            )
        }

    // -------------------------------------------------------------------------
    // Bug 2b: Bots tab unblocks as soon as bots arrive (1 slow peer != infinite sync)
    // -------------------------------------------------------------------------

    @Test
    fun bug2_botsTabShowsArrivedBotsWithoutWaitingForeverForSlowPeerCardsCaughtUp() =
        runTest(UnconfinedTestDispatcher()) {
            val hostSlow = pairedHost(envId = "env-slow", label = "Slow Mac")
            val hostFast = pairedHost(envId = "env-fast", label = "Fast Mac")
            val rt = makeRuntime(hosts = listOf(hostSlow, hostFast))
            rt.activeEnvironmentId = hostSlow.environmentId

            val persistence = BotRosterPersistence(clockMs = rt.clockMs, minPersistIntervalMs = 0L)
            val http = LivePenHttp(
                channel = PenChannel.DEV,
                hostFor = { null },
                identityFor = { error("unused") },
                socketFor = { null },
                ioDispatcher = UnconfinedTestDispatcher(),
                execute = { _, _ -> JSONObject() },
            )
            val roster = LiveBotRoster(
                runtime = rt,
                workspace = rt.workspaceFlow,
                paired = { it == "env-slow" || it == "env-fast" },
                reconnect = { CoreActionResult.Accepted },
                http = http,
                persistence = persistence,
            )

            // Mark both hosts online and connect bot roster machines
            rt.attachedSockets["env-slow"] = LiveGoatCoreClientRuntime.AttachedSocket("env-slow", "sock-slow", 1L)
            rt.attachedSockets["env-fast"] = LiveGoatCoreClientRuntime.AttachedSocket("env-fast", "sock-fast", 1L)
            rt.rebuildHostList()
            rt.frames.botRoster.connect("env-slow", "sock-slow", "Slow Mac")
            rt.frames.botRoster.connect("env-fast", "sock-fast", "Fast Mac")

            // On env-fast, bot_changed arrives immediately while cards_caught_up is delayed by 1 slow remote peer
            val botFrame = JSONObject()
                .put("type", "bot_changed")
                .put("subId", "sub-cards-fast")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "bot-main")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-main"),
                )
            rt.frames.handleInboundFrame("env-fast", "sock-fast", botFrame.toString())

            // Even with a pagination frame arriving on a list subId, bot roster must not lose its subscription
            val pageFrame = JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-ws:cards:list:1")
            rt.frames.handleInboundFrame("env-fast", "sock-fast", pageFrame.toString())

            // Case A: Explicitly selecting env-fast MUST render READY immediately once bot_changed arrived!
            roster.selectBotRosterMachine("env-fast")
            val fastSnap = roster.botRoster.value
            assertEquals(
                "Bots tab must NOT stay trapped on PENDING/Syncing once bots have arrived from host",
                BotRosterPhase.READY,
                fastSnap.phase,
            )
            assertEquals(listOf("bot-main"), fastSnap.entries.map { it.id })

            // Case B: Default ("All machines" / selected == null) when active host env-slow has 0 bots and is still syncing,
            // while connected host env-fast ALREADY has bots: must NOT trap the Bots tab on env-slow's empty sync screen!
            roster.selectBotRosterMachine(null)
            val defaultSnap = roster.botRoster.value
            assertEquals(
                "Default Bots roster must surface ready/arrived bots from connected host instead of trapping on 1 slow peer",
                BotRosterPhase.READY,
                defaultSnap.phase,
            )
            assertEquals("env-fast", defaultSnap.environmentId)
            assertEquals(listOf("bot-main"), defaultSnap.entries.map { it.id })
        }

    // -------------------------------------------------------------------------
    // Bug 3a: lastPromptAt never falls back to lastActivityAt / updatedAt
    // -------------------------------------------------------------------------

    @Test
    fun bug3_lastPromptAtUsesAuthoredThenUserMessageMaxCreatedAtAndNeverLastActivityAt() {
        val nowMs = 1_770_000_000_000L

        // Card A: latestUserAuthoredMessageAt wins over later agent-wake latestUserMessageAt and lastActivityAt
        val cardAJson = JSONObject()
            .put("id", "t-authored")
            .put("title", "Authored Prompt")
            .put("status", "running")
            .put("createdAt", "2026-12-20T01:00:00Z")
            .put("latestUserAuthoredMessageAt", "2026-12-20T02:00:00Z")
            .put("latestUserMessageAt", "2026-12-20T09:00:00Z")
            .put("lastActivityAt", "2026-12-20T10:00:00Z")

        // Card B: no latestUserAuthoredMessageAt -> falls back to latestUserMessageAt (NOT lastActivityAt)
        val cardBJson = JSONObject()
            .put("id", "t-user-msg")
            .put("title", "User Message Prompt")
            .put("status", "running")
            .put("createdAt", "2026-12-20T01:30:00Z")
            .put("latestUserMessageAt", "2026-12-20T03:00:00Z")
            .put("lastActivityAt", "2026-12-20T11:00:00Z")

        // Card C: missing createdAt & latestUserMessageAt -> lastPromptEpochMs MUST be null and MUST NOT use lastActivityAt!
        val cardCJson = JSONObject()
            .put("id", "t-activity-only")
            .put("title", "Activity Only")
            .put("status", "running")
            .put("lastActivityAt", "2026-12-20T23:59:00Z")
            .put("updatedAt", "2026-12-20T23:59:00Z")

        val metaA = LiveGoatCoreClientCardMetadata.parseCardMetadata("env-1", "env-1:t-authored", "env-1", emptyMap(), emptyMap(), cardAJson, nowMs)
        val metaB = LiveGoatCoreClientCardMetadata.parseCardMetadata("env-1", "env-1:t-user-msg", "env-1", emptyMap(), emptyMap(), cardBJson, nowMs)
        val metaC = LiveGoatCoreClientCardMetadata.parseCardMetadata("env-1", "env-1:t-activity-only", "env-1", emptyMap(), emptyMap(), cardCJson, nowMs)

        assertEquals(LiveGoatCoreClientProjections.parseRfc3339Ms("2026-12-20T02:00:00Z"), metaA.lastPromptEpochMs)
        assertEquals(LiveGoatCoreClientProjections.parseRfc3339Ms("2026-12-20T03:00:00Z"), metaB.lastPromptEpochMs)
        assertNull("Card with only lastActivityAt/updatedAt must have null lastPromptEpochMs", metaC.lastPromptEpochMs)

        val sumA = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), cardAJson, nowMs)!!.first
        val sumB = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), cardBJson, nowMs)!!.first
        val sumC = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), cardCJson, nowMs)!!.first

        // In Priority (all rank 1 running), order MUST be B (03:00) -> A (02:00) -> C (0, NOT 23:59!)
        val partition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(sumC, sumA, sumB),
                metadataByThreadId = mapOf(sumA.id to metaA, sumB.id to metaB, sumC.id to metaC),
                nowEpochMs = nowMs,
            ),
        )
        assertEquals(
            "Priority sort must use lastPromptAt desc and NEVER fall back to lastActivityAt/updatedAt",
            listOf(sumB.id, sumA.id, sumC.id),
            partition.visibleThreads.map { it.id },
        )

        // Active section also sorts by max(lastPromptAt, unsettledAt), NOT updatedEpochMs/lastActivityAt!
        val activeOldPromptHighActivity = JSONObject()
            .put("id", "t-active-noisy")
            .put("title", "Noisy Active")
            .put("status", "idle")
            .put("createdAt", "2026-12-20T01:00:00Z")
            .put("latestUserMessageAt", "2026-12-20T02:00:00Z")
            .put("lastActivityAt", "2026-12-20T23:59:00Z")
        val activeRecentPrompt = JSONObject()
            .put("id", "t-active-prompted")
            .put("title", "Prompted Active")
            .put("status", "idle")
            .put("createdAt", "2026-12-20T01:00:00Z")
            .put("latestUserMessageAt", "2026-12-20T05:00:00Z")
            .put("lastActivityAt", "2026-12-20T05:01:00Z")

        val sumNoisy = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), activeOldPromptHighActivity, nowMs)!!.first
        val sumPrompted = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), activeRecentPrompt, nowMs)!!.first
        val metaNoisy = LiveGoatCoreClientCardMetadata.parseCardMetadata("env-1", sumNoisy.id, "env-1", emptyMap(), emptyMap(), activeOldPromptHighActivity, nowMs)
        val metaPrompted = LiveGoatCoreClientCardMetadata.parseCardMetadata("env-1", sumPrompted.id, "env-1", emptyMap(), emptyMap(), activeRecentPrompt, nowMs)

        val activePartition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(sumNoisy, sumPrompted),
                metadataByThreadId = mapOf(sumNoisy.id to metaNoisy, sumPrompted.id to metaPrompted),
                nowEpochMs = nowMs,
            ),
        )
        assertEquals(
            "Active threads must sort by lastPromptAt desc, never lastActivityAt/updatedAt",
            listOf(sumPrompted.id, sumNoisy.id),
            activePartition.visibleThreads.map { it.id },
        )
    }

    // -------------------------------------------------------------------------
    // Bug 3b & 3c: Priority, Settled, Launch-Fold lift rules & filled child dots
    // -------------------------------------------------------------------------

    @Test
    fun bug3_settledParentNotFalselyPromotedPinnedChildNotFoldedAndFailedReadStaysSettled() {
        val nowMs = 1_770_000_000_000L
        fun t(id: String, pinned: Boolean = false, updated: Long = 1_000L) = ThreadSummary(
            id = id,
            title = id,
            projectName = "goat",
            environmentName = "Mac",
            updatedRelativeLabel = "1m",
            environmentId = "env-1",
            isPinned = pinned,
            updatedEpochMs = updated,
        )

        // 1. Settled parent + unsettled unread child:
        //    RN staysFoldedUnderLauncher returns FALSE -> child keeps own row in Priority,
        //    settled parent stays in Settled and is NOT falsely promoted into Priority!
        val settledParent = t("settled-parent", updated = 5_000L)
        val unsettledUnreadChild = t("unsettled-unread-child", updated = 6_000L)

        // 2. Settled read FAILED thread MUST stay in Settled (NOT falsely promoted to Priority!)
        val settledReadFailed = t("settled-read-failed", updated = 4_000L)

        // 3. Pinned child launched by an active parent MUST NOT fold under parent (pinned stays on top!)
        val activeParent = t("active-parent", updated = 3_000L)
        val pinnedChild = t("pinned-child", pinned = true, updated = 2_000L)

        // 4. Live working child under a snoozed parent MUST NOT hide under snoozed parent (keeps own row in Priority!)
        val snoozedParent = t("snoozed-parent", updated = 2_500L)
        val workingUnderSnoozed = t("working-under-snoozed", updated = 2_600L)

        val meta = mapOf(
            "settled-parent" to ThreadListItemMetadata(
                threadId = "settled-parent",
                environmentId = "env-1",
                isSettled = true,
                settledEpochMs = 5_000L,
            ),
            "unsettled-unread-child" to ThreadListItemMetadata(
                threadId = "unsettled-unread-child",
                environmentId = "env-1",
                launchedByThreadId = "settled-parent",
                hasUnseenCompletion = true,
                isSettled = false,
                lastPromptEpochMs = 6_000L,
            ),
            "settled-read-failed" to ThreadListItemMetadata(
                threadId = "settled-read-failed",
                environmentId = "env-1",
                status = ThreadListStatus.FAILED,
                hasUnseenCompletion = false,
                isSettled = true,
                settledEpochMs = 4_000L,
            ),
            "active-parent" to ThreadListItemMetadata(
                threadId = "active-parent",
                environmentId = "env-1",
                lastPromptEpochMs = 3_000L,
            ),
            "pinned-child" to ThreadListItemMetadata(
                threadId = "pinned-child",
                environmentId = "env-1",
                launchedByThreadId = "active-parent",
                lastPromptEpochMs = 2_000L,
            ),
            "snoozed-parent" to ThreadListItemMetadata(
                threadId = "snoozed-parent",
                environmentId = "env-1",
                snoozedUntilEpochMs = nowMs + 60_000L,
                snoozedUntilLabel = "1h",
            ),
            "working-under-snoozed" to ThreadListItemMetadata(
                threadId = "working-under-snoozed",
                environmentId = "env-1",
                launchedByThreadId = "snoozed-parent",
                status = ThreadListStatus.WORKING,
                lastPromptEpochMs = 2_600L,
            ),
        )

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(
                    settledParent,
                    unsettledUnreadChild,
                    settledReadFailed,
                    activeParent,
                    pinnedChild,
                    snoozedParent,
                    workingUnderSnoozed,
                ),
                metadataByThreadId = meta,
                nowEpochMs = nowMs,
                settledShelfExpanded = true,
                snoozedShelfExpanded = true,
            ),
        )

        val priorityHeader = result.entries.filterIsInstance<ThreadListV2Entry.PriorityHeader>().single()
        assertEquals(
            "Priority must contain ONLY working-under-snoozed (rank 1) and unsettled-unread-child (rank 2) — NEVER settled-parent or settled-read-failed",
            listOf("working-under-snoozed", "unsettled-unread-child"),
            priorityHeader.rowThreadIds,
        )

        val rowById = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().associateBy { it.thread.id }
        assertEquals("pinned-child must stay a top-level pinned row (depth 0)", 0, rowById["pinned-child"]?.depth)
        assertTrue("pinned-child must render as pinned", rowById["pinned-child"]?.isPinned == true)
        assertTrue("settled-parent must stay settled (slim)", rowById["settled-parent"]?.isSettled == true)
        assertTrue("settled-read-failed must stay settled (slim)", rowById["settled-read-failed"]?.isSettled == true)

        // Verify LaunchGroupRow child dots use RN filled emerald/focus/muted colors (not hollow outlines or faint tertiary gray)
        val sectionSrc = mainSource("features/threads/list/ThreadsSectionComponents.kt")
        assertTrue(
            "Launch group FINISHED child dot must use filled emerald colors.statusOnline matching RN bg-adaptive-emerald-600-400",
            sectionSrc.contains("ThreadListV2LaunchChildState.FINISHED -> colors.statusOnline"),
        )
        assertFalse(
            "Launch group child dots must not use faint foregroundTertiary for FINISHED",
            sectionSrc.contains("ThreadListV2LaunchChildState.FINISHED -> colors.foregroundTertiary"),
        )

        // Verify states cap at MAX_DOTS = 8 when > 8 children are folded
        val bigParent = t("big-parent", updated = 9_000L)
        val tenChildren = (1..10).map { i -> t("big-child-$i", updated = 8_000L + i) }
        val bigMeta = buildMap {
            put("big-parent", ThreadListItemMetadata("big-parent", "env-1"))
            tenChildren.forEach { c ->
                put(c.id, ThreadListItemMetadata(c.id, "env-1", launchedByThreadId = "big-parent"))
            }
        }
        val bigPartition = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(bigParent) + tenChildren, metadataByThreadId = bigMeta),
        )
        val groupRow = bigPartition.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertEquals("Launch group dot list must cap at RN MAX_DOTS = 8", 8, groupRow.states.size)
        assertTrue(groupRow.states.all { it == ThreadListV2LaunchChildState.FINISHED })
    }

    // -------------------------------------------------------------------------
    // Bug 3d: Global terminal roster discovery after cold-start cards arrive
    // -------------------------------------------------------------------------

    @Test
    fun bug3_globalTerminalRosterDiscoversTerminalsAfterColdStartCardsArrive() =
        runTest(UnconfinedTestDispatcher()) {
            val host = pairedHost(envId = "env-1", label = "Mac Studio")
            val nowMs = AtomicLong(1_770_000_000_000L)
            val terminalListCalls = AtomicInteger(0)
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "terminal_list") {
                    terminalListCalls.incrementAndGet()
                    true to JSONObject()
                        .put(
                            "terminals",
                            JSONArray().put(
                                JSONObject()
                                    .put("terminalId", "term-cold-1")
                                    .put("threadId", "thr-term-1")
                                    .put("title", "zsh")
                                    .put("cwd", "/repo")
                                    .put("status", "running")
                                    .put("live", true),
                            ),
                        )
                        .toString()
                } else {
                    true to "{}"
                }
            }
            val rt = makeRuntime(hosts = listOf(host), bridge = bridge, clockMs = { nowMs.get() })
            bridge.subscribeWake { _, _ -> rt.scheduleDrain() }
            rt.activeEnvironmentId = "env-1"
            rt.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
            rt.rebuildHostList()

            val store = LiveThreadsTerminalsStore(rt)
            rt.frames.onCardsCaughtUp = store::onCardsCaughtUp

            // 1. Cold start: loadThreadsTerminals runs BEFORE any cards arrive -> returns 0, MUST NOT poison 15s cooldown!
            val coldResult = store.loadThreadsTerminals()
            assertTrue(coldResult is si.goat.mobile.features.devtools.CoreValueResult.Success)
            assertEquals(0, store.threadsTerminals.value.size)
            assertEquals(0, terminalListCalls.get())

            // 2. 1 second later (well inside 15s cooldown!), a card with canOpenTerminal=true + cards_caught_up arrive!
            //    onCardsCaughtUp MUST trigger automatic terminal discovery without manual re-tap!
            nowMs.addAndGet(1_000L)
            val cardFrame = JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-term-1")
                        .put("title", "Terminal Host Thread")
                        .put("canOpenTerminal", true)
                        .put("updatedAt", "2026-12-20T10:00:00Z"),
                )
            rt.frames.handleInboundFrame("env-1", "sock-1", cardFrame.toString())
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-1").toString(),
            )

            // Must discover the terminal immediately instead of staying stuck at 0!
            assertEquals(1, terminalListCalls.get())
            assertEquals(1, store.threadsTerminals.value.size)
            assertEquals("term-cold-1", store.threadsTerminals.value.single().sessionId)
            assertEquals(TerminalStatus.RUNNING, store.threadsTerminals.value.single().status)

            // 3. Subsequent cards_caught_up in the same connect epoch must NOT spam terminal_list again!
            nowMs.addAndGet(20_000L)
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-1").toString(),
            )
            assertEquals(1, terminalListCalls.get())

            // Verify LiveGoatCoreClient hooks onCardsCaughtUp to trigger terminal discovery once cards arrive
            val liveClientSrc = mainSource("core/rpc/LiveGoatCoreClient.kt")
            assertTrue(
                "LiveGoatCoreClient must wire runtime.frames.onCardsCaughtUp to terminalsStore",
                liveClientSrc.contains("onCardsCaughtUp") && liveClientSrc.contains("terminalsStore"),
            )
        }

    // -------------------------------------------------------------------------
    // C-Gate R1 P0-1, P1-1, P1-2, P1-3, P1-4, P1-5 regressions
    // -------------------------------------------------------------------------

    @Test
    fun cGateR1_p0_1_loadNextCardPageSendsSortSettledForProjectNextCursor() =
        runTest(UnconfinedTestDispatcher()) {
            val host = pairedHost(envId = "env-hub", label = "Hub")
            val bridge = FakeNativeClientBridge()
            val rt = makeRuntime(hosts = listOf(host), bridge = bridge)
            rt.attachedSockets["env-hub"] = LiveGoatCoreClientRuntime.AttachedSocket("env-hub", "sock-1", 1L)

            val cardPageFrame = JSONObject()
                .put("type", "card_page")
                .put("subId", "sub-1")
                .put(
                    "pages",
                    JSONArray().put(
                        JSONObject()
                            .put("projectId", "proj-1")
                            .put("before", "settled-cursor-anchor-1")
                            .put("totalCount", 120)
                            .put("remaining", 100),
                    ),
                )
            rt.frames.handleInboundFrame("env-hub", "sock-1", cardPageFrame.toString())

            bridge.sentSubscriptions.clear()
            assertTrue(rt.loadNextCardPage("env-hub", "proj-1"))

            val pageSub = bridge.sentSubscriptions.last { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
            assertNull("Pagination subscribe_cards must keep cursor null", pageSub.cursor)
            val pageObj = JSONObject(pageSub.paramsJson!!).getJSONObject("projectPage")
            assertEquals("next", pageObj.getString("kind"))
            assertEquals(
                "P0-1: kind=next MUST pass sort=settled to match initial projectPage anchor encoding",
                "settled",
                pageObj.getString("sort"),
            )
            assertEquals("settled-cursor-anchor-1", pageObj.getString("before"))
        }

    @Test
    fun cGateR1_p1_1_relayedInboxReplyPreservesWireNodeIdPrefersDirectAndResetsCanonicalCards() =
        runTest(UnconfinedTestDispatcher()) {
            val hostStudio = pairedHost(envId = "env-mac-studio", label = "Mac Studio", nodeId = "pen-studio")
            val hostMini = pairedHost(envId = "env-mac-mini", label = "Mac mini", nodeId = "pen-mini")
            val bridge = FakeNativeClientBridge()
            val rt = makeRuntime(hosts = listOf(hostStudio, hostMini), bridge = bridge)
            rt.activeEnvironmentId = "env-mac-studio"
            rt.attachedSockets["env-mac-studio"] = LiveGoatCoreClientRuntime.AttachedSocket("env-mac-studio", "sock-studio", 1L)

            // Both hosts announced local mesh nodeIds, then Mini goes offline so Studio relays for it
            rt.frames.handleInboundFrame(
                "env-mac-studio",
                "sock-studio",
                JSONObject()
                    .put("type", "phone_hello")
                    .put("environmentId", "node-studio-uuid")
                    .put("label", "Mac Studio")
                    .put("phoneId", "aaaaaaaaaaaaaaaaaaaaaaaaaa")
                    .put("hello", JSONObject().put("nodeId", "node-studio-uuid"))
                    .toString(),
            )
            rt.frames.handleInboundFrame(
                "env-mac-mini",
                "sock-mini",
                JSONObject()
                    .put("type", "phone_hello")
                    .put("environmentId", "node-mini-uuid")
                    .put("label", "Mac mini")
                    .put("phoneId", "aaaaaaaaaaaaaaaaaaaaaaaaaa")
                    .put("hello", JSONObject().put("nodeId", "node-mini-uuid"))
                    .toString(),
            )
            rt.attachedSockets.remove("env-mac-mini")

            // Studio relays an inbox item from Mini (Mini's direct socket is OFFLINE right now)
            val relayedInbox = JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "req-mini-1")
                            .put("status", "open")
                            .put("kind", "approval")
                            .put("title", "Deploy on Mini")
                            .put("machine", JSONObject().put("nodeId", "node-mini-uuid").put("name", "Mac mini"))
                            .put(
                                "pending",
                                JSONObject()
                                    .put("threadId", "thr-mini-1")
                                    .put("requestId", "req-mini-1")
                                    .put("approval", JSONObject().put("kind", "command").put("prompt", "deploy")),
                            ),
                    ),
                )
            rt.frames.handleInboundFrame("env-mac-studio", "sock-studio", relayedInbox.toString())

            val meta = rt.frames.inboxResolutionMeta("req-mini-1")!!
            assertEquals("env-mac-mini", meta.remoteMachineNodeId)
            assertEquals("node-mini-uuid", meta.wireRemoteMachineNodeId)

            // Case A: Mini direct socket offline -> relay via Studio using RAW wire nodeId ("node-mini-uuid")!
            val (relayTransport, relayRef) = rt.resolveTransportAndMachine(
                targetEnvironmentId = meta.environmentId,
                remoteMachineNodeId = meta.remoteMachineNodeId,
                remoteMachineName = meta.remoteMachineName,
                wireRemoteMachineNodeId = meta.wireRemoteMachineNodeId,
            )
            assertEquals("env-mac-studio", relayTransport)
            assertEquals("node-mini-uuid", relayRef?.optString("nodeId"))

            // Case B: Mini direct socket online -> route DIRECTLY to env-mac-mini with machineRef == null!
            rt.attachedSockets["env-mac-mini"] = LiveGoatCoreClientRuntime.AttachedSocket("env-mac-mini", "sock-mini", 1L)
            val (directTransport, directRef) = rt.resolveTransportAndMachine(
                targetEnvironmentId = meta.environmentId,
                remoteMachineNodeId = meta.remoteMachineNodeId,
                remoteMachineName = meta.remoteMachineName,
                wireRemoteMachineNodeId = meta.wireRemoteMachineNodeId,
            )
            assertEquals("env-mac-mini", directTransport)
            assertNull("When directly paired peer is attached, route directly without machine relay ref", directRef)

            // Case C: Remote cards_reset carrying raw wire nodeId ("node-mini-uuid") clears canonicalized peer cards
            rt.frames.handleInboundFrame(
                "env-mac-studio",
                "sock-studio",
                JSONObject()
                    .put("type", "card_changed")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", "thr-stale-mini")
                            .put("title", "Stale Mini Card")
                            .put("machine", JSONObject().put("nodeId", "node-mini-uuid").put("name", "Mac mini")),
                    )
                    .toString(),
            )
            rt.frames.flushCardsNow(forceIfDirtyOnly = false)
            assertTrue(rt.workspaceFlow.value.threads.any { it.title == "Stale Mini Card" })

            rt.frames.handleInboundFrame(
                "env-mac-studio",
                "sock-studio",
                JSONObject()
                    .put("type", "cards_reset")
                    .put("machine", JSONObject().put("nodeId", "node-mini-uuid").put("name", "Mac mini"))
                    .toString(),
            )
            rt.frames.flushCardsNow(forceIfDirtyOnly = false)
            assertFalse(
                "Remote cards_reset with wire nodeId must clear canonicalized cards for that peer",
                rt.workspaceFlow.value.threads.any { it.title == "Stale Mini Card" },
            )
        }

    @Test
    fun cGateR1_p1_2_p1_3_p1_4_botsFailTimerOpaquePageSubIdAndSyncingNewBotMessage() =
        runTest(UnconfinedTestDispatcher()) {
            val host = pairedHost(envId = "env-fast", label = "Fast Mac")
            val rt = makeRuntime(hosts = listOf(host))
            rt.activeEnvironmentId = "env-fast"
            rt.attachedSockets["env-fast"] = LiveGoatCoreClientRuntime.AttachedSocket("env-fast", "sock-fast", 1L)
            rt.rebuildHostList()
            rt.frames.botRoster.connect("env-fast", "sock-fast", "Fast Mac")

            val persistence = BotRosterPersistence(clockMs = rt.clockMs, minPersistIntervalMs = 0L)
            val http = LivePenHttp(
                channel = PenChannel.DEV,
                hostFor = { null },
                identityFor = { error("unused") },
                socketFor = { null },
                ioDispatcher = UnconfinedTestDispatcher(),
                execute = { _, _ -> JSONObject() },
            )
            val roster = LiveBotRoster(
                runtime = rt,
                workspace = rt.workspaceFlow,
                paired = { true },
                reconnect = { CoreActionResult.Accepted },
                http = http,
                persistence = persistence,
            )

            // P1-3: Mark opaque Rust FFI pagination subId ("sub-2") ignored BEFORE main bot_changed arrives
            rt.frames.botRoster.markIgnoredSubscriptionId("sub-2")
            rt.frames.handleInboundFrame(
                "env-fast",
                "sock-fast",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-2").toString(),
            )
            assertNull(
                "Ignored opaque pagination subId must not hijack botRoster subscription",
                rt.frames.botRoster.machines.value["env-fast"]?.subscription,
            )

            // Main bot_changed arrives on sub-1 while cards_caught_up is delayed >45s
            rt.frames.handleInboundFrame(
                "env-fast",
                "sock-fast",
                JSONObject()
                    .put("type", "bot_changed")
                    .put("subId", "sub-1")
                    .put(
                        "bot",
                        JSONObject()
                            .put("botId", "bot-main")
                            .put("role", "main")
                            .put("name", "GOAT Bot")
                            .put("sessionThreadId", "thr-bot-main"),
                    )
                    .toString(),
            )

            // P1-2: 45s fail timer firing MUST NOT wipe already-arrived bots
            rt.frames.botRoster.fail("env-fast", "sock-fast")
            val snap = roster.botRoster.value
            assertEquals(BotRosterPhase.READY, snap.phase)
            assertNull("45s timer must not overwrite arrived bots with error", snap.error)
            assertEquals(listOf("bot-main"), snap.entries.map { it.id })

            // P1-4: While reading == true and canCreate == false, newBotUnavailable must show syncing, NOT false permission error
            assertEquals(
                "Syncing your bots and recent activity.",
                newBotUnavailable(snap),
            )
        }

    @Test
    fun cGateR1_p1_5_multiHostColdStartTerminalsDoNotStarveSecondHost() =
        runTest(UnconfinedTestDispatcher()) {
            val host1 = pairedHost(envId = "env-1", label = "Host 1")
            val host2 = pairedHost(envId = "env-2", label = "Host 2")
            val nowMs = AtomicLong(1_770_000_000_000L)
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "terminal_list") {
                    val termId = if (rpc.environmentId == "env-1") "term-h1" else "term-h2"
                    val thrId = if (rpc.environmentId == "env-1") "thr-h1" else "thr-h2"
                    true to JSONObject()
                        .put(
                            "terminals",
                            JSONArray().put(
                                JSONObject()
                                    .put("terminalId", termId)
                                    .put("threadId", thrId)
                                    .put("title", "zsh")
                                    .put("cwd", "/repo")
                                    .put("status", "running")
                                    .put("live", true),
                            ),
                        )
                        .toString()
                } else {
                    true to "{}"
                }
            }
            val rt = makeRuntime(hosts = listOf(host1, host2), bridge = bridge, clockMs = { nowMs.get() })
            bridge.subscribeWake { _, _ -> rt.scheduleDrain() }
            rt.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
            rt.attachedSockets["env-2"] = LiveGoatCoreClientRuntime.AttachedSocket("env-2", "sock-2", 1L)
            rt.rebuildHostList()

            val store = LiveThreadsTerminalsStore(rt)
            rt.frames.onCardsCaughtUp = store::onCardsCaughtUp

            // Both Host 1 and Host 2 catch up within 100ms (well inside 15s cooldown!)
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "card_changed").put(
                    "card",
                    JSONObject().put("id", "thr-h1").put("title", "H1").put("canOpenTerminal", true),
                ).toString(),
            )
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-1").toString(),
            )

            nowMs.addAndGet(100L)
            rt.frames.handleInboundFrame(
                "env-2",
                "sock-2",
                JSONObject().put("type", "card_changed").put(
                    "card",
                    JSONObject().put("id", "thr-h2").put("title", "H2").put("canOpenTerminal", true),
                ).toString(),
            )
            rt.frames.handleInboundFrame(
                "env-2",
                "sock-2",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-2").toString(),
            )

            val discoveredIds = store.threadsTerminals.value.map { it.sessionId }.toSet()
            assertEquals(
                "Both Host 1 and Host 2 must discover terminals on cold start without global cooldown starvation",
                setOf("term-h1", "term-h2"),
                discoveredIds,
            )
        }
}
