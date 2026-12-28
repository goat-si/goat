package si.goat.mobile.crash

import android.app.Application
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.LiveBotChatTabRecord
import si.goat.mobile.features.bots.LiveBotProfile
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.issues.IssueListItem
import si.goat.mobile.features.issues.IssueSearchPage
import si.goat.mobile.features.issues.IssueState
import si.goat.mobile.features.issues.IssuesHostCalls
import si.goat.mobile.features.issues.IssuesViewModel
import si.goat.mobile.features.prs.LivePullRequestWorkflowParsers
import si.goat.mobile.features.prs.activity.ActivityFilter
import si.goat.mobile.features.prs.activity.buildTimelineRows
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.files.PullRequestDiffPage
import si.goat.mobile.features.prs.files.PullRequestParsedDiff
import si.goat.mobile.features.prs.files.combinePullRequestDiffPages
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Parsers
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardPlanEditor
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.parseDirectoryBrowse
import si.goat.mobile.preview.PreviewGoatCoreClient

/** A lazy list ends the app when two entries have one key. What a computer sends twice is on the list once. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class RepeatedListEntriesTest {
    private fun json(text: String) = JSONObject(text)

    @Test
    fun chatTabsOfABotKeepEveryChatUnderAnIdOfItsOwn() {
        val profile = LiveBotProfile(
            BotRosterEntry("goat", "GOAT", isMain = true), "main", null,
            listOf(LiveBotChatTabRecord("t1", "A", "thread-a"), LiveBotChatTabRecord("t1", "B", "thread-b"), LiveBotChatTabRecord("main", "C", "thread-c")),
        )
        val tabs = RustWave2BotSessionAdapter.projectOpenTabs(profile)
        assertEquals(listOf("main", "thread-a", "thread-b", "thread-c"), tabs.map { it.threadId })
        assertEquals(listOf("main", "t1", "thread-b", "thread-c"), tabs.map { it.tabId })
    }

    @Test
    fun foldersOfAComputer() {
        val answer = parseDirectoryBrowse("""{"parentPath":"/home","entries":[{"name":"a"},{"name":"a","fullPath":"/home/a"},"/home/b","/home/b"]}""", "/home")
        assertEquals(listOf("/home/a", "/home/b"), answer.entries.map { it.fullPath })
    }

    @Test
    fun branchesOnTheFirstPage() = runTest(UnconfinedTestDispatcher()) {
        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) =
                CoreValueResult.Success(NewTaskBranchPage(listOf(NewTaskBranch("main"), NewTaskBranch("main"), NewTaskBranch("main", isRemote = true)), null))
        }
        val store = NewTaskFlowStore()
        NewTaskDraftController(client, store, this).searchBranches("r1", NewTaskProjectRef("host-mac-lan", "goat"), "")
        assertEquals(listOf(false, true), store.get("r1").branchSearch?.branches?.map { it.isRemote })
    }

    @Test
    fun outcomesOfABoardPlan() = runTest(UnconfinedTestDispatcher()) {
        val plan = MobileWireBoardProjector.decodePlan(json("""{"outcomes":[{"id":"o1","text":"old"},{"id":"o2","text":"b"},{"id":"o1","text":"new"}]}"""))
        assertEquals(listOf("o1" to "new", "o2" to "b"), plan.outcomes.map { it.id to it.text })

        // The editor reads the plan through its client, which may have it from somewhere else.
        val repeated = BoardPlanView(outcomes = listOf(BoardOutcome("o1", "old", 0), BoardOutcome("o1", "new", 1)))
        val client = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(ThreadBoardClient::class.java)) { _, method, _ ->
            if (method.name == "readPlan") repeated else null
        } as ThreadBoardClient
        val editor = ThreadBoardPlanEditor("board", client, this) { "request" }
        editor.load()
        assertEquals(listOf("o1" to "new"), editor.state.value.outcomes.map { it.id to it.text })
    }

    @Test
    fun rowsOfPullRequestActivity() {
        fun thread(id: String) = PullRequestReviewThread(id, null, null, PullRequestDiffSide.RIGHT, isResolved = false, isOutdated = false, comments = emptyList())
        fun comment(id: String) = PullRequestComment(id, PullRequestCommentKind.ISSUE_COMMENT, null, "hi", "2026-12-01T00:00:00Z", null, null, null)
        val activity = PullRequestActivity(
            comments = listOf(comment("c1"), comment("c1")), commentCount = 2, commentsTruncated = false,
            reviewThreads = listOf(thread("t1")), commits = emptyList(), overviewThreads = listOf(thread("t1"), thread("t2")),
        )
        assertEquals(listOf("t1", "t2"), activity.conversationThreads.map { it.id })
        val keys = buildTimelineRows(activity, ActivityFilter(resolved = true)).map { it.key }
        assertEquals(keys.distinct(), keys)
        assertTrue("$keys", "comment:c1" in keys)
    }

    @Test
    fun runsJobsAndDeployments() {
        val runs = LivePullRequestWorkflowParsers.workflowRuns(
            json("""{"runs":[{"id":1},{"id":1}],"jobs":[{"id":5,"name":"a"},{"id":5,"name":"a"},{"name":"x"},{"name":"y"}],"workflows":[{"id":2,"inputs":[{"name":"v"},{"name":"v"}]},{"id":2}]}"""),
        )
        assertEquals(listOf(1L), runs.runs.map { it.id })
        assertEquals(listOf(5L), runs.jobs.map { it.id })
        assertEquals(listOf(listOf("v")), runs.workflows?.map { flow -> flow.inputs.map { it.name } })
        val deployments = LivePullRequestWorkflowParsers.deployments(
            json("""{"deployments":[{"id":3},{"id":3},{},{}],"pendingReviews":[{"runId":1,"environments":[{"id":7},{"id":7},{"id":8}]},{"runId":1,"environments":[{"id":8}]}]}"""),
        )
        assertEquals(listOf(3L), deployments.deployments.map { it.id })
        assertEquals(listOf(1L to 7L, 1L to 8L), deployments.pending.map { it.runId to it.environmentId })
    }

    @Test
    fun issuesOnTheFirstPageAndAfterIt() = runTest(UnconfinedTestDispatcher()) {
        fun issue(repository: String, number: Int) = IssueListItem("github.com", repository, number, "", "t", IssueState.OPEN)
        val pages = ArrayDeque(
            listOf(
                IssueSearchPage(listOf(issue("a", 1), issue("a", 1)), hasMore = true, incomplete = false, nextPage = 2),
                IssueSearchPage(listOf(issue("a", 1), issue("b", 1)), hasMore = false, incomplete = false),
            ),
        )
        val calls = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(IssuesHostCalls::class.java)) { _, method, _ ->
            if (method.name == "searchIssues") CoreValueResult.Success(pages.removeFirst()) else null
        } as IssuesHostCalls
        val model = IssuesViewModel(calls, "env", "/work", scope = this)
        model.loadIssues()
        assertEquals(listOf("a" to 1), model.uiState.value.items.map { it.repository to it.number })
        model.loadMoreIssues()
        assertEquals("Two repositories can have the same number", listOf("a" to 1, "b" to 1), model.uiState.value.items.map { it.repository to it.number })
    }

    @Test
    fun aFileOnTwoPagesOfADiff() {
        val patch = "diff --git a/x.kt b/x.kt\n--- a/x.kt\n+++ b/x.kt\n@@ -1 +1 @@\n-a\n+b\n"
        val pages = listOf(null, "2").map { PullRequestDiffPage(it, PullRequestDiffResult(patch, truncated = false, nextCursor = null)) }
        val diff = combinePullRequestDiffPages(pages, "pr", ChangeRequestTerminology.UNKNOWN) as PullRequestParsedDiff.Files
        assertEquals(listOf("x.kt"), diff.files.map { it.path })
        assertEquals(1, diff.fileCount)
    }

    @Test
    fun memorySearchAndHistory() {
        val hits = SettingsMemoryV2Parsers.parseSearchHits("""{"hits":[{"path":"a.md","excerpt":"x"},{"path":"a.md","excerpt":"x"},{"path":"a.md","excerpt":"y"}]}""")
        assertEquals("Another place in the same file stays", listOf("x", "y"), hits.map { it.excerpt })
        assertEquals(listOf("r1", "r2"), SettingsMemoryV2Parsers.parseHistoryRuns("""{"runs":[{"runId":"r1"},{"runId":"r1"},{"id":"r2"}]}""").map { it.runId })
    }

    @Test
    fun connectorsAndTheirApprovals() {
        val snapshot = LiveSettingsSuiteParsers.parseConnectorsSnapshot(
            json("""{"connectors":[{"id":"slack"},{"id":"slack"}],"pendingApprovals":[{"approvalId":"p1"},{"approvalId":"p1"}]}"""), null,
        )
        assertEquals(listOf("slack"), snapshot.connectors.map { it.id })
        assertEquals(listOf("p1"), snapshot.approvals.map { it.id })
    }

    @Test
    fun aReviewCommentThatIsAlsoInAThread() {
        val comments = LiveGoatCoreClientDevParsers.parseReviewComments(
            """{"comments":[{"id":"c1","body":"x"}],"reviewThreads":[{"path":"a.kt","line":7,"isResolved":true,"comments":[{"id":"c1","body":"x"}]}]}""", "a.kt",
        )
        assertEquals(listOf(Triple("c1", 7, true)), comments.map { Triple(it.commentId, it.line, it.resolved) })
    }
}
