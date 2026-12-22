package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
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
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.diff.DiffFileLoadState
import si.goat.mobile.features.devtools.diff.DiffLineCommentTarget
import si.goat.mobile.features.devtools.diff.DiffViewerLoadState
import si.goat.mobile.features.devtools.diff.DiffViewerViewModel
import si.goat.mobile.features.devtools.diff.ReviewCommentSelectionStore
import si.goat.mobile.features.devtools.diff.resolveProjectFilesArgs
import si.goat.mobile.features.devtools.diff.resolveThreadFileArgs
import si.goat.mobile.features.devtools.diff.resolveThreadFilesArgs
import si.goat.mobile.features.devtools.diff.resolveThreadReviewArgs
import si.goat.mobile.features.devtools.diff.resolveThreadTerminalArgs
import si.goat.mobile.features.devtools.files.FilePreviewLoadState
import si.goat.mobile.features.devtools.files.FilesBrowserLoadState
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.devtools.terminal.TerminalLoadState
import si.goat.mobile.features.devtools.terminal.TerminalQuickKey
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Comprehensive parity test suite for Android-TF5-B covering R2 Audit S6-01 through S6-10.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class LiveTF5BDevToolsParityTest {

    private val commitFrom = "1111111111111111111111111111111111111111"
    private val commitTo = "2222222222222222222222222222222222222222"
    private val commitFrom2 = "3333333333333333333333333333333333333333"
    private val commitTo2 = "4444444444444444444444444444444444444444"

    private fun emptyWorkspace(
        threads: List<ThreadSummary> = emptyList(),
        hosts: List<HostConnectionSummary> = emptyList(),
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected,
        activeEnvironmentName = null,
        accountInitial = "G",
        needsYouCount = 0,
        bots = emptyList(),
        threads = threads,
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = hosts,
        cacheSummary = ClientCacheSummary(),
    )

    // -------------------------------------------------------------------------
    // S6-01 [P0]: Live Files Browser absolute cwd, empty root directoryPath, & fleet peer routing
    // -------------------------------------------------------------------------

    @Test
    fun s6_01_liveFilesBrowserResolvesAbsoluteRootAndFleetPeerMachine() = runTest(UnconfinedTestDispatcher()) {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val workspaceFlow = MutableStateFlow(
            emptyWorkspace(
                threads = listOf(
                    ThreadSummary(
                        id = "env-hub::thr-local",
                        title = "Local work",
                        projectName = "goat",
                        environmentName = "Mac Hub",
                        updatedRelativeLabel = "now",
                        environmentId = "env-hub",
                        threadCwd = "/Users/dev/goat",
                        workspaceRoot = "/Users/dev/goat",
                    ),
                    ThreadSummary(
                        id = "peer-linux::thr-remote",
                        title = "Remote work",
                        projectName = "remote-repo",
                        environmentName = "Linux Box",
                        updatedRelativeLabel = "now",
                        environmentId = "peer-linux",
                        threadCwd = "/srv/remote-repo",
                        workspaceRoot = "/srv/remote-repo",
                    ),
                ),
            ),
        )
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

        // Attach hub socket and announce remote fleet peer `peer-linux` behind `env-hub`.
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
        bridge.emitInboundFrame(
            "env-hub",
            "sock-hub",
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "env-hub").put("name", "Mac Hub").put("isLocal", true).put("state", "online"))
                        .put(JSONObject().put("nodeId", "peer-linux").put("name", "Linux Box").put("isLocal", false).put("state", "online")),
                )
                .toString(),
        )

        val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
        val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, _ ->
                recorded += Triple(envId, method, JSONObject(params.toString()))
                CoreValueResult.Success("""{"workspaceListing":{"entries":[{"path":"README.md","kind":"file"}],"truncated":false}}""")
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = runtime.frames.terminalState,
            runtime = runtime,
        )

        // Local hub thread: resolves absolute threadCwd and sends directoryPath="" (even when "." is passed!).
        val localRes = surfaces.loadFilesSnapshot("env-hub::thr-local", ".")
        assertTrue(localRes is CoreValueResult.Success)
        val localCall = recorded.last()
        assertEquals("env-hub", localCall.first)
        assertEquals(LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES, localCall.second)
        assertEquals("/Users/dev/goat", localCall.third.getString("cwd"))
        assertEquals("", localCall.third.getString("directoryPath"))
        assertEquals("thr-local", localCall.third.getString("threadId"))
        assertFalse("Local hub call must not attach remote machine ref", localCall.third.has("machine"))

        // Remote fleet peer: routes to transport hub `env-hub` with `machine.nodeId = peer-linux` and absolute remote cwd.
        val remoteRes = surfaces.loadFilesSnapshot("peer-linux::thr-remote", "src")
        assertTrue(remoteRes is CoreValueResult.Success)
        val remoteCall = recorded.last()
        assertEquals("env-hub", remoteCall.first)
        assertEquals("/srv/remote-repo", remoteCall.third.getString("cwd"))
        assertEquals("src", remoteCall.third.getString("directoryPath"))
        assertEquals("thr-remote", remoteCall.third.getString("threadId"))
        val machine = remoteCall.third.optJSONObject("machine")
        assertNotNull("Remote fleet peer must carry machine ref", machine)
        assertEquals("peer-linux", machine!!.getString("nodeId"))
        assertEquals("Linux Box", machine.getString("name"))
    }

    @Test
    fun s6_01_filesBrowserViewModelResolvesFleetPeerAndCwdViaLiveViewHostRpc() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val catalog = MutableStateFlow(
                NewTaskCatalog(
                    attached = true,
                    hasConnections = true,
                    hasLoadedProjects = true,
                    environments = listOf(
                        NewTaskEnvironment(
                            environmentId = "peer-arm",
                            label = "ARM Runner",
                            phase = NewTaskConnectionPhase.CONNECTED,
                            fleet = NewTaskFleetMachine(
                                transportEnvironmentId = "env-hub",
                                status = NewTaskFleetStatus.ONLINE,
                            ),
                        ),
                    ),
                    projects = listOf(
                        NewTaskProject(
                            environmentId = "peer-arm",
                            id = "proj-arm",
                            title = "ARM Repo",
                            workspaceRoot = "/home/arm/repo",
                        ),
                    ),
                ),
            )
            val liveClient = object : GoatCoreClient by base, LiveViewHostRpc {
                override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalog.asStateFlow()
                override suspend fun performLiveViewRpc(
                    environmentId: String?,
                    method: String,
                    params: JSONObject,
                    clientRequestId: String?,
                ): CoreValueResult<String> {
                    recorded += Triple(environmentId, method, JSONObject(params.toString()))
                    return CoreValueResult.Success("""{"workspaceListing":{"entries":[{"path":"Cargo.toml","kind":"file"}],"truncated":false}}""")
                }

                override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            }

            val vm = FilesBrowserViewModel(
                threadId = null,
                coreClient = liveClient,
                scope = backgroundScope,
                environmentId = "peer-arm",
                projectId = "proj-arm",
            )
            vm.load()

            assertTrue(vm.uiState.value.treeState is FilesBrowserLoadState.Loaded)
            val call = recorded.single()
            assertEquals("env-hub", call.first)
            assertEquals("/home/arm/repo", call.third.getString("cwd"))
            assertEquals("", call.third.getString("directoryPath"))
            assertEquals("peer-arm", call.third.getJSONObject("machine").getString("nodeId"))
        }

    // -------------------------------------------------------------------------
    // S6-02 [P0]: Live Diff Viewer real commit OIDs, changeType/oldPath, & stale range reissue
    // -------------------------------------------------------------------------

    @Test
    fun s6_02_liveDiffFileContentsUsesIssuedOidsRealChangeTypesAndReissuesOnStaleRange() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Pair<String, JSONObject>>()
            var diffCalls = 0
            var failFirstContentsStale = true
            val surfaces = LiveGoatCoreClientDevSurfaces(
                performRpc = { _, method, params, _ ->
                    recorded += method to JSONObject(params.toString())
                    when (method) {
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF -> {
                            diffCalls += 1
                            val from = if (diffCalls == 1) commitFrom else commitFrom2
                            val to = if (diffCalls == 1) commitTo else commitTo2
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "diff",
                                    JSONObject()
                                        .put("from", from)
                                        .put("to", to)
                                        .put(
                                            "files",
                                            JSONArray()
                                                .put(
                                                    JSONObject()
                                                        .put("path", "src/NewName.kt")
                                                        .put("previousPath", "src/OldName.kt")
                                                        .put("changeType", "rename-changed")
                                                        .put("additions", 2)
                                                        .put("deletions", 1),
                                                )
                                                .put(
                                                    JSONObject()
                                                        .put("path", "src/Added.kt")
                                                        .put("changeType", "new")
                                                        .put("additions", 5)
                                                        .put("deletions", 0),
                                                )
                                                .put(
                                                    JSONObject()
                                                        .put("path", "src/Removed.kt")
                                                        .put("changeType", "deleted")
                                                        .put("additions", 0)
                                                        .put("deletions", 4),
                                                ),
                                        ),
                                ).toString(),
                            )
                        }
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS -> {
                            if (failFirstContentsStale && params.getString("newPath") == "src/Removed.kt") {
                                failFirstContentsStale = false
                                return@LiveGoatCoreClientDevSurfaces CoreValueResult.Failure(
                                    "Host rejected 'vcs_diff_file_contents': ask vcs_diff first",
                                    errorCode = "bad_frame",
                                )
                            }
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "contents",
                                    JSONObject()
                                        .put("oldContents", "val old = 1\n")
                                        .put("newContents", "val old = 2\nval added = 3\n"),
                                ).toString(),
                            )
                        }
                        else -> CoreValueResult.Failure("Unexpected method: $method")
                    }
                },
                subscribeTopic = { _, _, _, _ -> true },
                sendFireAndForget = { _, _ -> true },
                terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
            )

            val snapRes = surfaces.loadDiffSnapshot("env-1::thr-1", DiffScope.WORKING_TREE)
            assertTrue(snapRes is CoreValueResult.Success)
            val snap = (snapRes as CoreValueResult.Success).value
            assertEquals(commitFrom, snap.fromCommit)
            assertEquals(commitTo, snap.toCommit)

            val renameRes = surfaces.loadDiffFile("env-1::thr-1", DiffScope.WORKING_TREE, "src/NewName.kt")
            assertTrue(renameRes is CoreValueResult.Success)
            val renameParams = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS }.second
            assertEquals(commitFrom, renameParams.getString("from"))
            assertEquals(commitTo, renameParams.getString("to"))
            assertEquals("src/OldName.kt", renameParams.getString("oldPath"))
            assertEquals("src/NewName.kt", renameParams.getString("newPath"))
            assertEquals("rename-changed", renameParams.getString("changeType"))
            assertEquals(DiffFileStatus.RENAMED, (renameRes as CoreValueResult.Success).value.summary.status)
            assertEquals("src/OldName.kt", renameRes.value.summary.oldPath)

            val addedRes = surfaces.loadDiffFile("env-1::thr-1", DiffScope.WORKING_TREE, "src/Added.kt")
            assertTrue(addedRes is CoreValueResult.Success)
            val addedParams = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS }.second
            assertEquals("new", addedParams.getString("changeType"))
            assertEquals(DiffFileStatus.ADDED, (addedRes as CoreValueResult.Success).value.summary.status)

            // Stale range triggers one automatic vcs_diff reissue + retry with fresh commit OIDs!
            val deletedRes = surfaces.loadDiffFile("env-1::thr-1", DiffScope.WORKING_TREE, "src/Removed.kt")
            assertTrue(deletedRes is CoreValueResult.Success)
            val deletedParams = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS }.second
            assertEquals(commitFrom2, deletedParams.getString("from"))
            assertEquals(commitTo2, deletedParams.getString("to"))
            assertEquals("deleted", deletedParams.getString("changeType"))
            assertEquals(DiffFileStatus.DELETED, (deletedRes as CoreValueResult.Success).value.summary.status)
            assertEquals(2, diffCalls)
        }

    // -------------------------------------------------------------------------
    // S6-03 [P0]: Terminal submitCommand() appends \r & restores draft cleanly
    // -------------------------------------------------------------------------

    @Test
    fun s6_03_terminalSubmitCommandAppendsCarriageReturnAndRestoresDraftWithoutCrOnFailure() =
        runTest(UnconfinedTestDispatcher()) {
            val sent = mutableListOf<String>()
            var failNext = false
            val base = PreviewGoatCoreClient()
            val spy = object : GoatCoreClient by base {
                override suspend fun sendTerminalInput(
                    sessionId: String,
                    input: String,
                ): CoreValueResult<TerminalSessionItem> {
                    if (failNext) {
                        failNext = false
                        return CoreValueResult.Failure("Write error")
                    }
                    sent += input
                    return base.sendTerminalInput(sessionId, input)
                }
            }
            val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = spy, scope = backgroundScope)
            vm.load()

            vm.updateCommandInput("ls -la")
            vm.submitCommand()
            vm.submitCommand() // empty enter
            vm.toggleCtrlModifier()
            vm.updateCommandInput("c") // Ctrl+C without \r
            assertEquals(listOf("ls -la\r", "\r", "\u0003"), sent)

            // On failure, restored draft must NOT include trailing \r.
            failNext = true
            vm.updateCommandInput("git status")
            vm.submitCommand()
            assertEquals("git status", vm.uiState.value.commandInput)
        }

    // -------------------------------------------------------------------------
    // S6-04 [P0]: DevToolsDestinations preserves environmentId, terminalId/scriptId, cwd, path, line
    // -------------------------------------------------------------------------

    @Test
    fun s6_04_devToolsDestinationsPreserveAllRouteParamsAndThreadFileOpensTargetLine() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val scopedClient = object : GoatCoreClient by base {
                override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
            }

            val reviewArgs = resolveThreadReviewArgs(
                GoatRoute.ThreadReview(GoatThreadRef("env-2", "thr-9")),
                scopedClient,
            )
            assertEquals("env-2", reviewArgs.environmentId)
            assertEquals("env-2::thr-9", reviewArgs.scopedThreadId)

            val termExistingArgs = resolveThreadTerminalArgs(
                GoatRoute.ThreadTerminal(GoatThreadRef("env-2", "thr-9"), GoatTerminalTarget.Existing("term-42")),
                scopedClient,
            )
            assertEquals("env-2", termExistingArgs.environmentId)
            assertEquals("env-2::thr-9", termExistingArgs.scopedThreadId)
            assertEquals(GoatTerminalTarget.Existing("term-42"), termExistingArgs.terminalTarget)

            val termScriptArgs = resolveThreadTerminalArgs(
                GoatRoute.ThreadTerminal(GoatThreadRef("env-2", "thr-9"), GoatTerminalTarget.ProjectScript("script-test")),
                scopedClient,
            )
            assertEquals(GoatTerminalTarget.ProjectScript("script-test"), termScriptArgs.terminalTarget)

            val scope = GoatFilesScope(
                environmentId = "env-2",
                threadId = "thr-9",
                projectId = "proj-7",
                cwd = "/srv/app",
                projectName = "App",
                machineId = "peer-2",
            )
            val filesArgs = resolveThreadFilesArgs(GoatRoute.ThreadFiles(scope), scopedClient)
            assertEquals("env-2", filesArgs.environmentId)
            assertEquals("env-2::thr-9", filesArgs.scopedThreadId)
            assertEquals("proj-7", filesArgs.projectId)
            assertEquals("/srv/app", filesArgs.cwd)
            assertEquals("peer-2", filesArgs.machineId)
            assertEquals("App", filesArgs.projectSubtitle)

            val fileArgs = resolveThreadFileArgs(
                GoatRoute.ThreadFile(scope = scope, path = listOf("src", "Main.kt"), line = 245),
                scopedClient,
            )
            assertEquals("env-2", fileArgs.environmentId)
            assertEquals("env-2::thr-9", fileArgs.scopedThreadId)
            assertEquals("/srv/app", fileArgs.cwd)
            assertEquals("src/Main.kt", fileArgs.initialFilePath)
            assertEquals(245, fileArgs.initialLine)

            val projectArgs = resolveProjectFilesArgs(
                GoatRoute.ProjectFiles(environmentId = "env-2", projectId = "proj-7", cwd = "/srv/app", projectName = "App"),
            )
            assertEquals("env-2", projectArgs.environmentId)
            assertEquals("proj-7", projectArgs.projectId)
            assertEquals("/srv/app", projectArgs.cwd)
            assertEquals("App", projectArgs.projectName)

            // Verify FilesBrowserViewModel auto-opens initialFilePath at page containing initialLine (245 -> 201..400).
            val requestedRanges = mutableListOf<Triple<String, Int, Int>>()
            val rangeSpyClient = object : GoatCoreClient by base {
                override suspend fun loadFilePreview(
                    threadId: String?,
                    path: String,
                    startLine: Int,
                    endLine: Int,
                ): CoreValueResult<si.goat.mobile.features.devtools.FilePreviewResult> {
                    requestedRanges += Triple(path, startLine, endLine)
                    return base.loadFilePreview(threadId, "apps/mobile-ios/Package.swift", startLine, endLine)
                }
            }
            val filesVm = FilesBrowserViewModel(
                threadId = "env-2::thr-9",
                coreClient = rangeSpyClient,
                scope = backgroundScope,
                environmentId = "env-2",
                explicitCwd = "/srv/app",
                initialFilePath = "src/Main.kt",
                initialLine = 245,
            )
            filesVm.load()
            assertEquals(Triple("src/Main.kt", 201, 400), requestedRanges.single())
            assertEquals(245, filesVm.uiState.value.highlightedLine)
            assertTrue(filesVm.uiState.value.previewState is FilePreviewLoadState.Loaded)
        }

    // -------------------------------------------------------------------------
    // S6-05 [P0]: Diff Viewer review comment submission (header + line comments with real context)
    // -------------------------------------------------------------------------

    @Test
    fun s6_05_diffViewerAddsHeaderAndLineReviewCommentsToTheDraftWithContextAndSurfacesErrors() =
        runTest(UnconfinedTestDispatcher()) {
            val sentMessages = mutableListOf<Pair<String, String>>()
            val base = PreviewGoatCoreClient()
            val spyClient = object : GoatCoreClient by base {
                override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
                override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
                    sentMessages += threadId to text
                    return CoreActionResult.Accepted
                }
            }
            val drafts = ThreadDraftStore(persistence = null)
            fun viewModel(store: ThreadDraftStore?) = DiffViewerViewModel(
                threadId = "env-1::thr-review",
                coreClient = spyClient,
                scope = backgroundScope,
                environmentId = "env-1",
                draftStore = store,
            ).also { it.load() }

            val vm = viewModel(drafts)
            val selectedPath = vm.uiState.value.selectedFilePath!!

            // 1. Line review comment carries real file path, line number, diff block, and comment body.
            val lineTarget = DiffLineCommentTarget(
                filePath = selectedPath,
                line = DiffLineItem("l-1", DiffLineKind.ADDITION, oldLine = null, newLine = 42, content = "val x = 1"),
            )
            assertTrue(vm.addReviewCommentToDraft(lineTarget, "Please rename x to count"))
            val first = drafts.get("env-1::thr-review").draftText
            assertTrue(first.contains("<review_comment"))
            assertTrue(first.contains("filePath=\"$selectedPath\""))
            assertTrue(first.contains("rangeLabel=\"+42\""))
            assertTrue(first.contains("Please rename x to count"))
            assertTrue(first.contains("+val x = 1"))
            assertTrue(vm.uiState.value.reviewComments.any { it.body == "Please rename x to count" && it.line == 42 })

            // 2. Header comment (target == null) also joins with file context instead of dropping.
            assertTrue(vm.addReviewCommentToDraft(target = null, commentBody = "Overall looks solid"))
            val both = drafts.get("env-1::thr-review").draftText
            assertTrue("the first comment stays", both.startsWith(first))
            assertTrue(both.removePrefix(first).contains("filePath=\"$selectedPath\""))
            assertTrue(both.contains("Overall looks solid"))

            // 3. Without a draft to add to, the reason is shown and the caller keeps the text.
            val detached = viewModel(store = null)
            assertFalse(detached.addReviewCommentToDraft(lineTarget, "Should surface the reason"))
            assertEquals("Open this review from a thread to add a comment.", detached.uiState.value.actionBannerMessage)
            assertEquals("a review comment is never sent", emptyList<Pair<String, String>>(), sentMessages)
            ReviewCommentSelectionStore.clear()
        }

    // -------------------------------------------------------------------------
    // S6-06 [P1]: Files Browser pagination range + line numbering + syntax hint
    // -------------------------------------------------------------------------

    @Test
    fun s6_06_filePreviewPaginationSlicesRequestedRangeAndPreservesRealLineNumbers() {
        val content = (1..450).joinToString("\n") { "line-$it" }
        val raw = JSONObject().put(
            "workspaceFile",
            JSONObject()
                .put("relativePath", "src/Big.kt")
                .put("contents", content)
                .put("byteLength", content.toByteArray().size)
                .put("truncated", false),
        ).toString()

        val page1 = LiveGoatCoreClientDevParsers.parseFilePreview(raw, "src/Big.kt", startLine = 1, endLine = 200)
        assertEquals("kotlin", page1.syntaxHint)
        assertEquals(450, page1.meta.totalLines)
        val slice1 = page1.slice!!
        assertEquals(1, slice1.startLine)
        assertEquals(200, slice1.endLine)
        assertEquals(450, slice1.totalLines)
        assertTrue(slice1.hasMore)
        assertEquals(200, slice1.lines.size)
        assertEquals(1, slice1.lines.first().lineNumber)
        assertEquals("line-1", slice1.lines.first().text)
        assertEquals(200, slice1.lines.last().lineNumber)
        assertEquals("line-200", slice1.lines.last().text)

        val page2 = LiveGoatCoreClientDevParsers.parseFilePreview(raw, "src/Big.kt", startLine = 201, endLine = 400)
        val slice2 = page2.slice!!
        assertEquals(201, slice2.startLine)
        assertEquals(400, slice2.endLine)
        assertTrue(slice2.hasMore)
        assertEquals(200, slice2.lines.size)
        assertEquals(201, slice2.lines.first().lineNumber)
        assertEquals("line-201", slice2.lines.first().text)
        assertEquals(400, slice2.lines.last().lineNumber)
        assertEquals("line-400", slice2.lines.last().text)

        val page3 = LiveGoatCoreClientDevParsers.parseFilePreview(raw, "src/Big.kt", startLine = 401, endLine = 600)
        val slice3 = page3.slice!!
        assertEquals(401, slice3.startLine)
        assertEquals(450, slice3.endLine)
        assertFalse(slice3.hasMore)
        assertEquals(50, slice3.lines.size)
        assertEquals(401, slice3.lines.first().lineNumber)
        assertEquals("line-401", slice3.lines.first().text)
        assertEquals(450, slice3.lines.last().lineNumber)
        assertEquals("line-450", slice3.lines.last().text)
    }

    // -------------------------------------------------------------------------
    // S6-07 [P1]: Wire New Folder (`workspace_create_directory` + `create_directory`)
    // -------------------------------------------------------------------------

    @Test
    fun s6_07_filesBrowserNewFolderCallsWorkspaceCreateDirectoryAndRefreshes() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val recorded = mutableListOf<Triple<String?, String, JSONObject>>()
            val liveClient = object : GoatCoreClient by base, LiveViewHostRpc {
                override suspend fun performLiveViewRpc(
                    environmentId: String?,
                    method: String,
                    params: JSONObject,
                    clientRequestId: String?,
                ): CoreValueResult<String> {
                    recorded += Triple(environmentId, method, JSONObject(params.toString()))
                    return when (method) {
                        LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY ->
                            CoreValueResult.Success("""{"workspaceDirectoryCreated":{"relativePath":"docs/specs"}}""")
                        LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES ->
                            CoreValueResult.Success("""{"workspaceListing":{"entries":[{"path":"docs","kind":"directory"}],"truncated":false}}""")
                        else -> CoreValueResult.Failure("Unexpected: $method")
                    }
                }

                override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            }

            val vm = FilesBrowserViewModel(
                threadId = "env-1::thr-1",
                coreClient = liveClient,
                scope = backgroundScope,
                environmentId = "env-1",
                explicitCwd = "/srv/repo",
            )
            vm.load()
            vm.createFolder("docs/specs")

            val createCall = recorded.first { it.second == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY }
            assertEquals("env-1", createCall.first)
            assertEquals("/srv/repo", createCall.third.getString("cwd"))
            assertEquals("thr-1", createCall.third.getString("threadId"))
            assertEquals("docs/specs", createCall.third.getString("relativePath"))
            assertEquals(
                "Tree must refresh after creating directory",
                2,
                recorded.count { it.second == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES },
            )
            assertNull(vm.uiState.value.actionErrorMessage)
        }

    // -------------------------------------------------------------------------
    // S6-08 [P1]: toggleDiffFileReviewed / loadDiffReviewComments + turn/commit diff scopes
    // -------------------------------------------------------------------------

    @Test
    fun s6_08_toggleReviewedLocalAndPrPlusReviewThreadsAndTurnCommitScopes() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Pair<String, JSONObject>>()
            val surfaces = LiveGoatCoreClientDevSurfaces(
                performRpc = { _, method, params, _ ->
                    recorded += method to JSONObject(params.toString())
                    when (method) {
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF -> CoreValueResult.Success(
                            JSONObject().put(
                                "diff",
                                JSONObject()
                                    .put("from", commitFrom)
                                    .put("to", commitTo)
                                    .put("runId", "run-7")
                                    .put(
                                        "turns",
                                        JSONArray().put(
                                            JSONObject().put("turn", 1).put("runId", "run-7").put("label", "Turn 1"),
                                        ),
                                    )
                                    .put("files", JSONArray()),
                            ).toString(),
                        )
                        LiveGoatCoreClientDevSurfaces.METHOD_PR_SET_FILE_VIEWED ->
                            CoreValueResult.Success(JSONObject().put("viewed", params.getJSONObject("input").getBoolean("viewed")).toString())
                        LiveGoatCoreClientDevSurfaces.METHOD_PR_GET -> CoreValueResult.Success(
                            JSONObject().put(
                                "pullRequestDetail",
                                JSONObject().put(
                                    "reviewThreads",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("path", "src/App.kt")
                                            .put("line", 18)
                                            .put("isResolved", false)
                                            .put(
                                                "comments",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("id", "c-pr-1")
                                                        .put("author", JSONObject().put("login", "octocat"))
                                                        .put("body", "Nice cleanup"),
                                                ),
                                            ),
                                    ),
                                ),
                            ).toString(),
                        )
                        else -> CoreValueResult.Success("{}")
                    }
                },
                subscribeTopic = { _, _, _, _ -> true },
                sendFireAndForget = { _, _ -> true },
                terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
            )

            // 1. Non-PR thread toggles reviewed true -> false cleanly instead of failing.
            val first = surfaces.toggleDiffFileReviewed("env-1::thr-regular", DiffScope.WORKING_TREE, "src/Main.kt")
            assertEquals(CoreValueResult.Success(true), first)
            val second = surfaces.toggleDiffFileReviewed("env-1::thr-regular", DiffScope.WORKING_TREE, "src/Main.kt")
            assertEquals(CoreValueResult.Success(false), second)

            // 2. PR ref sends viewed=true then viewed=false (not hardcoded viewed=true!).
            val prFirst = surfaces.toggleDiffFileReviewed("env-1::owner/repo#42", DiffScope.BRANCH_BASE, "src/App.kt")
            assertEquals(CoreValueResult.Success(true), prFirst)
            val prSecond = surfaces.toggleDiffFileReviewed("env-1::owner/repo#42", DiffScope.BRANCH_BASE, "src/App.kt")
            assertEquals(CoreValueResult.Success(false), prSecond)
            val viewedCalls = recorded.filter { it.first == LiveGoatCoreClientDevSurfaces.METHOD_PR_SET_FILE_VIEWED }
            assertEquals(listOf(true, false), viewedCalls.map { it.second.getJSONObject("input").getBoolean("viewed") })

            // 3. loadDiffReviewComments parses nested pullRequestDetail.reviewThreads!
            val commentsRes = surfaces.loadDiffReviewComments("env-1::owner/repo#42", "src/App.kt")
            assertTrue(commentsRes is CoreValueResult.Success)
            val comments = (commentsRes as CoreValueResult.Success).value
            assertEquals(1, comments.size)
            assertEquals("octocat", comments[0].author)
            assertEquals(18, comments[0].line)
            assertEquals("Nice cleanup", comments[0].body)

            // 4. Turn & Commit diff scopes send canonical scope + runId / commitSha and parse turns!
            val turnRes = surfaces.loadDiffSnapshot("env-1::thr-1", DiffScope.TURN, runId = "run-7")
            assertTrue(turnRes is CoreValueResult.Success)
            assertEquals(1, (turnRes as CoreValueResult.Success).value.turns.size)
            val turnParams = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF }.second
            assertEquals("turn", turnParams.getString("scope"))
            assertEquals("run-7", turnParams.getString("runId"))

            val commitRes = surfaces.loadDiffSnapshot("env-1::thr-1", DiffScope.COMMIT, commitSha = commitTo)
            assertTrue(commitRes is CoreValueResult.Success)
            val commitParams = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF }.second
            assertEquals("commit", commitParams.getString("scope"))
            assertEquals(commitTo, commitParams.getString("commitSha"))

            // Regression for C-Gate P1 #4: PR-ref calls must omit `threadId` so Rust host does not reject thread_not_found.
            assertTrue(viewedCalls.all { !it.second.has("threadId") })
            val prGetCall = recorded.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_PR_GET }
            assertFalse("PR-ref pull_request_get must omit threadId", prGetCall.second.has("threadId"))
        }

    // -------------------------------------------------------------------------
    // C-Gate Regression Tests (#1 P0, #2 P1, #3 P1, #7 P2, #8 P2)
    // -------------------------------------------------------------------------

    @Test
    fun cgate_r1_remoteMachinesDisplayNameNeverUsedAsTransportEnv() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val recordedFiles = mutableListOf<Triple<String?, String, JSONObject>>()
        val recordedSubs = mutableListOf<Pair<String?, JSONObject?>>()
        val remoteOnlyClient = object : GoatCoreClient by base,
            LiveViewHostRpc,
            GoatRemoteMachinesSource,
            FleetHubClient,
            LiveTerminalStreamClient {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(NewTaskCatalog.NotAttached)
            override val remoteMachines: StateFlow<Map<String, String>> =
                MutableStateFlow(mapOf("peer-linux" to "Linux Box"))
            override val fleetHubId: StateFlow<String?> = MutableStateFlow("env-hub")
            override suspend fun setFleetHub(id: String): CoreActionResult = CoreActionResult.Accepted
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                recordedFiles += Triple(environmentId, method, JSONObject(params.toString()))
                return when (method) {
                    LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES ->
                        CoreValueResult.Success("""{"workspaceListing":{"entries":[],"truncated":false}}""")
                    LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF ->
                        CoreValueResult.Success("""{"diff":{"from":"$commitFrom","to":"$commitTo","files":[]}}""")
                    else -> CoreValueResult.Success("{}")
                }
            }

            override fun subscribeLiveViewTopicWithId(
                scopeId: String,
                environmentId: String?,
                topic: String,
                params: JSONObject?,
            ): String {
                recordedSubs += environmentId to params?.let { JSONObject(it.toString()) }
                return "sub-remote-1"
            }

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
                CoreValueResult.Success(
                    TerminalSnapshot(
                        revision = 1L,
                        activeSessionId = "term-remote",
                        sessions = listOf(
                            TerminalSessionItem(
                                sessionId = "term-remote",
                                environmentId = "peer-linux",
                                threadId = "thr-remote",
                                cwd = "/srv/repo",
                                status = TerminalStatus.RUNNING,
                                metadata = TerminalMetadata(title = "Shell", scrollbackLines = 0),
                            ),
                        ),
                    ),
                )

            override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
                MutableStateFlow(null)

            override suspend fun resizeTerminalSession(
                sessionId: String,
                cols: Int,
                rows: Int,
                threadId: String?,
            ): CoreValueResult<TerminalDimensions> = CoreValueResult.Success(TerminalDimensions(cols, rows))
        }

        // FilesBrowserViewModel routes to hub "env-hub" (NOT display name "Linux Box") with machine.name="Linux Box".
        val filesVm = FilesBrowserViewModel(
            threadId = "peer-linux::thr-remote",
            coreClient = remoteOnlyClient,
            scope = backgroundScope,
            environmentId = "peer-linux",
            explicitCwd = "/srv/repo",
        )
        filesVm.load()
        val filesCall = recordedFiles.first { it.second == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES }
        assertEquals("env-hub", filesCall.first)
        assertEquals("peer-linux", filesCall.third.getJSONObject("machine").getString("nodeId"))
        assertEquals("Linux Box", filesCall.third.getJSONObject("machine").getString("name"))

        // DiffViewerViewModel routes to hub "env-hub" (NOT "Linux Box").
        val diffVm = DiffViewerViewModel(
            threadId = "peer-linux::thr-remote",
            coreClient = remoteOnlyClient,
            scope = backgroundScope,
            environmentId = "peer-linux",
        )
        diffVm.load()
        val diffCall = recordedFiles.first { it.second == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF }
        assertEquals("env-hub", diffCall.first)
        assertEquals("peer-linux", diffCall.third.getJSONObject("machine").getString("nodeId"))
        assertEquals("Linux Box", diffCall.third.getJSONObject("machine").getString("name"))

        // TerminalViewModel routes subscription to hub "env-hub" (NOT "Linux Box").
        val termVm = TerminalViewModel(
            threadId = "peer-linux::thr-remote",
            coreClient = remoteOnlyClient,
            scope = backgroundScope,
            environmentId = "peer-linux",
        )
        termVm.load()
        assertEquals("env-hub", recordedSubs.single().first)
        assertEquals("peer-linux", recordedSubs.single().second!!.getJSONObject("machine").getString("nodeId"))
        assertEquals("Linux Box", recordedSubs.single().second!!.getJSONObject("machine").getString("name"))
    }

    @Test
    fun cgate_r1_commitScopeFetchesVcsCommitsBeforeVcsDiffAndHandlesEmptyCommits() =
        runTest(UnconfinedTestDispatcher()) {
            val recorded = mutableListOf<Pair<String, JSONObject>>()
            var emptyCommits = false
            val base = PreviewGoatCoreClient()
            val liveClient = object : GoatCoreClient by base, LiveViewHostRpc {
                override suspend fun performLiveViewRpc(
                    environmentId: String?,
                    method: String,
                    params: JSONObject,
                    clientRequestId: String?,
                ): CoreValueResult<String> {
                    recorded += method to JSONObject(params.toString())
                    return when (method) {
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_COMMITS -> {
                            val arr = JSONArray()
                            if (!emptyCommits) {
                                arr.put(
                                    JSONObject()
                                        .put("sha", commitTo)
                                        .put("subject", "feat: commit diff")
                                        .put("author", "dev")
                                        .put("committedAt", "2026-12-20T00:00:00Z")
                                        .put("parents", JSONArray()),
                                )
                            }
                            CoreValueResult.Success(
                                JSONObject().put("list", JSONObject().put("commits", arr).put("truncated", false)).toString(),
                            )
                        }
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF -> {
                            assertTrue(
                                "commit scope MUST always carry a valid commitSha",
                                params.optString("scope") != "commit" ||
                                    LiveGoatCoreClientDevSurfaces.isValidCommitSha(params.optString("commitSha")),
                            )
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "diff",
                                    JSONObject()
                                        .put("from", commitFrom)
                                        .put("to", commitTo)
                                        .put(
                                            "files",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("path", "assets/logo.png")
                                                    .put("changeType", "change")
                                                    .put("binary", true),
                                            ),
                                        ),
                                ).toString(),
                            )
                        }
                        LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS ->
                            CoreValueResult.Failure("Binary file must not invoke vcs_diff_file_contents!")
                        else -> CoreValueResult.Success("{}")
                    }
                }

                override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            }

            val vm = DiffViewerViewModel(
                threadId = "env-1::thr-1",
                initialScope = DiffScope.COMMIT,
                coreClient = liveClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            vm.load()

            // Verified: vcs_commits fetched first -> commitSha passed to vcs_diff -> binary file short-circuited!
            assertEquals(1, vm.uiState.value.commits.size)
            assertEquals(commitTo, vm.uiState.value.selectedCommitSha)
            assertTrue(recorded.any { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_COMMITS })
            val diffCall = recorded.first { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF }
            assertEquals("commit", diffCall.second.getString("scope"))
            assertEquals(commitTo, diffCall.second.getString("commitSha"))
            assertTrue(vm.uiState.value.fileState is DiffFileLoadState.Loaded)
            assertTrue(vm.uiState.value.selectedFileDetail!!.summary.isBinary)
            assertFalse(recorded.any { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS })

            // Empty commit list: must NOT send invalid commit-scope vcs_diff without commitSha!
            recorded.clear()
            emptyCommits = true
            val emptyVm = DiffViewerViewModel(
                threadId = "env-1::thr-1",
                initialScope = DiffScope.COMMIT,
                coreClient = liveClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            emptyVm.load()
            assertTrue(emptyVm.uiState.value.snapshotState is DiffViewerLoadState.Loaded)
            assertTrue(emptyVm.uiState.value.snapshot!!.files.isEmpty())
            assertFalse(recorded.any { it.first == LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF })
        }

    @Test
    fun cgate_r1_devSurfacesReconnectDoesNotDoubleSubscribeAndEucKrTextPreviewWorks() =
        runTest(UnconfinedTestDispatcher()) {
            // Regression for C-Gate P1 #2: reconnectTerminalSession must NOT auto-subscribe (avoids double-sub).
            var devSurfacesSubscribeCount = 0
            var restartRpcCount = 0
            val unsubscribed = mutableListOf<String>()
            val termState = LiveTerminalFrameState(clockMs = { 1_000L })
            termState.seedSession(
                "env-1",
                TerminalSessionItem(
                    sessionId = "term-old",
                    environmentId = "env-1",
                    threadId = "thr-1",
                    cwd = "/repo",
                    status = TerminalStatus.EXITED,
                    metadata = TerminalMetadata(title = "Shell", scrollbackLines = 0),
                ),
            )
            val surfaces = LiveGoatCoreClientDevSurfaces(
                performRpc = { _, method, _, _ ->
                    if (method == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_RESTART) {
                        restartRpcCount += 1
                        CoreValueResult.Success(
                            """{"terminal":{"terminalId":"term-new-2","threadId":"thr-1","cwd":"/repo","title":"Shell","status":"running"}}""",
                        )
                    } else {
                        CoreValueResult.Success("{}")
                    }
                },
                subscribeTopic = { _, _, _, _ ->
                    devSurfacesSubscribeCount += 1
                    true
                },
                sendFireAndForget = { _, _ -> true },
                terminalState = termState,
                subscribeTopicWithId = { _, _, _, _ ->
                    devSurfacesSubscribeCount += 1
                    "sub-old"
                },
                unsubscribeTopic = { _, subId -> unsubscribed += subId },
            )

            assertTrue(surfaces.selectTerminalSession("term-old") is CoreValueResult.Success)
            assertEquals(1, devSurfacesSubscribeCount)
            val reattached = surfaces.reconnectTerminalSession("term-old")
            assertTrue(reattached is CoreValueResult.Success)
            assertEquals("Reconnect keeps the same terminal", "term-old", (reattached as CoreValueResult.Success).value.sessionId)
            assertEquals("Reconnect must never send terminal_restart (Beta .21 P0-04)", 0, restartRpcCount)
            assertEquals("Old subscription must be released on reconnect", listOf("sub-old"), unsubscribed)
            assertEquals("reconnectTerminalSession must not auto-subscribe and duplicate TerminalViewModel", 1, devSurfacesSubscribeCount)

            // Regression for C-Gate P2 #7: host-decoded EUC-KR/CP949 text with encoding="unsupported" renders cleanly.
            val eucKrJson = JSONObject().put(
                "workspaceFile",
                JSONObject()
                    .put("relativePath", "notes/korean.txt")
                    .put("contents", "안녕하세요\n두 번째 줄")
                    .put("byteLength", 28)
                    .put("truncated", false)
                    .put("textFormat", JSONObject().put("encoding", "unsupported")),
            ).toString()
            val preview = LiveGoatCoreClientDevParsers.parseFilePreview(eucKrJson, "notes/korean.txt", 1, 200)
            assertFalse("Host-decoded EUC-KR text must not be blocked as binary", preview.isBinaryBlocked)
            assertNotNull(preview.slice)
            assertEquals(listOf("안녕하세요", "두 번째 줄"), preview.slice!!.lines.map { it.text })
        }

    // -------------------------------------------------------------------------
    // S6-09 [P1]: Terminal multi-session, reconnect re-subscribe, unsub leak fix, empty-thread
    // -------------------------------------------------------------------------

    @Test
    fun s6_09_terminalMultiSessionReconnectResubscribeUnsubscribeAndEmptyThread() =
        runTest(UnconfinedTestDispatcher()) {
            // 1. Empty thread fails gracefully without firing empty-thread RPC.
            var rpcCalled = false
            val base = PreviewGoatCoreClient()
            val emptySpy = object : GoatCoreClient by base {
                override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> {
                    rpcCalled = true
                    return base.loadTerminalSnapshot(threadId)
                }
            }
            val emptyVm = TerminalViewModel(threadId = "  ", coreClient = emptySpy, scope = backgroundScope)
            emptyVm.load()
            assertFalse("Empty thread must not send terminal_list RPC", rpcCalled)
            assertTrue(emptyVm.uiState.value.loadState is TerminalLoadState.Failed)

            // 2. Live multi-session + subscription cleanup + reconnect with NEW terminalId.
            val subscribedIds = mutableListOf<String>()
            val unsubscribedSubIds = mutableListOf<String>()
            var subSeq = 0
            val sessionFlows = mutableMapOf<String, MutableStateFlow<TerminalSessionItem?>>()
            val session1 = TerminalSessionItem(
                sessionId = "term-1",
                environmentId = "env-1",
                threadId = "thr-1",
                cwd = "/repo",
                status = TerminalStatus.EXITED,
                metadata = TerminalMetadata(title = "Shell 1", scrollbackLines = 0),
            )
            val session2 = TerminalSessionItem(
                sessionId = "term-2",
                environmentId = "env-1",
                threadId = "thr-1",
                cwd = "/repo",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = "Shell 2", scrollbackLines = 0),
            )
            val sessions = mutableListOf(session1, session2)

            val liveTermClient = object : GoatCoreClient by base, LiveTerminalStreamClient, LiveViewHostRpc {
                override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
                    CoreValueResult.Success(TerminalSnapshot(1L, sessions.first().sessionId, sessions = sessions.toList()))

                override suspend fun createTerminalSession(
                    threadId: String?,
                    cwd: String?,
                    title: String?,
                ): CoreValueResult<TerminalSessionItem> {
                    val created = TerminalSessionItem(
                        sessionId = "term-3",
                        environmentId = "env-1",
                        threadId = "thr-1",
                        cwd = cwd ?: "/repo",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata(title = title ?: "Shell 3", scrollbackLines = 0),
                    )
                    sessions += created
                    return CoreValueResult.Success(created)
                }

                override suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> {
                    val restarted = TerminalSessionItem(
                        sessionId = "term-restarted-99",
                        environmentId = "env-1",
                        threadId = "thr-1",
                        cwd = "/repo",
                        status = TerminalStatus.RUNNING,
                        metadata = TerminalMetadata(title = "Shell 1", scrollbackLines = 0),
                        reconnectGeneration = 2L,
                    )
                    return CoreValueResult.Success(restarted)
                }

                override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
                    sessionFlows.getOrPut(sessionId) { MutableStateFlow(sessions.firstOrNull { it.sessionId == sessionId }) }.asStateFlow()

                override suspend fun resizeTerminalSession(
                    sessionId: String,
                    cols: Int,
                    rows: Int,
                    threadId: String?,
                ): CoreValueResult<TerminalDimensions> = CoreValueResult.Success(TerminalDimensions(cols, rows))

                override suspend fun performLiveViewRpc(
                    environmentId: String?,
                    method: String,
                    params: JSONObject,
                    clientRequestId: String?,
                ): CoreValueResult<String> = CoreValueResult.Success("{}")

                override fun subscribeLiveViewTopicWithId(
                    scopeId: String,
                    environmentId: String?,
                    topic: String,
                    params: JSONObject?,
                ): String {
                    params?.optString("terminalId")?.let(subscribedIds::add)
                    return "sub-${++subSeq}"
                }

                override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
                    unsubscribedSubIds += subId
                }
            }

            // Opening with Existing("term-2") selects term-2 immediately!
            val vm = TerminalViewModel(
                threadId = "env-1::thr-1",
                coreClient = liveTermClient,
                scope = backgroundScope,
                environmentId = "env-1",
                terminalTarget = GoatTerminalTarget.Existing("term-2"),
            )
            vm.load()
            assertEquals("term-2", vm.uiState.value.activeSession?.sessionId)
            assertEquals(listOf("term-2"), subscribedIds)

            // Switching to term-1 unsubscribes sub-1 and subscribes term-1!
            vm.selectSession("term-1")
            assertEquals("term-1", vm.uiState.value.activeSession?.sessionId)
            assertEquals(listOf("sub-1"), unsubscribedSubIds)
            assertEquals(listOf("term-2", "term-1"), subscribedIds)

            // Reconnecting term-1 when host returns NEW terminalId `term-restarted-99`:
            // replaces session, keeps it active, unsubscribes sub-2, and re-subscribes `term-restarted-99`!
            vm.reconnectActiveSession()
            assertEquals("term-restarted-99", vm.uiState.value.activeSession?.sessionId)
            assertEquals(TerminalStatus.RUNNING, vm.uiState.value.activeSession?.status)
            assertTrue("sub-2" in unsubscribedSubIds)
            assertEquals("term-restarted-99", subscribedIds.last())

            // Creating a new session selects the newly created session `term-3` (not sessions.first()!).
            vm.createSession(title = "Shell 3")
            assertEquals("term-3", vm.uiState.value.activeSession?.sessionId)
            assertEquals("term-3", subscribedIds.last())

            // Clearing ViewModel unsubscribes active subscription (zero leak).
            val countBeforeClear = unsubscribedSubIds.size
            vm.onCleared()
            assertEquals(countBeforeClear + 1, unsubscribedSubIds.size)
        }

    // -------------------------------------------------------------------------
    // S6-10 [P1/P2]: Remove KeyboardType.Ascii + chunk paste at 65,536 UTF-16 (surrogate-safe)
    // -------------------------------------------------------------------------

    @Test
    fun s6_10_terminalAllowsKoreanCjkImeAndChunksLargePasteSurrogateSafely() =
        runTest(UnconfinedTestDispatcher()) {
            val terminalScreenFile = listOf(
                File("src/main/java/si/goat/mobile/features/devtools/terminal/TerminalScreen.kt"),
                File("app/src/main/java/si/goat/mobile/features/devtools/terminal/TerminalScreen.kt"),
                File("apps/mobile-android/app/src/main/java/si/goat/mobile/features/devtools/terminal/TerminalScreen.kt"),
            ).first { it.isFile }
            val text = terminalScreenFile.readText()
            assertFalse(
                "TerminalScreen must not force KeyboardType.Ascii so Korean/CJK IME works",
                text.contains("KeyboardType.Ascii"),
            )
            assertTrue(
                "TerminalScreen should use KeyboardType.Text for full Unicode/Korean IME",
                text.contains("KeyboardType.Text"),
            )

            // Surrogate pair (😀 = 2 UTF-16 code units) straddling index 65,535..65,536 must NOT be split!
            val emoji = "\uD83D\uDE00"
            val straddling = "a".repeat(LiveGoatCoreClientDevSurfaces.TERMINAL_INPUT_MAX_UTF16 - 1) + emoji + "tail"
            val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(straddling)
            assertEquals(2, chunks.size)
            assertEquals(LiveGoatCoreClientDevSurfaces.TERMINAL_INPUT_MAX_UTF16 - 1, chunks[0].length)
            assertTrue("First chunk must not end with lone high surrogate", !Character.isHighSurrogate(chunks[0].last()))
            assertTrue("Second chunk must start with full emoji surrogate pair", chunks[1].startsWith(emoji))
            assertEquals(straddling, chunks.joinToString(""))

            // LiveGoatCoreClientDevSurfaces.sendTerminalInput sends multiple bounded frames.
            val sentFrames = mutableListOf<String>()
            val surfaces = LiveGoatCoreClientDevSurfaces(
                performRpc = { _, _, _, _ -> CoreValueResult.Success("{}") },
                subscribeTopic = { _, _, _, _ -> true },
                sendFireAndForget = { _, frame ->
                    if (frame.optString("type") == LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_INPUT) {
                        sentFrames += frame.getString("data")
                    }
                    true
                },
                terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
            )
            val hugeKorean = "한글테스트".repeat(15_000) // 75,000 UTF-16 units
            val res = surfaces.sendTerminalInput("term-1", hugeKorean)
            assertTrue(res is CoreValueResult.Success)
            assertEquals(2, sentFrames.size)
            assertTrue(sentFrames.all { it.length <= LiveGoatCoreClientDevSurfaces.TERMINAL_INPUT_MAX_UTF16 })
            assertEquals(hugeKorean, sentFrames.joinToString(""))
        }
}
