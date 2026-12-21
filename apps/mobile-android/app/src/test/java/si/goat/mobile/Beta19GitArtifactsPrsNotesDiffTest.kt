package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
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
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.media.ArtifactDeleted
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.artifacts.ArtifactListState
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactsController
import si.goat.mobile.features.artifacts.ResourcesArtifactStrings
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.diff.DiffLineCommentTarget
import si.goat.mobile.features.devtools.diff.DiffViewerLoadState
import si.goat.mobile.features.devtools.diff.DiffViewerViewModel
import si.goat.mobile.features.devtools.diff.ReviewCommentImageAttachment
import si.goat.mobile.features.devtools.diff.ReviewCommentPasteLogic
import si.goat.mobile.features.devtools.diff.buildDiffVirtualItems
import si.goat.mobile.features.devtools.files.FilesBrowserLoadState
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitBranchRef
import si.goat.mobile.features.git.GitBranchesController
import si.goat.mobile.features.git.GitBranchesUiState
import si.goat.mobile.features.git.GitOverviewController
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.git.PreviewGitHostCalls
import si.goat.mobile.features.inbox.DecisionHistoryPage
import si.goat.mobile.features.inbox.DecisionHistoryQuery
import si.goat.mobile.features.inbox.ReviewDecisionsRepository
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.notes.NOTE_AUTOSAVE_DEBOUNCE_MS
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.features.notes.isNoteEditorInputEnabled
import si.goat.mobile.features.notes.shouldTriggerNoteAutosave
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.detail.PullRequestMarkdownBlock
import si.goat.mobile.features.prs.detail.PullRequestMarkdownLogic
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Red-first verification suite for Android Beta .19 Lane AND-19D (seq 858/859/860):
 * - S1-P0-15: LiveGitHostCalls 5 missing RPC overrides + GitBranches delete-branch UI
 * - S1-P0-16: Artifacts viewer write mutations on LocalUiOnly must not wipe offline cache or brick UI
 * - S1-P1-18: PR detail mutations invalidate host cache + toggleReaction race safety
 * - S1-P1-19: LiveNotesHostCalls omits `machine` / refuses relayed remote peer on local-only `notes.*` + debounced autosave
 * - S2-P1-13: Pull-to-refresh on GitOverview, GitBranches, DiffViewer, FilesBrowser, PRInlineReview
 * - S2-P2-3: Diff word-wrap toggle + DiffReviewCommentSheet clipboard image paste
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19GitArtifactsPrsNotesDiffTest {

    private val vmScopes = mutableListOf<CoroutineScope>()
    private val mainTestDispatcher = StandardTestDispatcher()

    private fun TestScope.testChildScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { vmScopes += it }

    @Before
    fun setUpMainDispatcher() {
        Dispatchers.setMain(mainTestDispatcher)
    }

    @After
    fun drainMainLooper() {
        vmScopes.forEach { it.cancel() }
        vmScopes.clear()
        Dispatchers.resetMain()
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private fun makeRuntime(
        bridge: FakeNativeClientBridge,
        threads: List<ThreadSummary> = emptyList(),
    ): LiveGoatCoreClientRuntime {
        val hub = PersistedPairedHost(
            "env-hub",
            "Studio Hub",
            "node-hub",
            "pk-hub",
            "dev-1",
            emptyList(),
            emptyList(),
            ConnectionRouteKind.PEN_RELAY,
        )
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                CoreConnectionState.Disconnected,
                null,
                "Studio Hub",
                0,
                emptyList(),
                threads,
                emptyList(),
                emptyList(),
            ),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == hub.environmentId) hub else null },
            allHostsProvider = { listOf(hub) },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 50_000L },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        bridge.emitInboundFrame("env-hub", "sock-1", """{"type":"phone_hello","environmentId":"env-hub"}""")
        return runtime
    }

    // -------------------------------------------------------------------------
    // S1-P0-15: LiveGitHostCalls 5 missing overrides
    // -------------------------------------------------------------------------

    @Test
    fun s1P015_liveGitHostCallsImplementsAllFiveOverrides() = runTest {
        val bridge = FakeNativeClientBridge()
        val thread = ThreadSummary(
            id = "env-hub::thr-1",
            title = "Git test",
            projectName = "goat",
            environmentName = "Studio Hub",
            updatedRelativeLabel = "now",
            environmentId = "env-hub",
            threadCwd = "/work/repo",
            workspaceRoot = "/work/repo",
        )
        val runtime = makeRuntime(bridge, threads = listOf(thread))
        val git = LiveGitHostCalls(runtime)

            // 1. deleteGitBranch
            bridge.rpcResponder = { _ ->
                true to JSONObject().put(
                    "gitDeleteBranch",
                    JSONObject().put("branch", "feat/old").put("forced", true).put("deletedSha", "abc123"),
                ).toString()
            }
            val del = git.deleteGitBranch("env-hub", "thr-1", "feat/old", force = true)
            assertTrue("deleteGitBranch must succeed, got: $del", del is CoreValueResult.Success)
            val delRpc = bridge.sentRpcs.last()
            assertEquals("git_delete_branch", delRpc.method)
            val delParams = JSONObject(delRpc.paramsJson)
            assertEquals("/work/repo", delParams.getString("cwd"))
            assertEquals("feat/old", delParams.getString("branch"))
            assertEquals(true, delParams.getBoolean("force"))
            assertEquals("thr-1", delParams.getString("threadId"))
            assertEquals("feat/old", (del as CoreValueResult.Success).value.branch)

            // 2. preparePullRequestThread
            bridge.rpcResponder = { _ ->
                true to JSONObject().put(
                    "gitPreparePullRequestThread",
                    JSONObject()
                        .put("branch", "pr/42")
                        .put("worktreePath", "/work/.wt/pr-42")
                        .put("isOnPullRequestHead", true),
                ).toString()
            }
            val prep = git.preparePullRequestThread("env-hub", "thr-1", "42", GitPreparePullRequestThreadMode.WORKTREE)
            assertTrue("preparePullRequestThread must succeed, got: $prep", prep is CoreValueResult.Success)
            val prepRpc = bridge.sentRpcs.last()
            assertEquals("git_prepare_pull_request_thread", prepRpc.method)
            val prepParams = JSONObject(prepRpc.paramsJson)
            assertEquals("/work/repo", prepParams.getString("cwd"))
            assertEquals("42", prepParams.getString("reference"))
            assertEquals("worktree", prepParams.getString("mode"))
            assertEquals("pr/42", (prep as CoreValueResult.Success).value.branch)
            assertEquals("/work/.wt/pr-42", prep.value.worktreePath)

            // 3. refreshVcsUpstream
            bridge.rpcResponder = { _ ->
                true to JSONObject().put(
                    "gitStatus",
                    JSONObject().put("isRepo", true).put("refName", "feat/b19").put("behindCount", 2),
                ).toString()
            }
            val up = git.refreshVcsUpstream("env-hub", "thr-1", includePr = true, includeBranchChanges = false)
            assertTrue("refreshVcsUpstream must succeed, got: $up", up is CoreValueResult.Success)
            val upRpc = bridge.sentRpcs.last()
            assertEquals("vcs_refresh_upstream", upRpc.method)
            val upParams = JSONObject(upRpc.paramsJson)
            assertEquals("/work/repo", upParams.getString("cwd"))
            assertEquals(true, upParams.getBoolean("includePr"))
            assertEquals(false, upParams.getBoolean("includeBranchChanges"))
            assertEquals(2, (up as CoreValueResult.Success).value.behindCount)

            // 4. loadWorkspaceGitStatus
            bridge.rpcResponder = { _ ->
                true to JSONObject().put(
                    "workspaceGitStatus",
                    JSONObject()
                        .put("entries", JSONArray().put(JSONObject().put("path", "src/Main.kt").put("status", "modified")))
                        .put("truncated", false),
                ).toString()
            }
            val wsStatus = git.loadWorkspaceGitStatus("env-hub", "thr-1")
            assertTrue("loadWorkspaceGitStatus must succeed, got: $wsStatus", wsStatus is CoreValueResult.Success)
            val wsRpc = bridge.sentRpcs.last()
            assertEquals("workspace_git_status", wsRpc.method)
            assertEquals("/work/repo", JSONObject(wsRpc.paramsJson).getString("cwd"))
            assertEquals(1, (wsStatus as CoreValueResult.Success).value.entries.size)
            assertEquals("src/Main.kt", wsStatus.value.entries.single().path)

            // 5. searchWorkspaceContents (cwd must be inside input, NOT top-level!)
            bridge.rpcResponder = { _ ->
                true to JSONObject().put(
                    "workspaceSearchContents",
                    JSONObject()
                        .put(
                            "matches",
                            JSONArray().put(
                                JSONObject()
                                    .put("path", "src/Main.kt")
                                    .put("lineNumber", 12)
                                    .put("lineContent", "fun main() {}")
                                    .put("matchRanges", JSONArray().put(JSONObject().put("start", 4).put("end", 8))),
                            ),
                        )
                        .put("truncated", false),
                ).toString()
            }
            val search = git.searchWorkspaceContents("env-hub", "thr-1", "main", limit = 50, caseSensitive = true, wholeWord = true, useRegex = false)
            assertTrue("searchWorkspaceContents must succeed, got: $search", search is CoreValueResult.Success)
            val searchRpc = bridge.sentRpcs.last()
            assertEquals("workspace_search_contents", searchRpc.method)
            val searchParams = JSONObject(searchRpc.paramsJson)
            assertFalse("workspace_search_contents must NOT put cwd at top level", searchParams.has("cwd"))
            val input = searchParams.getJSONObject("input")
            assertEquals("/work/repo", input.getString("cwd"))
            assertEquals("main", input.getString("query"))
            assertEquals(50, input.getInt("limit"))
            assertEquals(true, input.getBoolean("caseSensitive"))
            assertEquals(true, input.getBoolean("wholeWord"))
            assertEquals(false, input.getBoolean("useRegex"))
            assertEquals(1, (search as CoreValueResult.Success).value.matches.size)
            assertEquals(12, search.value.matches.single().lineNumber)
        runtime.scope.cancel()
    }

    // -------------------------------------------------------------------------
    // S1-P0-16: Artifacts viewer write mutations must NOT wipe cache on LocalUiOnly
    // -------------------------------------------------------------------------

    private class MemoryKv : ArtifactKeyValueStore {
        private val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) { map[key] = value }
        override fun remove(key: String) { map.remove(key) }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    @Test
    fun s1P016_artifactViewerWriteLocalUiOnlyShowsActionErrorWithoutWipingCache() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val strings = ResourcesArtifactStrings(ApplicationProvider.getApplicationContext<Context>().resources)
        var cleared = false
        val cache = createArtifactCache(MemoryKv(), "env-1", onClear = { cleared = true })
        val rec = ArtifactRecord(
            artifactId = "art-1",
            title = "Design Doc",
            kind = "markdown",
            latestVersion = 2,
            latestVersionId = "art-1-v2",
            updatedAtMs = 100L,
            createdAtMs = 10L,
            versionCount = 2,
        )
        val v2 = ArtifactVersionRecord("art-1", 2, "art-1-v2", "sha2", 10L, false, "edit", 100L)
        val v1 = ArtifactVersionRecord("art-1", 1, "art-1-v1", "sha1", 8L, false, "init", 10L)
        val detail = ArtifactDetail(rec, listOf(v2, v1))
        cache.writeList(listOf(rec), now = 100L, complete = true)
        cache.writeDetail(detail, now = 100L)

        val localUiOnlyErr = HostCallError(
            code = "permission_denied",
            message = "This action is LocalUiOnly on phone sessions.",
        )

        val host = object : GoatRichContentHost, ArtifactParityHost {
            override suspend fun listArtifacts(environmentId: String) =
                HostCallResult.Success(ArtifactListRead(listOf(rec), complete = true))
            override suspend fun getArtifact(environmentId: String, artifactId: String) =
                HostCallResult.Success(detail)
            override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) =
                HostCallResult.Success(ArtifactText(rec, v2, "# Hello"))
            override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?) =
                HostCallResult.Failure(localUiOnlyErr)
            override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean) =
                HostCallResult.Failure(localUiOnlyErr)
        }

        val controller = ArtifactsController(
            host = host,
            environmentId = "env-1",
            cache = cache,
            scope = this,
            strings = strings,
            dispatcher = dispatcher,
        )
        controller.loadList(connected = true)
        controller.openArtifact(rec, connected = true)
        advanceUntilIdle()

        // Every viewer write must surface actionError, preserve viewer/list/cache, and NEVER set denied=true.
        controller.togglePin(version = 2, pinned = true)
        advanceUntilIdle()
        assertFalse("togglePin LocalUiOnly must NOT clear cache", cleared)
        assertFalse("togglePin LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertNotNull("viewer must remain mounted after togglePin LocalUiOnly", controller.uiState.value.viewer)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)

        controller.openRename()
        controller.setRenameValue("Renamed Doc")
        controller.performRename()
        advanceUntilIdle()
        assertFalse("rename LocalUiOnly must NOT clear cache", cleared)
        assertFalse("rename LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)

        controller.performStar()
        advanceUntilIdle()
        assertFalse("star LocalUiOnly must NOT clear cache", cleared)
        assertFalse("star LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)

        controller.performDelete()
        advanceUntilIdle()
        assertFalse("delete LocalUiOnly must NOT clear cache", cleared)
        assertFalse("delete LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)

        controller.performRestore(version = 1, connected = true)
        advanceUntilIdle()
        assertFalse("restore LocalUiOnly must NOT clear cache", cleared)
        assertFalse("restore LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)

        controller.updateArtifact("# Updated", connected = true)
        advanceUntilIdle()
        assertFalse("update LocalUiOnly must NOT clear cache", cleared)
        assertFalse("update LocalUiOnly must NOT set denied", controller.uiState.value.denied)
        assertEquals(localUiOnlyErr.message, controller.uiState.value.actionError)
        assertTrue("offline list must stay Ready", controller.uiState.value.list is ArtifactListState.Ready)
        assertNotNull("offline cache list must stay intact", cache.readList())
    }

    // -------------------------------------------------------------------------
    // S1-P1-18: PR mutations invalidate host cache + toggleReaction race safety
    // -------------------------------------------------------------------------

    @Test
    fun s1P118_prDetailMutationsInvalidateHostCacheAndProtectConcurrentReactions() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = PreviewGoatCoreClient()
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val invalidations = mutableListOf<Pair<String, PullRequestRef?>>()

        val thumbsGate = CompletableDeferred<CoreValueResult<Unit>>()
        val heartGate = CompletableDeferred<CoreValueResult<Unit>>()
        var serverReactions = mutableListOf<PullRequestReaction>()

        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = preview.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(
                    base.value.copy(
                        body = "- [ ] Check item\n",
                        viewerPermissions = base.value.viewerPermissions.copy(maintainerEdits = true, comment = true),
                        maintainerCanModify = false,
                    ),
                )
            }

            override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> {
                val base = preview.loadPullRequestActivity(ref) as CoreValueResult.Success
                return CoreValueResult.Success(base.value.copy(reactions = serverReactions.toList()))
            }

            override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
                invalidations += environmentId to ref
                return CoreValueResult.Success(Unit)
            }

            override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> =
                CoreValueResult.Success(Unit)

            override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
                CoreValueResult.Success(Unit)

            override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
                when (input.content) {
                    PullRequestReactionContent.THUMBS_UP -> thumbsGate.await()
                    PullRequestReactionContent.HEART -> heartGate.await()
                    else -> CoreValueResult.Success(Unit)
                }
        }

        val vm = PullRequestDetailViewModel(target, client, ThreadDraftStore(), testChildScope(), dispatcher)
        advanceUntilIdle()
        invalidations.clear()

        // 1. performAction invalidates host cache
        vm.performAction(PullRequestAction.CLOSE)
        advanceUntilIdle()
        assertEquals("performAction must call invalidatePullRequests", 1, invalidations.size)

        // 2. toggleMaintainerEdits invalidates host cache
        vm.toggleMaintainerEdits()
        advanceUntilIdle()
        assertEquals("toggleMaintainerEdits must call invalidatePullRequests", 2, invalidations.size)

        // 3. toggleDescriptionTask invalidates host cache
        val task = PullRequestMarkdownLogic.parseBlocks(vm.state.value.effectiveDescriptionBody)
            .filterIsInstance<PullRequestMarkdownBlock.TaskItem>().single()
        assertTrue(vm.toggleDescriptionTask(task.markerOffset, checked = true))
        advanceUntilIdle()
        assertEquals("toggleDescriptionTask must call invalidatePullRequests", 3, invalidations.size)

        // 4. Concurrent toggleReaction: THUMBS_UP finishes while HEART is still in-flight -> HEART must NOT snap back!
        vm.toggleReaction(PullRequestReactionContent.THUMBS_UP, reacted = true)
        vm.toggleReaction(PullRequestReactionContent.HEART, reacted = true)
        assertEquals(true, vm.state.value.pendingReactions[PullRequestReactionContent.THUMBS_UP])
        assertEquals(true, vm.state.value.pendingReactions[PullRequestReactionContent.HEART])

        serverReactions = mutableListOf(
            PullRequestReaction(PullRequestReactionContent.THUMBS_UP, count = 1, actors = listOf("you"), viewerHasReacted = true),
        )
        thumbsGate.complete(CoreValueResult.Success(Unit))
        advanceUntilIdle()

        assertEquals("toggleReaction success must call invalidatePullRequests", 4, invalidations.size)
        assertEquals(
            "In-flight HEART reaction must NOT be wiped when THUMBS_UP reloads activity",
            true,
            vm.state.value.pendingReactions[PullRequestReactionContent.HEART],
        )

        serverReactions.add(
            PullRequestReaction(PullRequestReactionContent.HEART, count = 1, actors = listOf("you"), viewerHasReacted = true),
        )
        heartGate.complete(CoreValueResult.Success(Unit))
        advanceUntilIdle()
        assertTrue("Both settled reactions should clear pendingReactions", vm.state.value.pendingReactions.isEmpty())
    }

    // -------------------------------------------------------------------------
    // S1-P1-19: LiveNotesHostCalls must NOT send `machine` on local-only `notes.*`
    // -------------------------------------------------------------------------

    @Test
    fun s1P119_liveNotesHostCallsNeverSendsMachineOnLocalOnlyNotesRpcs() = runTest {
        val bridge = FakeNativeClientBridge()
        val runtime = makeRuntime(bridge)
        bridge.emitInboundFrame(
            "env-hub",
            "sock-1",
            """{"type":"fleet","snapshot":{"machines":[{"penNodeId":"peer-mini","status":{"machine":{"nodeId":"peer-mini","name":"Mac Mini"},"state":"online","path":"relayed"}}]}}""",
        )
        val notes = LiveNotesHostCalls(runtime)

        // Remote relayed peer must fail closed without emitting `machine` on local-only `notes.*`.
        val remoteList = notes.loadNotesFeed("peer-mini")
        assertTrue("Relayed peer notes.list must fail closed, got: $remoteList", remoteList is CoreValueResult.Failure)
        assertTrue(
            "No notes.* RPC with machine must be sent to bridge, got: ${bridge.sentRpcs}",
            bridge.sentRpcs.none { it.method.startsWith("notes.") && JSONObject(it.paramsJson).has("machine") },
        )
        val remoteAccess = notes.loadNotesEnvironmentAccess("peer-mini") as CoreValueResult.Success
        assertFalse("Relayed peer must not report notes canWrite=true", remoteAccess.value.canWrite)

        // Local Hub notes.list + notes.write succeed cleanly with NO `machine` field.
        bridge.rpcResponder = { _ -> true to """{"notes":[],"folders":[]}""" }
        val localList = notes.loadNotesFeed("env-hub")
        assertTrue("Local Hub notes.list must succeed, got: $localList", localList is CoreValueResult.Success)
        val sent = bridge.sentRpcs.last()
        assertEquals("notes.list", sent.method)
        assertFalse("Local notes.list must omit machine", JSONObject(sent.paramsJson).has("machine"))

        bridge.rpcResponder = { _ -> true to """{"note":{"path":"plan.md","body":"hello","status":"idea","revision":"rev1"}}""" }
        val localWrite = notes.writeNote("env-hub", NoteWriteRequest(path = "plan.md", body = "hello"))
        assertTrue("Local Hub notes.write must succeed, got: $localWrite", localWrite is CoreValueResult.Success)
        assertFalse("Local notes.write must omit machine", JSONObject(bridge.sentRpcs.last().paramsJson).has("machine"))
        runtime.scope.cancel()
    }

    @Test
    fun s1P119_noteAutosaveGuardAndDebounceContract() {
        assertTrue("Debounce must be positive and bounded", NOTE_AUTOSAVE_DEBOUNCE_MS in 500L..3_000L)
        assertTrue(
            shouldTriggerNoteAutosave(
                editing = true,
                dirty = true,
                canWrite = true,
                restored = true,
                saving = false,
                deleting = false,
                hasConflict = false,
            ),
        )
        assertFalse(shouldTriggerNoteAutosave(editing = false, dirty = true, canWrite = true, restored = true, saving = false, deleting = false, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = false, canWrite = true, restored = true, saving = false, deleting = false, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = true, canWrite = false, restored = true, saving = false, deleting = false, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = true, canWrite = true, restored = false, saving = false, deleting = false, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = true, canWrite = true, restored = true, saving = true, deleting = false, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = true, canWrite = true, restored = true, saving = false, deleting = true, hasConflict = false))
        assertFalse(shouldTriggerNoteAutosave(editing = true, dirty = true, canWrite = true, restored = true, saving = false, deleting = false, hasConflict = true))

        // C-Gate P1 #1: background autosave must keep NoteMarkdownEditor enabled (preserves IME composition);
        // explicit blocking save disables input.
        assertTrue(isNoteEditorInputEnabled(canWrite = true, saving = true, autosaving = true, deleting = false, restored = true, hasConflict = false))
        assertFalse(isNoteEditorInputEnabled(canWrite = true, saving = true, autosaving = false, deleting = false, restored = true, hasConflict = false))
    }

    @Test
    fun s1P015_gitBranchesControllerDeletesLocalBranchAndProtectsCurrentDefaultOccupied() = runTest(mainTestDispatcher) {
        GitActionStateStore.clearAllForTest()
        val ref = GoatThreadRef("env-1", "thr-git-del")
        val preview = PreviewGitHostCalls()
        val controller = GitBranchesController(ref, preview, this)
        controller.load()
        advanceUntilIdle()

        val state = controller.uiState.value
        val current = state.localBranches.first { it.current }
        val defaultBranch = state.localBranches.first { it.isDefault }
        val occupied = state.localBranches.first { !it.current && it.worktreePath != null && it.worktreePath != state.currentWorktreePath }
        val deletable = state.localBranches.first { it.name == "feat/notes-sync" }

        assertFalse("Current branch must not be deletable", state.canDeleteBranch(current))
        assertFalse("Default branch must not be deletable", state.canDeleteBranch(defaultBranch))
        assertFalse("Branch checked out in another worktree must not be deletable", state.canDeleteBranch(occupied))
        assertTrue("Clean local feature branch must be deletable", state.canDeleteBranch(deletable))

        var deletedCallback = false
        controller.deleteBranch(deletable, force = false) { deletedCallback = true }
        advanceUntilIdle()
        assertTrue("onDeleted callback must fire after delete", deletedCallback)
        assertTrue(
            "Deleted branch must be removed from UI list",
            controller.uiState.value.localBranches.none { it.name == "feat/notes-sync" },
        )
        GitActionStateStore.clearAllForTest()
    }

    @Test
    fun s1P118_rapidSameReactionToggleFailureDoesNotClobberNewerToggle() = runTest(mainTestDispatcher) {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = PreviewGoatCoreClient()
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val firstGate = CompletableDeferred<CoreValueResult<Unit>>()
        val secondGate = CompletableDeferred<CoreValueResult<Unit>>()
        var callIndex = 0
        val client = object : GoatCoreClient by preview {
            override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
                if (++callIndex == 1) firstGate.await() else secondGate.await()
        }
        val vm = PullRequestDetailViewModel(target, client, ThreadDraftStore(), testChildScope(), dispatcher)
        advanceUntilIdle()

        vm.toggleReaction(PullRequestReactionContent.THUMBS_UP, reacted = true)
        vm.toggleReaction(PullRequestReactionContent.THUMBS_UP, reacted = false)
        assertEquals(false, vm.state.value.pendingReactions[PullRequestReactionContent.THUMBS_UP])

        // First (stale) toggle fails -> must NOT clobber second toggle's pending=false or show spurious alert.
        firstGate.complete(CoreValueResult.Failure("Transient error"))
        advanceUntilIdle()
        assertEquals(false, vm.state.value.pendingReactions[PullRequestReactionContent.THUMBS_UP])
        assertNull("Stale reaction failure must not raise alert over newer toggle", vm.state.value.alert)

        secondGate.complete(CoreValueResult.Success(Unit))
        advanceUntilIdle()
        assertTrue(vm.state.value.pendingReactions.isEmpty())
    }

    // -------------------------------------------------------------------------
    // S2-P1-13: Pull-to-Refresh across GitOverview, GitBranches, DiffViewer, FilesBrowser, PRInlineReview
    // -------------------------------------------------------------------------

    @Test
    fun s2P113_pullToRefreshControllersUpdateIsRefreshingAndPreserveLoadedState() = runTest(mainTestDispatcher) {
        GitActionStateStore.clearAllForTest()
        val gitRef = GoatThreadRef("env-1", "thr-ptr")
        val gitHost = PreviewGitHostCalls()

        // 1. GitOverviewController
        val overview = GitOverviewController(gitRef, gitHost, this)
        overview.load(refresh = false)
        advanceUntilIdle()
        assertNotNull(overview.uiState.value.status)
        overview.load(refresh = true)
        advanceUntilIdle()
        assertFalse(overview.uiState.value.isRefreshing)

        // 2. GitBranchesController
        val branches = GitBranchesController(gitRef, gitHost, this)
        branches.load()
        advanceUntilIdle()
        assertTrue(branches.uiState.value.localBranches.isNotEmpty())
        branches.refresh()
        advanceUntilIdle()
        assertFalse(branches.uiState.value.isRefreshing)
        assertTrue(branches.uiState.value.localBranches.isNotEmpty())

        // 3. DiffViewerViewModel
        val previewClient = PreviewGoatCoreClient()
        val diffVm = DiffViewerViewModel(threadId = "thr-1", coreClient = previewClient, scope = this)
        diffVm.load()
        advanceUntilIdle()
        assertTrue(diffVm.uiState.value.snapshotState is DiffViewerLoadState.Loaded)
        diffVm.refresh()
        advanceUntilIdle()
        assertFalse(diffVm.uiState.value.isRefreshing)
        assertTrue(diffVm.uiState.value.snapshotState is DiffViewerLoadState.Loaded)

        // 4. FilesBrowserViewModel (tree refresh + search refresh)
        val filesVm = FilesBrowserViewModel(threadId = "thr-1", coreClient = previewClient, scope = this, searchDebounceMs = 0L)
        filesVm.load()
        advanceUntilIdle()
        assertTrue(filesVm.uiState.value.treeState is FilesBrowserLoadState.Loaded)
        filesVm.refresh()
        advanceUntilIdle()
        assertFalse(filesVm.uiState.value.isRefreshing)
        filesVm.updateSearchQuery("README")
        advanceUntilIdle()
        filesVm.refresh()
        advanceUntilIdle()
        assertFalse(filesVm.uiState.value.isRefreshing)

        // 5. ReviewAndDecisionsViewModel (PRInlineReviewScreen)
        var reviewRefreshedCount = 0
        val reviewVm = ReviewAndDecisionsViewModel(
            repository = object : ReviewDecisionsRepository {
                override suspend fun loadDecisions(query: DecisionHistoryQuery) = Result.success(DecisionHistoryPage(emptyList(), false))
            },
        )
        reviewVm.setReviewRefresher { reviewRefreshedCount += 1 }
        reviewVm.refreshReview()
        advanceUntilIdle()
        assertEquals(1, reviewRefreshedCount)
        assertFalse(reviewVm.uiState.value.isRefreshing)
        GitActionStateStore.clearAllForTest()
    }

    // -------------------------------------------------------------------------
    // S2-P2-3: Diff word-wrap toggle + DiffReviewCommentSheet clipboard image paste
    // -------------------------------------------------------------------------

    @Test
    fun s2P23_diffWordWrapToggleAndClipboardImagePasteParity() = runTest(mainTestDispatcher) {
        val sentWithAttachments = mutableListOf<Pair<String, List<ComposerAttachment>>>()
        val preview = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by preview {
            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                sentWithAttachments += text to attachments
                return CoreActionResult.Accepted
            }
        }
        val diffVm = DiffViewerViewModel(threadId = "thr-1", coreClient = client, scope = this)
        assertFalse("wordWrap defaults to false", diffVm.uiState.value.wordWrap)
        diffVm.toggleWordWrap()
        assertTrue("toggleWordWrap must enable wordWrap", diffVm.uiState.value.wordWrap)
        diffVm.setWordWrap(false)
        assertFalse("setWordWrap(false) must disable wordWrap", diffVm.uiState.value.wordWrap)

        // Virtual items keep long lines unsplit (no artificial 240-col ↳ chunk) when wordWrap = true.
        val longLine = "a".repeat(300)
        val detail = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "src/Long.kt",
                status = DiffFileStatus.MODIFIED,
                additions = 1,
                deletions = 0,
                syntaxHint = "kotlin",
            ),
            hunks = listOf(
                DiffHunkItem(
                    id = "h1",
                    header = "@@ -1,1 +1,1 @@",
                    oldStart = 1,
                    oldCount = 1,
                    newStart = 1,
                    newCount = 1,
                    lines = listOf(DiffLineItem("l1", DiffLineKind.ADDITION, null, 1, longLine)),
                ),
            ),
        )
        val unwrappedItems = buildDiffVirtualItems(detail, emptySet(), wordWrap = false) { emptyList() }
        val wrappedItems = buildDiffVirtualItems(detail, emptySet(), wordWrap = true) { emptyList() }
        assertTrue("Unwrapped 300-col line splits into 2 chunks", unwrappedItems.size == 3)
        assertTrue("Wrapped 300-col line stays 1 code row for native Compose softWrap", wrappedItems.size == 2)

        // Clipboard image format detection & validation (PNG, JPEG, GIF, WebP, unsupported, oversized, cap).
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val jpegBytes = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xE0.toByte())
        val gifBytes = byteArrayOf(0x47, 0x49, 0x46, 0x38, 0x39, 0x61)
        val webpBytes = byteArrayOf(0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42, 0x50)
        val badBytes = byteArrayOf(0x01, 0x02, 0x03, 0x04)

        assertEquals("image/png" to "png", ReviewCommentPasteLogic.detectImageFormat(pngBytes))
        assertEquals("image/jpeg" to "jpg", ReviewCommentPasteLogic.detectImageFormat(jpegBytes))
        assertEquals("image/gif" to "gif", ReviewCommentPasteLogic.detectImageFormat(gifBytes))
        assertEquals("image/webp" to "webp", ReviewCommentPasteLogic.detectImageFormat(webpBytes))
        assertNull(ReviewCommentPasteLogic.detectImageFormat(badBytes))

        val badPaste = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(badBytes))
        assertTrue(badPaste.attachments.isEmpty())
        assertEquals("Unsupported image format.", badPaste.errorMessage)

        val oversized = ByteArray(ReviewCommentPasteLogic.MAX_IMAGE_BYTES + 1).apply {
            pngBytes.copyInto(this)
        }
        val oversizedPaste = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(oversized))
        assertTrue(oversizedPaste.attachments.isEmpty())
        assertTrue(oversizedPaste.errorMessage.orEmpty().contains("10 MB"))

        val goodPaste = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(pngBytes)) { name, _ -> "file:///cache/$name" }
        assertNull(goodPaste.errorMessage)
        assertEquals(1, goodPaste.attachments.size)
        assertEquals("image/png", goodPaste.attachments.single().mimeType)

        // Submitting review comment with pasted image sends through sendMessageWithOptions with ComposerAttachment.
        val target = DiffLineCommentTarget("src/Long.kt", DiffLineItem("l1", DiffLineKind.ADDITION, null, 1, "val x = 1"))
        diffVm.submitReviewComment(
            target = target,
            commentBody = "See screenshot",
            postToLinkedPr = false,
            attachments = goodPaste.attachments,
        )
        advanceUntilIdle()
        assertEquals("Review comment with image must use sendMessageWithOptions", 1, sentWithAttachments.size)
        assertEquals(1, sentWithAttachments.single().second.size)
        assertEquals("image/png", sentWithAttachments.single().second.single().mimeType)

        // C-Gate P1 #3: image-only review comment passes non-blank effectiveBody to callback & local comment list.
        var delegatedBody: String? = null
        diffVm.submitReviewComment(
            target = target,
            commentBody = "   ",
            postToLinkedPr = false,
            onAcceptedInlineComment = { _, body -> delegatedBody = body },
            attachments = goodPaste.attachments,
        )
        advanceUntilIdle()
        assertEquals("Attached 1 image(s).", delegatedBody)

        // C-Gate P2 #4: sequential naming without index double-counting, bounded stream reads, and failed uriFactory.
        val multi = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(pngBytes, jpegBytes, gifBytes))
        assertEquals(listOf("pasted-image-1.png", "pasted-image-2.jpg", "pasted-image-3.gif"), multi.attachments.map { it.filename })

        val failedUri = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(pngBytes)) { _, _ -> null }
        assertTrue("Failed temp-file persist must NOT append broken uriString=null attachment", failedUri.attachments.isEmpty())
        assertNotNull(failedUri.errorMessage)

        val bounded = ReviewCommentPasteLogic.readBoundedBytes(java.io.ByteArrayInputStream(ByteArray(128)), maxBytes = 16)
        assertEquals(16, bounded.size)
    }

    @Test
    fun cGateRegressions_filesPtrInteractionClearsRefreshingAndReactionInvalidationErrorCleansUp() = runTest(mainTestDispatcher) {
        // C-Gate P1 #2: interrupting an in-flight FilesBrowserViewModel.refresh() must not stick isRefreshing=true.
        val treeGate = CompletableDeferred<CoreValueResult<si.goat.mobile.features.devtools.FilesSnapshot>>()
        val preview = PreviewGoatCoreClient()
        val gatedFilesClient = object : GoatCoreClient by preview {
            override suspend fun invalidateFilePath(threadId: String?, path: String) = treeGate.await()
        }
        val filesVm = FilesBrowserViewModel(threadId = "thr-1", coreClient = gatedFilesClient, scope = this, searchDebounceMs = 0L)
        filesVm.load()
        advanceUntilIdle()
        filesVm.refresh()
        assertTrue(filesVm.uiState.value.isRefreshing)
        filesVm.updateSearchQuery("foo")
        assertFalse("updateSearchQuery during PTR must clear isRefreshing", filesVm.uiState.value.isRefreshing)
        treeGate.complete(preview.loadFilesSnapshot("thr-1", ""))
        advanceUntilIdle()
        assertFalse(filesVm.uiState.value.isRefreshing)

        // C-Gate P2 #6: invalidatePullRequests throwing inside toggleReaction must still clear reactionTracker/pendingReactions.
        val dispatcher = StandardTestDispatcher(testScheduler)
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val throwingPrClient = object : GoatCoreClient by preview {
            override suspend fun setPullRequestReaction(input: PullRequestReactionInput) = CoreValueResult.Success(Unit)
            override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
                throw kotlinx.coroutines.CancellationException("Simulated invalidate cancellation")
            }
        }
        val prVm = PullRequestDetailViewModel(target, throwingPrClient, ThreadDraftStore(), testChildScope(), dispatcher)
        advanceUntilIdle()
        prVm.toggleReaction(PullRequestReactionContent.ROCKET, reacted = true)
        advanceUntilIdle()
        assertTrue(
            "pendingReactions must be cleaned up if invalidatePullRequests throws",
            prVm.state.value.pendingReactions.isEmpty(),
        )

        // C-Gate P2 #7: older GitOverviewController.load(false) finishing after load(true) must not clobber refresh.
        GitActionStateStore.clearAllForTest()
        val gitRef = GoatThreadRef("env-1", "thr-race")
        val oldLoadGate = CompletableDeferred<CoreValueResult<si.goat.mobile.features.git.GitThreadStatusSnapshot>>()
        val newRefreshGate = CompletableDeferred<CoreValueResult<si.goat.mobile.features.git.GitThreadStatusSnapshot>>()
        val raceGitHost = object : si.goat.mobile.features.git.GitHostCalls {
            override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) =
                if (refresh) newRefreshGate.await() else oldLoadGate.await()
        }
        val overview = GitOverviewController(gitRef, raceGitHost, this)
        overview.load(refresh = false)
        overview.load(refresh = true)
        oldLoadGate.complete(CoreValueResult.Success(si.goat.mobile.features.git.GitThreadStatusSnapshot(refName = "stale-branch")))
        advanceUntilIdle()
        assertTrue("Stale load(false) must NOT clear newer refresh's isRefreshing", overview.uiState.value.isRefreshing)
        assertNull("Stale load(false) must NOT overwrite status", overview.uiState.value.status)
        newRefreshGate.complete(CoreValueResult.Success(si.goat.mobile.features.git.GitThreadStatusSnapshot(refName = "fresh-branch")))
        advanceUntilIdle()
        assertFalse(overview.uiState.value.isRefreshing)
        assertEquals("fresh-branch", overview.uiState.value.status?.refName)
        GitActionStateStore.clearAllForTest()
    }
}
