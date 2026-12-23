package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileLineSliceItem
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.PendingTerminalLaunch
import si.goat.mobile.features.devtools.PendingTerminalLaunchTarget
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalLocationLike
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOpenLocation
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.clearPendingTerminalLaunchesForTest
import si.goat.mobile.features.devtools.parseProjectScriptFromGoatJson
import si.goat.mobile.features.devtools.projectScriptTerminalInput
import si.goat.mobile.features.devtools.resolvePreferredThreadWorktreePath
import si.goat.mobile.features.devtools.resolveTerminalOpenLocation
import si.goat.mobile.features.devtools.resolveThreadWorkspaceRoot
import si.goat.mobile.features.devtools.stagePendingTerminalLaunch
import si.goat.mobile.features.devtools.takePendingTerminalLaunch
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeCommit
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeOutcome
import si.goat.mobile.features.devtools.terminal.RustTerminalSessionInput
import si.goat.mobile.features.devtools.terminal.RustTerminalStoreAdapter
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17TerminalWorktreeCwdTest {

    private fun emptyWorkspace(threads: List<ThreadSummary> = emptyList()): WorkspaceSnapshot =
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Mac Hub", "Pen"),
            activeEnvironmentName = "Mac Hub",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = threads,
            inboxItems = emptyList(),
            librarySections = emptyList(),
        )

    private fun createRuntimeAndSurfaces(
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        recorded: MutableList<Triple<String?, String, JSONObject>>,
        rpcResponder: ((String?, String, JSONObject) -> CoreValueResult<String>)? = null,
    ): Triple<FakeNativeClientBridge, LiveGoatCoreClientRuntime, LiveGoatCoreClientDevSurfaces> {
        val bridge = FakeNativeClientBridge()
        val workspaceFlow = MutableStateFlow(emptyWorkspace())
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = workspaceFlow,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>(),
            streamingDeltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>(),
            hostLookup = { null },
            allHostsProvider = { emptyList() },
            ioDispatcher = dispatcher,
            clockMs = { 10_000L },
        )
        runtime.activeEnvironmentId = "env-hub"
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub",
                socketId = "sock-hub",
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, _ ->
                val copy = JSONObject(params.toString())
                recorded += Triple(envId, method, copy)
                rpcResponder?.invoke(envId, method, copy) ?: CoreValueResult.Success(
                    JSONObject().put(
                        "terminal",
                        JSONObject()
                            .put("terminalId", params.optString("terminalId").ifBlank { "term-opened-${recorded.size}" })
                            .put("threadId", params.optString("threadId", "thr-1"))
                            .put("cwd", params.optString("cwd", "~"))
                            .put("title", "Shell")
                            .put("live", true),
                    ).toString(),
                )
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = runtime.frames.terminalState,
            runtime = runtime,
        )
        return Triple(bridge, runtime, surfaces)
    }

    // ---- 1. Pure RN 1:1 resolveTerminalOpenLocation unit tests ----

    @Test
    fun resolveTerminalOpenLocation_prefersDetailWorktreeThenShellWorktreeThenWorkspaceRoot() {
        assertEquals(
            "/repo/worktrees/detail",
            resolvePreferredThreadWorktreePath(
                threadShellWorktreePath = "/repo/worktrees/shell",
                threadDetailWorktreePath = "/repo/worktrees/detail",
            ),
        )
        assertEquals(
            "/repo/worktrees/shell",
            resolvePreferredThreadWorktreePath(
                threadShellWorktreePath = "/repo/worktrees/shell",
                threadDetailWorktreePath = "   ",
            ),
        )
        assertNull(
            resolvePreferredThreadWorktreePath(
                threadShellWorktreePath = null,
                threadDetailWorktreePath = "",
            ),
        )

        assertEquals(
            TerminalOpenLocation(cwd = "/repo/worktrees/detail", worktreePath = "/repo/worktrees/detail"),
            resolveTerminalOpenLocation(
                terminalLocation = null,
                activeSessionLocation = null,
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = "/repo/worktrees/shell",
                threadDetailWorktreePath = "/repo/worktrees/detail",
            ),
        )
        assertEquals(
            TerminalOpenLocation(cwd = "/repo/worktrees/shell", worktreePath = "/repo/worktrees/shell"),
            resolveTerminalOpenLocation(
                terminalLocation = null,
                activeSessionLocation = null,
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = "/repo/worktrees/shell",
                threadDetailWorktreePath = null,
            ),
        )
        assertEquals(
            TerminalOpenLocation(cwd = "/repo/root", worktreePath = null),
            resolveTerminalOpenLocation(
                terminalLocation = null,
                activeSessionLocation = null,
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = null,
                threadDetailWorktreePath = null,
            ),
        )
    }

    @Test
    fun resolveTerminalOpenLocation_preservesActiveSessionAndCheckoutIdentityOnAttach() {
        assertEquals(
            TerminalOpenLocation(cwd = "/repo/worktrees/feature", worktreePath = "/repo/worktrees/feature"),
            resolveTerminalOpenLocation(
                terminalLocation = null,
                activeSessionLocation = TerminalLocationLike(
                    cwd = "/repo/worktrees/feature",
                    worktreePath = "/repo/worktrees/feature",
                ),
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = null,
                threadDetailWorktreePath = "/repo/worktrees/other",
            ),
        )

        val checkout = TerminalLocationLike(cwd = "/repo/root/packages/app", worktreePath = null)
        assertEquals(
            TerminalOpenLocation(cwd = "/repo/root/packages/app", worktreePath = null),
            resolveTerminalOpenLocation(
                terminalLocation = checkout,
                activeSessionLocation = TerminalLocationLike(
                    cwd = "/repo/worktrees/other",
                    worktreePath = "/repo/worktrees/other",
                ),
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = "/repo/worktrees/feature",
                threadDetailWorktreePath = "/repo/worktrees/feature",
            ),
        )
        assertEquals(
            TerminalOpenLocation(cwd = "/repo/root/packages/app", worktreePath = null),
            resolveTerminalOpenLocation(
                terminalLocation = null,
                activeSessionLocation = checkout,
                workspaceRoot = "/repo/root",
                threadShellWorktreePath = "/repo/worktrees/feature",
                threadDetailWorktreePath = "/repo/worktrees/feature",
            ),
        )
    }

    @Test
    fun resolveThreadWorkspaceRoot_projectlessThreadNeverBorrowsUnrelatedSingleProject() {
        val unrelatedProjects = listOf(
            NewTaskProject(environmentId = "env-hub", id = "proj-other", title = "Other", workspaceRoot = "/srv/other"),
        )
        val projectlessMeta = ThreadListItemMetadata(
            threadId = "env-hub::thr-scratch",
            environmentId = "env-hub",
            projectId = "",
            projectWorkspaceRoot = null,
            worktreePath = null,
        )
        assertEquals(
            "",
            resolveThreadWorkspaceRoot(projectlessMeta, thread = null, projects = unrelatedProjects, targetEnvironmentId = "env-hub"),
        )
        // When metadata has a projectId that wasn't resolved directly, single-project fallback is allowed.
        val linkedMeta = projectlessMeta.copy(projectId = "proj-other")
        assertEquals(
            "/srv/other",
            resolveThreadWorkspaceRoot(linkedMeta, thread = null, projects = unrelatedProjects, targetEnvironmentId = "env-hub"),
        )
    }

    // ---- 2. LiveGoatCoreClientDevSurfacesTerminal wire payload tests ----

    @Test
    fun devSurfacesTerminalOpen_resolvesWorktreeAndPreservesAcrossUntaggedListSessionsAndDotCwd() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val (bridge, runtime, surfaces) = createRuntimeAndSurfaces(UnconfinedTestDispatcher(testScheduler), recorded)
            bridge.emitInboundFrame(
                "env-hub",
                "sock-hub",
                JSONObject()
                    .put("type", "card_changed")
                    .put("subId", "sub-cards")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", "thr-wt")
                            .put("title", "Worktree thread")
                            .put("projectId", "proj-goat")
                            .put("status", "idle")
                            .put(
                                "workspace",
                                JSONObject()
                                    .put("root", "/Users/jun/Developer/goat")
                                    .put("branch", "goat2_b17_fix")
                                    .put("worktreePath", "/Users/jun/.goat2/worktrees/goat/b17"),
                            ),
                    )
                    .toString(),
            )
            runtime.frames.flushCardsNow(forceIfDirtyOnly = false)
            runCurrent()

            // Seed an untagged cold terminal_list session at the worktree path (Rust TerminalSummary has no worktreePath)
            // plus a running checkout session.
            runtime.frames.terminalState.seedSessions(
                "env-hub",
                listOf(
                    TerminalSessionItem(
                        sessionId = "t-checkout",
                        environmentId = "env-hub",
                        threadId = "thr-wt",
                        cwd = "/Users/jun/Developer/goat",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata("Checkout", 0),
                        worktreePath = null,
                    ),
                    TerminalSessionItem(
                        sessionId = "t-listed-wt",
                        environmentId = "env-hub",
                        threadId = "thr-wt",
                        cwd = "/Users/jun/.goat2/worktrees/goat/b17",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata("Listed WT", 0),
                        worktreePath = null,
                    ),
                ),
            )

            // (a) Brand-new session (cwd = null, terminalId = null) opens in thread worktree, NOT stealing checkout session.
            val openedNew = surfaces.createTerminalSession(threadId = "env-hub::thr-wt", cwd = null, title = "Shell")
            assertTrue(openedNew is CoreValueResult.Success)
            val newRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("thr-wt", newRpc.third.getString("threadId"))
            assertFalse(newRpc.third.has("terminalId"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", newRpc.third.getString("cwd"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", newRpc.third.getString("worktreePath"))
            assertEquals(80, newRpc.third.getInt("cols"))
            assertEquals(24, newRpc.third.getInt("rows"))
            assertFalse(newRpc.third.has("machine"))

            // (b) 3-arg call with cwd == worktreePath still sends worktreePath even though t-listed-wt had worktreePath = null.
            surfaces.createTerminalSession(
                threadId = "env-hub::thr-wt",
                cwd = "/Users/jun/.goat2/worktrees/goat/b17",
                title = "Shell",
            )
            val via3ArgRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", via3ArgRpc.third.getString("cwd"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", via3ArgRpc.third.getString("worktreePath"))

            // (c) Explicit "." cwd falls back to worktree instead of sending literal ".".
            surfaces.createTerminalSession(threadId = "env-hub::thr-wt", cwd = ".", title = "Shell")
            val dotRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", dotRpc.third.getString("cwd"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", dotRpc.third.getString("worktreePath"))

            // (d) Explicit worktreePath with cwd = null wins directly over activeSessionLocation/threadDetailWorktreePath.
            surfaces.createTerminalSession(
                threadId = "env-hub::thr-wt",
                cwd = null,
                title = "Explicit WT",
                worktreePath = "/Users/jun/.goat2/worktrees/goat/explicit",
                threadDetailWorktreePath = "/Users/jun/.goat2/worktrees/goat/detail",
                activeSessionLocation = TerminalLocationLike("/Users/jun/Developer/goat", null),
            )
            val explicitWtRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/Users/jun/.goat2/worktrees/goat/explicit", explicitWtRpc.third.getString("cwd"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/explicit", explicitWtRpc.third.getString("worktreePath"))

            // (e) Attaching by terminalId to existing checkout session preserves checkout cwd & omits worktreePath.
            surfaces.createTerminalSession(
                threadId = "env-hub::thr-wt",
                cwd = null,
                title = "Attach Checkout",
                terminalId = "t-checkout",
            )
            val attachCheckoutRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("t-checkout", attachCheckoutRpc.third.getString("terminalId"))
            assertEquals("/Users/jun/Developer/goat", attachCheckoutRpc.third.getString("cwd"))
            assertFalse(attachCheckoutRpc.third.has("worktreePath"))
        }

    @Test
    fun devSurfacesTerminalOpen_fallsBackToWorkspaceRootForNonWorktreeThread() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val (bridge, runtime, surfaces) = createRuntimeAndSurfaces(UnconfinedTestDispatcher(testScheduler), recorded)
            bridge.emitInboundFrame(
                "env-hub",
                "sock-hub",
                JSONObject()
                    .put("type", "card_changed")
                    .put("subId", "sub-cards")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", "thr-root")
                            .put("title", "Main checkout thread")
                            .put("projectId", "proj-goat")
                            .put("status", "idle")
                            .put("workspace", JSONObject().put("root", "/Users/jun/Developer/goat")),
                    )
                    .toString(),
            )
            runtime.frames.flushCardsNow(forceIfDirtyOnly = false)
            runCurrent()

            val opened = surfaces.createTerminalSession("env-hub::thr-root", cwd = "   ", title = "Shell")
            assertTrue(opened is CoreValueResult.Success)

            val rpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/Users/jun/Developer/goat", rpc.third.optString("cwd"))
            assertFalse("Non-worktree thread must omit worktreePath", rpc.third.has("worktreePath"))
            assertFalse("Blank/null terminalId must be omitted", rpc.third.has("terminalId"))
        }

    @Test
    fun devSurfacesTerminalOpen_scopesTerminalIdLookupPerHostAndThreadAndPreservesWorktreeOnReconnect() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val (bridge, runtime, surfaces) = createRuntimeAndSurfaces(
                UnconfinedTestDispatcher(testScheduler),
                recorded,
                rpcResponder = { _, method, params ->
                    when (method) {
                        LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_RESTART -> CoreValueResult.Success(
                            JSONObject().put(
                                "terminal",
                                JSONObject()
                                    .put("terminalId", "t-restarted-new")
                                    .put("threadId", params.optString("threadId", "thr-remote"))
                                    .put("cwd", "/srv/worktrees/b17")
                                    .put("title", "Shell")
                                    .put("live", true),
                            ).toString(),
                        )
                        else -> CoreValueResult.Success(
                            JSONObject().put(
                                "terminal",
                                JSONObject()
                                    .put("terminalId", params.optString("terminalId").ifBlank { "t-new" })
                                    .put("threadId", params.optString("threadId"))
                                    .put("cwd", params.optString("cwd", "~"))
                                    .put("title", "Shell")
                                    .put("live", true),
                            ).toString(),
                        )
                    }
                },
            )
            bridge.emitInboundFrame(
                "env-hub",
                "sock-hub",
                JSONObject()
                    .put("type", "fleet_summary")
                    .put(
                        "machines",
                        JSONArray()
                            .put(JSONObject().put("nodeId", "env-hub").put("name", "Mac Hub").put("isLocal", true).put("state", "online"))
                            .put(JSONObject().put("nodeId", "peer-linux").put("name", "Lidge").put("isLocal", false).put("state", "online")),
                    )
                    .toString(),
            )
            bridge.emitInboundFrame(
                "env-hub",
                "sock-hub",
                JSONObject()
                    .put("type", "card_changed")
                    .put("subId", "sub-cards")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", "thr-remote")
                            .put("title", "Remote worktree")
                            .put("projectId", "proj-remote")
                            .put("status", "idle")
                            .put("machine", JSONObject().put("nodeId", "peer-linux").put("name", "Lidge"))
                            .put(
                                "workspace",
                                JSONObject()
                                    .put("root", "/srv/goat")
                                    .put("worktreePath", "/srv/worktrees/b17"),
                            ),
                    )
                    .toString(),
            )
            runtime.frames.flushCardsNow(forceIfDirtyOnly = false)
            runCurrent()

            // Seed colliding terminalId `t1` on a DIFFERENT host (`env-hub`).
            runtime.frames.terminalState.seedSession(
                "env-hub",
                TerminalSessionItem(
                    sessionId = "t1",
                    environmentId = "env-hub",
                    threadId = "thr-other",
                    cwd = "/Users/jun/unrelated",
                    status = TerminalStatus.RUNNING,
                    metadata = TerminalMetadata("Other Host", 0),
                    worktreePath = null,
                ),
            )

            // Opening `t1` on `peer-linux::thr-remote` must NOT pick up `env-hub`'s `t1` cwd!
            val opened = surfaces.createTerminalSession(
                threadId = "peer-linux::thr-remote",
                cwd = null,
                title = "Remote Shell",
                terminalId = "t1",
            )
            assertTrue(opened is CoreValueResult.Success)
            val rpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("env-hub", rpc.first)
            assertEquals("thr-remote", rpc.third.getString("threadId"))
            assertEquals("t1", rpc.third.getString("terminalId"))
            assertEquals("/srv/worktrees/b17", rpc.third.getString("cwd"))
            assertEquals("/srv/worktrees/b17", rpc.third.getString("worktreePath"))
            assertEquals("peer-linux", rpc.third.getJSONObject("machine").getString("nodeId"))

            // Reconnecting `t1` keeps the same shell and its `worktreePath` and never restarts it (Beta .21 P0-04).
            // Two computers have a t1 now, so the id alone is refused (Beta .25 D4-NEW-05).
            assertTrue(surfaces.reconnectTerminalSession("t1") is CoreValueResult.Failure)
            val reconnected = surfaces.reconnectTerminalSession(TerminalKey("peer-linux", "t1").address)
            assertTrue(reconnected is CoreValueResult.Success)
            val reattachedItem = (reconnected as CoreValueResult.Success).value
            assertEquals("t1", reattachedItem.sessionId)
            assertEquals("/srv/worktrees/b17", reattachedItem.worktreePath)
            assertFalse(recorded.any { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_RESTART })
        }

    // ---- 3. Parser & LiveTerminalFrameState worktreePath invariants ----

    @Test
    fun parserAndFrameState_handleExplicitNullWorktreeAndCwdChangesCorrectly() {
        // Explicit JSON `"worktreePath": null` overrides fallbackWorktreePath.
        val explicitNull = LiveGoatCoreClientDevParsers.parseTerminalSession(
            rawJson = """{"terminal":{"terminalId":"t-1","cwd":"/repo/wt","worktreePath":null,"title":"Shell","live":true}}""",
            fallbackCwd = "/repo/wt",
            fallbackTitle = "Shell",
            fallbackWorktreePath = "/repo/wt",
        )
        assertNull(explicitNull.worktreePath)

        // Omitted `worktreePath` inherits fallback ONLY when server cwd matches fallbackCwd.
        val matchingCwd = LiveGoatCoreClientDevParsers.parseTerminalSession(
            rawJson = """{"terminal":{"terminalId":"t-2","cwd":"/repo/wt","title":"Shell","live":true}}""",
            fallbackCwd = "/repo/wt",
            fallbackTitle = "Shell",
            fallbackWorktreePath = "/repo/wt",
        )
        assertEquals("/repo/wt", matchingCwd.worktreePath)

        val differentServerCwd = LiveGoatCoreClientDevParsers.parseTerminalSession(
            rawJson = """{"terminal":{"terminalId":"t-3","cwd":"/other/dir","title":"Shell","live":true}}""",
            fallbackCwd = "/repo/wt",
            fallbackTitle = "Shell",
            fallbackWorktreePath = "/repo/wt",
        )
        assertNull(differentServerCwd.worktreePath)

        // LiveTerminalFrameState.seedSessions preserves worktreePath when cwd matches, clears when cwd changes.
        val state = si.goat.mobile.features.devtools.LiveTerminalFrameState(clockMs = { 1_000L })
        val initial = TerminalSessionItem(
            sessionId = "t-seed",
            environmentId = "env-1",
            threadId = "thr-1",
            cwd = "/repo/wt",
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata("Shell", 0),
            worktreePath = "/repo/wt",
        )
        state.seedSession("env-1", initial)
        val sameCwdListUpdate = state.seedSession("env-1", initial.copy(worktreePath = null))
        assertEquals("/repo/wt", sameCwdListUpdate.worktreePath)

        val changedCwdUpdate = state.seedSession("env-1", initial.copy(cwd = "/repo/root", worktreePath = null))
        assertNull(changedCwdUpdate.worktreePath)
    }

    // ---- 4. TerminalViewModel wiring + direct wire open + stripping store adapter tests ----

    @Test
    fun terminalViewModel_newSessionOpensInWorktree_attachPreservesCheckout_andDirectWireCarriesTerminalIdAndWorktree() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val captured3ArgCwds = mutableListOf<String?>()
            val capturedLiveRpcs = mutableListOf<Triple<String?, String, JSONObject>>()
            val currentSessions = mutableListOf<TerminalSessionItem>()
            var failLoadSnapshot = false
            val metadataFlow = MutableStateFlow(
                mapOf(
                    "env-1::thr-wt" to ThreadListItemMetadata(
                        threadId = "env-1::thr-wt",
                        environmentId = "env-1",
                        projectWorkspaceRoot = "/repo/root",
                        worktreePath = "/repo/worktrees/feature",
                    ),
                    "env-1::thr-plain" to ThreadListItemMetadata(
                        threadId = "env-1::thr-plain",
                        environmentId = "env-1",
                        projectWorkspaceRoot = "/repo/root",
                        worktreePath = null,
                    ),
                ),
            )
            val workspaceFlow = MutableStateFlow(
                emptyWorkspace(
                    threads = listOf(
                        ThreadSummary(
                            id = "env-1::thr-wt",
                            title = "Feature branch",
                            projectName = "repo",
                            environmentName = "Mac",
                            updatedRelativeLabel = "now",
                            environmentId = "env-1",
                            workspaceRoot = "/repo/root",
                        ),
                        ThreadSummary(
                            id = "env-1::thr-plain",
                            title = "Main checkout",
                            projectName = "repo",
                            environmentName = "Mac",
                            updatedRelativeLabel = "now",
                            environmentId = "env-1",
                            workspaceRoot = "/repo/root",
                        ),
                    ),
                ),
            )
            // Simulates DirectTerminalStoreAdapter stripping worktreePath on upsertItem.
            val delegateStore = RustTerminalStoreAdapter.create()
            val strippingStore = object : RustTerminalStoreAdapter by delegateStore {
                override fun upsertItem(item: TerminalSessionItem): TerminalSessionItem =
                    delegateStore.upsertItem(item).copy(worktreePath = null)
            }

            val sessionFlows = mutableMapOf<String, MutableStateFlow<TerminalSessionItem?>>()
            val fakeClient = object : GoatCoreClient by base, ThreadsListClient, LiveViewHostRpc, LiveTerminalStreamClient {
                override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow.asStateFlow()
                override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
                override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metadataFlow.asStateFlow()
                override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())
                override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest): CoreValueResult<ThreadsIndexPageResult> =
                    CoreValueResult.Success(ThreadsIndexPageResult(emptyList()))
                override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) = CoreActionResult.Accepted
                override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) = CoreActionResult.Accepted
                override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> =
                    CoreValueResult.Success(emptyMap())
                override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
                    sessionFlows.getOrPut(sessionId) { MutableStateFlow(null) }.asStateFlow()
                override suspend fun resizeTerminalSession(
                    sessionId: String,
                    cols: Int,
                    rows: Int,
                    threadId: String?,
                ): CoreValueResult<TerminalDimensions> = CoreValueResult.Success(TerminalDimensions(cols, rows))

                override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
                    if (failLoadSnapshot) {
                        CoreValueResult.Failure("transient list failure")
                    } else {
                        CoreValueResult.Success(TerminalSnapshot(1L, currentSessions.firstOrNull()?.sessionId, sessions = currentSessions.toList()))
                    }

                override suspend fun createTerminalSession(
                    threadId: String?,
                    cwd: String?,
                    title: String?,
                ): CoreValueResult<TerminalSessionItem> {
                    captured3ArgCwds += cwd
                    val created = TerminalSessionItem(
                        sessionId = "term-3arg-${captured3ArgCwds.size}",
                        environmentId = "env-1",
                        threadId = "thr-wt",
                        cwd = cwd ?: "~",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata(title = title ?: "Shell", scrollbackLines = 0),
                    )
                    currentSessions += created
                    return CoreValueResult.Success(created)
                }

                override suspend fun performLiveViewRpc(
                    environmentId: String?,
                    method: String,
                    params: JSONObject,
                    clientRequestId: String?,
                ): CoreValueResult<String> {
                    val copy = JSONObject(params.toString())
                    capturedLiveRpcs += Triple(environmentId, method, copy)
                    val sid = copy.optString("terminalId").ifBlank { "term-wire-${capturedLiveRpcs.size}" }
                    val cwd = copy.optString("cwd", "~")
                    val created = TerminalSessionItem(
                        sessionId = sid,
                        environmentId = "env-1",
                        threadId = copy.optString("threadId", "thr-wt"),
                        cwd = cwd,
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata(title = "Shell", scrollbackLines = 0),
                    )
                    currentSessions.removeAll { it.sessionId == sid }
                    currentSessions += created
                    return CoreValueResult.Success(
                        JSONObject().put(
                            "terminal",
                            JSONObject()
                                .put("terminalId", sid)
                                .put("threadId", created.threadId)
                                .put("cwd", cwd)
                                .put("title", "Shell")
                                .put("live", true),
                        ).toString(),
                    )
                }

                override fun subscribeLiveViewTopicWithId(
                    scopeId: String,
                    environmentId: String?,
                    topic: String,
                    params: JSONObject?,
                ): String = "sub-1"

                override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            }

            // (a) Worktree thread with an existing running checkout session:
            //     Opening a NEW terminal (`terminalId = null`) opens in the thread's worktree, NOT stealing checkout!
            //     AND strippingStore does not erase worktreePath!
            currentSessions += TerminalSessionItem(
                sessionId = "term-existing-checkout",
                environmentId = "env-1",
                threadId = "thr-wt",
                cwd = "/repo/root/packages/app",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = "Checkout", scrollbackLines = 0),
                worktreePath = null,
            )
            val wtVm = TerminalViewModel(
                threadId = "env-1::thr-wt",
                coreClient = fakeClient,
                scope = backgroundScope,
                environmentId = "env-1",
                terminalStore = strippingStore,
            )
            wtVm.load()
            wtVm.createSession(cwd = null)
            assertEquals("/repo/worktrees/feature", captured3ArgCwds.last())
            assertEquals("/repo/worktrees/feature", wtVm.uiState.value.activeSession?.worktreePath)

            // (b) Explicit caller cwd is always preserved.
            wtVm.createSession(cwd = "/custom/explicit/dir")
            assertEquals("/custom/explicit/dir", captured3ArgCwds.last())
            assertNull(wtVm.uiState.value.activeSession?.worktreePath)

            // (c) Attaching/reopening existing checkout session (`terminalId = "term-existing-checkout"`)
            //     preserves checkout cwd and omits worktreePath on wire, and replaces stale item even if snapshot load fails!
            failLoadSnapshot = true
            wtVm.createSession(cwd = null, terminalId = "term-existing-checkout")
            val attachRpc = capturedLiveRpcs.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("term-existing-checkout", attachRpc.third.getString("terminalId"))
            assertEquals("/repo/root/packages/app", attachRpc.third.getString("cwd"))
            assertFalse(attachRpc.third.has("worktreePath"))
            assertEquals(TerminalStatus.RUNNING, wtVm.uiState.value.activeSession?.status)
            assertNull(wtVm.uiState.value.activeSession?.worktreePath)

            // (d) Explicit worktree subdir via ViewModel dispatches terminal_open directly with both cwd + worktreePath + terminalId.
            failLoadSnapshot = false
            wtVm.createSession(
                cwd = "/repo/worktrees/feature/apps/mobile",
                worktreePath = "/repo/worktrees/feature",
                terminalId = "term-sub-1",
            )
            val subdirRpc = capturedLiveRpcs.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("term-sub-1", subdirRpc.third.getString("terminalId"))
            assertEquals("/repo/worktrees/feature/apps/mobile", subdirRpc.third.getString("cwd"))
            assertEquals("/repo/worktrees/feature", subdirRpc.third.getString("worktreePath"))
            assertEquals("/repo/worktrees/feature", wtVm.uiState.value.activeSession?.worktreePath)

            // Live stream update with same cwd & null worktreePath must NOT wipe worktreePath;
            // live stream update with changed cwd & null worktreePath MUST clear worktreePath.
            val streamFlow = sessionFlows.getOrPut("term-sub-1") { MutableStateFlow(null) }
            streamFlow.value = TerminalSessionItem(
                sessionId = "term-sub-1",
                environmentId = "env-1",
                threadId = "thr-wt",
                cwd = "/repo/worktrees/feature/apps/mobile",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = "Shell", scrollbackLines = 1),
                worktreePath = null,
            )
            assertEquals("/repo/worktrees/feature", wtVm.uiState.value.activeSession?.worktreePath)
            streamFlow.value = TerminalSessionItem(
                sessionId = "term-sub-1",
                environmentId = "env-1",
                threadId = "thr-wt",
                cwd = "/repo/root",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = "Shell", scrollbackLines = 2),
                worktreePath = null,
            )
            assertNull(wtVm.uiState.value.activeSession?.worktreePath)

            // (e) EXITED existing session on attach still preserves its location when targeted by terminalId.
            currentSessions.clear()
            currentSessions += TerminalSessionItem(
                sessionId = "term-exited-wt",
                environmentId = "env-1",
                threadId = "thr-wt",
                cwd = "/repo/worktrees/other",
                status = TerminalStatus.EXITED,
                metadata = TerminalMetadata(title = "Exited", scrollbackLines = 0),
                worktreePath = "/repo/worktrees/other",
            )
            wtVm.load()
            wtVm.createSession(cwd = null, terminalId = "term-exited-wt")
            val exitedAttachRpc = capturedLiveRpcs.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("term-exited-wt", exitedAttachRpc.third.getString("terminalId"))
            assertEquals("/repo/worktrees/other", exitedAttachRpc.third.getString("cwd"))
            assertEquals("/repo/worktrees/other", exitedAttachRpc.third.getString("worktreePath"))

            // (f) Non-worktree thread with no active session falls back to workspaceRoot.
            currentSessions.clear()
            val plainVm = TerminalViewModel(
                threadId = "env-1::thr-plain",
                coreClient = fakeClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            plainVm.load()
            plainVm.createSession(cwd = null)
            assertEquals("/repo/root", captured3ArgCwds.last())
            assertNull(plainVm.uiState.value.activeSession?.worktreePath)
        }

    // ---- 5. Coordinator Addendum (Android P0-5): GoatTerminalTarget.ProjectScript execution & shell RPC ----

    @Test
    fun projectScriptTarget_executesStagedAndGoatJsonCommandsEvenWhenSessionsExist_andShellForwardsOnWire() =
        runTest(UnconfinedTestDispatcher()) {
            clearPendingTerminalLaunchesForTest()
            try {
                // (a) projectScriptTerminalInput matches RN ` ${command}\r` and staging is one-shot.
                assertEquals(" pnpm dev\r", projectScriptTerminalInput("pnpm dev"))
                val target = PendingTerminalLaunchTarget("env-1", "env-1::thr-wt", "dev")
                stagePendingTerminalLaunch(
                    target = target,
                    launch = PendingTerminalLaunch(
                        cwd = "/repo/worktrees/feature",
                        worktreePath = "/repo/worktrees/feature",
                        initialInput = projectScriptTerminalInput("pnpm dev"),
                        title = "Dev server",
                        stopOnSettle = true,
                    ),
                )
                val parsedGoatJson = parseProjectScriptFromGoatJson(
                    """{"scripts":[{"name":"Setup","command":"pnpm install","runOnWorktreeCreate":true},{"id":"check","name":"Check","command":"pnpm test"}]}""",
                    "goat-file-setup",
                )
                assertEquals("Setup", parsedGoatJson?.name)
                assertEquals("pnpm install", parsedGoatJson?.command)

                // (b) LiveGoatCoreClientDevSurfacesTerminal forwards `shell` array in terminal_open wire params.
                val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
                val (_, _, surfaces) = createRuntimeAndSurfaces(UnconfinedTestDispatcher(testScheduler), recorded)
                surfaces.createTerminalSession(
                    threadId = "env-hub::thr-shell",
                    cwd = "/repo/worktrees/feature",
                    title = "Script",
                    worktreePath = "/repo/worktrees/feature",
                    shell = listOf("/bin/zsh", "-lc", " pnpm test"),
                )
                val shellRpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
                val shellArr = shellRpc.third.getJSONArray("shell")
                assertEquals(listOf("/bin/zsh", "-lc", " pnpm test"), (0 until shellArr.length()).map { shellArr.getString(it) })

                // (c) TerminalViewModel executes GoatTerminalTarget.ProjectScript even when an existing session is open!
                val base = PreviewGoatCoreClient()
                val sentInputs = mutableListOf<Pair<String, String>>()
                val createdSessions = mutableListOf(
                    TerminalSessionItem(
                        sessionId = "term-existing",
                        environmentId = "env-1",
                        threadId = "thr-wt",
                        cwd = "/repo/root",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata("Existing Shell", 0),
                    ),
                )
                val metadataFlow = MutableStateFlow(
                    mapOf(
                        "env-1::thr-wt" to ThreadListItemMetadata(
                            threadId = "env-1::thr-wt",
                            environmentId = "env-1",
                            projectWorkspaceRoot = "/repo/root",
                            worktreePath = "/repo/worktrees/feature",
                        ),
                    ),
                )
                val goatJsonLines = listOf(
                    FileLineItem(1, """{"scripts":[{"name":"Setup","command":"pnpm install","runOnWorktreeCreate":true},{"id":"test","name":"Run tests","command":"pnpm test"}]}"""),
                )
                val scriptClient = object : GoatCoreClient by base, ThreadsListClient {
                    override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
                    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metadataFlow.asStateFlow()
                    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())
                    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest): CoreValueResult<ThreadsIndexPageResult> =
                        CoreValueResult.Success(ThreadsIndexPageResult(emptyList()))
                    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) = CoreActionResult.Accepted
                    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) = CoreActionResult.Accepted
                    override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> =
                        CoreValueResult.Success(emptyMap())

                    override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
                        CoreValueResult.Success(TerminalSnapshot(1L, createdSessions.firstOrNull()?.sessionId, sessions = createdSessions.toList()))

                    override suspend fun createTerminalSession(
                        threadId: String?,
                        cwd: String?,
                        title: String?,
                    ): CoreValueResult<TerminalSessionItem> {
                        val item = TerminalSessionItem(
                            sessionId = "term-script-${createdSessions.size}",
                            environmentId = "env-1",
                            threadId = "thr-wt",
                            cwd = cwd ?: "~",
                            status = TerminalStatus.RUNNING,
                            metadata = TerminalMetadata(title = title ?: "Shell", scrollbackLines = 0),
                        )
                        createdSessions += item
                        return CoreValueResult.Success(item)
                    }

                    override suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> {
                        sentInputs += sessionId to input
                        val session = createdSessions.first { it.sessionId == sessionId }
                        return CoreValueResult.Success(session)
                    }

                    override suspend fun loadFilePreview(
                        threadId: String?,
                        path: String,
                        startLine: Int,
                        endLine: Int,
                    ): CoreValueResult<FilePreviewResult> =
                        if (path == "goat.json") {
                            CoreValueResult.Success(
                                FilePreviewResult(
                                    meta = FilePreviewMetaItem("goat.json", 128L, 1, false, false),
                                    slice = FileLineSliceItem("goat.json", 1, 1, 1, false, false, goatJsonLines),
                                ),
                            )
                        } else {
                            CoreValueResult.Failure("not found")
                        }
                }

                // Staged ProjectScript opens in worktree AND sends ` pnpm dev\r` (one-shot consumed).
                val stagedVm = TerminalViewModel(
                    threadId = "env-1::thr-wt",
                    coreClient = scriptClient,
                    scope = backgroundScope,
                    environmentId = "env-1",
                    terminalTarget = GoatTerminalTarget.ProjectScript("dev"),
                )
                stagedVm.load()
                assertEquals("Dev server", stagedVm.uiState.value.activeSession?.metadata?.title)
                assertEquals("/repo/worktrees/feature", stagedVm.uiState.value.activeSession?.cwd)
                assertEquals(" pnpm dev\r", sentInputs.last().second)
                assertEquals(stagedVm.uiState.value.activeSession?.sessionId, sentInputs.last().first)
                assertNull("Staged launch must be consumed once", takePendingTerminalLaunch(target))

                // Unstaged ProjectScript resolves command from goat.json and runs ` pnpm test\r` in worktree!
                val goatJsonVm = TerminalViewModel(
                    threadId = "env-1::thr-wt",
                    coreClient = scriptClient,
                    scope = backgroundScope,
                    environmentId = "env-1",
                    terminalTarget = GoatTerminalTarget.ProjectScript("test"),
                )
                goatJsonVm.load()
                assertEquals("Run tests", goatJsonVm.uiState.value.activeSession?.metadata?.title)
                assertEquals("/repo/worktrees/feature", goatJsonVm.uiState.value.activeSession?.cwd)
                assertEquals(" pnpm test\r", sentInputs.last().second)
                assertEquals(goatJsonVm.uiState.value.activeSession?.sessionId, sentInputs.last().first)
            } finally {
                clearPendingTerminalLaunchesForTest()
            }
        }
}
