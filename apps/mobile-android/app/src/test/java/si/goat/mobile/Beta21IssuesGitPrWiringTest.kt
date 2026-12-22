package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.io.File
import java.nio.file.Files
import java.time.Duration
import java.util.Locale
import kotlin.random.Random
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.diff.DiffViewerScreen
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitBranchesDestination
import si.goat.mobile.features.git.GitHunkPatch
import si.goat.mobile.features.git.GitHunkPatchBuilder
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.GitOverviewDestination
import si.goat.mobile.features.git.GitStatusParser
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.git.decodeGitSubscriptionThread
import si.goat.mobile.features.git.gitInitPatchCallsFor
import si.goat.mobile.features.issues.IssueSearchInput
import si.goat.mobile.features.issues.IssueState
import si.goat.mobile.features.issues.IssuesStrings
import si.goat.mobile.features.issues.IssuesViewModel
import si.goat.mobile.features.issues.issueThreadFor
import si.goat.mobile.features.issues.issuesHostCallsFor
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Lane B21-F (audit B22: A-3, A-8, A-9, A-14, A-16, A-22). Every screen test drives the real destination through the
 * client chain the app uses (hot shell overlay, cutover gate, live client) down to the frames that leave the phone,
 * so a control that only works with a bare live client fails here.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h2400dp")
class Beta21IssuesGitPrWiringTest {
    private val bridge = FakeNativeClientBridge()
    private val clientScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private lateinit var live: LiveGoatCoreClient
    private lateinit var client: GoatCoreClient
    private val answers = HashMap<String, (JSONObject) -> Pair<Boolean, String>>()
    private val ref = GoatThreadRef(ENV, THREAD)

    @Before
    fun setUp() {
        GitLiveSubscriptionStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
        bridge.rpcResponder = { rpc -> answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: (true to "{}") }
        live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = Dispatchers.Unconfined)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        frame("""{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio"}""")
        frame("""{"type":"projects","projects":[{"id":"proj-goat","title":"goat","workspaceRoot":"$CWD"}]}""")
        live.runtime.workspaceFlow.update { it.copy(threads = listOf(thread())) }
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = cutover, underlyingProvider = { live },
            scope = clientScope, ioDispatcher = Dispatchers.Unconfined,
        )
        client = HotShellOverlayGoatCoreClient(
            gated = gated, cutoverState = cutover, hotShellWorkspace = MutableStateFlow(null),
            scope = clientScope, dispatcher = Dispatchers.Unconfined,
        )
    }

    @After
    fun tearDown() {
        clientScope.cancel()
        GitLiveSubscriptionStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
        idle()
    }

    // A-3 ------------------------------------------------------------------------------------------------------------

    @Test
    fun a3_issuesRoutesAreRegisteredAndOpenFromThePullRequestList() {
        val names = listOf("Issues", "IssueDetail", "IssueCreate").map { GoatRouteName.fromRnName(it) }
        assertTrue("Issues list, detail and create need route names, got $names", names.none { it == null })
        val nav = navigator()
        names.forEach { assertTrue("$it has no screen", nav.canOpen(it!!)) }

        nav.push(GoatRoute.PullRequests)
        mount(nav, { nav.registry.Content(GoatRoute.PullRequests) }) {
            click("Issues")
            assertEquals("Issues", nav.topRoute?.name?.rnName)
        }
    }

    // A-8 ------------------------------------------------------------------------------------------------------------

    @Test
    fun a3_aNewRepositoryWithoutIssuesOrPullRequestsCanGetItsFirstIssue() {
        frame(
            """{"type":"projects","projects":[{"id":"proj-goat","title":"goat","workspaceRoot":"$CWD",
                "repositoryIdentity":{"canonicalKey":"github.com/goat-si/fresh"}}]}""",
        )
        answer("issue_search") { """{"issueSearch":{"items":[]}}""" }
        answer("issue_write") { params ->
            if (params.getJSONObject("input").getString("kind") == "capabilities") {
                """{"issueWrite":{"kind":"capabilities","accountId":"acc","create":true}}"""
            } else {
                """{"issueWrite":{"kind":"created","number":1,"url":"https://github.com/Goat-Si/Fresh/issues/1"}}"""
            }
        }
        val nav = navigator()
        val route = GoatRoute.IssueCreate(ENV, "proj-goat")
        nav.push(route)
        mount(nav, { nav.registry.Content(route) }) {
            type("Title", "First")
            click("Create issue")
            assertEquals("${texts()}", GoatRoute.IssueDetail(ENV, "proj-goat", "github.com", "Goat-Si/Fresh", 1), nav.topRoute)
            assertEquals("goat-si/fresh", sent("issue_write").last().getJSONObject("issue").getString("repository"))
        }
    }

    @Test
    fun a3_aRemoteMachineIsAskedThroughAThreadThatOwnsTheProjectFolder() {
        val project = NewTaskProject(environmentId = "node-2", id = "p", title = "p", workspaceRoot = CWD)
        val worktree = thread().copy(id = "node-2::wt", environmentId = "node-2", threadCwd = "/work/wt/goat")
        val unknown = worktree.copy(id = "node-2::unknown", threadCwd = null)
        val inFolder = worktree.copy(id = "node-2::main", threadCwd = CWD)
        assertEquals(inFolder, issueThreadFor(listOf(worktree, unknown, inFolder), project))
        assertEquals(unknown, issueThreadFor(listOf(worktree, unknown), project))
        assertEquals(unknown, issueThreadFor(listOf(inFolder.copy(isArchived = true), unknown), project))
        assertNull("the host refuses the project folder for a worktree thread", issueThreadFor(listOf(worktree), project))
    }

    @Test
    fun a3_issueDetailCommentsAndCloses() {
        answer("issue_get") {
            """{"issue":{"host":"github.com","repository":"goat-si/goat","number":12,"title":"Crash","state":"open","body":"Steps"}}"""
        }
        answer("issue_write") { params ->
            when (params.getJSONObject("input").getString("kind")) {
                "capabilities" -> """{"issueWrite":{"kind":"capabilities","accountId":"acc","comment":true,"close":true,"reopen":true}}"""
                else -> """{"issueWrite":{"kind":"done"}}"""
            }
        }
        val nav = navigator()
        val route = GoatRoute.IssueDetail(ENV, "proj-goat", "github.com", "goat-si/goat", 12)
        nav.push(route)
        mount(nav, { nav.registry.Content(route) }) {
            type(IssuesStrings.commentPlaceholder(Locale.ENGLISH), "On it")
            click(IssuesStrings.postComment(Locale.ENGLISH))
            click(IssuesStrings.closeIssue(Locale.ENGLISH))
            val writes = sent("issue_write").map { it.getJSONObject("input") }.filter { it.getString("kind") != "capabilities" }
            assertEquals(listOf("comment", "state"), writes.map { it.getString("kind") })
            assertEquals("On it", writes[0].getString("body"))
            assertEquals("closed", writes[1].getString("state"))
            assertEquals("acc", sent("issue_write").last().getString("expectedAccountId"))
        }
    }

    @Test
    fun callsBeforeTheLiveClientExistsAreRefusedAndLaterOnesGoOut() {
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        LiveHostRuntimeRegistry.clearForTesting()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = cutover, underlyingProvider = { live },
            scope = clientScope, ioDispatcher = Dispatchers.Unconfined,
        )
        val calls = gitInitPatchCallsFor(gated)!!
        assertTrue(runBlocking { calls.gitInit(ENV, THREAD) } is CoreValueResult.Failure)
        assertEquals(0, sent("git_init").size)
        LiveHostRuntimeRegistry.register(live.runtime)
        assertTrue(runBlocking { calls.gitInit(ENV, THREAD) } is CoreValueResult.Success)
    }

    // A-8 ------------------------------------------------------------------------------------------------------------

    @Test
    fun a3_listOpensAnIssueInItsOwnRoute() {
        answer("issue_search") {
            """{"issueSearch":{"items":[{"host":"github.com","repository":"goat-si/goat","number":12,"title":"Crash","state":"open"}]}}"""
        }
        answer("issue_get") {
            """{"issue":{"host":"github.com","repository":"goat-si/goat","number":12,"title":"Crash","state":"open","body":"Steps"}}"""
        }
        val nav = navigator()
        nav.push(GoatRoute.Issues(ENV))
        mount(nav, { nav.registry.Content(nav.topRoute!!) }) {
            click("Crash")
            assertEquals(GoatRoute.IssueDetail(ENV, "proj-goat", "github.com", "goat-si/goat", 12), nav.topRoute)
            assertEquals(12, sent("issue_get").last().getJSONObject("issue").getInt("number"))
        }
    }

    @Test
    fun a3_aProjectWithoutOpenIssuesStillFindsTheRepositoryForANewOne() {
        answer("issue_search") { params ->
            val closed = params.toString().contains("closed")
            val item = """{"host":"github.com","repository":"goat-si/goat","number":3,"title":"Old","state":"closed"}"""
            """{"issueSearch":{"items":[${if (closed) item else ""}]}}"""
        }
        answer("issue_write") { params ->
            if (params.getJSONObject("input").getString("kind") == "capabilities") {
                """{"issueWrite":{"kind":"capabilities","accountId":"acc","create":true}}"""
            } else {
                """{"issueWrite":{"kind":"created","number":13,"url":"https://github.com/goat-si/goat/issues/13"}}"""
            }
        }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val calls = issuesHostCallsFor(client)
        val viewModel = IssuesViewModel(
            hostCalls = calls, environmentId = ENV, cwd = CWD, scope = scope,
            repositoryLookup = {
                val found = runBlocking { calls.searchIssues(ENV, CWD, IssueSearchInput(state = IssueState.CLOSED), null) }
                (found as CoreValueResult.Success).value.items.first().let { it.host to it.repository }
            },
        )
        var created: Pair<Int, String>? = null
        viewModel.createIssue("New", "Body") { issue, repository -> created = issue.number to repository.second }
        idle()
        assertEquals(viewModel.uiState.value.bannerMessage, 13 to "goat-si/goat", created)
        val write = sent("issue_write").last()
        assertEquals("create", write.getJSONObject("input").getString("kind"))
        assertEquals("goat-si/goat", write.getJSONObject("issue").getString("repository"))
        scope.cancel()
    }

    // A-8 ------------------------------------------------------------------------------------------------------------

    @Test
    fun a8_overviewOffersGitInitOnlyWhenTheFolderIsNotARepository() {
        var isRepo = false
        answer("git_status") { gitStatus(isRepo = isRepo) }
        answer("git_init") { isRepo = true; """{"gitInit":{"cwd":"$CWD"}}""" }
        val nav = navigator()
        mount(nav, { GitOverviewDestination(GoatRoute.GitOverview(ref), client) }) {
            assertNull("a folder without a repository has no HEAD", find("Detached HEAD"))
            click("Initialize")
            val sent = sent("git_init").single()
            assertEquals(CWD, sent.getString("cwd"))
            assertEquals(THREAD, sent.getString("threadId"))
            assertNull("the banner leaves once the folder is a repository", find("Initialize"))
        }
    }

    @Test
    fun a8_aRefusedInitSaysWhyAndKeepsTheBanner() {
        answer("git_status") { gitStatus(isRepo = false) }
        refuse("git_init", "internal", "disk is read-only")
        mount(navigator(), { GitOverviewDestination(GoatRoute.GitOverview(ref), client) }) {
            click("Initialize")
            assertTrue("the failure is shown", texts().any { "disk is read-only" in it })
            assertNotNull(find("Initialize"))
        }
    }

    // A-9 ------------------------------------------------------------------------------------------------------------

    @Test
    fun a9_workingTreeHunkCanBeStagedAndRevertedWithAnExactPatch() {
        answerDiff(old = "one\ntwo\nthree\n", new = "one\n2\nthree\n")
        answer("git_apply_patch") { """{"gitApplyPatch":{"action":"stage","files":["a.txt"]}}""" }
        val patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n"
        mount(navigator(), { DiffViewerScreen(THREAD, client, {}, DiffScope.WORKING_TREE, environmentId = ENV) }) {
            assertNull("the working tree has nothing to unstage", find("Unstage hunk"))
            click("Stage hunk")
            assertEquals("stage", sent("git_apply_patch").single().getString("action"))
            assertEquals(patch, sent("git_apply_patch").single().getString("patch"))

            click("Undo")
            assertEquals("unstage", sent("git_apply_patch").last().getString("action"))

            click("Revert hunk")
            assertEquals("revert waits for a confirmation", 2, sent("git_apply_patch").size)
            click("Revert")
            assertEquals("revert", sent("git_apply_patch").last().getString("action"))
            assertEquals(patch, sent("git_apply_patch").last().getString("patch"))
        }
    }

    @Test
    fun a9_stagedHunkCanOnlyBeUnstaged() {
        answerDiff(old = "one\n", new = "two\n")
        mount(navigator(), { DiffViewerScreen(THREAD, client, {}, DiffScope.STAGED, environmentId = ENV) }) {
            assertNull(find("Stage hunk"))
            assertNull(find("Revert hunk"))
            click("Unstage hunk")
            assertEquals("unstage", sent("git_apply_patch").single().getString("action"))
        }
    }

    // A-14 -----------------------------------------------------------------------------------------------------------

    @Test
    fun a9_aFileThatChangedSinceTheDiffWasReadIsNotPatched() {
        answerDiff(old = "one\ntwo\n", new = "one\n2\n")
        mount(navigator(), { DiffViewerScreen(THREAD, client, {}, DiffScope.WORKING_TREE, environmentId = ENV) }) {
            answerDiff(old = "one\ntwo\n", new = "one\n22\n")
            click("Stage hunk")
            assertEquals("nothing is applied", 0, sent("git_apply_patch").size)
            assertTrue("${texts()}", texts().any { "nothing was applied" in it })
            click("Stage hunk")
            assertTrue("the refreshed hunk applies", sent("git_apply_patch").single().getString("patch").contains("+22\n"))
        }
    }

    @Test
    fun a9_aPatchTheHostCannotApplyRefreshesTheDiff() {
        answerDiff(old = "one\ntwo\n", new = "one\n2\n")
        refuse("git_apply_patch", "conflict", "error: patch failed: a.txt:1")
        mount(navigator(), { DiffViewerScreen(THREAD, client, {}, DiffScope.WORKING_TREE, environmentId = ENV) }) {
            click("Stage hunk")
            assertTrue("${texts()}", texts().any { "nothing was applied" in it })
            assertEquals("no undo for a patch that was refused", null, find("Undo"))
            // One read for the screen, one before the patch, one after the refusal.
            assertEquals(3, sent("vcs_diff").size)
        }
    }

    @Test
    fun a9_blankLinesAndMissingFinalNewlinesBecomeRealPatchLines() {
        assertEquals(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,3 @@\n a\n+\n+b\n",
            patches("a\n", "a\n\nb\n").single(),
        )
        assertEquals(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-a\n\\ No newline at end of file\n+a\n",
            patches("a", "a\n").single(),
        )
        val hunk = hunks("a\n", "b\n").single()
        assertEquals(GitHunkPatch.Stale, GitHunkPatchBuilder.build("a.txt", hunk, "a\n", "c\n"))
        assertEquals(GitHunkPatch.Unsupported, GitHunkPatchBuilder.build("../a.txt", hunk, "a\n", "b\n"))
    }

    /** Git itself is the judge: every hunk of a file, applied one at a time, must give the new file, and undo it. */
    @Test
    fun a9_gitAppliesEveryHunkPatchForwardsAndBackwards() {
        val dir = Files.createTempDirectory("b21f-hunks").toFile()
        try {
            val random = Random(21)
            fun text() = (0..random.nextInt(14)).joinToString("\n") { listOf("", "a", "b", "c")[random.nextInt(4)] } +
                if (random.nextBoolean()) "\n" else ""
            val file = dir.resolve("a.txt")
            var checked = 0
            repeat(80) {
                val old = text()
                val new = text()
                if (old == new || old.isEmpty() || new.isEmpty()) return@repeat
                val patches = patches(old, new)
                file.writeText(old)
                // Later hunks first, so the line numbers of the earlier ones stay right.
                patches.asReversed().forEach { git(dir, it) }
                assertEquals("old=${JSONObject.quote(old)}", new, file.readText())
                patches.forEach { git(dir, it, "-R") }
                assertEquals("undo of new=${JSONObject.quote(new)}", old, file.readText())
                checked += patches.size
            }
            assertTrue("only $checked hunks were checked", checked > 60)
        } finally {
            dir.deleteRecursively()
        }
    }

    // A-14 -----------------------------------------------------------------------------------------------------------

    @Test
    fun a14_overviewFollowsVcsStatusFramesFromItsOwnSubscription() {
        answer("git_status") { gitStatus(refName = "main") }
        mount(navigator(), { GitOverviewDestination(GoatRoute.GitOverview(ref), client) }) {
            val sub = bridge.sentSubscriptions.lastOrNull { it.topic == "subscribe_vcs_status" }
            assertNotNull("topics: ${bridge.sentSubscriptions.map { it.topic }}", sub)
            assertEquals(CWD, JSONObject(sub!!.paramsJson!!).getString("cwd"))
            assertNotNull(find("main"))
            vcsStatus(liveSubId("subscribe_vcs_status"), revision = 2, refName = "feat/live")
            settle()
            assertNotNull("a pushed status changes the branch title", find("feat/live"))
            vcsStatus("another-subscription", revision = 9, refName = "feat/other")
            settle()
            assertNull("another subscription's status is ignored", find("feat/other"))
        }
        assertTrue("closing the sheet unsubscribes", liveSubId("subscribe_vcs_status") in bridge.unsubscribedIds)
    }

    @Test
    fun a14_liveStatusFollowsItsSubscriptionAcrossAReconnect() {
        answer("git_status") { gitStatus(refName = "main") }
        mount(navigator(), { GitOverviewDestination(GoatRoute.GitOverview(ref), client) }) {
            vcsStatus(liveSubId("subscribe_vcs_status"), revision = 7, refName = "feat/one")
            settle()
            assertNotNull(find("feat/one"))
            // A reconnect replays the topic under a new id, and the host counts revisions from the start again.
            val scope = bridge.sentSubscriptions.last { it.topic == "subscribe_vcs_status" }.scopeId
            assertNotNull(live.runtime.rpcCoordinator.subscriptionIdForScope(ENV, scope))
            live.runtime.rpcCoordinator.bindSubscriptionId(ENV, scope, "sub-after-reconnect")
            vcsStatus("sub-after-reconnect", revision = 1, refName = "feat/two")
            settle()
            assertNotNull("${texts()}", find("feat/two"))
        }
        assertTrue("closing unsubscribes the replayed one: ${bridge.unsubscribedIds}", "sub-after-reconnect" in bridge.unsubscribedIds)
    }

    @Test
    fun a14_subscriptionsDecodeRemoteThreadIdsAndJsonNullBranches() {
        assertEquals("node-2" to "thr-9", decodeGitSubscriptionThread(ENV, "goat2-remote:node-2:thr-9"))
        assertEquals(ENV to THREAD, decodeGitSubscriptionThread(ENV, THREAD))
        val detached = GitStatusParser.parse(JSONObject(gitStatus(refName = null)).getJSONObject("gitStatus"))
        assertNull(detached.refName)
    }

    @Test
    fun a14_twoSheetsOnOneFolderKeepTheirOwnSubscriptions() {
        answer("git_status") { gitStatus(refName = "main") }
        val topic = "subscribe_vcs_branch"
        mount(navigator(), { GitOverviewDestination(GoatRoute.GitOverview(ref), client) }) {
            val overview = liveSubId(topic)
            mount(navigator(), { GitBranchesDestination(GoatRoute.GitBranches(ref), client) }) {
                assertTrue("$overview is shared", liveSubId(topic) != overview)
            }
            assertTrue("closing Branches leaves the overview's watch", overview !in bridge.unsubscribedIds)
        }
    }

    // A-16 -----------------------------------------------------------------------------------------------------------

    @Test
    fun a16_branchSheetHidesTheDeleteThatPhonesAreRefused() {
        answer("git_status") { gitStatus(refName = "main") }
        answer("list_refs") {
            """{"listRefs":{"isRepo":true,"hasPrimaryRemote":true,"nextCursor":null,"totalCount":2,"refs":[
                {"name":"main","current":true,"isDefault":true},{"name":"feat/old","current":false,"isDefault":false}]}}"""
        }
        mount(navigator(), { GitBranchesDestination(GoatRoute.GitBranches(ref), client) }) {
            assertNotNull(find("feat/old"))
            assertNull("git_delete_branch is refused from phones", find("Delete feat/old"))
        }
    }

    // A-22 -----------------------------------------------------------------------------------------------------------

    @Test
    fun a22_pullRequestDetailOpensEveryForgeControl() {
        answerPullRequest()
        val nav = navigator()
        val route = GoatRoute.PullRequest(ENV, "proj-goat", "goat-si/goat", 700)
        nav.push(route)
        mount(nav, { nav.registry.Content(route) }) {
            click("More actions")
            click("Manage")

            click("Base branch")
            click("release")
            click("Change base")
            val update = sent("pull_request_update").single().getJSONObject("input")
            assertEquals("release", update.getString("baseRefName"))

            click("Assignees")
            click("jun")
            val assignees = sent("pull_request_set_assignees").single().getJSONObject("input")
            assertEquals("jun", assignees.getJSONArray("assignees").getString(0))
            assertEquals(true, assignees.getBoolean("assigned"))
            click("Back")

            click("Milestone")
            click("Beta .21")
            assertEquals(21, sent("pull_request_set_milestone").single().getJSONObject("input").getInt("milestone"))
            click("Back")

            click("Deployments")
            assertNotNull(find("preview"))
            click("Back")

            click("Check logs")
            click("unit")
            assertEquals(CHECK_URL, sent("pull_request_check_log").single().getString("checkUrl"))
            assertNotNull(find("2 tests failed"))
        }
    }

    // Fixtures -------------------------------------------------------------------------------------------------------

    @Test
    fun a22_aFailedWriteShowsTheHostsReasonAndReadsAgain() {
        answerPullRequest()
        refuse("pull_request_set_assignees", "forbidden", "jun cannot be assigned")
        val nav = navigator()
        val route = GoatRoute.PullRequest(ENV, "proj-goat", "goat-si/goat", 700)
        nav.push(route)
        mount(nav, { nav.registry.Content(route) }) {
            click("More actions")
            click("Manage")
            click("Assignees")
            click("jun")
            assertTrue("${texts()}", texts().any { "jun cannot be assigned" in it })
            assertNull("the refused person is not marked", find("Assigned"))
            assertEquals("the list is read again", 2, sent("pull_request_assignee_candidates").size)
        }
    }

    // Fixtures -------------------------------------------------------------------------------------------------------

    private fun hunks(old: String, new: String): List<DiffHunkItem> = LiveGoatCoreClientDevParsers.parseDiffFileDetail(
        JSONObject().put("contents", JSONObject().put("oldContents", old).put("newContents", new)).toString(), "a.txt",
    ).hunks

    private fun patches(old: String, new: String): List<String> =
        hunks(old, new).map { (GitHunkPatchBuilder.build("a.txt", it, old, new) as GitHunkPatch.Ready).patch }

    private fun git(dir: File, patch: String, vararg options: String) {
        val process = ProcessBuilder(listOf("git", "apply", "--whitespace=nowarn", *options, "-"))
            .directory(dir).redirectErrorStream(true).start()
        process.outputStream.use { it.write(patch.toByteArray()) }
        val output = process.inputStream.bufferedReader().readText()
        assertEquals("git apply ${options.toList()}: $output\n$patch", 0, process.waitFor())
    }

    private fun frame(json: String) = bridge.emitInboundFrame(ENV, SOCKET, json)

    private fun answer(method: String, body: (JSONObject) -> String) {
        answers[method] = { true to body(it) }
    }

    /** Refuses [method] with the code and message the shared client passes on from the host's error. */
    private fun refuse(method: String, code: String, message: String) {
        answers.remove(method)
        bridge.rpcResponder = { rpc ->
            if (rpc.method != method) {
                answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: (true to "{}")
            } else {
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV, requestId = rpc.requestId,
                        method = method, ok = false, errorCodeText = code, errorMessage = message, revision = 1L,
                    ),
                )
                false to "{}"
            }
        }
    }

    private fun sent(method: String): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    /** The id FakeNativeClientBridge hands out for the latest subscription to [topic]. */
    private fun liveSubId(topic: String): String = "sub-" + bridge.sentSubscriptions.last { it.topic == topic }.scopeId

    private fun vcsStatus(subId: String, revision: Int, refName: String) {
        val status = JSONObject(gitStatus(refName = refName)).getJSONObject("gitStatus")
        frame(
            JSONObject().put("type", "vcs_status_changed").put("subId", subId).put("cwd", CWD)
                .put("revision", revision).put("updateKind", "local").put("status", status).toString(),
        )
        idle()
    }

    /** The wire shape of goat2_contracts GitStatusResult: it names no folder of its own (no cwd). */
    private fun gitStatus(isRepo: Boolean = true, refName: String? = "main"): String = JSONObject().put(
        "gitStatus",
        JSONObject().put("isRepo", isRepo).put("hasPrimaryRemote", isRepo).put("isDefaultRef", false)
            .put("refName", if (isRepo) refName else JSONObject.NULL).put("hasUpstream", isRepo)
            .put("aheadCount", 0).put("behindCount", 0).put("hasWorkingTreeChanges", false)
            .put("workingTree", JSONObject().put("rootPath", CWD).put("files", JSONArray()).put("insertions", 0).put("deletions", 0))
            .put("pr", JSONObject.NULL),
    ).toString()

    private fun answerDiff(old: String, new: String) {
        answer("vcs_diff") {
            """{"diff":{"from":"aaa","to":"bbb","files":[{"path":"a.txt","changeType":"change","additions":1,"deletions":1}]}}"""
        }
        answer("vcs_diff_file_contents") {
            JSONObject().put("contents", JSONObject().put("oldContents", old).put("newContents", new)).toString()
        }
    }

    private fun answerPullRequest() {
        val permissions = """"capabilities":{"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":true,
            "edit":{"changeRequest":true,"comment":true}},
            "viewerPermissions":{"actions":[],"comment":true,"resolve":true,"verdicts":[],"requestReviewers":true,"editChangeRequest":true}"""
        answer("pull_request_get") {
            """{"pullRequestDetail":{"summary":{"host":"github.com","repository":"goat-si/goat","number":700,"title":"Wire it",
                "url":"https://github.com/goat-si/goat/pull/700","state":"open","baseBranch":"goat2","headBranch":"feat"},
                "body":"","checks":[{"name":"unit","status":"failure","url":"$CHECK_URL"}],$permissions}}"""
        }
        answer("pull_request_capabilities") { """{"pullRequestCapabilities":{$permissions}}""" }
        answer("pull_request_base_candidates") { """{"pullRequestBaseCandidates":["goat2","release"]}""" }
        answer("pull_request_assignee_candidates") {
            """{"pullRequestAssigneeCandidates":{"truncated":false,"candidates":[{"id":"1","login":"jun","isAssigned":false}]}}"""
        }
        answer("pull_request_milestone_candidates") {
            """{"pullRequestMilestoneCandidates":{"truncated":false,"candidates":[{"number":21,"title":"Beta .21","isCurrent":false}]}}"""
        }
        answer("pull_request_deployments") {
            """{"pullRequestDeployments":{"deployments":[{"id":1,"environment":"preview","state":"success","environmentUrl":"https://p.example"}]}}"""
        }
        answer("pull_request_check_log") { """{"pullRequestCheckLog":{"log":"2 tests failed","detail":null}}""" }
    }

    private fun thread() = ThreadSummary(
        id = "$ENV::$THREAD", title = "Lane", projectName = "goat", environmentName = "Mac Studio",
        updatedRelativeLabel = "now", environmentId = ENV, threadCwd = CWD, workspaceRoot = CWD,
    )

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            registerPullRequestDestinations(client, ThreadDraftStore())
            GoatRouteName.entries.filterNot(::isRegistered).forEach { register(it) {} }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))

    /** Draws [content] on a manual frame clock: an open Compose menu asks for frames forever. */
    private fun mount(nav: GoatNavigator, content: @Composable () -> Unit, verify: Screen.() -> Unit) {
        val host = McpAppTestComposeHost()
        try {
            host.setContent {
                CompositionLocalProvider(LocalGoatNavigator provides nav) { GoatNativeTheme { content() } }
            }
            val screen = Screen(host)
            screen.settle()
            screen.verify()
        } finally {
            host.dispose()
        }
    }

    /** Finds and clicks nodes in every attached window, menus and sheets included. */
    private inner class Screen(private val host: McpAppTestComposeHost) {
        @OptIn(ExperimentalComposeUiApi::class)
        fun settle() = repeat(5) {
            host.pumpFrames(12)
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(60))
            windows().flatMap(::roots).forEach { (it as? ViewRootForTest)?.measureAndLayoutForTest() }
        }

        private fun roots(view: View): List<RootForTest> = when (view) {
            is RootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
            else -> emptyList()
        }

        @Suppress("UNCHECKED_CAST")
        private fun windows(): List<View> {
            val global = Class.forName("android.view.WindowManagerGlobal")
            val instance = global.getMethod("getInstance").invoke(null)
            return (global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>).toList()
        }

        private fun nodes(): List<SemanticsNode> {
            fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
            return windows().asReversed().flatMap(::roots).flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
        }

        /** The front-most node whose text or content description is exactly [label]. */
        fun find(label: String): SemanticsNode? = nodes().firstOrNull { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
                label in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }

        fun click(label: String) {
            var node = find(label) ?: throw AssertionError("No node '$label'. Visible: ${visible()}")
            while (node.config.getOrNull(SemanticsActions.OnClick) == null) {
                node = node.parent ?: throw AssertionError("'$label' is not clickable")
            }
            node.config[SemanticsActions.OnClick].action!!.invoke()
            settle()
        }

        fun texts(): List<String> = visible()

        /** Types into the field labelled [label]. */
        fun type(label: String, text: String) {
            var node = find(label) ?: throw AssertionError("No field '$label'. Visible: ${visible()}")
            while (node.config.getOrNull(SemanticsActions.SetText) == null) {
                node = node.parent ?: throw AssertionError("'$label' is not a field")
            }
            node.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
            settle()
        }

        private fun visible(): List<String> =
            nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { text -> text.text } }.distinct()
    }

    private companion object {
        const val ENV = "env-hub"
        const val SOCKET = "sock-1"
        const val THREAD = "thr-1"
        const val CWD = "/work/goat"
        const val CHECK_URL = "https://github.com/goat-si/goat/actions/runs/1/job/2"
    }
}
