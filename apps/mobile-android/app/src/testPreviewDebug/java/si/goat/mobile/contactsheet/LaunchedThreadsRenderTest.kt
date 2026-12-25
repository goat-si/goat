package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.RustExternalJob
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.launched.CoordinatorCounts
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.ExternalJobLists
import si.goat.mobile.features.threads.launched.FakeComputers
import si.goat.mobile.features.threads.launched.LaunchedGroupPage
import si.goat.mobile.features.threads.launched.LaunchedGroupSource
import si.goat.mobile.features.threads.launched.LaunchedThread
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.PastJobs
import si.goat.mobile.features.threads.launched.PastJobsPage
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

private const val STUDIO = "env_studio"
private const val MINUTE = 60_000L

/** The list with a job, a coordinator and the line of past jobs, and the sheet behind each. PNG files go to build/outputs/launched-threads/. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LaunchedThreadsRenderTest {
    private val now = System.currentTimeMillis()
    private val scope = CoroutineScope(UnconfinedTestDispatcher())

    @After
    fun tearDown() {
        scope.cancel()
        RuntimeEnvironment.setFontScale(1f)
        ShadowTrace.reset()
    }

    private fun thread(
        id: String, title: String, minutes: Long, status: ThreadListStatus = ThreadListStatus.READY, unread: Boolean = false, by: String? = null,
        provider: String = "codex",
    ) = LaunchedThread(
        ThreadSummary(
            "$STUDIO::$id", title, "goat", "Studio", if (minutes < 60) "${minutes}m" else "${minutes / 60}h", environmentId = STUDIO, updatedEpochMs = now - minutes * MINUTE, threadStatus = status,
            isRunning = status == ThreadListStatus.WORKING, unreadCount = if (unread) 1 else 0, providerId = provider,
            activeRunStartedAtMs = if (status == ThreadListStatus.WORKING) now - minutes * MINUTE else null,
        ),
        ThreadListItemMetadata(
            "$STUDIO::$id", STUDIO, status = status, hasUnseenCompletion = unread, launchedByThreadId = by, launchedByEnvironmentId = by?.let { STUDIO },
            launchedByKind = by?.let { "launch" }, hasActiveRun = status == ThreadListStatus.WORKING,
        ),
        sequence = 1L,
    )

    private val listed = listOf(
        thread("lead", "Rebuild the storefront", 4, ThreadListStatus.WORKING),
        thread("w1", "Move the cart to the new layout", 3, ThreadListStatus.WORKING, by = "lead"),
        thread("w2", "Write tests for the checkout", 7, ThreadListStatus.WORKING, by = "lead", provider = "claude"),
        thread("w3", "Load the product list in pages", 12, ThreadListStatus.WORKING, by = "lead"),
        thread("help", "Help pages for returns", 26, unread = true, provider = "claude"),
        thread("sale", "Ideas for the summer sale", 55),
        thread("photos", "Photo sizes on the product page", 130),
    )
    private val finished = List(25) { index ->
        thread(
            "old-$index", listOf("Sort the size filter", "Fix the back button in the cart", "Shorten the address form", "Check the texts in German", "Remove the old banner")[index % 5] +
                " (" + (index + 1) + ")",
            90L + index * 17, unread = index % 4 == 0,
        )
    }

    private fun job(id: String, title: String, client: String, minutes: Long, status: RustJobStatus, counts: RustGroupCounts) = ExternalJobItem(
        STUDIO, RustExternalJob(id, title, client, "other", null, null, java.time.Instant.ofEpochMilli(now - minutes * MINUTE).toString(), status, counts, failed = 0, unavailable = 0),
    )
    private val job = job("job-1", "Prepare the spring release", "Desk Assistant", 2, RustJobStatus.NEEDS_YOU, RustGroupCounts(total = 48, running = 3, needsYou = 1, unread = 2))
    private val pastJobs = listOf(
        job("past-1", "Clean up the product photos", "Desk Assistant", 300, RustJobStatus.DONE, RustGroupCounts(total = 8, unread = 1)),
        job("past-2", "Compare the delivery services", "Desk Assistant", 1_500, RustJobStatus.DONE, RustGroupCounts(total = 12)),
        job("past-3", "Translate the size guide", "Night Runner", 3_100, RustJobStatus.DONE, RustGroupCounts(total = 1)),
        job("past-4", "Check every link in the newsletter and in all the pages it points to", "Night Runner", 4_600, RustJobStatus.DONE, RustGroupCounts(total = 31)),
    )

    private fun jobDetail(id: String): String {
        val shown = (pastJobs + job).first { it.job.jobId == id }.job
        fun card(id: String, title: String, status: String, minutes: Long, asks: Boolean = false, unread: Boolean = false) = JSONObject().put("id", id).put("title", title)
            .put("status", status).put("unread", unread).put("needsYou", if (asks) JSONObject().put("kind", "approval") else JSONObject.NULL)
            .put("updatedAt", java.time.Instant.ofEpochMilli(now - minutes * MINUTE).toString())
        val header = JSONObject().put("jobId", id).put("title", shown.title).put("originClient", JSONObject().put("label", shown.clientLabel).put("kind", "other"))
            .put("updatedAt", shown.updatedAt).put("totalThreads", shown.counts.total).put("runningThreads", shown.counts.running)
            .put("needsYouThreads", shown.counts.needsYou).put("failedThreads", 0).put("unreadThreads", shown.counts.unread)
        fun pr(number: Int, title: String, state: String) = JSONObject().put("threadId", "j1").put(
            "pullRequest", JSONObject().put("number", number).put("url", "https://example.test/pull/$number").put("state", state).put("title", title).put("isDraft", false),
        )
        val isPast = id != job.job.jobId
        return JSONObject().put("job", header).put(
            "activeThreads",
            if (isPast) JSONArray() else JSONArray().put(card("ask", "Publish the release notes", "waiting", 2, asks = true))
                .put(card("j1", "Update the price list", "running", 5)).put(card("j2", "Test the discount codes", "running", 6)),
        ).put(
            "completedThreads",
            JSONArray().put(card("d1", "Collect the changes since winter", "idle", 30, unread = true)).put(card("d2", "Draw the new banner", "idle", 48, unread = !isPast))
                .put(card("d3", "Check the opening hours", "idle", 95)),
        ).put("completedNextCursor", JSONObject.NULL)
            .put("pullRequests", if (isPast) JSONArray() else JSONArray().put(pr(482, "Add the spring collection", "open")).put(pr(479, "Remove the winter banner", "merged")))
            .put("artifacts", if (isPast) JSONArray() else JSONArray().put(JSONObject().put("artifactId", "a1").put("title", "Release checklist").put("kind", "html"))).toString()
    }

    private val computers: LaunchedThreadsClient = object : LaunchedThreadsClient by FakeComputers(emptyList()) {
        override val groupCounts = MutableStateFlow(mapOf("$STUDIO::lead" to CoordinatorCounts(RustGroupCounts(total = 1475, running = 13, unread = 42))))
        override val externalJobs = MutableStateFlow(ExternalJobLists(active = listOf(job), past = listOf(PastJobs(STUDIO, 4))))
        override fun groupSources(coordinatorId: String) = listOf(LaunchedGroupSource(STUDIO, null, "g", "lead", 1475))
        override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?) = CoreValueResult.Success(LaunchedGroupPage(finished, null, 0))
        override suspend fun loadExternalJob(environmentId: String, paramsJson: String) = CoreValueResult.Success(jobDetail(JSONObject(paramsJson).getString("jobId")))
        override suspend fun loadPastJobs(environmentId: String, before: String?) = CoreValueResult.Success(PastJobsPage(pastJobs, null))
        override fun launchedThreads(environmentId: String, cards: List<String>) = cards.map { text ->
            val card = JSONObject(text)
            val status = if (!card.isNull("needsYou")) ThreadListStatus.APPROVAL else if (card.getString("status") == "running") ThreadListStatus.WORKING else ThreadListStatus.READY
            thread(card.getString("id"), card.getString("title"), (now - java.time.Instant.parse(card.getString("updatedAt")).toEpochMilli()) / MINUTE, status, card.getBoolean("unread"))
        }
    }

    private inner class Client(list: List<LaunchedThread> = listed, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, ThreadsListClient by base, InboxQueueClient {
        val answers = mutableListOf<String>()
        override val workspace = MutableStateFlow(
            base.workspace.value.copy(
                isOffline = false, isLoading = false, threads = list.map { it.thread }, bots = emptyList(), inboxItems = emptyList(),
                hosts = listOf(HostConnectionSummary(STUDIO, "Studio", ConnectionRouteKind.PEN_RELAY, "", isActive = true, isOnline = true)),
            ),
        )
        override val threadsListMetadata = MutableStateFlow(list.associate { it.thread.id to it.metadata!! })
        override val pendingThreadDrafts = MutableStateFlow(emptyList<PendingThreadDraft>())
        override val launchedThreads = MutableStateFlow(computers)
        override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = CoreValueResult.Success(ThreadsIndexPageResult(emptyList()))
        override val inboxQueue = MutableStateFlow(
            InboxQueueSnapshot(
                items = listOf(
                    InboxQueueItem(
                        "i1", InboxQueueKind.APPROVAL, STUDIO, "Studio", "Publish the release notes", "Run a command", STUDIO, "req-1", "ask",
                        detail = "publish release-notes --to customers", canOperate = true, responseCapability = InboxResponseCapability.LIVE,
                        approvalOptions = listOf(InboxApprovalOption("accept", "Approve"), InboxApprovalOption("decline", "Decline")),
                    ),
                ),
            ),
        )
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult = CoreActionResult.Accepted.also { answers += ref.requestId + ":" + decision }
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult = CoreActionResult.Accepted
    }

    private fun onPhone(look: String, dark: Boolean, client: Client = Client(), body: (ComposeWindowDriver, (String) -> Unit) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val model = ThreadsViewModel(
            client, scope, FleetSelectionStore(InMemoryFleetKeyValueStore()), filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
            computeDispatcher = UnconfinedTestDispatcher(),
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {}; register(GoatRouteName.ArtifactViewer) {} })
        val host = DeterministicComposeHost(controller.get()) {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}, viewModel = model)
                }
            }
        }
        val ui = ComposeWindowDriver(host.clock)
        try {
            ui.settle()
            body(ui) { name ->
                val metrics = Resources.getSystem().displayMetrics
                ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/launched-threads/$name-$look.png"))
                ShadowTrace.reset()
            }
        } finally {
            host.dispose()
            controller.pause().stop().destroy()
        }
    }

    private fun capture(look: String, dark: Boolean, line: String, all: String, close: String, past: String) = onPhone(look, dark) { ui, save ->
        ui.assertShows(line)
        ui.assertShows(past)
        save("1-list")
        ui.clickContaining(line)
        ui.assertShows("Move the cart to the new layout")
        save("2-thread-sheet-running")
        val top = ui.topOf(all)
        ui.click(all)
        ui.assertShows("Sort the size filter (1)")
        assertEquals("The sheet keeps its size for every filter", top, ui.topOf(all), 0f)
        save("2-thread-sheet-all")
        ui.click(close)
        ui.clickContaining("Prepare the spring release")
        ui.assertShows("publish release-notes --to customers")
        save("3-job-sheet")
        ui.click(close)
        ui.clickContaining(past)
        ui.assertShows("Translate the size guide")
        save("4-past-jobs")
    }

    @Test
    fun listAndSheetsInLight() = capture("light", dark = false, "1,475 threads", "All", "Close", "4 past jobs")

    @Test
    fun listAndSheetsInDark() = capture("dark", dark = true, "1,475 threads", "All", "Close", "4 past jobs")

    @Test
    fun listAndSheetsInKoreanWithLargeText() {
        RuntimeEnvironment.setQualifiers("+ko")
        RuntimeEnvironment.setFontScale(1.6f)
        capture("korean-large", dark = false, "스레드 1,475개", "전체", "닫기", "지난 작업 4개")
    }

    @Test
    fun aRequestIsAnsweredInTheJobSheet() {
        val client = Client()
        onPhone("answer", dark = false, client) { ui, _ ->
            ui.clickContaining("Prepare the spring release")
            ui.assertShows("Approve")
            ui.click("Approve")
            assertEquals(listOf("req-1:accept"), client.answers)
        }
    }

    @Test
    fun aChipSaysWhatItIsAndShowsOnlyTheNumber() = onPhone("chips", dark = false) { ui, _ ->
        ui.clickContaining("Prepare the spring release")
        ui.assertShows("#482 pull request open, Add the spring collection")
        ui.assertShows("#479 pull request merged, Remove the winter banner")
        ui.assertShows("Release checklist")
        val shown = ui.rootViews().size
        assertEquals("The sheet is open once", 2, shown)
    }

    /** The threads that "Move the cart to the new layout" started itself open in the same place as the sheet they were opened from. */
    @Test
    fun aGroupInsideAGroupThatIsSwipedAwayShowsTheOneBelow() {
        val list = listed + List(3) { thread("cart-$it", "Cart step " + (it + 1), 5, ThreadListStatus.WORKING, by = "w1") }
        onPhone("nested", dark = false, Client(list)) { ui, _ ->
            ui.clickContaining("1,475 threads")
            val top = ui.topOf("Running")
            ui.clickContaining("3 threads")
            ui.assertShows("Cart step 1")
            ui.dismissTopmost()
            ui.assertShows("Write tests for the checkout")
            assertEquals("The sheet below is back at its place", top, ui.topOf("Running"), 0f)
        }
    }

    @Test
    fun aPastJobClosesBackToThePastJobsAlsoWhenItWasSwipedAway() = onPhone("past", dark = false) { ui, _ ->
        ui.clickContaining("4 past jobs")
        repeat(2) { index ->
            ui.clickContaining("Clean up the product photos")
            ui.assertShows("Collect the changes since winter")
            if (index == 0) ui.click("Close") else ui.dismissTopmost()
            ui.assertShows("Compare the delivery services")
            assertEquals("The list of past jobs is visible again", true, ui.topOf("Past jobs") in 0f..600f)
        }
        ui.click("Close")
        ui.assertAbsent("Compare the delivery services")
    }
}
