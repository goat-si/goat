package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.Beta26Computer.Companion.AT
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.MINI
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.Beta26Computer.Companion.line
import si.goat.mobile.Beta26Computer.Companion.page
import si.goat.mobile.Beta26Computer.Companion.summary
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.secrets.SecretRequestFactsStore
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.settings.account.SettingsAccountDeleteForm
import si.goat.mobile.features.settings.account.SettingsAccountScreen
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures

/** Android Beta .29, first slice: the open P2 of Beta .28 (devlog 2026-12-24-android-beta28-store-rc). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h891dp-xhdpi")
class Beta29StabilityTest {
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ShadowChoreographer.setPaused(false)
        reset()
    }

    @After
    fun tearDown() {
        reset()
        Dispatchers.resetMain()
        Locale.setDefault(originalLocale)
    }

    private fun reset() {
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadOpenStore.clearForTests()
        ThreadLogNotes.clearForTests()
        ThreadHostAccessStore.clearForTesting()
        SecretRequestFactsStore.clearForTests()
    }

    // ---- P2 1: an id that two computers use ----

    private fun TestScope.twoComputers() = Beta26Computer.start(this, pairsMacmini = true).apply {
        connectMacmini(scopes = listOf("orchestration:read", "orchestration:operate"))
    }

    private fun approval(requestId: String, threadId: String) = JSONObject()
        .put("id", "pending:$threadId:$requestId").put("kind", "approval").put("source", "pending_request").put("title", "Title").put("context", "Context")
        .put("from", JSONObject().put("threadId", threadId)).put("status", "open").put("createdAt", AT).put("updatedAt", AT)
        .put("pending", JSONObject().put("threadId", threadId).put("requestId", requestId).put(
            "approval", JSONObject().put("kind", "command").put("prompt", "ls")
                .put("options", JSONArray(listOf("accept", "decline").map { JSONObject().put("decision", it).put("label", it) })),
        ))

    /** The thread screen of a computer read the request too. */
    private fun Beta26Computer.reads(env: String, threadId: String, requestId: String) {
        client.observeThread(HostScopedThreadId(env, threadId).compositeId)
        emit(
            JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put(
                "lines", JSONArray().put(line(1, "request.opened") { put("requestId", requestId).put("kind", "approval").put("summary", "Run ls").put("context", "ls") }),
            ),
            env,
        )
        pump()
    }

    private fun TestScope.answer(pc: Beta26Computer, send: suspend () -> CoreActionResult): CoreActionResult {
        val sent = async(start = CoroutineStart.UNDISPATCHED) { send() }
        pc.pump()
        return sent.getCompleted()
    }

    private fun assertSentNowhere(pc: Beta26Computer, result: CoreActionResult) {
        assertEquals("$result", "request_not_found", (result as? CoreActionResult.Rejected)?.reason)
        assertEquals(emptyList<String>(), pc.bridge.sentRpcs.filter { it.method == "resolve_request" }.map { it.environmentId })
    }

    @Test
    fun aRequestIdThatTwoComputersListIsNeverSentToOneOfThemByChance() = runTest {
        val pc = twoComputers()
        pc.reads(ENV, "thr-a", "r1")
        pc.reads(MINI, "thr-b", "r1")
        pc.inbox(approval("r1", "thr-a"))
        pc.inbox(approval("r1", "thr-b"), env = MINI)
        assertEquals(2, pc.client.inboxQueue.value.items.size)
        assertSentNowhere(pc, answer(pc) { pc.client.respondToInboxItem("r1", true) })
        assertSentNowhere(pc, answer(pc) { pc.client.answerInboxQuestion("r1", "yes") })
    }

    @Test
    fun aCardIdThatTwoComputersListIsNeverSentToOneOfThemByChance() = runTest {
        val pc = twoComputers()
        pc.inbox(approval("r1", "thr-a"))
        pc.inbox(approval("r1", "thr-a"), env = MINI)
        assertSentNowhere(pc, answer(pc) { pc.client.respondToInboxItem("pending:thr-a:r1", true) })
    }

    @Test
    fun aRequestIdThatOnlyTwoThreadsShowIsNotGuessedEither() = runTest {
        val pc = twoComputers()
        pc.reads(ENV, "thr-a", "r1")
        pc.reads(MINI, "thr-b", "r1")
        assertTrue(answer(pc) { pc.client.respondToInboxItem("r1", true) } is CoreActionResult.Rejected)
        assertTrue(pc.sent("resolve_request").isEmpty())
    }

    @Test
    fun aRequestIdThatOneThreadShowsIsStillAnswered() = runTest {
        val pc = twoComputers()
        pc.reads(MINI, "thr-b", "r1")
        assertEquals(CoreActionResult.Accepted, answer(pc) { pc.client.respondToInboxItem("r1", true) })
        val sent = pc.bridge.sentRpcs.single { it.method == "resolve_request" }
        assertEquals(MINI to "thr-b", sent.environmentId to JSONObject(sent.paramsJson).getString("threadId"))
    }

    @Test
    fun oneComputerWithTwoNamesIsOneComputer() = runTest {
        val pc = twoComputers()
        pc.reads(MINI, "thr-b", "r1")
        pc.client.runtime.frames.recordThreadRequestTarget("r1", REMOTE, "thr-b")
        assertEquals(MINI to "thr-b", pc.client.runtime.threadRequestTarget("r1"))
    }

    // ---- P2 2: a secret that only a hub lists ----

    private fun secretLine(requestId: String = "sec-1") = line(5, "request.opened") {
        put("requestId", requestId).put("kind", "secret").put("summary", "npm token")
            .put("secret", JSONObject().put("kind", "login").put("label", "npm token").put("reason", "To publish"))
    }

    @Test
    fun aSecretThatOnlyAHubListsIsAnsweredFromItsThread() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", secretLine())
        pc.inbox(summary("secret", "npm token"))
        val controller = ThreadFeedController(HostScopedThreadId(REMOTE, "thr-r").compositeId, pc.client, backgroundScope)
        pc.pump()
        val shown = checkNotNull(controller.uiState.value.secretRequest)
        assertEquals("The request, and not the card of the Inbox", "sec-1" to InboxSecretKind.LOGIN, shown.requestId to shown.kind)
        controller.submitSecret(shown.requestId, InboxSecretReply.Login("ada", "pw", ""))
        pc.pump()
        val rpc = pc.bridge.sentRpcs.single { it.method == "answer_secret_request" }
        val sent = JSONObject(rpc.paramsJson)
        assertEquals(listOf(ENV, "thr-r", "sec-1", REMOTE), listOf(rpc.environmentId, sent.getString("threadId"), sent.getString("requestId"), sent.getJSONObject("machine").getString("nodeId")))
        assertEquals("save_login", sent.getJSONObject("answer").getString("type"))
        assertNull("It is answered", controller.uiState.value.secretRequest)
    }

    @Test
    fun aSecretThatCouldNotBeReadIsNotAnsweredWithTheIdOfItsCard() = runTest {
        val pc = Beta26Computer.start(this)
        pc.refuse("read_page")
        pc.inbox(summary("secret", "npm token"))
        val controller = ThreadFeedController(HostScopedThreadId(REMOTE, "thr-r").compositeId, pc.client, backgroundScope)
        pc.pump()
        val shown = checkNotNull(controller.uiState.value.secretRequest)
        controller.submitSecret(shown.requestId, InboxSecretReply.Save("value"))
        controller.declineSecret(shown.requestId)
        pc.pump()
        assertTrue(pc.sent("answer_secret_request").isEmpty())
        // The person tries again once the computer answers.
        pc.accept("read_page")
        pc.pages["thr-r"] = page("thr-r", secretLine())
        controller.listedRequests.retry(checkNotNull(shown.inboxItem))
        pc.pump()
        assertEquals("sec-1", controller.uiState.value.secretRequest?.requestId)
    }

    @Test
    fun decliningASecretThatJustEndedClosesItsCardWithoutAnError() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", secretLine())
        pc.inbox(summary("secret", "npm token"))
        pc.refuse("answer_secret_request", "request_not_found")
        val controller = ThreadFeedController(HostScopedThreadId(REMOTE, "thr-r").compositeId, pc.client, backgroundScope)
        pc.pump()
        controller.declineSecret("sec-1")
        pc.pump()
        assertEquals("The decline went out", 1, pc.sent("answer_secret_request").size)
        assertNull(controller.uiState.value.errorMessage)
        assertNull(controller.uiState.value.secretRequest)
    }

    @Test
    fun theNextSecretIsStillFollowedAfterThePersonLeftAndCameBack() = runTest {
        val pc = Beta26Computer.start(this)
        val thread = HostScopedThreadId(REMOTE, "thr-r").compositeId
        fun resolved(seq: Long, id: String) = line(seq, "request.resolved") { put("requestId", id) }
        fun asked(seq: Long, id: String) = secretLine(id).put("seq", seq)
        pc.pages["thr-r"] = page("thr-r", secretLine())
        pc.inbox(summary("secret", "npm token"))
        val firstVisit = CoroutineScope(UnconfinedTestDispatcher(testScheduler) + Job())
        val first = ThreadFeedController(thread, pc.client, firstVisit)
        pc.pump()
        first.declineSecret("sec-1")
        pc.pump()
        // The hub uses the same item for the next request of the thread.
        pc.lines("thr-r", resolved(6, "sec-1"), asked(7, "sec-2"), machine = REMOTE)
        pc.inbox(summary("secret", "npm token").put("createdAt", "2026-12-23T09:00:00Z"))
        pc.await("the second secret") { first.uiState.value.secretRequest?.requestId == "sec-2" }
        firstVisit.cancel()
        pc.pump()

        val second = ThreadFeedController(thread, pc.client, backgroundScope)
        pc.pump()
        pc.lines("thr-r", resolved(8, "sec-2"), asked(9, "sec-3"), machine = REMOTE)
        pc.inbox(summary("secret", "npm token").put("createdAt", "2026-12-23T10:00:00Z"))
        pc.await("the third secret") { second.uiState.value.secretRequest?.requestId == "sec-3" }
    }

    @Test
    fun aHandoffThatOnlyAHubListsIsAnsweredFromItsThread() = runTest {
        val pc = Beta26Computer.start(this)
        pc.hold("read_page")
        pc.pages["thr-r"] = page("thr-r", line(5, "request.opened") {
            put("requestId", "hand-1").put("kind", "handoff").put("summary", "Enter the code").put("handoff", JSONObject().put("title", "Enter the code").put("location", "Chrome"))
        })
        pc.inbox(summary("handoff", "Enter the code"))
        val controller = ThreadFeedController(HostScopedThreadId(REMOTE, "thr-r").compositeId, pc.client, backgroundScope)
        pc.pump()
        val waiting = checkNotNull(controller.uiState.value.handoffRequest)
        controller.reviewHandoff(waiting.requestId)
        controller.respondHandoff(waiting.requestId, InboxHandoffAction.CANCELLED)
        pc.pump()
        assertTrue("The id of a card names no request", pc.sent("handoff_take_over").isEmpty() && pc.sent("resolve_request").isEmpty())
        pc.release("read_page")
        assertEquals("hand-1", controller.uiState.value.handoffRequest?.requestId)
        controller.respondHandoff("hand-1", InboxHandoffAction.CANCELLED)
        pc.pump()
        val sent = pc.sent("resolve_request").single()
        assertEquals(listOf("thr-r", "hand-1", "cancel", REMOTE), listOf(sent.getString("threadId"), sent.getString("requestId"), sent.getString("outcome"), sent.getJSONObject("machine").getString("nodeId")))
    }

    // ---- P2 3: deleting an account while no computer is there ----

    private val web = "url:" + LegalDocumentUrl.ACCOUNT_DELETION_URL

    private fun snapshot(connected: Boolean?) = SettingsSuiteFixtures.snapshot().let { all ->
        all.copy(environments = if (connected == null) emptyList() else all.environments.map { it.copy(connected = connected) })
    }

    private fun webLinks(snapshot: SettingsSuiteSnapshot) = SettingsPages.build(SettingsRoute.ACCOUNT_DELETE, snapshot, SettingsPageUi()).sections
        .map { section -> section.controls.filterIsInstance<SettingsControl.Action>().any { it.effect == SettingsActionEffect.External(web) } }

    @Test
    fun withoutAComputerTheDeletionPageStartsWithTheWebsite() {
        for (connected in listOf(null, false)) {
            assertEquals("$connected", listOf(0), webLinks(snapshot(connected)).withIndex().filter { it.value }.map { it.index })
        }
        assertFalse("A connected computer deletes it here", webLinks(snapshot(true)).any { it })
    }

    private fun settings(snapshot: SettingsSuiteSnapshot, route: SettingsRoute, verify: Beta22TestScreen.(List<SettingsTarget>) -> Unit) {
        val targets = mutableListOf<SettingsTarget>()
        val service = object : SettingsSuiteService by PreviewGoatCoreClient().settingsSuite {
            override suspend fun loadSnapshot() = M4CResult.Success(snapshot)
        }
        val viewModel = SettingsSuiteViewModel(service).apply { load() }
        val actions = SettingsActions({ true }, targets::add, {})
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val shown = Beta22TestScreen {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme {
                    val state by viewModel.uiState.collectAsState()
                    if (route == SettingsRoute.ACCOUNT) SettingsAccountScreen(viewModel, actions) else SettingsAccountDeleteForm(viewModel, state, actions)
                }
            }
        }
        try {
            shown.settle()
            shown.verify(targets)
        } finally {
            shown.close()
        }
    }

    @Test
    fun theWebsiteIsOneTapAwayOnTheDeletionPage() = settings(snapshot(connected = false), SettingsRoute.ACCOUNT_DELETE) { targets ->
        settleUntil { has("Before you delete") }
        val texts = texts()
        assertTrue("${texts}", texts.indexOf("Permanently delete your GOAT Cloud account, relay access, and bindings.") in 0 until texts.indexOf("Before you delete"))
        click("Delete account")
        assertEquals(listOf<SettingsTarget>(SettingsTarget.Url("https://trygoat.ai/account/delete/")), targets)
    }

    @Test
    fun accountSettingsOfferTheWebsiteWhileTheStatusOfTheAccountIsUnknown() {
        val away = snapshot(connected = false).let { it.copy(account = it.account.copy(statusLoaded = false, statusLoading = false, signedIn = false, statusError = "Offline")) }
        settings(away, SettingsRoute.ACCOUNT) { targets ->
            settleUntil { texts().isNotEmpty() }
            click("Delete account")
            assertEquals(listOf<SettingsTarget>(SettingsTarget.Url("https://trygoat.ai/account/delete/")), targets)
        }
    }
}
