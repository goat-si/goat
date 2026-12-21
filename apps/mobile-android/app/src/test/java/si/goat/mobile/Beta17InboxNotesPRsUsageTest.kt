package si.goat.mobile

import java.time.ZoneId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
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
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.DecisionHistoryParser
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxFleetFanInDedup
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxUndoClock
import si.goat.mobile.features.inbox.inboxActionableBadgeCount
import si.goat.mobile.features.notes.LiveNotesWireCodec
import si.goat.mobile.features.notes.NoteDeleteOutcome
import si.goat.mobile.features.notes.NoteModelSelection
import si.goat.mobile.features.notes.NoteStartWorkOutcome
import si.goat.mobile.features.notes.NoteStartWorkRequest
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWorkTarget
import si.goat.mobile.features.notes.NoteWriteOutcome
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestCapabilities
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewCapabilities
import si.goat.mobile.features.prs.data.PullRequestReviewerCapabilities
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestViewerPermissions
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.list.PullRequestEnvironmentFallbackResolver
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageFleetHydrator
import si.goat.mobile.features.usage.UsageFleetMachine
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageFleetThread
import si.goat.mobile.features.usage.UsageFleetThreadState
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageTab
import si.goat.mobile.features.usage.UsageViewModel
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17InboxNotesPRsUsageTest {

    private fun pairedHost(envId: String, label: String): PersistedPairedHost = PersistedPairedHost(
        environmentId = envId,
        label = label,
        nodeId = "NODE_$envId",
        remoteNoisePubB64 = "ZmFrZS1ub2lzZS1wdWI=",
        deviceId = "phone-dev-1",
        relays = emptyList(),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    private fun connectLiveHub(
        bridge: FakeNativeClientBridge,
        envId: String,
        label: String,
    ) {
        val sockId = "pen-$envId-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = sockId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            sockId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", label)
                .toString(),
        )
    }

    // -------------------------------------------------------------------------
    // B18-ILP-01: #6417 Inbox from.host, Canonical Relay Dedup & NOT_RESUMABLE
    // -------------------------------------------------------------------------

    @Test
    fun b18Ilp01NotResumableDecisionIsRejectedAndNotDispatched() = runTest {
        val answeredDecisions = mutableListOf<Pair<InboxRequestRef, String>>()
        val notResumableDecision = InboxQueueItem(
            id = "dec-truncated-remote",
            kind = InboxQueueKind.DECISION,
            machineId = "peer-1",
            machineLabel = "Peer 1",
            threadTitle = "Deploy Pipeline",
            title = "Approve production rollout?",
            environmentId = "hub-a",
            requestId = "dec-truncated-remote",
            threadId = "goat2-remote:peer-1:thr-42",
            canOperate = true,
            responseCapability = InboxResponseCapability.NOT_RESUMABLE,
            decisionOptions = listOf(
                InboxDecisionOption("ship", "Ship now"),
                InboxDecisionOption("hold", "Hold"),
            ),
            decisionRecommended = "ship",
        )
        val otherCapabilityDecision = notResumableDecision.copy(
            id = "dec-other-cap",
            requestId = "dec-other-cap",
            responseCapability = InboxResponseCapability.OTHER,
        )
        val liveDecision = notResumableDecision.copy(
            id = "dec-live-1",
            requestId = "dec-live-1",
            responseCapability = InboxResponseCapability.LIVE,
        )
        val queueFlow = MutableStateFlow(
            InboxQueueSnapshot(items = listOf(notResumableDecision, otherCapabilityDecision, liveDecision)),
        )
        val client = object : InboxQueueClient {
            override val inboxQueue: StateFlow<InboxQueueSnapshot> = queueFlow
            override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = CoreActionResult.Accepted
            override suspend fun answerInboxQuestions(
                ref: InboxRequestRef,
                answers: Map<String, si.goat.mobile.features.inbox.InboxQuestionAnswer>,
            ) = CoreActionResult.Accepted

            override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult {
                answeredDecisions += ref to optionId
                return CoreActionResult.Accepted
            }
        }
        val vm = InboxQueueViewModel(client, backgroundScope, InboxUndoClock {})

        // NOT_RESUMABLE and OTHER decisions must NOT dispatch synthetic answers or mutate drafts
        vm.chooseDecision(notResumableDecision, "hold")
        assertEquals("ship", vm.decisionChoice(notResumableDecision))
        vm.answerDecision(notResumableDecision, "ship")
        vm.answerDecision(otherCapabilityDecision, "ship")
        runCurrent()
        assertTrue("NOT_RESUMABLE / OTHER decisions must never dispatch", answeredDecisions.isEmpty())

        // LIVE decision dispatches normally
        vm.chooseDecision(liveDecision, "hold")
        assertEquals("hold", vm.decisionChoice(liveDecision))
        vm.answerDecision(liveDecision, "hold")
        runCurrent()
        assertEquals(1, answeredDecisions.size)
        assertEquals("hold", answeredDecisions.single().second)
    }

    @Test
    fun b18Ilp01InboxCanonicalRelayDedupPrefersDirectAndDeterministicHub() {
        val directApproval = InboxQueueItem(
            id = "direct-appr",
            kind = InboxQueueKind.APPROVAL,
            machineId = "node-worker-1",
            machineLabel = "Worker 1",
            threadTitle = "Build",
            title = "Run gradle",
            environmentId = "node-worker-1",
            requestId = "req-99",
            threadId = "thr-1",
            canOperate = true,
            responseCapability = InboxResponseCapability.LIVE,
        )
        val relayedSameApproval = directApproval.copy(
            id = "hub-b-relayed-appr",
            environmentId = "hub-b",
            threadId = "goat2-remote:node-worker-1:thr-1",
        )
        val hubBRelayedOnly = InboxQueueItem(
            id = "dec-remote-1",
            kind = InboxQueueKind.DECISION,
            machineId = "node-worker-2",
            machineLabel = "Worker 2",
            threadTitle = "Release",
            title = "Cut tag?",
            environmentId = "hub-b",
            requestId = "dec-remote-1",
            threadId = "goat2-remote:node-worker-2:thr-2",
            canOperate = true,
            responseCapability = InboxResponseCapability.LIVE,
        )
        val hubARelayedOnly = hubBRelayedOnly.copy(
            environmentId = "hub-a",
        )

        val snapshot = InboxQueueSnapshot(
            items = listOf(relayedSameApproval, directApproval, hubBRelayedOnly, hubARelayedOnly),
        )
        // Badge count and queue state must deduplicate canonical items across direct + multi-Hub fan-in
        assertEquals(2, inboxActionableBadgeCount(snapshot))
        val state = InboxQueueState(items = snapshot.items)
        assertEquals(2, state.filteredItems.size)
        val keptApproval = state.filteredItems.first { it.kind == InboxQueueKind.APPROVAL }
        assertEquals("Direct owner must win over Hub relay", "node-worker-1", keptApproval.environmentId)
        val keptDecision = state.filteredItems.first { it.kind == InboxQueueKind.DECISION }
        assertEquals("Lexicographically smallest Hub must win multi-Hub relay", "hub-a", keptDecision.environmentId)

        // DecisionHistoryParser must also deduplicate duplicate relayed decision rows and preserve from.host
        val historyJson = JSONObject().put(
            "items",
            JSONArray()
                .put(
                    JSONObject()
                        .put("id", "dec-1")
                        .put("status", "open")
                        .put("title", "Deploy?")
                        .put("from", JSONObject().put("environmentId", "hub-b").put("host", "worker-2")),
                )
                .put(
                    JSONObject()
                        .put("id", "dec-1")
                        .put("status", "open")
                        .put("title", "Deploy?")
                        .put("from", JSONObject().put("environmentId", "hub-a").put("host", "worker-2")),
                ),
        ).toString()
        val page = DecisionHistoryParser.parseHistoryPage(historyJson, fallbackEnvironmentId = "hub-a")
        assertEquals(1, page.items.size)
        assertEquals("worker-2", page.items.single().host)
    }

    // -------------------------------------------------------------------------
    // B18-ILP-03: Real Canonical RN Notes Hub RPCs
    // -------------------------------------------------------------------------

    @Test
    fun b18Ilp03NotesBackendUsesCanonicalNotesHubRpcsForListReadWriteDeleteAndStartWork() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val shaRev1 = "a".repeat(64)
        val shaRev2 = "b".repeat(64)
        bridge.rpcResponder = { req ->
            val p = JSONObject(req.paramsJson)
            when (req.method) {
                "notes.list" -> true to JSONObject()
                    .put(
                        "notes",
                        JSONArray().put(
                            JSONObject()
                                .put("path", "android/plan.md")
                                .put("folder", "android")
                                .put("title", "Beta 17 Plan")
                                .put("status", "doing")
                                .put("pinned", true)
                                .put("preview", "Ship canonical hub notes RPCs")
                                .put("revision", shaRev1)
                                .put("updatedAt", "2026-12-21T10:00:00Z")
                                .put("size", 42)
                                .put("updatedBy", "user")
                                .put("threads", JSONArray()),
                        ),
                    )
                    .put("folders", JSONArray().put("android"))
                    .put("truncated", false)
                    .toString()

                "notes.read" -> true to JSONObject()
                    .put("path", p.getString("path"))
                    .put("folder", "android")
                    .put("title", "Beta 17 Plan")
                    .put("status", "doing")
                    .put("pinned", true)
                    .put("preview", "Ship canonical hub notes RPCs")
                    .put("revision", shaRev1)
                    .put("updatedAt", "2026-12-21T10:00:00Z")
                    .put("size", 42)
                    .put("body", "# Beta 17 Plan\n\nShip canonical hub notes RPCs")
                    .toString()

                "notes.write" -> true to JSONObject()
                    .put("path", p.getString("path"))
                    .put("folder", "android")
                    .put("title", "Beta 17 Plan")
                    .put("status", p.optString("status", "idea"))
                    .put("revision", shaRev2)
                    .put("updatedAt", "2026-12-21T10:05:00Z")
                    .put("size", p.getString("body").length)
                    .put("body", p.getString("body"))
                    .toString()

                "notes.delete" -> true to JSONObject()
                    .put("path", p.getString("path"))
                    .toString()

                "notes.workTargets" -> true to JSONObject()
                    .put(
                        "hub",
                        JSONObject().put(
                            "projects",
                            JSONArray().put(
                                JSONObject()
                                    .put("projectId", "proj-1")
                                    .put("title", "goat")
                                    .put("workspaceRoot", "/work/goat"),
                            ),
                        ),
                    )
                    .put(
                        "hosts",
                        JSONArray().put(
                            JSONObject()
                                .put("host", "lidge")
                                .put("label", "Lidge Builder")
                                .put("kind", "linked"),
                        ),
                    )
                    .toString()

                "notes.workTargetProjects" -> true to JSONObject()
                    .put(
                        "projects",
                        JSONArray().put(
                            JSONObject().put("title", "goat-linux").put("path", "/home/lidge/goat"),
                        ),
                    )
                    .toString()

                "notes.startWork" -> true to JSONObject()
                    .put("threadId", "thr-started-99")
                    .put("host", JSONObject.NULL)
                    .put(
                        "note",
                        JSONObject()
                            .put("path", p.getString("path"))
                            .put("title", "Beta 17 Plan")
                            .put("status", "doing")
                            .put("revision", shaRev2)
                            .put("updatedAt", "2026-12-21T10:06:00Z")
                            .put("body", "# Beta 17 Plan"),
                    )
                    .toString()

                "assets.createUrl" -> true to JSONObject()
                    .put("relativeUrl", "/api/assets/note-tok-77")
                    .put("expiresAt", 1_800_000_000_000L)
                    .toString()

                else -> false to "unexpected rpc ${req.method}"
            }
        }

        val live = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val envId = "env-notes-hub"
        connectLiveHub(bridge, envId, "Notes Hub")

        // Environment access must allow writes when connected even with NO projects/threads
        val access = live.loadNotesEnvironmentAccess(envId) as CoreValueResult.Success
        assertTrue("Connected hub must allow note writes without active workspace thread", access.value.canWrite)
        assertTrue(access.value.connected)

        // notes.list
        val feed = live.loadNotesFeed(envId) as CoreValueResult.Success
        assertEquals(1, feed.value.notes.size)
        assertEquals("android/plan.md", feed.value.notes.single().path)
        assertEquals(listOf("android"), feed.value.folders)
        assertTrue(bridge.sentRpcs.any { it.method == "notes.list" })
        assertTrue(bridge.sentRpcs.none { it.method == "workspace_list_entries" })

        // notes.read
        val doc = live.readNote(envId, "android/plan.md") as CoreValueResult.Success
        assertEquals(shaRev1, doc.value.revision)
        assertTrue(doc.value.body.contains("Ship canonical hub notes RPCs"))
        val readParams = JSONObject(bridge.sentRpcs.last { it.method == "notes.read" }.paramsJson)
        assertEquals("android/plan.md", readParams.getString("path"))

        // notes.write (create with null baseRevision + update with shaRev1)
        val created = live.writeNote(envId, NoteWriteRequest("android/new.md", "# New", NoteStatus.IDEA, baseRevision = null))
        assertTrue(created is CoreValueResult.Success && created.value is NoteWriteOutcome.Saved)
        val createParams = JSONObject(bridge.sentRpcs.last { it.method == "notes.write" }.paramsJson)
        assertEquals("android/new.md", createParams.getString("path"))
        assertTrue("Create must send baseRevision=null", createParams.isNull("baseRevision"))

        val updated = live.writeNote(envId, NoteWriteRequest("android/plan.md", "# Updated", NoteStatus.DONE, baseRevision = shaRev1))
        assertTrue(updated is CoreValueResult.Success && updated.value is NoteWriteOutcome.Saved)
        val updateParams = JSONObject(bridge.sentRpcs.last { it.method == "notes.write" }.paramsJson)
        assertEquals(shaRev1, updateParams.getString("baseRevision"))
        assertEquals("done", updateParams.getString("status"))

        // notes.delete
        val deleted = live.deleteNote(envId, "android/plan.md", shaRev2)
        assertTrue("notes.delete must succeed instead of hardcoded unsupported failure", deleted is CoreValueResult.Success)
        assertEquals(NoteDeleteOutcome.Deleted("android/plan.md"), (deleted as CoreValueResult.Success).value)
        val deleteParams = JSONObject(bridge.sentRpcs.last { it.method == "notes.delete" }.paramsJson)
        assertEquals("android/plan.md", deleteParams.getString("path"))
        assertEquals(shaRev2, deleteParams.getString("baseRevision"))

        // notes.workTargets, notes.workTargetProjects, notes.startWork, assets.createUrl
        val targets = live.loadNoteWorkTargets(envId) as CoreValueResult.Success
        assertEquals(1, targets.value.hubProjects.size)
        assertEquals("proj-1", targets.value.hubProjects.single().projectId)
        assertEquals(1, targets.value.hosts.size)
        assertEquals("lidge", targets.value.hosts.single().host)

        val hostProjects = live.loadNoteWorkTargetProjects(envId, "lidge") as CoreValueResult.Success
        assertEquals(listOf("/home/lidge/goat"), hostProjects.value.map { it.path })

        val started = live.startNoteWork(
            envId,
            NoteStartWorkRequest(
                path = "android/plan.md",
                requestId = "req-start-1",
                target = NoteWorkTarget.Hub("proj-1"),
                modelSelection = NoteModelSelection("anthropic", "claude-opus-4"),
            ),
        ) as CoreValueResult.Success
        assertEquals("thr-started-99", (started.value as NoteStartWorkOutcome.Started).threadId)
        val startParams = JSONObject(bridge.sentRpcs.last { it.method == "notes.startWork" }.paramsJson)
        assertEquals("req-start-1", startParams.getString("requestId"))
        assertEquals("hub", startParams.getJSONObject("target").getString("type"))
        assertEquals("proj-1", startParams.getJSONObject("target").getString("projectId"))

        val minted = live.mintNoteFileUrl(envId, ".attachments/0123456789abcdef.png", "attachment") as CoreValueResult.Success
        assertEquals("/api/assets/note-tok-77", minted.value.url)
        val assetParams = JSONObject(bridge.sentRpcs.last { it.method == "assets.createUrl" }.paramsJson)
        assertEquals("note-file", assetParams.getJSONObject("resource").getString("_tag"))
        assertEquals("attachment", assetParams.getJSONObject("resource").getString("disposition"))
    }

    // -------------------------------------------------------------------------
    // B18-ILP-04: Populate Live Usage fleetOverview / peers
    // -------------------------------------------------------------------------

    @Test
    fun b18Ilp04UsagePopulatesLiveFleetOverviewAndPeersFromCatalogAndFleetRpc() = runTest(UnconfinedTestDispatcher()) {
        // 1. LiveGoatCoreClientUsageAndCatalog.buildUsageSnapshot must populate fleetOverview (non-empty machines)
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_766_100_000_000L })
        val hosts = listOf(
            pairedHost("env-mac", "Mac Studio"),
            pairedHost("env-linux", "Lidge"),
        )
        val window = UsageWindowRequest("2026-12-15", "2026-12-21", "UTC")
        val built = catalog.buildUsageSnapshot(
            window = window,
            targetHosts = hosts,
            connectedEnvIds = setOf("env-mac"),
            fetchedLedgers = emptyMap(),
        )
        assertEquals("buildUsageSnapshot must populate fleetOverview machines", 2, built.fleetOverview.machineCount)
        assertEquals(1, built.fleetOverview.answeringCount)
        assertEquals(1, built.fleetOverview.disconnectedCount)

        // 2. UsageViewModel hydrates fleetOverview & peers from loadFleetUsageSnapshot() + newTaskCatalog + workspace
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-mac", "Mac Studio", "LAN", ConnectionRouteKind.DIRECT_LAN),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "J",
                needsYouCount = 0,
                bots = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = listOf(
                    HostConnectionSummary(
                        id = "env-mac",
                        name = "Mac Studio",
                        routeKind = ConnectionRouteKind.DIRECT_LAN,
                        endpointSummary = "mac.local",
                        isActive = true,
                        isOnline = true,
                    ),
                    HostConnectionSummary(
                        id = "env-linux",
                        name = "Lidge",
                        routeKind = ConnectionRouteKind.TAILSCALE,
                        endpointSummary = "lidge.ts",
                        isActive = false,
                        isOnline = true,
                    ),
                ),
                threads = listOf(
                    ThreadSummary(
                        id = "env-mac::thr-1",
                        title = "Ship Beta 17",
                        projectName = "goat",
                        environmentName = "Mac Studio",
                        updatedRelativeLabel = "1m ago",
                        environmentId = "env-mac",
                        isRunning = true,
                    ),
                ),
            ),
        )
        val taskCatalogFlow = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                hasConnections = true,
                hasLoadedProjects = true,
                environments = listOf(
                    NewTaskEnvironment("env-mac", "Mac Studio", NewTaskConnectionPhase.CONNECTED),
                    NewTaskEnvironment(
                        environmentId = "peer-gpu-1",
                        label = "GPU Box",
                        phase = NewTaskConnectionPhase.CONNECTED,
                        fleet = NewTaskFleetMachine("env-mac", NewTaskFleetStatus.ONLINE),
                    ),
                ),
            ),
        )
        val fakeClient = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = taskCatalogFlow

            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> = CoreValueResult.Success(
                UsageSnapshotData(
                    window = window,
                    environments = listOf(
                        UsageEnvironmentSummary(
                            environmentId = "env-mac",
                            label = "Mac Studio",
                            localNodeId = "env-mac",
                            connected = true,
                            totalTokens = 120_000L,
                            costUsd = 1.45,
                        ),
                    ),
                    // Deliberately empty as returned by legacy live snapshot before B18-ILP-04
                    peers = emptyList(),
                    fleetOverview = UsageFleetOverview(),
                ),
            )

            override suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> =
                CoreValueResult.Success(
                    UsageFleetOverview(
                        machines = listOf(
                            UsageFleetMachine(
                                id = "env-mac",
                                environmentId = "env-mac",
                                label = "Mac Studio",
                                answering = true,
                                connectionLabel = "LAN",
                                threads = listOf(
                                    UsageFleetThread(
                                        threadId = "env-mac::thr-1",
                                        environmentId = "env-mac",
                                        title = "Ship Beta 17",
                                        state = UsageFleetThreadState.RUNNING,
                                        agentLabel = "goat",
                                    ),
                                ),
                            ),
                            UsageFleetMachine(
                                id = "peer-gpu-1",
                                environmentId = "peer-gpu-1",
                                label = "GPU Box",
                                answering = true,
                                connectionLabel = "Relay",
                                threads = listOf(
                                    UsageFleetThread(
                                        threadId = "peer-gpu-1::thr-9",
                                        environmentId = "peer-gpu-1",
                                        title = "Train LoRA",
                                        state = UsageFleetThreadState.ATTENTION,
                                        agentLabel = "ml",
                                    ),
                                ),
                            ),
                        ),
                    ),
                )
        }

        val vm = UsageViewModel(
            coreClient = fakeClient,
            clock = { 1_766_100_000_000L },
            zoneId = ZoneId.of("UTC"),
            autoLoad = true,
        )
        runCurrent()

        val ui = vm.uiState.value
        val snap = ui.snapshot
        assertNotNull(snap)
        assertTrue("Fleet tab must be visible when peers/multi-host fleet data exist", UsageTab.FLEET in ui.availableTabs)
        assertEquals(2, snap!!.fleetOverview.machineCount)
        assertEquals(1, snap.fleetOverview.runningTotal)
        assertEquals(1, snap.fleetOverview.attentionTotal)
        assertEquals(1, snap.peers.size)
        assertEquals("peer-gpu-1", snap.peers.single().nodeId)
        assertEquals("env-mac", snap.peers.single().viaEnvironmentId)
        assertTrue(snap.peers.single().online)
    }

    // -------------------------------------------------------------------------
    // B18-ILP-05: Wire PullRequestEnvironmentFallback.kt into Live PR Flow
    // -------------------------------------------------------------------------

    @Test
    fun b18Ilp05PullRequestDetailViewModelFallsBackToConnectedEnvironmentForSameRepo() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val requestedDetailRefs = mutableListOf<PullRequestRef>()
        val dispatchedActionRefs = mutableListOf<PullRequestRef>()
        val catalogFlow = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                hasConnections = true,
                hasLoadedProjects = true,
                environments = listOf(
                    NewTaskEnvironment("env-offline", "Laptop", NewTaskConnectionPhase.OFFLINE),
                    NewTaskEnvironment("env-online", "Studio", NewTaskConnectionPhase.CONNECTED),
                ),
                projects = listOf(
                    NewTaskProject(
                        environmentId = "env-offline",
                        id = "proj-laptop",
                        title = "goat",
                        workspaceRoot = "/Users/dev/goat",
                        repositoryKey = "github.com/goat-si/goat",
                    ),
                    NewTaskProject(
                        environmentId = "env-online",
                        id = "proj-studio",
                        title = "goat",
                        workspaceRoot = "/Volumes/work/goat",
                        repositoryKey = "github.com/goat-si/goat",
                    ),
                ),
            ),
        )
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalogFlow

            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(
                    listOf(
                        PullRequestEnvironment(
                            id = "env-offline",
                            name = "Laptop",
                            connected = false,
                            canWriteSourceControl = true,
                            canOperate = true,
                            canWatch = true,
                            linksThreads = true,
                            reviewGuidesEnabled = false,
                        ),
                        PullRequestEnvironment(
                            id = "env-online",
                            name = "Studio",
                            connected = true,
                            canWriteSourceControl = true,
                            canOperate = true,
                            canWatch = true,
                            linksThreads = true,
                            reviewGuidesEnabled = false,
                        ),
                    ),
                )

            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                requestedDetailRefs += ref
                if (ref.environmentId != "env-online") {
                    return CoreValueResult.Failure("Host is offline.", isUnavailable = true)
                }
                return CoreValueResult.Success(
                    PullRequestDetail(
                        provider = "github",
                        capabilities = PullRequestCapabilities(
                            diff = true,
                            comment = true,
                            actions = listOf(PullRequestAction.CLOSE, PullRequestAction.MERGE),
                            mergeMethods = listOf(PullRequestMergeMethod.SQUASH),
                            search = true,
                            review = PullRequestReviewCapabilities(true, false, true, true, emptyList()),
                            reviewers = PullRequestReviewerCapabilities(true, true, false),
                        ),
                        viewerPermissions = PullRequestViewerPermissions(
                            actions = listOf(PullRequestAction.CLOSE, PullRequestAction.MERGE),
                            comment = true,
                            resolve = true,
                            verdicts = emptyList(),
                            requestReviewers = true,
                        ),
                        projectId = ref.projectId,
                        projectTitle = "goat",
                        workspaceRoot = "/Volumes/work/goat",
                        repository = ref.repository,
                        number = ref.number,
                        title = "Fallback PR #6417",
                        body = "Loaded via connected fallback host.",
                        url = "https://github.com/goat-si/goat/pull/6417",
                        author = null,
                        state = PullRequestState.OPEN,
                        isDraft = false,
                        mergeability = PullRequestMergeability.MERGEABLE,
                        additions = 10,
                        deletions = 2,
                        changedFiles = 1,
                        headBranch = "feat/fallback",
                        baseBranch = "goat2",
                        createdAt = "2026-12-20T00:00:00Z",
                        updatedAt = "2026-12-21T00:00:00Z",
                        mergedAt = null,
                        closedAt = null,
                        reviewers = emptyList(),
                        labels = emptyList(),
                        checks = emptyList(),
                        mergeMethodsAllowed = setOf(PullRequestMergeMethod.SQUASH),
                        headSha = "deadbeef",
                        viewer = "jun",
                    ),
                )
            }

            override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
                CoreValueResult.Success(
                    PullRequestActivity(
                        comments = emptyList(),
                        commentCount = 0,
                        commentsTruncated = false,
                        reviewThreads = emptyList(),
                        commits = emptyList(),
                    ),
                )

            override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> {
                dispatchedActionRefs += input.ref
                return CoreValueResult.Success(Unit)
            }
        }

        val initialTarget = PullRequestTarget(
            environmentId = "env-offline",
            projectId = "proj-laptop",
            repository = "goat-si/goat",
            number = 6417,
            host = "github.com",
        )
        val vm = PullRequestDetailViewModel(
            target = initialTarget,
            coreClient = client,
            draftStore = ThreadDraftStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        val state = vm.state.value
        assertEquals("Fallback environmentId must become active target", "env-online", state.target.environmentId)
        assertEquals("Fallback projectId must become active target", "proj-studio", state.target.projectId)
        assertNotNull("PR detail must load via fallback environment", state.detail)
        assertEquals("Fallback PR #6417", state.detail?.title)
        assertTrue(
            "Detail load must hit fallback environment env-online",
            requestedDetailRefs.any { it.environmentId == "env-online" && it.projectId == "proj-studio" },
        )

        // Subsequent PR action must dispatch to the fallback environment, not the offline one
        vm.performAction(PullRequestAction.CLOSE)
        runCurrent()
        assertEquals(1, dispatchedActionRefs.size)
        assertEquals("env-online", dispatchedActionRefs.single().environmentId)
        assertEquals("proj-studio", dispatchedActionRefs.single().projectId)
    }

    @Test
    fun b18Ilp03NotesHandlesConflictExistsAmbiguousAndRejectsTraversalPath() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val revCurrent = "c".repeat(64)
        bridge.rpcResponder = { req ->
            when (req.method) {
                "notes.write" -> {
                    val p = JSONObject(req.paramsJson)
                    if (p.getString("path") == "exists.md") {
                        true to JSONObject().put("exists", true).toString()
                    } else {
                        true to JSONObject()
                            .put("conflict", true)
                            .put(
                                "current",
                                JSONObject()
                                    .put("path", p.getString("path"))
                                    .put("title", "Server Version")
                                    .put("status", "doing")
                                    .put("revision", revCurrent)
                                    .put("updatedAt", "2026-12-21T12:00:00Z")
                                    .put("body", "Remote edit"),
                            )
                            .toString()
                    }
                }
                "notes.delete" -> true to JSONObject()
                    .put("conflict", true)
                    .put(
                        "current",
                        JSONObject()
                            .put("path", "conflict.md")
                            .put("title", "Server Version")
                            .put("status", "doing")
                            .put("revision", revCurrent)
                            .put("updatedAt", "2026-12-21T12:00:00Z")
                            .put("body", "Remote edit"),
                    )
                    .toString()
                "notes.startWork" -> true to JSONObject()
                    .put("ambiguous", true)
                    .put("reason", "launch_ambiguous")
                    .put("message", "launch_ambiguous: remote machine timed out")
                    .toString()
                else -> false to "unexpected ${req.method}"
            }
        }
        val live = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        connectLiveHub(bridge, "env-notes-err", "Notes Hub")
        bridge.sentRpcs.clear()

        // Path traversal rejected locally without issuing an RPC
        val traversal = live.readNote("env-notes-err", "../secret.md")
        assertTrue(traversal is CoreValueResult.Failure)
        assertTrue(bridge.sentRpcs.isEmpty())

        // Create exists race
        val existsRes = live.writeNote("env-notes-err", NoteWriteRequest("exists.md", "hi", baseRevision = null))
        assertEquals(CoreValueResult.Success(NoteWriteOutcome.Exists), existsRes)

        // Write conflict returns current server doc
        val writeConflict = live.writeNote("env-notes-err", NoteWriteRequest("conflict.md", "local", baseRevision = "a".repeat(64)))
        assertTrue(writeConflict is CoreValueResult.Success && writeConflict.value is NoteWriteOutcome.Conflict)
        assertEquals(revCurrent, ((writeConflict as CoreValueResult.Success).value as NoteWriteOutcome.Conflict).current.revision)

        // Delete conflict returns current server doc
        val delConflict = live.deleteNote("env-notes-err", "conflict.md", "a".repeat(64))
        assertTrue(delConflict is CoreValueResult.Success && delConflict.value is NoteDeleteOutcome.Conflict)

        // Ambiguous remote startWork
        val ambig = live.startNoteWork(
            "env-notes-err",
            NoteStartWorkRequest("conflict.md", "req-ambig-1", NoteWorkTarget.Host("lidge", "/repo/goat")),
        )
        assertTrue(ambig is CoreValueResult.Success && ambig.value is NoteStartWorkOutcome.Ambiguous)
    }

    @Test
    fun b18Ilp05PullRequestDetailKeepsRequestedEnvironmentWhenConnectedAndFallsBackOnLoadFailure() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val catalogFlow = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                hasConnections = true,
                hasLoadedProjects = true,
                environments = listOf(
                    NewTaskEnvironment("env-primary", "Primary", NewTaskConnectionPhase.CONNECTED),
                    NewTaskEnvironment("env-backup", "Backup", NewTaskConnectionPhase.CONNECTED),
                ),
                projects = listOf(
                    NewTaskProject("env-primary", "proj-p", "goat", "/work/p", repositoryKey = "github.com/goat-si/goat"),
                    NewTaskProject("env-backup", "proj-b", "goat", "/work/b", repositoryKey = "github.com/goat-si/goat"),
                ),
            ),
        )
        val base = PreviewGoatCoreClient()
        var failPrimary = false
        val client = object : GoatCoreClient by base {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalogFlow
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(
                    listOf(
                        PullRequestEnvironment("env-primary", "Primary", true, true, true, true, true, false),
                        PullRequestEnvironment("env-backup", "Backup", true, true, true, true, true, false),
                    ),
                )

            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                if (failPrimary && ref.environmentId == "env-primary") {
                    return CoreValueResult.Failure("Connection reset", isUnavailable = true)
                }
                return CoreValueResult.Success(
                    PullRequestDetail(
                        provider = "github",
                        capabilities = PullRequestCapabilities(
                            diff = true,
                            comment = true,
                            actions = emptyList(),
                            mergeMethods = emptyList(),
                            search = true,
                            review = PullRequestReviewCapabilities(false, false, false, false, emptyList()),
                            reviewers = PullRequestReviewerCapabilities(false, false, false),
                        ),
                        viewerPermissions = PullRequestViewerPermissions(emptyList(), true, false, emptyList(), false),
                        projectId = ref.projectId,
                        projectTitle = "goat",
                        workspaceRoot = "/work",
                        repository = ref.repository,
                        number = ref.number,
                        title = "PR from ${ref.environmentId}",
                        body = "",
                        url = "https://github.com/goat-si/goat/pull/${ref.number}",
                        author = null,
                        state = PullRequestState.OPEN,
                        isDraft = false,
                        mergeability = PullRequestMergeability.MERGEABLE,
                        additions = 1,
                        deletions = 0,
                        changedFiles = 1,
                        headBranch = "feat",
                        baseBranch = "main",
                        createdAt = "2026-12-20T00:00:00Z",
                        updatedAt = "2026-12-21T00:00:00Z",
                        mergedAt = null,
                        closedAt = null,
                        reviewers = emptyList(),
                        labels = emptyList(),
                        checks = emptyList(),
                        mergeMethodsAllowed = emptySet(),
                    ),
                )
            }

            override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
                CoreValueResult.Success(PullRequestActivity(emptyList(), 0, false, emptyList(), emptyList()))
        }

        val initial = PullRequestTarget("env-primary", "proj-p", "goat-si/goat", 42, host = "github.com")
        // 1. Primary healthy -> must stay on env-primary
        val healthyVm = PullRequestDetailViewModel(initial, client, ThreadDraftStore(), backgroundScope, dispatcher)
        runCurrent()
        assertEquals("env-primary", healthyVm.state.value.target.environmentId)
        assertEquals("PR from env-primary", healthyVm.state.value.detail?.title)

        // 2. Primary fails on load -> must automatically fall back to env-backup
        failPrimary = true
        val failingVm = PullRequestDetailViewModel(initial, client, ThreadDraftStore(), backgroundScope, dispatcher)
        runCurrent()
        assertEquals("env-backup", failingVm.state.value.target.environmentId)
        assertEquals("proj-b", failingVm.state.value.target.projectId)
        assertEquals("PR from env-backup", failingVm.state.value.detail?.title)
    }

    // -------------------------------------------------------------------------
    // C-Gate R1 Regression Tests (P0 #1, P0 #2, P1 #3..#7, P2 #1..#3)
    // -------------------------------------------------------------------------

    @Test
    fun cGateR1InboxDedupNonPrefixedItemDispatchesAndStrictPercentDecodePreservesPlus() = runTest {
        val decoded = InboxFleetFanInDedup.decodeRemoteMachineThreadId("goat2-remote:node+1%3Adev:thr-9")
        assertNotNull(decoded)
        assertEquals("node+1:dev", decoded!!.nodeId)
        assertEquals("thr-9", decoded.threadId)
        assertNull(
            "Malformed percent sequence must return null",
            InboxFleetFanInDedup.decodeRemoteMachineThreadId("goat2-remote:bad%ZZ:thr-9"),
        )

        // Single non-prefixed relayed item (machineId != environmentId): deduped item must still match current()
        val rawItem = InboxQueueItem(
            id = "appr-relayed-plain",
            kind = InboxQueueKind.APPROVAL,
            machineId = "peer-1",
            machineLabel = "Peer 1",
            threadTitle = "Build",
            title = "Allow tool",
            environmentId = "hub-a",
            requestId = "req-7",
            threadId = "thr-7",
            canOperate = true,
            responseCapability = InboxResponseCapability.LIVE,
            approvalOptions = listOf(InboxApprovalOption("accept", "Allow once")),
        )
        val deduped = InboxFleetFanInDedup.deduplicateQueueItems(listOf(rawItem)).single()
        assertEquals("peer-1", deduped.fromHost)
        assertEquals(rawItem.requestRef(), deduped.requestRef())

        val dispatched = mutableListOf<InboxRequestRef>()
        val queueFlow = MutableStateFlow(InboxQueueSnapshot(items = listOf(rawItem)))
        val client = object : InboxQueueClient {
            override val inboxQueue: StateFlow<InboxQueueSnapshot> = queueFlow
            override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
                dispatched += ref
                return CoreActionResult.Accepted
            }
            override suspend fun answerInboxQuestions(
                ref: InboxRequestRef,
                answers: Map<String, si.goat.mobile.features.inbox.InboxQuestionAnswer>,
            ) = CoreActionResult.Accepted
        }
        val vm = InboxQueueViewModel(client, backgroundScope, InboxUndoClock {})
        assertTrue(vm.approve(deduped, "accept", grouped = false))
        runCurrent()
        assertEquals(1, dispatched.size)
        assertEquals("peer-1", dispatched.single().fromHost)

        // Multi-Hub workspace dedup picks lexicographically smallest Hub environmentId deterministically
        val wsHubB = InboxItem("id-1", "hub-b::goat2-remote:worker-1:thr-1", "Approve", "s", "Worker 1", InboxItemKind.APPROVAL, "1m", true)
        val wsHubA = wsHubB.copy(threadId = "hub-a::goat2-remote:worker-1:thr-1")
        val wsDeduped = InboxFleetFanInDedup.deduplicateWorkspaceItems(listOf(wsHubB, wsHubA))
        assertEquals(1, wsDeduped.size)
        assertTrue(wsDeduped.single().threadId.startsWith("hub-a::"))
    }

    @Test
    fun cGateR1NotesPreservesBodyWhitespaceRejectsAbsoluteAndHiddenPathsAndGuardsWireMapCollision() = runTest {
        // Leading indentation and trailing newline must be preserved byte-for-byte
        val indentedBody = "    code block line\n\nparagraph\n"
        val doc = LiveNotesWireCodec.parseNoteDocument(
            path = "plan.md",
            raw = JSONObject().put("path", "plan.md").put("body", indentedBody).put("revision", "r1").toString(),
        )
        assertEquals(indentedBody, doc.body)

        // Absolute paths & hidden dotfiles rejected
        assertNull(LiveNotesWireCodec.canonicalNotePath("/etc/passwd.md"))
        assertNull(LiveNotesWireCodec.canonicalNoteAssetPath("/etc/passwd"))
        assertNull(LiveNotesWireCodec.canonicalNoteAssetPath(".env"))
        assertEquals(
            ".attachments/0123456789abcdef.png",
            LiveNotesWireCodec.canonicalNoteAssetPath(".attachments/0123456789abcdef.png"),
        )

        // Nested value.current conflict unwraps cleanly
        val nestedConflict = JSONObject().put(
            "value",
            JSONObject()
                .put("conflict", true)
                .put("current", JSONObject().put("path", "plan.md").put("body", "  remote\n").put("revision", "rev-srv")),
        ).toString()
        val parsedConflict = LiveNotesWireCodec.parseConflictCurrent("plan.md", nestedConflict)
        assertNotNull(parsedConflict)
        assertEquals("rev-srv", parsedConflict!!.revision)
        assertEquals("  remote\n", parsedConflict.body)

        // Guard against native FFI wire_map.rs bot-notes collision (fail closed without misrouting)
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val backingBridge = FakeNativeClientBridge()
        val collidingBridge = object : NativeClientBridge by backingBridge {
            override fun canonicalHostWsMethod(method: String): String = when (method) {
                "notes.list" -> "list_bot_notes"
                "notes.write", "notes.update" -> "write_bot_notes"
                else -> method
            }
        }
        val live = LiveGoatCoreClient(PenChannel.RELEASE, collidingBridge, ioDispatcher = dispatcher)
        connectLiveHub(backingBridge, "env-wire-guard", "Hub")
        backingBridge.sentRpcs.clear()

        val access = live.loadNotesEnvironmentAccess("env-wire-guard") as CoreValueResult.Success
        assertFalse("canWrite must be false when FFI remaps notes.write -> write_bot_notes", access.value.canWrite)
        val listRes = live.loadNotesFeed("env-wire-guard")
        assertTrue("notes.list must fail closed when remapped to list_bot_notes", listRes is CoreValueResult.Failure)
        val writeRes = live.writeNote("env-wire-guard", NoteWriteRequest("plan.md", "hi", baseRevision = null))
        assertTrue("notes.write must fail closed when remapped to write_bot_notes", writeRes is CoreValueResult.Failure)
        assertTrue("No misrouted *_bot_notes RPC may be sent", backingBridge.sentRpcs.isEmpty())
    }

    @Test
    fun cGateR1UsageHydratorNeverPromotesExcludedDirectHostsOrDuplicatesLocalNodeId() {
        val base = UsageSnapshotData(
            window = UsageWindowRequest("2026-12-15", "2026-12-21", "UTC"),
            environments = listOf(
                UsageEnvironmentSummary(
                    environmentId = "env-mac",
                    label = "Mac Studio",
                    localNodeId = "node-mac-1",
                    connected = true,
                ),
            ),
        )
        val catalog = NewTaskCatalog(
            attached = true,
            hasConnections = true,
            environments = listOf(
                NewTaskEnvironment("env-mac", "Mac Studio", NewTaskConnectionPhase.CONNECTED),
                NewTaskEnvironment("env-sibling-direct", "Excluded Laptop", NewTaskConnectionPhase.CONNECTED),
                NewTaskEnvironment(
                    "peer-gpu",
                    "GPU Peer",
                    NewTaskConnectionPhase.CONNECTED,
                    fleet = NewTaskFleetMachine("env-mac", NewTaskFleetStatus.ONLINE),
                ),
            ),
        )
        val fleetRpc = UsageFleetOverview(
            machines = listOf(
                UsageFleetMachine("node-mac-1", "env-mac", "Mac Studio", true, "LAN"),
                UsageFleetMachine("env-sibling-direct", "env-sibling-direct", "Excluded Laptop", true, "LAN"),
                UsageFleetMachine("peer-gpu", "peer-gpu", "GPU Peer", true, "Relay"),
            ),
        )
        val ws = PreviewGoatCoreClient().workspace.value.copy(hosts = emptyList(), threads = emptyList())
        val hydrated = UsageFleetHydrator.hydrateUsageSnapshot(base, fleetRpc, ws, catalog)

        assertEquals("Only relayed peer-gpu should appear in peers, never excluded direct host", listOf("peer-gpu"), hydrated.peers.map { it.nodeId })
        assertEquals("Canonical dedup must merge node-mac-1 and env-mac into 1 machine + 1 peer", 2, hydrated.fleetOverview.machineCount)
    }

    @Test
    fun cGateR1PullRequestFallbackPreventsPingPongWhenBothHostsFailAndRespectsReconnecting() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val catalogFlow = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                hasConnections = true,
                hasLoadedProjects = true,
                environments = listOf(
                    NewTaskEnvironment("env-a", "Host A", NewTaskConnectionPhase.CONNECTED),
                    NewTaskEnvironment("env-b", "Host B", NewTaskConnectionPhase.CONNECTED),
                ),
                projects = listOf(
                    NewTaskProject("env-a", "proj-a", "goat", "/work/a", repositoryKey = "github.com/goat-si/goat"),
                    NewTaskProject("env-b", "proj-b", "goat", "/work/b", repositoryKey = "github.com/goat-si/goat"),
                ),
            ),
        )
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalogFlow
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(
                    listOf(
                        PullRequestEnvironment("env-a", "Host A", true, true, true, true, true, false),
                        PullRequestEnvironment("env-b", "Host B", true, true, true, true, true, false),
                    ),
                )
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
                CoreValueResult.Failure("404 Not Found", isUnavailable = false)
        }
        val targetA = PullRequestTarget("env-a", "proj-a", "goat-si/goat", 9999, host = "github.com")
        val vm = PullRequestDetailViewModel(targetA, client, ThreadDraftStore(), backgroundScope, dispatcher)
        runCurrent()
        assertEquals(
            "When both hosts fail, state.target must NOT bounce to env-b (prevents ping-pong loop)",
            "env-a",
            vm.state.value.target.environmentId,
        )
        assertNull(vm.state.value.detail)
        assertNotNull(vm.state.value.errorMessage)

        // RECONNECTING host must NOT trigger premature fallback even when PullRequestEnvironment.connected == false
        val reconnectingCatalog = NewTaskCatalog(
            attached = true,
            environments = listOf(
                NewTaskEnvironment("env-a", "Host A", NewTaskConnectionPhase.RECONNECTING),
                NewTaskEnvironment("env-b", "Host B", NewTaskConnectionPhase.CONNECTED),
            ),
            projects = catalogFlow.value.projects,
        )
        val prEnvs = listOf(
            PullRequestEnvironment("env-a", "Host A", false, true, true, true, true, false),
            PullRequestEnvironment("env-b", "Host B", true, true, true, true, true, false),
        )
        assertNull(
            "RECONNECTING environment must not prematurely fall back",
            PullRequestEnvironmentFallbackResolver.resolveFallbackTarget(targetA, reconnectingCatalog, prEnvs),
        )
    }
}
