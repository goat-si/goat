package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotFilePreview
import si.goat.mobile.features.bots.chat.GoatBotFilesListingResult
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotLibraryFile
import si.goat.mobile.features.bots.chat.GoatBotOnScreenEffect
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.devtools.mcpapp.openExternalHttpLink
import si.goat.mobile.features.git.openPullRequestRoute
import si.goat.mobile.features.prs.data.PullRequestAnchor
import si.goat.mobile.features.prs.data.PullRequestAnchorRequests
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.detail.ComposerCopy
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef

/** Android Beta .25: what the lanes left to be joined, through the parts the app really runs. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta25IntegrationWiringTest {
    @After
    fun tearDown() {
        PullRequestAnchorRequests.pending.value.keys.forEach(PullRequestAnchorRequests::done)
    }

    // ---- A6 and A8: the client of the app passes every call of a bot chat on ----

    private class RecordingBotService(private val preview: PreviewGoatBotFullService = PreviewGoatBotFullService()) : GoatBotFullService by preview {
        val calls = mutableListOf<String>()
        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> { calls += "loadSnapshot"; return preview.loadSnapshot() }
        override suspend fun refreshSnapshot(): M4CResult<GoatBotFullSnapshot> { calls += "refreshSnapshot"; return preview.loadSnapshot() }
        override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot { calls += "loadSavedSnapshot"; return GoatBotFullFixtures.snapshot() }
        override suspend fun renameChatTab(threadId: String, title: String): M4CResult<GoatBotFullSnapshot> { calls += "rename $threadId $title"; return preview.loadSnapshot() }
        override suspend fun answerQuestionFreeform(messageId: String, text: String): M4CResult<GoatBotFullSnapshot> { calls += "answer $messageId $text"; return preview.loadSnapshot() }
        override suspend fun markVisited(threadId: String, visitedAtMillis: Long) { calls += "visited $threadId $visitedAtMillis" }
        override suspend fun loadBotFiles(): M4CResult<GoatBotFilesListingResult> { calls += "files"; return preview.loadBotFiles() }
        override suspend fun readBotFilePreview(file: GoatBotLibraryFile): M4CResult<GoatBotFilePreview> { calls += "read ${file.relativePath}"; return preview.readBotFilePreview(file) }
    }

    @Test
    fun a8_theClientOfTheAppPassesEveryCallOfABotChatOn() = runTest {
        val real = RecordingBotService()
        val file = GoatBotFullFixtures.snapshot().libraryFiles.first()
        val core = object : GoatCoreClient by PreviewGoatCoreClient() {
            override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = real
        }
        val gated = CutoverGatedGoatCoreClient(
            PenChannel.DEV, MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData), { core }, backgroundScope, UnconfinedTestDispatcher(testScheduler),
        ).goatBotFull("goat", "env")
        suspend fun reaches(call: String, block: suspend () -> Any?) {
            real.calls.clear()
            val answer = block()
            assertEquals(listOf(call), real.calls)
            assertFalse("$call: $answer", answer is M4CResult.Failure)
        }
        reaches("refreshSnapshot") { gated.refreshSnapshot() }
        reaches("rename t1 Plans") { gated.renameChatTab("t1", "Plans") }
        reaches("answer m1 Tomorrow") { gated.answerQuestionFreeform("m1", "Tomorrow") }
        reaches("files") { gated.loadBotFiles() }
        reaches("read ${file.relativePath}") { gated.readBotFilePreview(file) }
        reaches("visited t1 42") { gated.markVisited("t1", 42L) }
        reaches("loadSavedSnapshot") { requireNotNull(gated.loadSavedSnapshot()) }
    }

    // ---- A7: a bot chat that slides out does not end the live updates of the one that slid in ----

    @Test
    fun a7_everyBotChatPageHoldsItsThreadItself() {
        val inside = mutableListOf<Any>()
        val presence = object : ClientPresenceClient {
            override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) = error("A page says who it is")
            override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) = error("A page says who it is")
            override fun enterThread(environmentId: String, rawThreadId: String, screen: Any) { assertEquals("env" to "t1", environmentId to rawThreadId); inside += screen }
            override fun leaveThread(environmentId: String, rawThreadId: String, screen: Any) { assertTrue("It leaves with the token it entered with", inside.remove(screen)) }
        }
        var oldPage by mutableStateOf(true)
        val ui = Beta25TestScreen {
            if (oldPage) GoatBotOnScreenEffect(visible = true, environmentId = "env", threadId = "t1", presenceClient = presence, resumed = true)
            GoatBotOnScreenEffect(visible = true, environmentId = "env", threadId = "t1", presenceClient = presence, resumed = true)
        }
        try {
            assertEquals("Each page has a token of its own", 2, inside.toSet().size)
            oldPage = false
            ui.settle()
            assertEquals("The new page still holds the thread", 1, inside.size)
        } finally {
            ui.close()
        }
        assertEquals(emptyList<Any>(), inside)
    }

    // ---- A2 and A3: a link to a place in a pull request ----

    private val link = "https://git.example.com/team/app/pull/7"
    private fun linked(place: String = "") = GoatRoute.PullRequest("env", "p1", "team/app", 7, host = "git.example.com", navigationUrl = link + place)
    private fun navigator() = GoatNavigator(
        GoatNavigationState(), GoatDestinationRegistry().apply { GoatRouteName.entries.forEach { name -> register(name) {} } },
    )
    private fun pending() = PullRequestAnchorRequests.pending.value

    @Test
    fun a21_theHostOfALinkReachesThePullRequestScreen() {
        val target = PullRequestTarget.of(linked())
        assertEquals("git.example.com", target.host)
        assertEquals("git.example.com", target.ref.host)
        assertEquals("The way back to the route keeps it", target, PullRequestTarget.of(PullRequestRoutes.pullRequest(target)))
    }

    @Test
    fun a21_aLinkAsksForItsPlaceOnTheRouteThatOpens() {
        val nav = navigator()
        assertTrue(nav.openPullRequestRoute(linked("/files")))
        assertEquals(mapOf(nav.topRoute to PullRequestAnchor.Code()), pending())
    }

    @Test
    fun a21_aLinkIntoTheOpenPullRequestMovesThereInsteadOfOpeningItAgain() {
        val nav = navigator()
        val fromAList = GoatRoute.PullRequest("env", "p1", "team/app", 7)
        nav.push(fromAList)
        assertTrue(nav.openPullRequestRoute(linked("#issuecomment-9")))
        assertEquals(listOf<GoatRoute>(fromAList), nav.stack.map { it.route })
        assertEquals(mapOf(fromAList to PullRequestAnchor.Timeline("issuecomment-9")), pending())
        assertTrue(nav.openPullRequestRoute(linked().copy(number = 8)))
        assertEquals("Another pull request opens", 2, nav.stack.size)
    }

    @Test
    fun a21_aLinkFromTheGitSheetTakesItsPlace() {
        val nav = navigator()
        nav.push(GoatRoute.GitOverview(GoatThreadRef("env", "t1")))
        assertTrue(nav.openPullRequestRoute(linked("/commits")))
        assertEquals(listOf<GoatRoute>(linked("/commits")), nav.stack.map { it.route })
        assertEquals(mapOf(linked("/commits") to PullRequestAnchor.Commits), pending())
    }

    // ---- A2 and secrets (#7095): a waiting message with a mention and a key ----

    @Test
    fun aWaitingMessageKeepsItsMentionAndItsKeysWhenItIsEdited() {
        val mention = "[Fix login](goat-thread://v1/thr-9)"
        val saved = mutableListOf<String>()
        var isRefused = true
        val waiting = OutboxMessageItem(id = "q1", threadId = "env::t1", text = "Look at this $mention [secret:API_KEY]", status = OutboxStatus.QUEUED)
        val ui = Beta25TestScreen {
            GoatNativeTheme {
                ThreadQueueStrip(
                    queuedItems = listOf(waiting), threadKey = "env::t1", initialExpanded = true, onEdit = { _, text -> saved += text },
                    prepareEdit = { text -> text.takeUnless { isRefused } }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = {},
                )
            }
        }
        try {
            ui.click(ComposerCopy.editQueuedPlaceholder())
            assertTrue("The field shows only the words: " + ui.texts(), ui.texts().none { "goat-thread" in it || "[secret:" in it })
            assertTrue(ui.has("Fix login") && ui.has("Secret API_KEY"))
            val key = "ghp_" + "a1B2".repeat(9)
            ui.moveCaret("Look at this".length)
            ui.typeAtCaret(" with $key")
            assertTrue("The key is taken out: " + ui.texts(), ui.texts().none { key in it })
            ui.click(ComposerCopy.saveLabel())
            assertTrue("A refused edit stays in the field: " + ui.texts(), saved.isEmpty() && ui.texts().any { it.startsWith("Look at this with") })
            isRefused = false
            ui.click(ComposerCopy.saveLabel())
            val text = saved.single()
            assertFalse(text, key in text)
            assertTrue(text, text.startsWith("Look at this with") && mention in text && "[secret:API_KEY]" in text)
            assertEquals("The new key goes by its name: $text", 2, Regex("\\[secret:[A-Z_]+]").findAll(text).count())
        } finally {
            ui.close()
        }
    }

    // ---- A7: an MCP app card cannot open pairing either ----

    @Test
    fun a7_anMcpAppCannotOpenPairing() {
        val context = RuntimeEnvironment.getApplication()
        for (address in listOf("https://goat.si/pair", "http://goat.si/pair", "https://app.trygoat.ai/threads/env-1/t2/git-confirm?confirmAction=push")) {
            assertFalse(address, openExternalHttpLink(context, address))
            assertNull(address, shadowOf(context).nextStartedActivity)
        }
        assertTrue(openExternalHttpLink(context, "https://goat.si/blog"))
        assertEquals("https://goat.si/blog", shadowOf(context).nextStartedActivity?.dataString)
    }
}
