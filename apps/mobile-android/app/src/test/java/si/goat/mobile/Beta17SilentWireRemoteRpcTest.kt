package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfacesFilesAndPrs
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.PrMergeMethod
import si.goat.mobile.features.devtools.PrState

/**
 * Red-first regression suite for Android Beta .17 silent wire bugs (`AUDIT_B18_SILENT_WIRE_BUGS_DONE`):
 * - [P0-6] `fork_thread` (`LiveNewTaskAndHistoryCalls.forkThreadFromMessage`) remote peer routing + `machine`
 * - [P0-6] `workspace_read_file` (`LiveLibraryAndMemoryClients.readBotLibraryFile`) remote peer routing + `machine`
 * - [P0-6] DevSurfaces PR RPCs (`pull_request_list`/`get`/`run_action`/`watch_thread_pull_request`)
 *          resolved `envId`/`cwd` + remote peer `machine`
 * - [P1-4] Project-only Files scope `createWorkspaceDirectory` never falls back to `create_directory`
 *          (which the Rust host rejects with `protected_location` inside Git repositories).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17SilentWireRemoteRpcTest {

    @After
    fun drainMainLooper() {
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

    private fun attachHubWithRemotePeer(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        seedHubProject: Boolean = true,
        seedRemoteCardAndProject: Boolean = true,
    ): LiveGoatCoreClient {
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = "Mac Studio",
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.com"),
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
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == HUB_ENV }?.second?.socketId
            ?: "pen-$HUB_ENV-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("scopes", JSONArray().put("orchestration:operate").put("orchestration:read").put("filesystem:read").put("filesystem:write"))
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "online")
                            .put("running", 1),
                    ),
                )
                .toString(),
        )
        if (seedHubProject) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "projects")
                    .put(
                        "projects",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "proj-hub")
                                .put("title", "Hub Repo")
                                .put("workspaceRoot", HUB_CWD),
                        ),
                    )
                    .toString(),
            )
        }
        if (seedRemoteCardAndProject) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "card_changed")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", REMOTE_THREAD_ID)
                            .put("title", "Remote Linux Task")
                            .put("projectId", "proj-linux")
                            .put("projectTitle", "Linux Repo")
                            .put("effectiveCwd", REMOTE_CWD)
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "idle"),
                    )
                    .toString(),
            )
            bridge.emitInboundFrame(
                REMOTE_NODE,
                socketId,
                JSONObject()
                    .put("type", "projects")
                    .put(
                        "projects",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "proj-linux")
                                .put("title", "Linux Repo")
                                .put("workspaceRoot", REMOTE_CWD),
                        ),
                    )
                    .toString(),
            )
        }
        return client
    }

    // -------------------------------------------------------------------------
    // [P0-6a] fork_thread (`LiveNewTaskAndHistoryCalls.forkThreadFromMessage`)
    // -------------------------------------------------------------------------

    @Test
    fun p0_6_forkThreadFromMessageRoutesRemotePeerViaHubWithMachineAndPreservesLocalDirect() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                "fork_thread" -> JSONObject().put("threadId", "thr-fork-99").toString()
                else -> "{}"
            }
        }
        val live = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()

        // 1. Relayed remote fleet peer thread -> routes via hub with `machine` ref and raw `threadId`.
        val (remoteRes, remoteForkedId) = live.forkThreadFromMessage("$REMOTE_NODE::$REMOTE_THREAD_ID", "run-msg-7")
        assertEquals(CoreActionResult.Accepted, remoteRes)
        assertEquals("$REMOTE_NODE::thr-fork-99", remoteForkedId)
        val remoteRpc = bridge.sentRpcs.last { it.method == "fork_thread" }
        assertEquals("Remote fork_thread must dial through hub transport", HUB_ENV, remoteRpc.environmentId)
        val remoteParams = JSONObject(remoteRpc.paramsJson)
        assertEquals(REMOTE_THREAD_ID, remoteParams.getString("threadId"))
        assertEquals("run-msg-7", remoteParams.getString("runId"))
        val machine = remoteParams.optJSONObject("machine")
        assertNotNull("Remote fork_thread must include machine wire field", machine)
        assertEquals(REMOTE_NODE, machine!!.getString("nodeId"))
        assertEquals(REMOTE_NAME, machine.getString("name"))

        // 2. Direct hub thread -> routes directly to hub with NO `machine` field.
        val (localRes, localForkedId) = live.forkThreadFromMessage("$HUB_ENV::thr-local-1", "run-local-2")
        assertEquals(CoreActionResult.Accepted, localRes)
        assertEquals("$HUB_ENV::thr-fork-99", localForkedId)
        val localRpc = bridge.sentRpcs.last { it.method == "fork_thread" }
        assertEquals(HUB_ENV, localRpc.environmentId)
        val localParams = JSONObject(localRpc.paramsJson)
        assertEquals("thr-local-1", localParams.getString("threadId"))
        assertEquals("run-local-2", localParams.getString("runId"))
        assertFalse("Direct hub fork_thread must omit machine", localParams.has("machine"))
    }

    // -------------------------------------------------------------------------
    // [P0-6b] workspace_read_file (`LiveLibraryAndMemoryClients.readBotLibraryFile`)
    // -------------------------------------------------------------------------

    @Test
    fun p0_6_readBotLibraryFileRoutesRemotePeerViaHubWithMachineAndPreservesLocalDirect() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE ->
                    JSONObject().put("workspaceFile", JSONObject().put("contents", "# Remote Notes")).toString()
                else -> "{}"
            }
        }
        val live = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()
        val botLib = live as GoatBotLibraryClient

        // 1. Remote fleet peer -> routes over hub with `machine`, absolute `cwd`, and peer `threadId`.
        val remoteContent = botLib.readBotLibraryFile(REMOTE_NODE, "docs/notes.md")
        assertEquals("text/markdown", remoteContent.mimeType)
        assertEquals("# Remote Notes", remoteContent.bytes.toString(Charsets.UTF_8))
        val remoteRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals("Remote workspace_read_file must dial through hub transport", HUB_ENV, remoteRpc.environmentId)
        val remoteParams = JSONObject(remoteRpc.paramsJson)
        assertEquals(REMOTE_CWD, remoteParams.getString("cwd"))
        assertEquals("docs/notes.md", remoteParams.getString("relativePath"))
        assertEquals(REMOTE_THREAD_ID, remoteParams.optString("threadId"))
        val machine = remoteParams.optJSONObject("machine")
        assertNotNull("Remote workspace_read_file must include machine wire field", machine)
        assertEquals(REMOTE_NODE, machine!!.getString("nodeId"))
        assertEquals(REMOTE_NAME, machine.getString("name"))

        // 2. Direct hub -> routes directly to hub with NO `machine` field.
        val localContent = botLib.readBotLibraryFile(HUB_ENV, "README.md")
        assertEquals("# Remote Notes", localContent.bytes.toString(Charsets.UTF_8))
        val localRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals(HUB_ENV, localRpc.environmentId)
        val localParams = JSONObject(localRpc.paramsJson)
        assertEquals(HUB_CWD, localParams.getString("cwd"))
        assertEquals("README.md", localParams.getString("relativePath"))
        assertFalse("Direct hub workspace_read_file must omit machine", localParams.has("machine"))

        // 3. Remote peer with ONLY a remote card (no remote `projects` frame) still resolves cwd + machine + threadId,
        //    and a peer with neither project nor card fails closed without sending cwd=".".
        val cardOnlyBridge = FakeNativeClientBridge()
        cardOnlyBridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE ->
                    JSONObject().put("workspaceFile", JSONObject().put("contents", "# Card Only")).toString()
                else -> "{}"
            }
        }
        val cardOnlyLive = attachHubWithRemotePeer(
            cardOnlyBridge,
            dispatcher,
            seedHubProject = false,
            seedRemoteCardAndProject = false,
        )
        val cardOnlySocket = cardOnlyBridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        cardOnlyBridge.emitInboundFrame(
            HUB_ENV,
            cardOnlySocket,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", REMOTE_THREAD_ID)
                        .put("title", "Remote Only Card")
                        .put("effectiveCwd", REMOTE_CWD)
                        .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                        .put("state", "idle"),
                )
                .toString(),
        )
        runCurrent()
        val cardOnlyContent = (cardOnlyLive as GoatBotLibraryClient).readBotLibraryFile(REMOTE_NODE, "notes.md")
        assertEquals("# Card Only", cardOnlyContent.bytes.toString(Charsets.UTF_8))
        val cardOnlyRpc = cardOnlyBridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals(HUB_ENV, cardOnlyRpc.environmentId)
        val cardOnlyParams = JSONObject(cardOnlyRpc.paramsJson)
        assertEquals(REMOTE_CWD, cardOnlyParams.getString("cwd"))
        assertEquals(REMOTE_THREAD_ID, cardOnlyParams.getString("threadId"))
        assertEquals(REMOTE_NODE, cardOnlyParams.getJSONObject("machine").getString("nodeId"))

        var missingRootFailed = false
        try {
            (cardOnlyLive as GoatBotLibraryClient).readBotLibraryFile(HUB_ENV, "missing.md")
        } catch (_: IllegalStateException) {
            missingRootFailed = true
        }
        assertTrue("Missing workspace root must fail closed", missingRootFailed)
        assertTrue(
            "Must never send cwd='.'",
            cardOnlyBridge.sentRpcs.none {
                it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE &&
                    JSONObject(it.paramsJson).optString("cwd") == "."
            },
        )
    }

    // -------------------------------------------------------------------------
    // [P0-6c] DevSurfaces PR RPCs (`LiveGoatCoreClientDevSurfacesFilesAndPrs`)
    // -------------------------------------------------------------------------

    @Test
    fun p0_6_devSurfacesPrRpcsResolveEnvCwdAndRemoteMachine() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_PR_LIST ->
                    JSONObject().put(
                        "pullRequestList",
                        JSONObject().put(
                            "items",
                            JSONArray().put(
                                JSONObject()
                                    .put("id", "owner/repo#42")
                                    .put("repository", "owner/repo")
                                    .put("number", 42)
                                    .put("title", "Remote PR")
                                    .put("state", "open"),
                            ),
                        ),
                    ).toString()
                LiveGoatCoreClientDevSurfaces.METHOD_PR_GET,
                LiveGoatCoreClientDevSurfaces.METHOD_PR_RUN_ACTION,
                -> JSONObject().put(
                    "pullRequestDetail",
                    JSONObject()
                        .put("body", "PR Body")
                        .put(
                            "summary",
                            JSONObject()
                                .put("id", "owner/repo#42")
                                .put("repository", "owner/repo")
                                .put("number", 42)
                                .put("title", "Remote PR")
                                .put("state", "open")
                                .put("headSha", "abc123"),
                        ),
                ).toString()
                LiveGoatCoreClientDevSurfaces.METHOD_PR_WATCH ->
                    JSONObject().put(
                        "threadPullRequest",
                        JSONObject().put(
                            "pullRequest",
                            JSONObject()
                                .put("id", "owner/repo#42")
                                .put("repository", "owner/repo")
                                .put("number", 42)
                                .put("title", "Remote PR")
                                .put("state", "open"),
                        ),
                    ).toString()
                else -> "{}"
            }
        }
        val live = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()

        // 1. loadPullRequests on active hub resolves explicit hub env & hub project cwd (not ".").
        val listRes = live.loadPullRequests(PrFilter(state = PrState.OPEN, repo = "owner/repo"))
        assertTrue("loadPullRequests must succeed: $listRes", listRes is CoreValueResult.Success)
        val listRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_LIST }
        assertEquals(HUB_ENV, listRpc.environmentId)
        val listParams = JSONObject(listRpc.paramsJson)
        assertEquals(HUB_CWD, listParams.getString("cwd"))
        assertFalse("Direct hub pull_request_list must omit machine", listParams.has("machine"))

        // 2. Host-scoped remote PR detail -> routes through hub with `machine`, remote `cwd`, clean `pullRequest`.
        val detailRes = live.loadPullRequestDetail("$REMOTE_NODE::owner/repo#42")
        assertTrue("Remote loadPullRequestDetail must succeed: $detailRes", detailRes is CoreValueResult.Success)
        val getRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_GET }
        assertEquals(HUB_ENV, getRpc.environmentId)
        val getParams = JSONObject(getRpc.paramsJson)
        assertEquals(REMOTE_CWD, getParams.getString("cwd"))
        assertEquals("owner/repo", getParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(42L, getParams.getJSONObject("pullRequest").getLong("number"))
        assertFalse("PR-ref pull_request_get without thread must omit threadId", getParams.has("threadId"))
        val getMachine = getParams.optJSONObject("machine")
        assertNotNull("Remote pull_request_get must include machine", getMachine)
        assertEquals(REMOTE_NODE, getMachine!!.getString("nodeId"))
        assertEquals(REMOTE_NAME, getMachine.getString("name"))

        // 3. Host-scoped remote watch -> routes through hub with `machine`, clean `pullRequest`, stripped `threadId`.
        val watchRes = live.setPullRequestWatched("$REMOTE_NODE::owner/repo#42", watched = true)
        assertTrue("Remote setPullRequestWatched must succeed: $watchRes", watchRes is CoreValueResult.Success)
        val watchRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_WATCH }
        assertEquals(HUB_ENV, watchRpc.environmentId)
        val watchParams = JSONObject(watchRpc.paramsJson)
        assertEquals("owner/repo#42", watchParams.getString("threadId"))
        assertEquals("owner/repo", watchParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(true, watchParams.getBoolean("watching"))
        val watchMachine = watchParams.optJSONObject("machine")
        assertNotNull("Remote watch_thread_pull_request must include machine", watchMachine)
        assertEquals(REMOTE_NODE, watchMachine!!.getString("nodeId"))

        // 4. Host-scoped remote PR action -> routes through hub with `machine`, remote `cwd`, clean `pullRequest`.
        val actionRes = live.performPullRequestAction(
            "$REMOTE_NODE::owner/repo#42",
            PrActionKind.Merge(PrMergeMethod.SQUASH, "abc123"),
        )
        assertTrue("Remote performPullRequestAction must succeed: $actionRes", actionRes is CoreValueResult.Success)
        val actionRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_RUN_ACTION }
        assertEquals(HUB_ENV, actionRpc.environmentId)
        val actionParams = JSONObject(actionRpc.paramsJson)
        assertEquals(REMOTE_CWD, actionParams.getString("cwd"))
        assertEquals("owner/repo", actionParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals("merge", actionParams.getJSONObject("input").getString("action"))
        assertEquals("squash", actionParams.getJSONObject("input").getString("mergeMethod"))
        val actionMachine = actionParams.optJSONObject("machine")
        assertNotNull("Remote pull_request_run_action must include machine", actionMachine)
        assertEquals(REMOTE_NODE, actionMachine!!.getString("nodeId"))

        // 5. Direct DevSurfacesFilesAndPrs scoped pull_request_list & watch_thread_pull_request with threadId/env/cwd.
        val recordedDirect = mutableListOf<Triple<String?, String, JSONObject>>()
        val standaloneSurfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, _ ->
                recordedDirect += Triple(envId, method, JSONObject(params.toString()))
                when (method) {
                    LiveGoatCoreClientDevSurfaces.METHOD_PR_WATCH ->
                        CoreValueResult.Success("""{"threadPullRequest":{"pullRequest":{"id":"owner/repo#42","repository":"owner/repo","number":42,"title":"Remote PR","state":"open"}}}""")
                    else -> CoreValueResult.Success("""{"pullRequestList":{"items":[]}}""")
                }
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
        )
        val filesAndPrs = LiveGoatCoreClientDevSurfacesFilesAndPrs(standaloneSurfaces)
        val scopedList = filesAndPrs.loadPullRequests(
            filter = PrFilter(state = PrState.OPEN),
            environmentId = HUB_ENV,
            threadId = "$HUB_ENV::thr-pr-1",
            explicitCwd = HUB_CWD,
        )
        assertTrue("Scoped loadPullRequests must succeed", scopedList is CoreValueResult.Success)
        val recordedListCall = recordedDirect.last()
        assertEquals(HUB_ENV, recordedListCall.first)
        assertEquals(LiveGoatCoreClientDevSurfaces.METHOD_PR_LIST, recordedListCall.second)
        assertEquals(HUB_CWD, recordedListCall.third.getString("cwd"))
        assertEquals("thr-pr-1", recordedListCall.third.getString("threadId"))

        val scopedWatch = filesAndPrs.setPullRequestWatched(
            prId = "owner/repo#42",
            watched = false,
            environmentId = HUB_ENV,
            threadId = "$HUB_ENV::thr-pr-1",
        )
        assertTrue("Scoped setPullRequestWatched must succeed", scopedWatch is CoreValueResult.Success)
        val recordedWatchCall = recordedDirect.last()
        assertEquals(HUB_ENV, recordedWatchCall.first)
        assertEquals(LiveGoatCoreClientDevSurfaces.METHOD_PR_WATCH, recordedWatchCall.second)
        assertEquals("thr-pr-1", recordedWatchCall.third.getString("threadId"))
        assertEquals(false, recordedWatchCall.third.getBoolean("watching"))

        // 6. Malformed host-scoped prId fails closed without sending any RPC.
        val beforeCount = bridge.sentRpcs.size
        val badRes = live.loadPullRequestDetail("$REMOTE_NODE::not-a-valid-pr")
        assertTrue("Malformed PR ID must fail", badRes is CoreValueResult.Failure)
        assertEquals("Malformed PR ID must not send any RPC", beforeCount, bridge.sentRpcs.size)
    }

    // -------------------------------------------------------------------------
    // [P1-4] Files scope `createWorkspaceDirectory` never falls back to `create_directory`
    // -------------------------------------------------------------------------

    @Test
    fun p1_4_projectOnlyCreateWorkspaceDirectoryRefusesCleanlyWithoutCallingCreateDirectory() = runTest {
        val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
        val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, _ ->
                recorded += Triple(envId, method, JSONObject(params.toString()))
                CoreValueResult.Success("""{"workspaceDirectoryCreated":{"relativePath":"docs/specs"}}""")
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
        )

        // 1. Project-only Files scope (`threadId = null`) must fail locally with `not_available`
        //    and NEVER invoke `create_directory` (which fails with `protected_location` inside Git repos).
        val nullThreadRes = surfaces.createWorkspaceDirectory(
            threadId = null,
            relativePath = "docs/specs",
            environmentId = HUB_ENV,
            projectId = "proj-hub",
            explicitCwd = HUB_CWD,
        )
        assertTrue("Project-only createWorkspaceDirectory must fail cleanly", nullThreadRes is CoreValueResult.Failure)
        val failure = nullThreadRes as CoreValueResult.Failure
        assertEquals("not_available", failure.errorCode)
        assertTrue(failure.isUnavailable)
        assertTrue(
            "Must NEVER call create_directory on project-only Files scope, got: $recorded",
            recorded.isEmpty(),
        )

        // 2. Blank / whitespace-only threadId must also refuse locally with zero RPCs.
        val blankThreadRes = surfaces.createWorkspaceDirectory(
            threadId = "   ",
            relativePath = "docs/specs",
            environmentId = HUB_ENV,
            explicitCwd = HUB_CWD,
        )
        assertTrue("Blank threadId createWorkspaceDirectory must fail cleanly", blankThreadRes is CoreValueResult.Failure)
        assertTrue("Blank threadId must send zero RPCs", recorded.isEmpty())

        // 3. Thread-scoped Files scope succeeds via `workspace_create_directory`.
        val threadRes = surfaces.createWorkspaceDirectory(
            threadId = "$HUB_ENV::thr-1",
            relativePath = "docs/specs",
            environmentId = HUB_ENV,
            explicitCwd = HUB_CWD,
        )
        assertEquals(CoreValueResult.Success("docs/specs"), threadRes)
        assertEquals(1, recorded.size)
        val call = recorded.single()
        assertEquals(HUB_ENV, call.first)
        assertEquals(LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY, call.second)
        assertEquals(HUB_CWD, call.third.getString("cwd"))
        assertEquals("thr-1", call.third.getString("threadId"))
        assertEquals("docs/specs", call.third.getString("relativePath"))
    }

    companion object {
        private const val HUB_ENV = "env-hub-1"
        private const val HUB_CWD = "/srv/hub-repo"
        private const val REMOTE_NODE = "node-remote-linux"
        private const val REMOTE_NAME = "Linux Box"
        private const val REMOTE_CWD = "/srv/linux-repo"
        private const val REMOTE_THREAD_ID = "thr-remote-42"
    }
}
