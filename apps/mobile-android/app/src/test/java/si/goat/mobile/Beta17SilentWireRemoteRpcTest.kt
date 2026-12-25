package si.goat.mobile

import si.goat.mobile.Beta17RemoteFixtures.Companion.HUB_ENV
import si.goat.mobile.Beta17RemoteFixtures.Companion.HUB_CWD
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_NODE
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_NAME
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_CWD
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_THREAD_ID
import si.goat.mobile.testsupport.LinkedSecretStore as InMemorySecretStore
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
 * - [P0-6] `workspace_read_file` (`LiveLibraryAndMemoryClients.readBotLibraryFile`) remote peer routing +
 *          matched `(cwd, threadId)` confinement + fail-closed when threadless
 * - [P0-6] DevSurfaces PR RPCs (`pull_request_list`/`get`/`run_action`/`watch_thread_pull_request`)
 *          resolved `envId`/`cwd` + remote peer `machine` + mandatory `threadId` & absolute remote `cwd`
 * - [P1-4] Project-only Files scope `createWorkspaceDirectory` never falls back to `create_directory`
 *          (which the Rust host rejects with `protected_location` inside Git repositories).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17SilentWireRemoteRpcTest : Beta17RemoteFixtures() {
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
        val (live, _) = attachHubWithRemotePeer(bridge, dispatcher)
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
    fun p0_6_readBotLibraryFileRoutesRemotePeerWithMatchedThreadCwdAndFailsClosedWhenThreadless() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE ->
                    JSONObject().put("workspaceFile", JSONObject().put("contents", "# Remote Notes")).toString()
                else -> "{}"
            }
        }
        val (live, _) = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()
        val botLib = live as GoatBotLibraryClient

        // 1. Card-only remote fleet peer -> routes over hub with `machine`, absolute `cwd`, and matched peer `threadId`.
        val remoteContent = botLib.readBotLibraryFile(REMOTE_NODE, "docs/notes.md")
        assertEquals("text/markdown", remoteContent.mimeType)
        assertEquals("# Remote Notes", remoteContent.bytes.toString(Charsets.UTF_8))
        val remoteRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals("Remote workspace_read_file must dial through hub transport", HUB_ENV, remoteRpc.environmentId)
        val remoteParams = JSONObject(remoteRpc.paramsJson)
        assertEquals(REMOTE_CWD, remoteParams.getString("cwd"))
        assertEquals("docs/notes.md", remoteParams.getString("relativePath"))
        assertEquals(REMOTE_THREAD_ID, remoteParams.getString("threadId"))
        val machine = remoteParams.optJSONObject("machine")
        assertNotNull("Remote workspace_read_file must include machine wire field", machine)
        assertEquals(REMOTE_NODE, machine!!.getString("nodeId"))
        assertEquals(REMOTE_NAME, machine.getString("name"))

        // 2. Direct hub -> routes directly to hub with NO `machine` and NO `threadId`.
        val localContent = botLib.readBotLibraryFile(HUB_ENV, "README.md")
        assertEquals("# Remote Notes", localContent.bytes.toString(Charsets.UTF_8))
        val localRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals(HUB_ENV, localRpc.environmentId)
        val localParams = JSONObject(localRpc.paramsJson)
        assertEquals(HUB_CWD, localParams.getString("cwd"))
        assertEquals("README.md", localParams.getString("relativePath"))
        assertFalse("Direct hub workspace_read_file must omit machine", localParams.has("machine"))
        assertFalse("Direct hub workspace_read_file must omit threadId", localParams.has("threadId"))

        // 3. Threadless remote peer (has project, zero threads) -> MUST fail closed locally (no invalid threadless remote panel RPC).
        val threadlessBridge = FakeNativeClientBridge()
        val (threadlessLive, threadlessSock) = attachHubWithRemotePeer(
            threadlessBridge,
            dispatcher,
            seedHubProject = false,
            seedRemoteCard = false,
        )
        threadlessBridge.emitInboundFrame(
            REMOTE_NODE,
            threadlessSock,
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "proj-a")
                            .put("title", "Project A")
                            .put("workspaceRoot", "/srv/project-a"),
                    ),
                )
                .toString(),
        )
        runCurrent()
        var threadlessFailed = false
        try {
            (threadlessLive as GoatBotLibraryClient).readBotLibraryFile(REMOTE_NODE, "notes.md")
        } catch (_: IllegalStateException) {
            threadlessFailed = true
        }
        assertTrue("Threadless remote peer readBotLibraryFile must fail closed", threadlessFailed)
        assertTrue(
            "Threadless remote peer must NOT send workspace_read_file without threadId",
            threadlessBridge.sentRpcs.none { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE },
        )

        // 4. Multi-project remote peer (Project A has no thread, Project B has thread `thr-proj-b`):
        //    MUST select matched pair (Project B cwd, thr-proj-b), NEVER Project A cwd + thr-proj-b!
        val multiBridge = FakeNativeClientBridge()
        multiBridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE ->
                    JSONObject().put("workspaceFile", JSONObject().put("contents", "# Project B")).toString()
                else -> "{}"
            }
        }
        val (multiLive, multiSock) = attachHubWithRemotePeer(
            multiBridge,
            dispatcher,
            seedHubProject = false,
            seedRemoteCard = false,
        )
        multiBridge.emitInboundFrame(
            REMOTE_NODE,
            multiSock,
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray()
                        .put(JSONObject().put("id", "proj-a").put("title", "Project A").put("workspaceRoot", "/srv/project-a"))
                        .put(JSONObject().put("id", "proj-b").put("title", "Project B").put("workspaceRoot", " /srv/project-b ")),
                )
                .toString(),
        )
        multiBridge.emitInboundFrame(
            HUB_ENV,
            multiSock,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-proj-b")
                        .put("title", "Project B Task")
                        .put("workspaceRoot", ".")
                        .put("effectiveCwd", "/srv/project-b")
                        .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                        .put("state", "idle"),
                )
                .toString(),
        )
        runCurrent()
        val multiContent = (multiLive as GoatBotLibraryClient).readBotLibraryFile(REMOTE_NODE, "README.md")
        assertEquals("# Project B", multiContent.bytes.toString(Charsets.UTF_8))
        val multiRpc = multiBridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE }
        assertEquals(HUB_ENV, multiRpc.environmentId)
        val multiParams = JSONObject(multiRpc.paramsJson)
        assertEquals("/srv/project-b", multiParams.getString("cwd"))
        assertEquals("thr-proj-b", multiParams.getString("threadId"))
        assertEquals(REMOTE_NODE, multiParams.getJSONObject("machine").getString("nodeId"))
    }

    // -------------------------------------------------------------------------
    // [P0-6c] DevSurfaces PR RPCs (`LiveGoatCoreClientDevSurfacesFilesAndPrs`)
    // -------------------------------------------------------------------------

    @Test
    fun p0_6_devSurfacesPrRpcsResolveEnvCwdRemoteMachineAndEnforceThreadContract() = runTest {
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
        val (live, socketId) = attachHubWithRemotePeer(bridge, dispatcher)
        // Also seed a remote card without an absolute cwd to verify fail-closed guard against cwd=".".
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-remote-no-cwd")
                        .put("title", "Remote No CWD")
                        .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                        .put("state", "idle"),
                )
                .toString(),
        )
        runCurrent()

        // 1. Direct hub loadPullRequests / loadPullRequestDetail / performPullRequestAction resolve hub env & hub cwd.
        val listRes = live.loadPullRequests(PrFilter(state = PrState.OPEN, repo = "owner/repo"))
        assertTrue("Direct hub loadPullRequests must succeed: $listRes", listRes is CoreValueResult.Success)
        val listRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_LIST }
        assertEquals(HUB_ENV, listRpc.environmentId)
        val listParams = JSONObject(listRpc.paramsJson)
        assertEquals(HUB_CWD, listParams.getString("cwd"))
        assertFalse("Direct hub pull_request_list must omit machine", listParams.has("machine"))

        val hubDetailRes = live.loadPullRequestDetail("$HUB_ENV::owner/repo#42")
        assertTrue("Direct hub loadPullRequestDetail must succeed: $hubDetailRes", hubDetailRes is CoreValueResult.Success)
        val hubGetRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_GET }
        assertEquals(HUB_ENV, hubGetRpc.environmentId)
        val hubGetParams = JSONObject(hubGetRpc.paramsJson)
        assertEquals(HUB_CWD, hubGetParams.getString("cwd"))
        assertEquals("owner/repo", hubGetParams.getJSONObject("pullRequest").getString("repository"))
        assertFalse("Direct hub PR detail must omit machine", hubGetParams.has("machine"))
        assertFalse("Direct hub PR detail without thread must omit threadId", hubGetParams.has("threadId"))

        // 2. Remote PR RPCs WITHOUT threadId MUST fail closed locally (unary.rs:31-45 rejects machine + null threadId),
        //    and setPullRequestWatched WITHOUT threadId MUST fail closed (never fabricating "owner/repo#42" as threadId).
        val countBeforeThreadless = bridge.sentRpcs.size
        val threadlessRemoteGet = live.loadPullRequestDetail("$REMOTE_NODE::owner/repo#42")
        assertTrue("Threadless remote pull_request_get must fail closed", threadlessRemoteGet is CoreValueResult.Failure)
        assertEquals("invalid_request", (threadlessRemoteGet as CoreValueResult.Failure).errorCode)

        val threadlessRemoteAction = live.performPullRequestAction(
            "$REMOTE_NODE::owner/repo#42",
            PrActionKind.Merge(PrMergeMethod.SQUASH, "abc123"),
        )
        assertTrue("Threadless remote pull_request_run_action must fail closed", threadlessRemoteAction is CoreValueResult.Failure)
        assertEquals("invalid_request", (threadlessRemoteAction as CoreValueResult.Failure).errorCode)

        val threadlessRemoteWatch = live.setPullRequestWatched("$REMOTE_NODE::owner/repo#42", watched = true)
        assertTrue("Threadless remote watch must fail closed", threadlessRemoteWatch is CoreValueResult.Failure)
        assertEquals("invalid_request", (threadlessRemoteWatch as CoreValueResult.Failure).errorCode)

        val threadlessHubWatch = live.setPullRequestWatched("$HUB_ENV::owner/repo#42", watched = true)
        assertTrue("Threadless local watch must fail closed instead of fabricating PR slug as threadId", threadlessHubWatch is CoreValueResult.Failure)
        assertEquals("invalid_request", (threadlessHubWatch as CoreValueResult.Failure).errorCode)
        assertEquals("Threadless PR calls must send zero RPCs", countBeforeThreadless, bridge.sentRpcs.size)

        // 3. Card-only remote peer WITH real threadId routes all 4 PR RPCs through HUB_ENV with `machine`,
        //    `threadId = REMOTE_THREAD_ID`, and absolute `cwd = REMOTE_CWD` resolved from the card (zero remote `projects` frame).
        val realSurfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, cid -> live.runtime.performCanonicalRpc(envId, method, params, cid) },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
            runtime = live.runtime,
        )
        val filesAndPrs = LiveGoatCoreClientDevSurfacesFilesAndPrs(realSurfaces)

        val remoteList = filesAndPrs.loadPullRequests(
            filter = PrFilter(state = PrState.OPEN, repo = "owner/repo"),
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
        )
        assertTrue("Remote thread-scoped pull_request_list must succeed: $remoteList", remoteList is CoreValueResult.Success)
        val remoteListRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_LIST }
        assertEquals(HUB_ENV, remoteListRpc.environmentId)
        val remoteListParams = JSONObject(remoteListRpc.paramsJson)
        assertEquals(REMOTE_CWD, remoteListParams.getString("cwd"))
        assertEquals(REMOTE_THREAD_ID, remoteListParams.getString("threadId"))
        assertEquals(REMOTE_NODE, remoteListParams.getJSONObject("machine").getString("nodeId"))
        assertEquals(REMOTE_NAME, remoteListParams.getJSONObject("machine").getString("name"))

        val remoteGet = filesAndPrs.loadPullRequestDetail(
            prId = "owner/repo#42",
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
        )
        assertTrue("Remote thread-scoped pull_request_get must succeed: $remoteGet", remoteGet is CoreValueResult.Success)
        val remoteGetRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_GET }
        assertEquals(HUB_ENV, remoteGetRpc.environmentId)
        val remoteGetParams = JSONObject(remoteGetRpc.paramsJson)
        assertEquals(REMOTE_CWD, remoteGetParams.getString("cwd"))
        assertEquals(REMOTE_THREAD_ID, remoteGetParams.getString("threadId"))
        assertEquals("owner/repo", remoteGetParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(42L, remoteGetParams.getJSONObject("pullRequest").getLong("number"))
        assertEquals(REMOTE_NODE, remoteGetParams.getJSONObject("machine").getString("nodeId"))

        val remoteWatch = filesAndPrs.setPullRequestWatched(
            prId = "owner/repo#42",
            watched = true,
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
        )
        assertTrue("Remote thread-scoped watch_thread_pull_request must succeed: $remoteWatch", remoteWatch is CoreValueResult.Success)
        val remoteWatchRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_WATCH }
        assertEquals(HUB_ENV, remoteWatchRpc.environmentId)
        val remoteWatchParams = JSONObject(remoteWatchRpc.paramsJson)
        assertEquals(REMOTE_THREAD_ID, remoteWatchParams.getString("threadId"))
        assertEquals("owner/repo", remoteWatchParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(true, remoteWatchParams.getBoolean("watching"))
        assertEquals(REMOTE_NODE, remoteWatchParams.getJSONObject("machine").getString("nodeId"))

        val remoteAction = filesAndPrs.performPullRequestAction(
            prId = "owner/repo#42",
            action = PrActionKind.Merge(PrMergeMethod.SQUASH, "abc123"),
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
        )
        assertTrue("Remote thread-scoped pull_request_run_action must succeed: $remoteAction", remoteAction is CoreValueResult.Success)
        val remoteActionRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_PR_RUN_ACTION }
        assertEquals(HUB_ENV, remoteActionRpc.environmentId)
        val remoteActionParams = JSONObject(remoteActionRpc.paramsJson)
        assertEquals(REMOTE_CWD, remoteActionParams.getString("cwd"))
        assertEquals(REMOTE_THREAD_ID, remoteActionParams.getString("threadId"))
        assertEquals("merge", remoteActionParams.getJSONObject("input").getString("action"))
        assertEquals("squash", remoteActionParams.getJSONObject("input").getString("mergeMethod"))
        assertEquals(REMOTE_NODE, remoteActionParams.getJSONObject("machine").getString("nodeId"))

        // 4. Remote peer thread with no absolute cwd fails closed locally instead of sending cwd="." (`validate.rs:124-129`).
        val countBeforeMissingCwd = bridge.sentRpcs.size
        val missingCwdRemoteGet = filesAndPrs.loadPullRequestDetail(
            prId = "owner/repo#42",
            threadId = "$REMOTE_NODE::thr-remote-no-cwd",
        )
        assertTrue("Remote PR get with relative '.' cwd must fail closed", missingCwdRemoteGet is CoreValueResult.Failure)
        assertEquals("not_available", (missingCwdRemoteGet as CoreValueResult.Failure).errorCode)
        assertEquals("Missing remote cwd must not send any RPC", countBeforeMissingCwd, bridge.sentRpcs.size)

        // 5. Malformed host-scoped prId fails closed without sending any RPC.
        val badRes = live.loadPullRequestDetail("$REMOTE_NODE::not-a-valid-pr")
        assertTrue("Malformed PR ID must fail", badRes is CoreValueResult.Failure)
        assertEquals("Malformed PR ID must not send any RPC", countBeforeMissingCwd, bridge.sentRpcs.size)
    }

    // -------------------------------------------------------------------------
    // [P1-4] Files scope `createWorkspaceDirectory` never falls back to `create_directory`
    // -------------------------------------------------------------------------

}
