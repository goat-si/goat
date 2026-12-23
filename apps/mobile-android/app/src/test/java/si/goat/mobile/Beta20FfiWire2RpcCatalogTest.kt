package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustCardModelOption
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.ffi.RustPlannedRemoteSubscriptionFrame
import si.goat.mobile.core.ffi.RustRemoteCommandBlock
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.ffi.RustRemoteFleetPeerInput
import si.goat.mobile.core.ffi.RustRemoteGateCheckResult
import si.goat.mobile.core.ffi.RustRemoteSubscriptionCapabilities
import si.goat.mobile.core.ffi.RustRemoteSubscriptionPlan
import si.goat.mobile.core.ffi.RustRemoteSubscriptionSkipReason
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTopic
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTransportMode
import si.goat.mobile.core.ffi.RustResolvedCardMetadata
import si.goat.mobile.core.ffi.RustRoutedRpcEnvelope
import si.goat.mobile.core.ffi.RustRoutedRpcResult
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.ffi.RustSkippedRemoteSubscription
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientRpc
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.rpc.RoutedRpcParamsOutcome
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.notes.LiveNotesWireCodec
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.WorktreeRemoveTarget
import si.goat.mobile.features.threads.resolveExtendedThreadOperationsClient
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first & regression verification suite for AND-20-FFI-Wire-2:
 * - R-19A: `wireBuildRoutedRpcEnvelope[WithGates]`, `wireCheckRemoteCommandGate`,
 *   `wireParseRemoteGateFlagsJson`, `wireMethodSupportsRemoteMachine`, auto-`machine` injection,
 *   self-`machine` stripping, Pen node ID rejection, and local-only fail-closed across
 *   `MobileWireFfi`, `LiveGoatCoreClientRpc`, `LibraryParityRpcExtensions`,
 *   `ThreadControlOperationsDispatcher`, and `LiveNotesWireCodec`.
 * - R-19B: `remoteCatalogLookupCardMetadata`, `remoteCatalogParseCardMetadataJson`,
 *   `remoteCatalogHydrateReadPage[IntoIndexes]`, `remoteCatalogMergeHydratedMetadata`,
 *   `remoteCatalogSynthesizeShellCard`, `remoteCatalogPlanPeerSubscriptions` across
 *   `MobileWireFfi`, `LiveGoatCoreClient`, `LiveGoatCoreClientCardsStore`, and
 *   `LiveGoatCoreClientUsageAndCatalog`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20FfiWire2RpcCatalogTest {

    @After
    fun tearDown() {
        MobileWireFfi.resetTestAdapter()
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    // -------------------------------------------------------------------------
    // R-19A: MobileWireFfi routed envelope, remote gates & fail-closed guards
    // -------------------------------------------------------------------------

    @Test
    fun r19aPrepareRoutedRpcParamsDelegatesToRustFfiAndExtractsCanonicalMachine() {
        var delegated = false
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun buildRoutedRpcEnvelopeWithGates(
                    method: String,
                    paramsJson: String,
                    targetNodeId: String,
                    targetMachineName: String?,
                    transportEnvId: String,
                    reqId: String,
                    clientRequestId: String?,
                    gateFlags: RustRemoteCommandGateFlags?,
                ): RustRoutedRpcResult {
                    delegated = true
                    val payload = JSONObject(paramsJson)
                        .put("type", method)
                        .put("reqId", reqId)
                        .put("clientRequestId", clientRequestId ?: "cid-1")
                        .put("machine", JSONObject().put("nodeId", targetNodeId).put("name", targetMachineName ?: "Peer Mac"))
                    return RustRoutedRpcResult.Ok(
                        RustRoutedRpcEnvelope(
                            method = method,
                            targetNodeId = targetNodeId,
                            transportEnvId = transportEnvId,
                            isRemote = true,
                            injectedMachine = MobileWireFfi.WireMachineRef(targetNodeId, targetMachineName ?: "Peer Mac"),
                            wireHeaderKind = "command",
                            payloadJson = payload.toString(),
                        ),
                    )
                }
            },
        )

        val outcome = MobileWireFfi.prepareRoutedRpcParams(
            method = "git_status",
            params = JSONObject().put("cwd", "/repo"),
            targetNodeId = PEER_UUID,
            targetMachineName = "Peer Mac",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-1",
            gateFlags = MobileWireFfi.allSupportedRemoteCommandGateFlags(),
        )
        assertTrue("Expected R-19A buildRoutedRpcEnvelopeWithGates delegation", delegated)
        assertTrue("Expected Allowed outcome, got $outcome", outcome is RoutedRpcParamsOutcome.Allowed)
        val allowed = outcome as RoutedRpcParamsOutcome.Allowed
        assertFalse(allowed.wireParams.has("type"))
        assertFalse(allowed.wireParams.has("reqId"))
        assertFalse(allowed.wireParams.has("clientRequestId"))
        assertEquals(PEER_UUID, allowed.wireParams.getJSONObject("machine").getString("nodeId"))
        assertEquals("Peer Mac", allowed.wireParams.getJSONObject("machine").getString("name"))
    }

    @Test
    fun r19aStubFallbackEnforcesLocalOnlyPenNodeIdUnparsedRemoteThreadAndGates() {
        // 1. Local-only method targeting remote peer MUST fail closed
        val localOnly = MobileWireFfi.prepareRoutedRpcParams(
            method = "checkpoint_restore",
            params = JSONObject().put("threadId", "thr-1"),
            targetNodeId = PEER_UUID,
            targetMachineName = "Peer",
            transportEnvId = HUB_UUID,
            clientRequestId = null,
            gateFlags = null,
        )
        assertTrue(localOnly is RoutedRpcParamsOutcome.Rejected)
        assertEquals("local_ui_only", (localOnly as RoutedRpcParamsOutcome.Rejected).code)

        // 2. Conflated 26-char Pen node ID MUST fail closed
        val penConflated = MobileWireFfi.prepareRoutedRpcParams(
            method = "git_status",
            params = JSONObject().put("cwd", "/repo"),
            targetNodeId = PEN_NODE_ID,
            targetMachineName = "Bad",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-2",
            gateFlags = null,
        )
        assertTrue(penConflated is RoutedRpcParamsOutcome.Rejected)

        // 3. Unparsed goat2-remote: threadId MUST fail closed
        val unparsedTid = MobileWireFfi.prepareRoutedRpcParams(
            method = "goal_control",
            params = JSONObject().put("threadId", "goat2-remote:$PEER_UUID:thr-9"),
            targetNodeId = PEER_UUID,
            targetMachineName = "Peer",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-3",
            gateFlags = null,
        )
        assertTrue(unparsedTid is RoutedRpcParamsOutcome.Rejected)

        // 4. Remote gate refusal when host lacks remotePanels / remoteStorageSupported
        val noCaps = RustRemoteCommandGateFlags(remotePanels = false, remoteStorageSupported = false)
        val panelBlocked = MobileWireFfi.prepareRoutedRpcParams(
            method = "git_status",
            params = JSONObject().put("cwd", "/repo"),
            targetNodeId = PEER_UUID,
            targetMachineName = "Peer",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-4",
            gateFlags = noCaps,
        )
        assertTrue(panelBlocked is RoutedRpcParamsOutcome.Rejected)
        assertEquals("unavailable", (panelBlocked as RoutedRpcParamsOutcome.Rejected).code)

        val storageBlocked = MobileWireFfi.prepareRoutedRpcParams(
            method = "run_storage_cleanup",
            params = JSONObject().put("background", true),
            targetNodeId = PEER_UUID,
            targetMachineName = "Peer",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-5",
            gateFlags = noCaps,
        )
        assertTrue(storageBlocked is RoutedRpcParamsOutcome.Rejected)
        assertEquals("failed_precondition", (storageBlocked as RoutedRpcParamsOutcome.Rejected).code)

        // 5. Local call strips redundant self-machine for optional_machine_ref methods
        val localSelf = MobileWireFfi.prepareRoutedRpcParams(
            method = "git_status",
            params = JSONObject()
                .put("cwd", "/repo")
                .put("machine", JSONObject().put("nodeId", HUB_UUID).put("name", "Hub")),
            targetNodeId = HUB_UUID,
            targetMachineName = "Hub",
            transportEnvId = HUB_UUID,
            clientRequestId = "crq-6",
            gateFlags = noCaps,
        )
        assertTrue(localSelf is RoutedRpcParamsOutcome.Allowed)
        assertFalse((localSelf as RoutedRpcParamsOutcome.Allowed).wireParams.has("machine"))
    }

    @Test
    fun r19aLiveGoatCoreClientRpcBlocksGatedAndLocalOnlyRemoteBeforeWire() = runTest {
        val bridge = FakeNativeClientBridge()
        val attached = LiveGoatCoreClientRuntime.AttachedSocket(HUB_UUID, "sock-1", 1L)
        val rpc = LiveGoatCoreClientRpc(bridge, { attached }, { 1_000L })

        val parsed = rpc.updateGateFlagsFromHostStatusJson(
            HUB_UUID,
            JSONObject()
                .put("type", "host_status")
                .put("remotePanels", false)
                .put("remoteStorage", false)
                .put("remoteMemory", true)
                .toString(),
        )
        assertNotNull(parsed)
        assertFalse(parsed!!.remotePanels)
        assertEquals(false, parsed.remoteStorageSupported)
        assertTrue(parsed.remoteMemory)

        // Remote git_status blocked by remotePanels=false BEFORE bridge.sendRpcRequest
        val panelRes = rpc.performCanonicalRpc(
            explicitEnvironmentId = HUB_UUID,
            method = "git_status",
            params = JSONObject()
                .put("cwd", "/repo")
                .put("machine", JSONObject().put("nodeId", PEER_UUID).put("name", "Peer")),
            clientRequestId = "crq-panel",
        )
        assertTrue(panelRes is CoreValueResult.Failure)
        assertEquals("unavailable", (panelRes as CoreValueResult.Failure).errorCode)
        assertTrue("Gated RPC must never hit bridge", bridge.sentRpcs.isEmpty())

        // A checkpoint_restore preview for another machine fails closed BEFORE bridge while the host does not pass it on (PR #7061)
        val localOnlyRes = rpc.performCanonicalRpc(
            explicitEnvironmentId = HUB_UUID,
            method = "checkpoint_restore",
            params = JSONObject()
                .put("threadId", "thr-1")
                .put("checkpointId", "turn:1")
                .put("dryRun", true)
                .put("machine", JSONObject().put("nodeId", PEER_UUID).put("name", "Peer")),
            clientRequestId = null,
        )
        assertTrue(localOnlyRes is CoreValueResult.Failure)
        assertEquals("remote_unsupported", (localOnlyRes as CoreValueResult.Failure).errorCode)
        assertTrue("Local-only remote attempt must never hit bridge", bridge.sentRpcs.isEmpty())
    }

    @Test
    fun r19aThreadControlDispatcherRoutesAndGatesThroughMobileWireFfi() = runTest {
        val sent = mutableListOf<Triple<String?, String, JSONObject>>()
        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(
                NewTaskCatalog(
                    attached = true,
                    hasConnections = true,
                    hasLoadedProjects = false,
                    environments = listOf(
                        NewTaskEnvironment(
                            environmentId = PEER_UUID,
                            label = "Remote Peer",
                            phase = NewTaskConnectionPhase.CONNECTED,
                            statusText = "online",
                            fleet = NewTaskFleetMachine(
                                transportEnvironmentId = HUB_UUID,
                                status = NewTaskFleetStatus.ONLINE,
                            ),
                        ),
                    ),
                    projects = emptyList(),
                ),
            )

            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                sent += Triple(environmentId, method, params)
                return CoreValueResult.Success("""{"ok":true}""")
            }
        }

        val control = resolveThreadControlOperationsClient(fakeClient)!!
        val ext = resolveExtendedThreadOperationsClient(fakeClient)!!

        // Remote goal_control auto-injects machine via R-19A
        val goalRes = control.goalControl("$PEER_UUID::$THREAD_ID", GoalControlAction.PAUSE)
        assertTrue(goalRes is CoreActionResult.Accepted)
        assertEquals(1, sent.size)
        assertEquals(HUB_UUID, sent[0].first)
        assertEquals("goal_control", sent[0].second)
        assertEquals(PEER_UUID, sent[0].third.getJSONObject("machine").getString("nodeId"))
        assertEquals("Remote Peer", sent[0].third.getJSONObject("machine").getString("name"))

        // Remote checkpoint_restore fails closed without calling performLiveViewRpc
        val cpRes = ext.checkpointRestore("$PEER_UUID::$THREAD_ID", "turn:1", dryRun = true)
        assertTrue(cpRes is CoreValueResult.Failure)
        assertEquals("remote_unsupported", (cpRes as CoreValueResult.Failure).errorCode)
        assertEquals(1, sent.size)

        // Remote codex_hooks strips cwd when threadId is absent & injects machine
        val hooksRes = ext.codexHooks(PEER_UUID, CodexHooksRequestSpec.List(cwd = "/local/path"))
        assertTrue(hooksRes is CoreValueResult.Success)
        assertEquals(2, sent.size)
        assertFalse(sent[1].third.getJSONObject("request").has("cwd"))
        assertEquals(PEER_UUID, sent[1].third.getJSONObject("machine").getString("nodeId"))

        // Remote remove_worktree(Path) rejected fail-closed
        val rmPath = ext.removeWorktree(PEER_UUID, WorktreeRemoveTarget.Path("/tmp/wt"))
        assertTrue(rmPath is CoreValueResult.Failure)
        assertEquals("invalid_request", (rmPath as CoreValueResult.Failure).errorCode)
        assertEquals(2, sent.size)
    }

    // -------------------------------------------------------------------------
    // R-19B: Remote catalog lookup, read_page hydration & peer subscription plan
    // -------------------------------------------------------------------------

    @Test
    fun r19bLiveGoatCoreClientEnsureRemoteProvidersUsesPeerSubscriptionPlanner() = runTest {
        var plannerCalled = false
        var seenRemoteSettingsCap: Boolean? = null
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun remoteCatalogPlanPeerSubscriptions(
                    transportEnvironmentId: String,
                    peers: List<RustRemoteFleetPeerInput>,
                    capabilities: RustRemoteSubscriptionCapabilities,
                    requestedTopics: List<RustRemoteSubscriptionTopic>,
                    activeSubscriptions: List<si.goat.mobile.core.ffi.RustActiveRemoteSubscription>,
                    transportMode: RustRemoteSubscriptionTransportMode,
                ): RustRemoteSubscriptionPlan {
                    plannerCalled = true
                    seenRemoteSettingsCap = capabilities.remoteSettings
                    val p = peers.first()
                    if (!capabilities.remoteSettings) {
                        return RustRemoteSubscriptionPlan(
                            subscribe = emptyList(),
                            unsubscribe = emptyList(),
                            skipped = listOf(
                                RustSkippedRemoteSubscription(
                                    p.nodeId,
                                    RustRemoteSubscriptionTopic.PROVIDERS,
                                    RustRemoteSubscriptionSkipReason.CAPABILITY_UNSUPPORTED,
                                ),
                            ),
                        )
                    }
                    return if (p.nodeId == PEN_NODE_ID) {
                        RustRemoteSubscriptionPlan(
                            subscribe = emptyList(),
                            unsubscribe = emptyList(),
                            skipped = listOf(
                                RustSkippedRemoteSubscription(
                                    p.nodeId,
                                    RustRemoteSubscriptionTopic.PROVIDERS,
                                    RustRemoteSubscriptionSkipReason.CONFLATED_PEN_NODE_ID,
                                ),
                            ),
                        )
                    } else {
                        RustRemoteSubscriptionPlan(
                            subscribe = listOf(
                                RustPlannedRemoteSubscriptionFrame(
                                    nodeId = p.nodeId,
                                    displayName = p.displayName,
                                    topic = RustRemoteSubscriptionTopic.PROVIDERS,
                                    frameType = LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS,
                                    subId = "sub-r19b-prov-${p.nodeId}",
                                    wireJson = JSONObject()
                                        .put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS)
                                        .put("machine", JSONObject().put("nodeId", p.nodeId).put("name", p.displayName))
                                        .toString(),
                                ),
                            ),
                            unsubscribe = emptyList(),
                            skipped = emptyList(),
                        )
                    }
                }
            },
        )

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_UUID,
                    label = "Hub Mac",
                    nodeId = PEN_NODE_ID,
                    remoteNoisePubB64 = ApprovalCodec.encode(ByteArray(32) { 0x22 }),
                    deviceId = "dev-1",
                    relays = listOf("wss://relay.example.test"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = RuntimeEnvironment.getApplication(),
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last { it.first == HUB_UUID }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_UUID,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()

        // 1. Lowercase canonical Pen node ID is skipped by R-19B planner; remoteSettings defaults true before host_status
        client.ensureRemoteProvidersSubscribed(HUB_UUID, JSONObject().put("nodeId", PEN_NODE_ID).put("name", "Bad"))
        assertTrue("Expected R-19B planner to be invoked", plannerCalled)
        assertEquals(true, seenRemoteSettingsCap)
        assertTrue(
            "Pen node ID must not emit subscribe_providers",
            bridge.sentSubscriptions.none { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS && it.paramsJson?.contains(PEN_NODE_ID) == true },
        )

        // 2. Valid remote peer emits subscribe_providers with machine ref once (deduped on repeat)
        client.ensureRemoteProvidersSubscribed(HUB_UUID, JSONObject().put("nodeId", PEER_UUID).put("name", "Peer Mac"))
        client.ensureRemoteProvidersSubscribed(HUB_UUID, JSONObject().put("nodeId", PEER_UUID).put("name", "Peer Mac"))
        val provSubs = bridge.sentSubscriptions.filter {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS && it.paramsJson?.contains(PEER_UUID) == true
        }
        assertEquals(1, provSubs.size)

        // 3. Explicit host_status remoteSettings=false propagates into capabilities and skips peer subscribe
        client.runtime.rpc.setHostGateFlags(HUB_UUID, RustRemoteCommandGateFlags(remoteSettings = false))
        val peer2 = "770e8400-e29b-41d4-a716-446655440002"
        client.ensureRemoteProvidersSubscribed(HUB_UUID, JSONObject().put("nodeId", peer2).put("name", "Peer 2"))
        assertEquals(false, seenRemoteSettingsCap)
        assertTrue(
            "remoteSettings=false must not emit subscribe_providers",
            bridge.sentSubscriptions.none { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS && it.paramsJson?.contains(peer2) == true },
        )
    }

    @Test
    fun r19bCardsStoreLookupAndHydrateReadPageDelegatesToRustCatalog() {
        val hydrated = RustHydratedThreadMetadata(
            machineNodeId = PEER_UUID,
            machineDisplayName = "Peer Mac",
            rawThreadId = THREAD_ID,
            title = "Hydrated Remote Thread",
            projectId = "proj-1",
            parentThreadId = null,
            workspaceCwd = "/work/repo",
            workspaceRoot = "/work/repo",
            worktreePath = null,
            branch = "main",
            providerInstanceId = "codex-work",
            modelId = "gpt-6.1-terra",
            modelOptions = listOf(RustCardModelOption("reasoningEffort", "xhigh", isBool = false)),
            interactionMode = "plan",
            runtimeMode = "full-access",
            titleSeq = 5L,
            engineSeq = 4L,
            modeSeq = 4L,
            workspaceSeq = 3L,
            highestLineSeq = 12L,
            hydratedFromReadPage = true,
            hasAuthoritativeCard = false,
        )
        var lookupCalled = false
        var hydrateCalled = false
        var synthCalled = false
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun remoteCatalogLookupCardMetadata(
                    rawCardIndexes: Any?,
                    nodeId: String?,
                    rawThreadId: String,
                    transportEnvironmentId: String?,
                    machineNamesJson: String?,
                ): RustResolvedCardMetadata? {
                    lookupCalled = true
                    return RustResolvedCardMetadata(
                        nodeId = nodeId ?: PEER_UUID,
                        rawThreadId = rawThreadId,
                        title = "Cached Title",
                        machineDisplayName = "Peer Mac",
                        projectId = "proj-1",
                        parentThreadId = null,
                        workspaceCwd = "/work/repo",
                        workspaceRoot = "/work/repo",
                        worktreePath = null,
                        branch = "main",
                        providerInstanceId = "codex-work",
                        modelId = "gpt-6.1-terra",
                        modelOptions = listOf(RustCardModelOption("reasoningEffort", "high", isBool = false)),
                        interactionMode = "default",
                        runtimeMode = "full-access",
                        isRelayed = true,
                        isSynthetic = false,
                        transportEnvironmentId = transportEnvironmentId ?: HUB_UUID,
                        appliedSeq = 10L,
                        cardSeq = 10L,
                        updatedAtMs = 2_000L,
                    )
                }

                override fun remoteCatalogHydrateReadPage(
                    readPageJson: String,
                    requestedNodeId: String?,
                    requestedThreadId: String,
                    existingCard: RustResolvedCardMetadata?,
                    machineNamesJson: String?,
                ): RustHydratedThreadMetadata {
                    hydrateCalled = true
                    return hydrated
                }

                override fun remoteCatalogSynthesizeShellCard(
                    hydrated: RustHydratedThreadMetadata,
                    updatedAtMs: Long,
                ): RustShellCardV3Record {
                    synthCalled = true
                    return RustShellCardV3Record(
                        machineId = hydrated.machineNodeId ?: PEER_UUID,
                        threadId = hydrated.rawThreadId,
                        projectId = hydrated.projectId.orEmpty(),
                        parentThreadId = hydrated.parentThreadId,
                        title = hydrated.title ?: "",
                        status = "idle",
                        running = false,
                        needsYou = false,
                        archived = false,
                        updatedAtMs = updatedAtMs,
                        cardSeq = hydrated.highestLineSeq ?: 0L,
                        payload = """{"id":"${hydrated.rawThreadId}"}""".toByteArray(Charsets.UTF_8),
                        launcherKey = null,
                        isRoot = true,
                        priorityFlags = 0,
                    )
                }
            },
        )

        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = "Hub",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
            ),
        )
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val catalog = LiveGoatCoreClientUsageAndCatalog { 2_000L }
        val store = LiveGoatCoreClientCardsStore(
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            threadModels = LiveThreadModels(catalog, threadFlows, { 2_000L }),
            onFleetUpdated = {},
            onCardsCaughtUpProvider = { null },
            onCardsCursorUpdatedProvider = { null },
            clockMs = { 2_000L },
            coalesceScope = null,
            cardsPublishDebounceMs = 0L,
            coalesceYieldOnly = true,
        )

        val lookedUp = store.lookupCardMetadata(
            nodeId = PEER_UUID,
            rawThreadId = THREAD_ID,
            transportEnvironmentId = HUB_UUID,
            rawCardIndexes = Any(),
        )
        assertTrue(lookupCalled)
        assertEquals("Cached Title", lookedUp?.title)
        assertEquals("codex-work", lookedUp?.providerInstanceId)

        val hydratedResult = store.hydrateReadPageMetadata(
            readPageJson = """{"lines":[]}""",
            requestedNodeId = PEER_UUID,
            requestedThreadId = THREAD_ID,
            transportEnvironmentId = HUB_UUID,
            rawCardIndexes = null,
        )
        assertTrue(hydrateCalled)
        assertEquals("Hydrated Remote Thread", hydratedResult?.title)

        val synthetic = store.synthesizeShellCard(hydratedResult!!)
        assertTrue(synthCalled)
        assertEquals(THREAD_ID, synthetic?.threadId)

        // R-19B hydrated metadata flows cleanly into LiveGoatCoreClientUsageAndCatalog ComposerSelection (including fallbackEnvId)
        catalog.handleProvidersFrame(
            HUB_UUID,
            JSONObject().put(
                "providers",
                JSONArray().put(
                    JSONObject().put("instanceId", "codex-work").put("driver", "codex").put("displayName", "Codex").put(
                        "models",
                        JSONArray().put(JSONObject().put("slug", "gpt-6.1-terra").put("name", "GPT-6.1 Terra")),
                    ),
                ),
            ),
        )
        val selection = catalog.selectionFromHydratedMetadata(
            PEER_UUID,
            hydratedResult.copy(providerInstanceId = null),
            fallbackEnvId = HUB_UUID,
        )
        assertNotNull(selection)
        assertEquals("gpt-6.1-terra", selection!!.modelId)
        assertEquals("GPT-6.1 Terra", selection.modelLabel)
        assertEquals("codex-work", selection.providerInstanceId)
        assertEquals("Plan", selection.mode)
        assertEquals("full-access", selection.runtimeMode)
        assertEquals(ComposerOptionValue.Text("xhigh"), selection.optionSelections["reasoningEffort"])
    }

    @Test
    fun r19aNotesWireCodecValidatesLocalOnlyTargetAndParsesFeedAndErrors() {
        // Local hub target allowed for notes.write
        val localOk = LiveNotesWireCodec.validateNotesRpcTarget("notes.write", HUB_UUID, HUB_UUID)
        assertNull(localOk)

        // Remote peer target and Pen-conflated transport rejected fail-closed for notes.write
        val remoteErr = LiveNotesWireCodec.validateNotesRpcTarget("notes.write", PEER_UUID, HUB_UUID)
        assertNotNull(remoteErr)
        assertEquals("local_only", remoteErr!!.second)
        val penTransportErr = LiveNotesWireCodec.validateNotesRpcTarget("notes.write", HUB_UUID, PEN_NODE_ID)
        assertEquals("invalid_request", penTransportErr?.second)

        // Parity check: feed & document parsing share canonical metadata parser
        val feedJson = JSONObject().put(
            "notesList",
            JSONObject().put(
                "notes",
                JSONArray().put(
                    JSONObject()
                        .put("path", ".goat/notes/work/plan.md")
                        .put("title", "Plan")
                        .put("status", "doing")
                        .put("pinned", true)
                        .put("preview", "Line 1")
                        .put("revision", "rev-2")
                        .put("size", 42),
                ),
            ),
        ).toString()
        val feed = LiveNotesWireCodec.parseNotesFeed(feedJson)
        assertEquals(1, feed.notes.size)
        assertEquals("work/plan.md", feed.notes[0].path)
        assertEquals("work", feed.notes[0].folder)
        assertEquals(NoteStatus.DOING, feed.notes[0].status)
        assertTrue(feed.notes[0].pinned)
        assertEquals(listOf("work"), feed.folders)
    }

    @Test
    fun r19aRpcRejectsMalformedMachineAndRoutesPerformRoutedRpc() = runTest {
        val bridge = FakeNativeClientBridge()
        val attached = LiveGoatCoreClientRuntime.AttachedSocket(HUB_UUID, "sock-2", 1L)
        val rpc = LiveGoatCoreClientRpc(bridge, { attached }, { 1_000L })

        // Empty machine.nodeId and JSONObject.NULL nodeId must fail closed (no "null" string coercion!)
        val emptyNode = rpc.performCanonicalRpc(
            HUB_UUID, "git_status",
            JSONObject().put("cwd", "/repo").put("machine", JSONObject().put("nodeId", "").put("name", "Bad")),
            "crq-empty",
        )
        assertTrue(emptyNode is CoreValueResult.Failure)
        assertEquals("invalid_request", (emptyNode as CoreValueResult.Failure).errorCode)

        val nullNode = rpc.performCanonicalRpc(
            HUB_UUID, "git_status",
            JSONObject().put("cwd", "/repo").put("machine", JSONObject().put("nodeId", JSONObject.NULL).put("name", "Bad")),
            "crq-null-node",
        )
        assertTrue(nullNode is CoreValueResult.Failure)
        assertEquals("invalid_request", (nullNode as CoreValueResult.Failure).errorCode)

        // Explicit {"machine": null} and non-object machine must fail closed
        val nullMachine = rpc.performCanonicalRpc(
            HUB_UUID, "git_status", JSONObject().put("cwd", "/repo").put("machine", JSONObject.NULL), "crq-null-m",
        )
        assertTrue(nullMachine is CoreValueResult.Failure)
        assertEquals("invalid_request", (nullMachine as CoreValueResult.Failure).errorCode)

        val nonObjMachine = rpc.performCanonicalRpc(
            HUB_UUID, "git_status", JSONObject().put("cwd", "/repo").put("machine", "not-an-object"), "crq-nonobj",
        )
        assertTrue(nonObjMachine is CoreValueResult.Failure)
        assertEquals("invalid_request", (nonObjMachine as CoreValueResult.Failure).errorCode)

        // Local RPC without "machine" still rejects unparsed goat2-remote: threadId and reserved keys
        val localUnparsed = rpc.performCanonicalRpc(
            HUB_UUID, "goal_control", JSONObject().put("threadId", "goat2-remote:$PEER_UUID:thr-7"), "crq-local-bad",
        )
        assertTrue(localUnparsed is CoreValueResult.Failure)
        assertEquals("invalid_request", (localUnparsed as CoreValueResult.Failure).errorCode)
        assertTrue(bridge.sentRpcs.isEmpty())

        // performRoutedRpc auto-injects machine when remote and enforces gates
        rpc.setHostGateFlags(HUB_UUID, RustRemoteCommandGateFlags(remoteMemory = false))
        val blockedMem = rpc.performRoutedRpc(
            targetEnvironmentId = PEER_UUID, targetMachineName = "Peer", transportEnvironmentId = HUB_UUID,
            method = "memory_list_files", params = JSONObject().put("includeConflicts", true), clientRequestId = "crq-mem",
        )
        assertTrue(blockedMem is CoreValueResult.Failure)
        assertEquals("failed_precondition", (blockedMem as CoreValueResult.Failure).errorCode)
        assertTrue(bridge.sentRpcs.isEmpty())

        // Usage quota errors must never be masked as transport backpressure
        assertEquals(
            "Quota exhausted",
            LiveGoatCoreClientRpc.formatUserFacingHostRejection("send_input", "usage_limit", "Quota exhausted"),
        )
    }

    @Test
    fun r19aErrorCodeNormalizationUnknownMethodsAndMalformedEnvelopeFailClosed() {
        // Unknown remote method fails closed in stub mode (never defaults to optional_machine_ref)
        val unknown = MobileWireFfi.prepareRoutedRpcParams(
            "totally_unknown_rpc_xyz", JSONObject(), PEER_UUID, "Peer", HUB_UUID, "crq-u", null,
        )
        assertTrue(unknown is RoutedRpcParamsOutcome.Rejected)
        assertEquals("unknown_remote_method", (unknown as RoutedRpcParamsOutcome.Rejected).code)

        // Expanded local-only table rejects create_scheduled_task / fleet_update_check on remote peer
        val schedRemote = MobileWireFfi.prepareRoutedRpcParams(
            "create_scheduled_task", JSONObject(), PEER_UUID, "Peer", HUB_UUID, "crq-s", null,
        )
        assertTrue(schedRemote is RoutedRpcParamsOutcome.Rejected)
        assertEquals("local_ui_only", (schedRemote as RoutedRpcParamsOutcome.Rejected).code)

        // Both lowercase canonical Pen 2 node IDs and uppercase Pen IDs are rejected
        assertTrue(MobileWireFfi.isValidPenNodeId(PEN_NODE_ID))
        assertTrue(MobileWireFfi.isValidPenNodeId(PEN_NODE_ID.uppercase()))

        // Rust FfiRoutedRpcException variant codes normalize to canonical snake_case & malformed JSON fails closed
        val cases = listOf(
            "LocalOnlyRemoteAttempt" to "local_ui_only",
            "RemoteUnsupported" to "remote_unsupported",
            "UnknownRemoteMethod" to "unknown_remote_method",
            "PayloadTooLarge" to "payload_too_large",
            "ConflatedPenNodeId" to "invalid_request",
        )
        for ((rustCode, expected) in cases) {
            MobileWireFfi.setTestAdapter(object : MobileWireFfi.Adapter {
                override fun buildRoutedRpcEnvelopeWithGates(
                    method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
                    transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
                ) = RustRoutedRpcResult.Rejected(rustCode, "rejected")
            })
            val res = MobileWireFfi.prepareRoutedRpcParams("git_status", JSONObject(), PEER_UUID, "Peer", HUB_UUID, "crq-c", null)
            assertEquals(expected, (res as RoutedRpcParamsOutcome.Rejected).code)
        }

        MobileWireFfi.setTestAdapter(object : MobileWireFfi.Adapter {
            override fun buildRoutedRpcEnvelopeWithGates(
                method: String, paramsJson: String, targetNodeId: String, targetMachineName: String?,
                transportEnvId: String, reqId: String, clientRequestId: String?, gateFlags: RustRemoteCommandGateFlags?,
            ) = RustRoutedRpcResult.Ok(RustRoutedRpcEnvelope(method, targetNodeId, transportEnvId, true, null, "command", "{not-json"))
        })
        val badEnv = MobileWireFfi.prepareRoutedRpcParams("git_status", JSONObject(), PEER_UUID, "Peer", HUB_UUID, "crq-m", null)
        assertTrue(badEnv is RoutedRpcParamsOutcome.Rejected)
        assertEquals("invalid_request", (badEnv as RoutedRpcParamsOutcome.Rejected).code)
    }

    @Test
    fun r19bCardsStoreDirectBucketPrecedenceAndMergeHydratedWork() {
        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = "Hub", accountInitial = "G",
                needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(),
                librarySections = emptyList(), hosts = emptyList(),
            ),
        )
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val catalog = LiveGoatCoreClientUsageAndCatalog { 5_000L }
        val store = LiveGoatCoreClientCardsStore(
            workspaceFlow, threadFlows, ConcurrentHashMap(), ConcurrentHashMap(),
            LiveThreadModels(catalog, threadFlows, { 5_000L }),
            onFleetUpdated = {}, onCardsCaughtUpProvider = { null }, onCardsCursorUpdatedProvider = { null },
            clockMs = { 5_000L }, coalesceScope = null, cardsPublishDebounceMs = 0L, coalesceYieldOnly = true,
        )
        // Insert relayed card under HUB_UUID first, then direct card under PEER_UUID
        store.upsertCards(
            HUB_UUID,
            listOf(
                JSONObject().put("id", THREAD_ID).put("title", "Relayed Stale").put("status", "idle").put("appliedSeq", 10)
                    .put("machine", JSONObject().put("nodeId", PEER_UUID).put("name", "Peer Studio")),
            ),
        )
        store.upsertCards(
            PEER_UUID,
            listOf(JSONObject().put("id", THREAD_ID).put("title", "Direct Fresh").put("status", "idle").put("appliedSeq", 25)),
        )
        val resolved = store.lookupCardMetadata(PEER_UUID, THREAD_ID, HUB_UUID)
        assertNotNull(resolved)
        assertEquals("Direct Fresh", resolved!!.title)
        assertFalse("Direct bucket must take precedence over relayed copy", resolved.isRelayed)
        assertEquals(PEER_UUID, resolved.transportEnvironmentId)
        assertEquals(25L, resolved.appliedSeq)

        // Verify mergeHydratedMetadata delegates to MobileWireFfi.remoteCatalogMergeHydratedMetadata
        var mergeCalled = false
        MobileWireFfi.setTestAdapter(object : MobileWireFfi.Adapter {
            override fun remoteCatalogMergeHydratedMetadata(
                current: RustHydratedThreadMetadata, incoming: RustHydratedThreadMetadata,
            ): RustHydratedThreadMetadata {
                mergeCalled = true
                return current.copy(title = incoming.title ?: current.title)
            }
        })
        val cur = RustHydratedThreadMetadata(
            PEER_UUID, "Peer", THREAD_ID, "Old", null, null, null, null, null, null, null, null,
            emptyList(), null, null, 1L, null, null, null, 1L, true, false,
        )
        val inc = cur.copy(title = "New", titleSeq = 5L)
        assertEquals("New", store.mergeHydratedMetadata(cur, inc)?.title)
        assertTrue(mergeCalled)
    }

    companion object {
        private const val HUB_UUID = "550e8400-e29b-41d4-a716-446655440000"
        private const val PEER_UUID = "660e8400-e29b-41d4-a716-446655440001"
        private const val PEN_NODE_ID = "gr2q7gf5lh6pzfdnurnkvputhm"
        private const val THREAD_ID = "thr-beta20-wire2"
    }
}
