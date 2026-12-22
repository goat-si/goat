package si.goat.mobile

import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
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
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientActionsQueueBackfill
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.terminal.TerminalTuiStrings
import si.goat.mobile.features.devtools.terminal.openTerminalTuiOnRuntime
import si.goat.mobile.features.devtools.worktrees.LiveWorktreeInventoryCalls
import si.goat.mobile.features.devtools.worktrees.ThreadWorkspaceState
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryFilter
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryStrings
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryViewModel
import si.goat.mobile.features.git.GitApplyPatchAction
import si.goat.mobile.features.git.GitCwdOnlyIntent
import si.goat.mobile.features.git.GitInitPatchStrings
import si.goat.mobile.features.git.LiveGitInitPatchCalls
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.issues.IssueRef
import si.goat.mobile.features.issues.IssueSearchInput
import si.goat.mobile.features.issues.IssueState
import si.goat.mobile.features.issues.IssueStateReason
import si.goat.mobile.features.issues.IssueWriteInput
import si.goat.mobile.features.issues.IssueWriteResult
import si.goat.mobile.features.issues.IssuesStrings
import si.goat.mobile.features.issues.IssuesViewModel
import si.goat.mobile.features.issues.LiveIssuesHostCalls
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestRef

/**
 * Red-first verification suite for Android Beta .20 Lane AND-20-20C (`U-P1-1`..`U-P1-4`):
 * - U-P1-1: Forge Issues (`issue_get`, `issue_search`, `issue_comments`, `issue_write`) + ViewModel + EN/KO
 * - U-P1-2: PR Candidate Pickers (`pull_request_{assignee,base,milestone}_candidates`)
 * - U-P1-3: `set_thread_parent`, `hold_queue`, `list_queued`, `history_backfill`
 * - U-P1-4: `list_worktrees`, `get_thread_workspace_status`, `git_init`, `git_apply_patch`, `terminal_open_tui`
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20IssuesPrsWorktreesQueueGitTest {

    private val vmScopes = mutableListOf<CoroutineScope>()
    private val mainTestDispatcher = StandardTestDispatcher()

    private fun TestScope.testChildScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { vmScopes += it }

    @Before
    fun setUpMainDispatcher() {
        Dispatchers.setMain(mainTestDispatcher)
    }

    @After
    fun tearDown() {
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
            environmentId = "env-hub",
            label = "Studio Hub",
            nodeId = "node-hub",
            remoteNoisePubB64 = "pk-hub",
            deviceId = "dev-1",
            relays = emptyList(),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = "Studio Hub",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = threads,
                inboxItems = emptyList(),
                librarySections = emptyList(),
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
    // U-P1-1: Forge Issues (`issue_search`, `issue_get`, `issue_comments`, `issue_write`)
    // -------------------------------------------------------------------------

    @Test
    fun uP11_liveIssuesHostCallsCoversAllFourPhoneAllowedRpcsAndValidation() = runTest {
        val bridge = FakeNativeClientBridge()
        val runtime = makeRuntime(bridge)
        val issues = LiveIssuesHostCalls(runtime)

        // 1. issue_search
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "issueSearch",
                JSONObject()
                    .put("hasMore", true)
                    .put("incomplete", false)
                    .put("nextPage", 2)
                    .put(
                        "items",
                        JSONArray().put(
                            JSONObject()
                                .put("host", "github.com")
                                .put("repository", "goat-si/goat")
                                .put("number", 42)
                                .put("url", "https://github.com/goat-si/goat/issues/42")
                                .put("title", "Repair worktree cache")
                                .put("state", "open")
                                .put("stateReason", JSONObject.NULL)
                                .put("commentCount", 3)
                                .put("author", JSONObject().put("login", "jun").put("name", "Jun").put("avatarUrl", JSONObject.NULL))
                                .put("labels", JSONArray().put(JSONObject().put("name", "bug").put("color", "d73a4a")))
                                .put("assignees", JSONArray())
                                .put("updatedAt", "2026-12-21T10:00:00Z"),
                        ),
                    ),
            ).toString()
        }
        val searchRes = issues.searchIssues(
            environmentId = "env-hub",
            cwd = "/work/goat",
            input = IssueSearchInput(state = IssueState.OPEN, query = "cache", labels = listOf("bug"), assignedToMe = true, page = 1),
        )
        assertTrue("issue_search must succeed, got: $searchRes", searchRes is CoreValueResult.Success)
        val searchRpc = bridge.sentRpcs.last()
        assertEquals("issue_search", searchRpc.method)
        val searchParams = JSONObject(searchRpc.paramsJson)
        assertEquals("/work/goat", searchParams.getString("cwd"))
        val searchInput = searchParams.getJSONObject("input")
        assertEquals("open", searchInput.getString("state"))
        assertEquals("cache", searchInput.getString("query"))
        assertEquals(true, searchInput.getBoolean("assignedToMe"))
        assertEquals(1, searchInput.getInt("page"))
        assertEquals(1, (searchRes as CoreValueResult.Success).value.items.size)
        assertEquals(42, searchRes.value.items.first().number)
        assertEquals(2, searchRes.value.nextPage)

        // 2. issue_get
        val ref = IssueRef(host = "github.com", repository = "goat-si/goat", number = 42)
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "issue",
                JSONObject()
                    .put("host", "github.com")
                    .put("repository", "goat-si/goat")
                    .put("number", 42)
                    .put("url", "https://github.com/goat-si/goat/issues/42")
                    .put("title", "Repair worktree cache")
                    .put("state", "open")
                    .put("stateReason", JSONObject.NULL)
                    .put("body", "Detailed description")
                    .put("commentCount", 1)
                    .put("author", JSONObject().put("login", "jun").put("name", "Jun").put("avatarUrl", JSONObject.NULL))
                    .put("labels", JSONArray().put(JSONObject().put("name", "bug").put("color", "d73a4a")))
                    .put("assignees", JSONArray())
                    .put("bodyTruncated", false),
            ).toString()
        }
        val getRes = issues.getIssue("env-hub", "/work/goat", ref)
        assertTrue("issue_get must succeed, got: $getRes", getRes is CoreValueResult.Success)
        val getRpc = bridge.sentRpcs.last()
        assertEquals("issue_get", getRpc.method)
        assertEquals(42, JSONObject(getRpc.paramsJson).getJSONObject("issue").getInt("number"))
        assertEquals("Detailed description", (getRes as CoreValueResult.Success).value.body)

        // 3. issue_comments
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "issueComments",
                JSONObject()
                    .put("hasOlder", true)
                    .put("page", 3)
                    .put(
                        "items",
                        JSONArray().put(
                            JSONObject()
                                .put("id", 9001L)
                                .put("url", "https://github.com/goat-si/goat/issues/42#issuecomment-9001")
                                .put("body", "Looks reproducible")
                                .put("createdAt", "2026-12-21T11:00:00Z")
                                .put("author", JSONObject().put("login", "reviewer").put("name", JSONObject.NULL).put("avatarUrl", JSONObject.NULL)),
                        ),
                    ),
            ).toString()
        }
        val commentsRes = issues.listIssueComments("env-hub", "/work/goat", ref, page = 0)
        assertTrue("issue_comments must succeed, got: $commentsRes", commentsRes is CoreValueResult.Success)
        val commentsRpc = bridge.sentRpcs.last()
        assertEquals("issue_comments", commentsRpc.method)
        assertEquals(0, JSONObject(commentsRpc.paramsJson).getInt("page"))
        assertEquals(3, (commentsRes as CoreValueResult.Success).value.page)
        assertEquals("Looks reproducible", commentsRes.value.items.first().body)

        // 4. issue_write capabilities -> comment -> state -> create
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "issueWrite",
                JSONObject()
                    .put("kind", "capabilities")
                    .put("accountId", "acct-gh-1")
                    .put("create", true)
                    .put("comment", true)
                    .put("update", true)
                    .put("close", true)
                    .put("reopen", true)
                    .put("metadata", true),
            ).toString()
        }
        val capsRes = issues.writeIssue("env-hub", "/work/goat", ref, IssueWriteInput.Capabilities)
        assertTrue(capsRes is CoreValueResult.Success)
        val caps = (capsRes as CoreValueResult.Success).value as IssueWriteResult.Capabilities
        assertEquals("acct-gh-1", caps.accountId)
        val capsParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertFalse(capsParams.has("expectedAccountId"))
        assertEquals("Capabilities must preserve actual issue number", 42, capsParams.getJSONObject("issue").getInt("number"))

        // Closed-schema validation rejections (bad host, .. repo, control chars, createdSince mismatch)
        assertTrue(issues.getIssue("env-hub", "/work/goat", IssueRef("github.com/evil", "goat-si/goat", 1)) is CoreValueResult.Failure)
        assertTrue(issues.getIssue("env-hub", "/work/goat", IssueRef("github.com", "goat-si/..", 1)) is CoreValueResult.Failure)
        assertTrue(issues.searchIssues("env-hub", "/work/goat", IssueSearchInput(query = "bad\u0007query")) is CoreValueResult.Failure)
        assertTrue(issues.searchIssues("env-hub", "/work/goat", IssueSearchInput(expectedAccountId = "acct-1")) is CoreValueResult.Failure)
        assertTrue(issues.writeIssue("env-hub", "/work/goat", ref, IssueWriteInput.Comment("ok"), expectedAccountId = "bad\nid") is CoreValueResult.Failure)

        // Missing expectedAccountId on mutation is rejected client-side before sending wire frame.
        val missingAcct = issues.writeIssue("env-hub", "/work/goat", ref, IssueWriteInput.Comment("hello"), expectedAccountId = null)
        assertTrue(missingAcct is CoreValueResult.Failure)

        // Invalid state + stateReason pair rejected client-side.
        val badState = issues.writeIssue(
            "env-hub",
            "/work/goat",
            ref,
            IssueWriteInput.State(IssueState.OPEN, IssueStateReason.COMPLETED),
            expectedAccountId = "acct-gh-1",
        )
        assertTrue(badState is CoreValueResult.Failure)

        // Valid create enforces issue.number == 1 and expectedAccountId.
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "issueWrite",
                JSONObject().put("kind", "created").put("number", 99).put("url", "https://github.com/goat-si/goat/issues/99"),
            ).toString()
        }
        val createRes = issues.writeIssue(
            environmentId = "env-hub",
            cwd = "/work/goat",
            issue = IssueRef("github.com", "goat-si/goat", 42),
            input = IssueWriteInput.Create(title = "New issue", body = "Body text", labels = listOf("bug")),
            expectedAccountId = "acct-gh-1",
        )
        assertTrue("issue_write create must succeed, got: $createRes", createRes is CoreValueResult.Success)
        val createParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals(1, createParams.getJSONObject("issue").getInt("number"))
        assertEquals("acct-gh-1", createParams.getString("expectedAccountId"))
        assertEquals("create", createParams.getJSONObject("input").getString("kind"))
        val created = (createRes as CoreValueResult.Success).value as IssueWriteResult.Created
        assertEquals(99, created.number)
    }

    @Test
    fun uP11_issuesViewModelAndKoreanStringsWorkEndToEnd() = runTest {
        val bridge = FakeNativeClientBridge()
        val runtime = makeRuntime(bridge)
        val hostCalls = LiveIssuesHostCalls(runtime)
        val vm = IssuesViewModel(
            hostCalls = hostCalls,
            environmentId = "env-hub",
            cwd = "/work/goat",
            defaultHost = "github.com",
            defaultRepository = "goat-si/goat",
            scope = testChildScope(),
        )
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "issue_search" -> true to JSONObject().put(
                    "issueSearch",
                    JSONObject().put("hasMore", false).put("incomplete", false).put("items", JSONArray()),
                ).toString()
                else -> true to "{}"
            }
        }
        vm.loadIssues()
        advanceUntilIdle()
        assertFalse(vm.uiState.value.isLoading)
        assertNull(vm.uiState.value.errorMessage)
        assertEquals("이슈", IssuesStrings.title(Locale.KOREAN))
        assertEquals("Issues", IssuesStrings.title(Locale.US))

        // Blank-repo createIssue surfaces localized error banner instead of silent no-op.
        val emptyRepoVm = IssuesViewModel(hostCalls, "env-hub", "/work/goat", defaultRepository = "", scope = testChildScope())
        emptyRepoVm.createIssue("New bug", "details")
        assertNotNull(emptyRepoVm.uiState.value.bannerMessage)

        // openIssue propagates listIssueComments failure to bannerMessage and refreshes per-issue capabilities.
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "issue_get" -> true to JSONObject().put(
                    "issue",
                    JSONObject()
                        .put("host", "github.com").put("repository", "goat-si/goat").put("number", 77)
                        .put("url", "https://github.com/goat-si/goat/issues/77").put("title", "Issue 77")
                        .put("state", "open").put("stateReason", JSONObject.NULL).put("body", "Body")
                        .put("commentCount", 1).put("author", JSONObject.NULL)
                        .put("labels", JSONArray()).put("assignees", JSONArray()),
                ).toString()
                "issue_comments" -> false to "comments_failed"
                "issue_write" -> true to JSONObject().put(
                    "issueWrite",
                    JSONObject().put("kind", "capabilities").put("accountId", "acct-77")
                        .put("create", true).put("comment", true).put("update", false)
                        .put("close", true).put("reopen", false).put("metadata", false),
                ).toString()
                else -> true to "{}"
            }
        }
        vm.openIssue(IssueRef("github.com", "goat-si/goat", 77))
        advanceUntilIdle()
        assertNotNull("listIssueComments failure must surface in bannerMessage", vm.uiState.value.bannerMessage)
        assertEquals("acct-77", vm.uiState.value.capabilities?.accountId)
    }

    // -------------------------------------------------------------------------
    // U-P1-2: PR Candidate Pickers (`pull_request_{assignee,base,milestone}_candidates`)
    // -------------------------------------------------------------------------

    @Test
    fun uP12_livePullRequestCoreCallsWiresAllThreeCandidatePickers() = runTest {
        val bridge = FakeNativeClientBridge()
        val thread = ThreadSummary(
            id = "env-hub::thr-pr",
            title = "PR thread",
            projectName = "goat",
            environmentName = "Studio Hub",
            updatedRelativeLabel = "now",
            environmentId = "env-hub",
            threadCwd = "/work/goat",
            workspaceRoot = "/work/goat",
        )
        val runtime = makeRuntime(bridge, threads = listOf(thread))
        val prCalls = LivePullRequestCoreCalls(runtime)
        val ref = PullRequestRef(
            environmentId = "env-hub",
            projectId = "/work/goat",
            repository = "goat-si/goat",
            number = 700,
            host = "github.com",
        )

        // 1. pull_request_assignee_candidates
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "pullRequestAssigneeCandidates",
                JSONObject()
                    .put("truncated", false)
                    .put(
                        "candidates",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "u-1")
                                .put("login", "jun")
                                .put("name", "Jun")
                                .put("avatarUrl", "https://example.com/a.png")
                                .put("isAssigned", true),
                        ),
                    ),
            ).toString()
        }
        val assignees = prCalls.loadPullRequestAssigneeCandidates(ref, query = "ju")
        assertTrue("assignee candidates must succeed, got: $assignees", assignees is CoreValueResult.Success)
        val assigneeRpc = bridge.sentRpcs.last()
        assertEquals("pull_request_assignee_candidates", assigneeRpc.method)
        assertEquals("ju", JSONObject(assigneeRpc.paramsJson).getJSONObject("input").getString("query"))
        assertEquals("jun", (assignees as CoreValueResult.Success).value.candidates.first().login)
        assertTrue(assignees.value.candidates.first().isAssigned)

        // 2. pull_request_base_candidates
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "pullRequestBaseCandidates",
                JSONArray().put("goat2").put("main"),
            ).toString()
        }
        val bases = prCalls.loadPullRequestBaseCandidates(ref)
        assertTrue("base candidates must succeed, got: $bases", bases is CoreValueResult.Success)
        val baseRpc = bridge.sentRpcs.last()
        assertEquals("pull_request_base_candidates", baseRpc.method)
        assertEquals(listOf("goat2", "main"), (bases as CoreValueResult.Success).value)

        // 3. pull_request_milestone_candidates
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "pullRequestMilestoneCandidates",
                JSONObject()
                    .put("truncated", false)
                    .put(
                        "candidates",
                        JSONArray().put(
                            JSONObject()
                                .put("number", 20)
                                .put("title", "Beta .20")
                                .put("description", "Native mobile parity")
                                .put("dueOn", "2026-12-31T00:00:00Z")
                                .put("isCurrent", true),
                        ),
                    ),
            ).toString()
        }
        val milestones = prCalls.loadPullRequestMilestoneCandidates(ref, query = "Beta")
        assertTrue("milestone candidates must succeed, got: $milestones", milestones is CoreValueResult.Success)
        val milestoneRpc = bridge.sentRpcs.last()
        assertEquals("pull_request_milestone_candidates", milestoneRpc.method)
        assertEquals("Beta", JSONObject(milestoneRpc.paramsJson).getJSONObject("input").getString("query"))
        val m = (milestones as CoreValueResult.Success).value.candidates.first()
        assertEquals(20, m.number)
        assertEquals("Beta .20", m.title)
        assertTrue(m.isCurrent)
    }

    // -------------------------------------------------------------------------
    // U-P1-3: `set_thread_parent`, `hold_queue`, `list_queued`, `history_backfill`
    // -------------------------------------------------------------------------

    @Test
    fun uP13_queueHoldListReparentAndHistoryBackfillWireCorrectly() = runTest {
        val bridge = FakeNativeClientBridge()
        val runtime = makeRuntime(bridge)
        val actions = LiveGoatCoreClientActionsQueueBackfill(runtime)

        // 1. set_thread_parent (reparent + explicit null to move to top level)
        bridge.rpcResponder = { _ -> true to "{}" }
        val reparent = actions.setThreadParent("env-hub::thr-child", "env-hub::thr-parent")
        assertEquals(CoreActionResult.Accepted, reparent)
        val rpRpc = bridge.sentRpcs.last()
        assertEquals("set_thread_parent", rpRpc.method)
        val rpParams = JSONObject(rpRpc.paramsJson)
        assertEquals("thr-child", rpParams.getString("threadId"))
        assertEquals("thr-parent", rpParams.getString("parentThreadId"))

        val promoteTop = actions.setThreadParent("env-hub::thr-child", null)
        assertEquals(CoreActionResult.Accepted, promoteTop)
        val topParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertTrue("parentThreadId key must be present as explicit null", topParams.has("parentThreadId"))
        assertTrue("parentThreadId must be JSON null", topParams.isNull("parentThreadId"))

        // Self-parenting rejected locally.
        val selfParent = actions.setThreadParent("env-hub::thr-1", "env-hub::thr-1")
        assertTrue(selfParent is CoreActionResult.Rejected)

        // 2. list_queued
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "queueState",
                JSONObject()
                    .put("threadId", "thr-1")
                    .put("queueRevision", 7L)
                    .put("held", false)
                    .put(
                        "queuedInputs",
                        JSONArray().put(
                            JSONObject().put("inputId", "inp-1").put("text", "Follow up").put("mode", "queue"),
                        ),
                    ),
            ).toString()
        }
        val listed = actions.listQueued("env-hub::thr-1")
        assertTrue("list_queued must succeed, got: $listed", listed is CoreValueResult.Success)
        assertEquals("list_queued", bridge.sentRpcs.last().method)
        assertEquals(7L, (listed as CoreValueResult.Success).value.queueRevision)
        assertFalse(listed.value.held)
        assertEquals("Follow up", listed.value.queuedInputs.first().text)

        // 3. hold_queue (with CAS expectedQueueRevision)
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "queueState",
                JSONObject()
                    .put("threadId", "thr-1")
                    .put("queueRevision", 8L)
                    .put("held", true)
                    .put("queuedInputs", JSONArray()),
            ).toString()
        }
        val held = actions.holdQueue("env-hub::thr-1", held = true, expectedQueueRevision = 7L)
        assertTrue("hold_queue must succeed, got: $held", held is CoreValueResult.Success)
        val holdRpc = bridge.sentRpcs.last()
        assertEquals("hold_queue", holdRpc.method)
        val holdParams = JSONObject(holdRpc.paramsJson)
        assertEquals(true, holdParams.getBoolean("held"))
        assertEquals(7L, holdParams.getLong("expectedQueueRevision"))
        assertTrue((held as CoreValueResult.Success).value.held)
        assertEquals(8L, held.value.queueRevision)

        // 4. history_backfill (bounded range, no clientRequestId, merges lines into threadFlow)
        bridge.rpcResponder = { _ ->
            true to JSONObject()
                .put("type", "history_backfill")
                .put("threadId", "thr-1")
                .put("hasMore", true)
                .put("nextBeforeSeq", 5L)
                .put(
                    "lines",
                    JSONArray().put(
                        JSONObject()
                            .put("v", 1)
                            .put("seq", 5L)
                            .put("at", "2026-12-21T10:00:00Z")
                            .put("type", "input.accepted")
                            .put("inputId", "in-5")
                            .put("text", "Backfilled message"),
                    ),
                ).toString()
        }
        val backfill = actions.backfillHistory("env-hub::thr-1", fromSeq = 1L, beforeSeq = 10L, limit = 100, maxBytes = 65536)
        assertTrue("history_backfill must succeed, got: $backfill", backfill is CoreValueResult.Success)
        val bfRpc = bridge.sentRpcs.last()
        assertEquals("history_backfill", bfRpc.method)
        assertNull("history_backfill has no clientRequestId in ClientFrame", bfRpc.clientRequestId)
        val bfParams = JSONObject(bfRpc.paramsJson)
        assertEquals(1L, bfParams.getLong("fromSeq"))
        assertEquals(10L, bfParams.getLong("beforeSeq"))
        assertEquals(100, bfParams.getInt("limit"))
        assertEquals(65536, bfParams.getInt("maxBytes"))
        val bfResult = (backfill as CoreValueResult.Success).value
        assertEquals(1, bfResult.rawLineCount)
        assertEquals(5L, bfResult.nextBeforeSeq)
        assertTrue(bfResult.hasMore)
        assertEquals(5L, runtime.oldestLoadedSeqForThread("env-hub::thr-1"))
    }

    // -------------------------------------------------------------------------
    // U-P1-4: Worktrees, Workspace Status, Git Init/Patch, Terminal Open TUI
    // -------------------------------------------------------------------------

    @Test
    fun uP14_worktreesWorkspaceStatusGitInitPatchAndTerminalOpenTui() = runTest {
        val bridge = FakeNativeClientBridge()
        val thread = ThreadSummary(
            id = "env-hub::thr-wt",
            title = "Worktree thread",
            projectName = "goat",
            environmentName = "Studio Hub",
            updatedRelativeLabel = "now",
            environmentId = "env-hub",
            threadCwd = "/work/goat",
            workspaceRoot = "/work/goat",
        )
        val runtime = makeRuntime(bridge, threads = listOf(thread))

        // 1. list_worktrees
        val wtCalls = LiveWorktreeInventoryCalls(runtime)
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "worktreeInventory",
                JSONObject()
                    .put("truncated", false)
                    .put(
                        "worktrees",
                        JSONArray().put(
                            JSONObject()
                                .put("path", "/home/user/.goat2/worktrees/goat/feat-a")
                                .put("repository", "/work/goat")
                                .put("branch", "feat-a")
                                .put("main", false)
                                .put("missing", false)
                                .put("managed", true)
                                .put("threads", JSONArray())
                                .put("dirtyCount", 2)
                                .put("aheadCount", 1)
                                .put("projectId", "proj-1")
                                .put("sizeBytes", 1048576L)
                                .put("lastUsedAt", "2026-12-21T12:00:00Z")
                                .put("cleanup", JSONObject().put("planned", true).put("reason", "Older than 14 days")),
                        ),
                    )
                    .put("snapshots", JSONArray()),
            ).toString()
        }
        val inv = wtCalls.listWorktrees(environmentId = "env-hub", repoPath = "/work/goat")
        assertTrue("list_worktrees must succeed, got: $inv", inv is CoreValueResult.Success)
        val wtRpc = bridge.sentRpcs.last()
        assertEquals("list_worktrees", wtRpc.method)
        assertEquals("/work/goat", JSONObject(wtRpc.paramsJson).getString("repo"))
        assertEquals(1, (inv as CoreValueResult.Success).value.worktrees.size)
        assertEquals("feat-a", inv.value.worktrees.first().branch)
        assertEquals(2, inv.value.worktrees.first().dirtyCount)

        // 2. get_thread_workspace_status
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "threadWorkspaceStatus",
                JSONObject()
                    .put("threadId", "thr-wt")
                    .put("state", "cleaned")
                    .put("worktreePath", "/home/user/.goat2/worktrees/goat/feat-a")
                    .put("branch", "feat-a")
                    .put("snapshot", JSONObject.NULL)
                    .put("setupIncomplete", false)
                    .put("recreatable", true),
            ).toString()
        }
        val wsStatus = wtCalls.getThreadWorkspaceStatus("env-hub", "thr-wt")
        assertTrue("get_thread_workspace_status must succeed, got: $wsStatus", wsStatus is CoreValueResult.Success)
        assertEquals("get_thread_workspace_status", bridge.sentRpcs.last().method)
        assertEquals(ThreadWorkspaceState.CLEANED, (wsStatus as CoreValueResult.Success).value.state)
        assertEquals(true, wsStatus.value.recreatable)

        // ViewModel filtering + EN/KO strings
        val wtVm = WorktreeInventoryViewModel(wtCalls, environmentId = "env-hub", scope = testChildScope())
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "worktreeInventory",
                JSONObject().put("truncated", false).put("worktrees", JSONArray()).put("snapshots", JSONArray()),
            ).toString()
        }
        wtVm.load()
        advanceUntilIdle()
        wtVm.selectFilter(WorktreeInventoryFilter.DIRTY)
        assertEquals(WorktreeInventoryFilter.DIRTY, wtVm.uiState.value.filter)
        assertEquals("워크트리", WorktreeInventoryStrings.title(Locale.KOREAN))
        assertEquals("Worktrees", WorktreeInventoryStrings.title(Locale.US))

        // 3. git_init
        val gitInitPatch = LiveGitInitPatchCalls(runtime)
        bridge.rpcResponder = { _ ->
            true to JSONObject().put("gitInit", JSONObject().put("cwd", "/work/goat")).toString()
        }
        val initRes = gitInitPatch.gitInit("env-hub", "thr-wt")
        assertTrue("git_init must succeed, got: $initRes", initRes is CoreValueResult.Success)
        val initRpc = bridge.sentRpcs.last()
        assertEquals("git_init", initRpc.method)
        assertEquals("/work/goat", JSONObject(initRpc.paramsJson).getString("cwd"))
        assertEquals("/work/goat", (initRes as CoreValueResult.Success).value.cwd)

        // 4. git_apply_patch (stage / unstage / revert / reapply + size/empty guard)
        val emptyPatch = gitInitPatch.gitApplyPatch("env-hub", "thr-wt", "", GitApplyPatchAction.STAGE)
        assertTrue(emptyPatch is CoreValueResult.Failure)

        val samplePatch = "--- a/foo.txt\n+++ b/foo.txt\n@@ -1 +1 @@\n-old\n+new\n"
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "gitApplyPatch",
                JSONObject().put("action", "stage").put("files", JSONArray().put("foo.txt")),
            ).toString()
        }
        val patchRes = gitInitPatch.gitApplyPatch("env-hub", "thr-wt", samplePatch, GitApplyPatchAction.STAGE)
        assertTrue("git_apply_patch must succeed, got: $patchRes", patchRes is CoreValueResult.Success)
        val patchRpc = bridge.sentRpcs.last()
        assertEquals("git_apply_patch", patchRpc.method)
        val patchParams = JSONObject(patchRpc.paramsJson)
        assertEquals("stage", patchParams.getString("action"))
        assertEquals(samplePatch, patchParams.getString("patch"))
        assertEquals(listOf("foo.txt"), (patchRes as CoreValueResult.Success).value.files)
        assertEquals("Git 저장소 초기화", GitInitPatchStrings.initTitle(Locale.KOREAN))

        // 5. terminal_open_tui
        bridge.rpcResponder = { _ ->
            true to JSONObject().put(
                "terminal",
                JSONObject()
                    .put("terminalId", "tui-1")
                    .put("threadId", "thr-wt")
                    .put("title", "Codex TUI")
                    .put("cwd", "/work/goat")
                    .put("cols", 120)
                    .put("rows", 40)
                    .put("status", "running"),
            ).toString()
        }
        val tuiRes = openTerminalTuiOnRuntime(runtime, "env-hub::thr-wt", cols = 120, rows = 40)
        assertTrue("terminal_open_tui must succeed, got: $tuiRes", tuiRes is CoreValueResult.Success)
        val tuiRpc = bridge.sentRpcs.last()
        assertEquals("terminal_open_tui", tuiRpc.method)
        val tuiParams = JSONObject(tuiRpc.paramsJson)
        assertEquals("thr-wt", tuiParams.getString("threadId"))
        assertEquals(120, tuiParams.getInt("cols"))
        assertEquals(40, tuiParams.getInt("rows"))
        assertEquals("tui-1", (tuiRes as CoreValueResult.Success).value.sessionId)
        assertEquals("CLI TUI 열기", TerminalTuiStrings.openTuiTitle(Locale.KOREAN))
        assertEquals("Open CLI TUI", TerminalTuiStrings.openTuiTitle(Locale.US))

        // Relative repo path rejected locally by list_worktrees before wire call.
        val badRepo = wtCalls.listWorktrees(environmentId = "env-hub", repoPath = "relative/repo")
        assertTrue(badRepo is CoreValueResult.Failure)

        // All four git_apply_patch actions + closed GitCwdOnlyIntent map to exact contract wire strings.
        assertEquals("unstage", GitApplyPatchAction.UNSTAGE.wireValue)
        assertEquals("revert", GitApplyPatchAction.REVERT.wireValue)
        assertEquals("reapply", GitApplyPatchAction.REAPPLY.wireValue)
        assertEquals("project", GitCwdOnlyIntent.PROJECT.wireValue)
        assertEquals("CLI TUI를 열려면 스레드를 열어 주세요.", TerminalTuiStrings.noThreadError(Locale.KOREAN))
    }

    @Test
    fun uP13_ingestHistoryBackfillFrameAndValidationGuards() = runTest {
        val bridge = FakeNativeClientBridge()
        val runtime = makeRuntime(bridge)
        val actions = LiveGoatCoreClientActionsQueueBackfill(runtime)

        // Invalid range guards
        assertTrue(actions.backfillHistory("env-hub::thr-1", fromSeq = 0L, beforeSeq = 5L) is CoreValueResult.Failure)
        assertTrue(actions.backfillHistory("env-hub::thr-1", fromSeq = 5L, beforeSeq = 5L) is CoreValueResult.Failure)
        assertTrue(actions.backfillHistory("env-hub::thr-1", fromSeq = 1L, beforeSeq = 5L, maxBytes = 0) is CoreValueResult.Failure)
        assertTrue(actions.holdQueue("env-hub::thr-1", held = true, expectedQueueRevision = -1L) is CoreValueResult.Failure)

        // Pre-populate newest-first threadFlow with seq 10 (newest, index 0) and seq 2 (oldest, index 1).
        val seededFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-hub::thr-2",
                title = "Backfill order",
                environmentName = "Studio Hub",
                modelLabel = "Codex",
                isStreaming = false,
                items = listOf(
                    ThreadFeedItem(id = "in-10", kind = ThreadMessageKind.USER, authorLabel = "You", body = "Newest", timestampLabel = "now", seq = 10L),
                    ThreadFeedItem(id = "in-2", kind = ThreadMessageKind.USER, authorLabel = "You", body = "Oldest", timestampLabel = "earlier", seq = 2L),
                ),
            ),
        )
        runtime.threadFlows["env-hub::thr-2"] = seededFlow

        // Standalone HostFrame::HistoryBackfill with hub nodeId ("node-hub") canonicalizes to "env-hub"
        // and inserts middle-gap seq 5 in strictly descending newest-first order: [10, 5, 2].
        val frame = JSONObject()
            .put("type", "history_backfill")
            .put("machine", JSONObject().put("nodeId", "node-hub").put("name", "Studio Hub"))
            .put("threadId", "thr-2")
            .put("hasMore", false)
            .put(
                "lines",
                JSONArray().put(
                    JSONObject()
                        .put("v", 1)
                        .put("seq", 5L)
                        .put("at", "2026-12-21T09:00:00Z")
                        .put("type", "input.accepted")
                        .put("inputId", "in-5")
                        .put("text", "Middle gap"),
                ),
            )
        val ingested = actions.ingestHistoryBackfillFrame("env-hub", frame)
        assertNotNull(ingested)
        assertEquals(5L, ingested!!.minSeq)
        assertFalse(ingested.hasMore)
        assertEquals(5L, runtime.oldestLoadedSeqForThread("env-hub::thr-2"))
        val seqsNewestFirst = seededFlow.value!!.items.map { it.seq }
        assertEquals("Backfill must preserve descending newest-first seq order", listOf(10L, 5L, 2L), seqsNewestFirst)
    }
}
