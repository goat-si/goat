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
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.TerminalLocationLike
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOpenLocation
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.resolvePreferredThreadWorktreePath
import si.goat.mobile.features.devtools.resolveTerminalOpenLocation
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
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
                recorded += Triple(envId, method, JSONObject(params.toString()))
                CoreValueResult.Success(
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
        // RN terminalLaunchContext.test.ts:12-28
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

        // RN terminalLaunchContext.test.ts:30-56: null worktreePath identifies project checkout.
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

    // ---- 2. LiveGoatCoreClientDevSurfacesTerminal wire payload tests ----

    @Test
    fun devSurfacesTerminalOpen_resolvesWorktreeThreadCwdAndWorktreePathWhenCwdNull() =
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

            val opened = surfaces.createTerminalSession(
                threadId = "env-hub::thr-wt",
                cwd = null,
                title = "Shell",
                terminalId = "term-req-7",
            )
            assertTrue(opened is CoreValueResult.Success)
            val createdItem = (opened as CoreValueResult.Success).value
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", createdItem.worktreePath)

            val rpc = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("thr-wt", rpc.third.getString("threadId"))
            assertEquals("term-req-7", rpc.third.getString("terminalId"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", rpc.third.optString("cwd"))
            assertEquals("/Users/jun/.goat2/worktrees/goat/b17", rpc.third.optString("worktreePath"))
            assertEquals(80, rpc.third.getInt("cols"))
            assertEquals(24, rpc.third.getInt("rows"))
            assertFalse("Local hub terminal_open must omit machine", rpc.third.has("machine"))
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
                            .put(
                                "workspace",
                                JSONObject().put("root", "/Users/jun/Developer/goat"),
                            ),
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
    fun devSurfacesTerminalOpen_preservesExplicitCwdAndActiveSessionLocationAndRemoteMachine() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val (bridge, runtime, surfaces) = createRuntimeAndSurfaces(UnconfinedTestDispatcher(testScheduler), recorded)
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

            // Active session checkout location overrides thread worktreePath and omits worktreePath.
            surfaces.createTerminalSession(
                threadId = "peer-linux::thr-remote",
                cwd = null,
                title = "Attach",
                terminalId = "term-existing",
                activeSessionLocation = TerminalLocationLike(cwd = "/srv/goat/packages/app", worktreePath = null),
            )
            val attachCall = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("env-hub", attachCall.first)
            assertEquals("thr-remote", attachCall.third.getString("threadId"))
            assertEquals("term-existing", attachCall.third.getString("terminalId"))
            assertEquals("/srv/goat/packages/app", attachCall.third.getString("cwd"))
            assertFalse("Checkout active session must omit worktreePath", attachCall.third.has("worktreePath"))
            assertEquals("peer-linux", attachCall.third.getJSONObject("machine").getString("nodeId"))

            // Explicit caller cwd is preserved verbatim and does not inherit unrelated worktreePath.
            surfaces.createTerminalSession(
                threadId = "peer-linux::thr-remote",
                cwd = "/tmp/explicit-dir",
                title = "Custom",
            )
            val explicitCall = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/tmp/explicit-dir", explicitCall.third.getString("cwd"))
            assertFalse(explicitCall.third.has("worktreePath"))

            // Matching worktree cwd passed through 3-arg GoatCoreClient forwards worktreePath on wire.
            surfaces.createTerminalSession(
                threadId = "peer-linux::thr-remote",
                cwd = "/srv/worktrees/b17",
                title = "Worktree",
            )
            val wtCall = recorded.last { it.second == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_OPEN }
            assertEquals("/srv/worktrees/b17", wtCall.third.getString("cwd"))
            assertEquals("/srv/worktrees/b17", wtCall.third.getString("worktreePath"))
        }

    // ---- 3. TerminalViewModel wiring tests ----

    @Test
    fun terminalViewModel_createSessionResolvesWorktreeFallbackActiveSessionAndExplicitCwd() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val capturedCwds = mutableListOf<String?>()
            val currentSessions = mutableListOf<TerminalSessionItem>()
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
            val fakeClient = object : GoatCoreClient by base, ThreadsListClient {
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

                override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
                    CoreValueResult.Success(TerminalSnapshot(1L, currentSessions.firstOrNull()?.sessionId, sessions = currentSessions.toList()))

                override suspend fun createTerminalSession(
                    threadId: String?,
                    cwd: String?,
                    title: String?,
                ): CoreValueResult<TerminalSessionItem> {
                    capturedCwds += cwd
                    val created = TerminalSessionItem(
                        sessionId = "term-${capturedCwds.size}",
                        environmentId = "env-1",
                        threadId = threadId.orEmpty(),
                        cwd = cwd ?: "~",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata(title = title ?: "Shell", scrollbackLines = 0),
                    )
                    currentSessions += created
                    return CoreValueResult.Success(created)
                }
            }

            // Worktree thread with no active session resolves threadCard.worktreePath.
            val wtVm = TerminalViewModel(
                threadId = "env-1::thr-wt",
                coreClient = fakeClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            wtVm.load()
            wtVm.createSession(cwd = null)
            assertEquals("/repo/worktrees/feature", capturedCwds.last())
            assertEquals("/repo/worktrees/feature", wtVm.uiState.value.activeSession?.worktreePath)

            // Explicit caller cwd is always preserved.
            wtVm.createSession(cwd = "/custom/explicit/dir")
            assertEquals("/custom/explicit/dir", capturedCwds.last())

            // Existing active session location is preserved when cwd is null.
            currentSessions.clear()
            currentSessions += TerminalSessionItem(
                sessionId = "term-existing-checkout",
                environmentId = "env-1",
                threadId = "thr-wt",
                cwd = "/repo/root/packages/app",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = "Checkout", scrollbackLines = 0),
                worktreePath = null,
            )
            wtVm.load()
            wtVm.createSession(cwd = null)
            assertEquals("/repo/root/packages/app", capturedCwds.last())
            assertNull(wtVm.uiState.value.activeSession?.worktreePath)

            // Non-worktree thread with no active session falls back to workspaceRoot.
            currentSessions.clear()
            val plainVm = TerminalViewModel(
                threadId = "env-1::thr-plain",
                coreClient = fakeClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            plainVm.load()
            plainVm.createSession(cwd = null)
            assertEquals("/repo/root", capturedCwds.last())
            assertNull(plainVm.uiState.value.activeSession?.worktreePath)
        }
}
