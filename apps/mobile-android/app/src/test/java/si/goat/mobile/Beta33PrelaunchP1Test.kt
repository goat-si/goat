package si.goat.mobile

import android.os.Looper
import androidx.activity.ComponentDialog
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.StandardTestDispatcher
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
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.MINI
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.GitCommitDestination
import si.goat.mobile.features.media.studio.MediaStudioDestination
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestPairingScopes
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.sheets.PullRequestEditSheetBody
import si.goat.mobile.features.prs.sheets.PullRequestEditUiState
import si.goat.mobile.features.prs.sheets.PullRequestMentionsUiState
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.SettingsPullRequestRouting
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.bot.BotProfileDraft
import si.goat.mobile.features.settings.bot.BotProfileEditorSheet
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.threads.detail.liveViewThreadRef
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .33 lane 6: the P1 findings of AUDIT-PreLaunch-5 about Media Studio, live view, bot models, pull requests and forms. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta33PrelaunchP1Test {
    private var openUi: Beta26Ui? = null

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        LiveSettingsSuiteRuntimeBindings.attach(RuntimeEnvironment.getApplication(), null)
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
        openUi?.close()
        LiveSettingsSuiteRuntimeBindings.appContext = null
        Dispatchers.resetMain()
    }

    private suspend fun <T> TestScope.answered(pc: Beta26Computer, call: suspend () -> T): T {
        val job = async { call() }
        pc.await("an answer") { job.isCompleted }
        return job.await()
    }

    // ---- P1-2: Media Studio ----

    private fun penHttp(dispatcher: kotlinx.coroutines.CoroutineDispatcher, execute: suspend (JSONObject) -> JSONObject) = LivePenHttp.withMediaProxyHooksForTest(
        channel = PenChannel.DEV,
        hostFor = { id -> PersistedPairedHost(id, "Mac", "node", "pub", "phone", listOf("wss://relay.example"), emptyList(), ConnectionRouteKind.PEN_RELAY) },
        identityFor = { PenPhoneIdentityRecord("node", "pub", "sign", "key") },
        socketFor = { "socket" },
        ioDispatcher = dispatcher,
        execute = { request, _ -> execute(request) },
    )

    @Test
    fun aPictureThatTakesLongerThanTwoMinutesStillArrives() = runTest {
        val timeouts = HashMap<String, Long>()
        val calls = LiveMediaHostCalls(penHttp(StandardTestDispatcher(testScheduler)) { request ->
            timeouts[request.getString("path").substringBefore('?')] = request.getLong("timeoutMs")
            delay(290_000)
            JSONObject().put("status", 200).put("body", """{"jobId":"j","libraryItemId":"made"}""")
        })
        val image = calls.generateMediaImage(LiveMediaHostCalls.encodeFleetTarget("hub", "node-b"), MediaGenerateImageArgs(prompt = "a goat", model = "m"))
        assertEquals("made", (image as CoreValueResult.Success).value.libraryItemId)
        assertTrue(calls.generateMediaVideo(ENV, MediaGenerateVideoArgs(prompt = "a goat", model = "m")) is CoreValueResult.Success)
        assertEquals("The longest the native transport takes", mapOf("/api/media-gen/generate-image" to 300_000L, "/api/media-gen/generate-video" to 300_000L), timeouts)
        assertTrue("A key is saved at once or not at all", calls.saveMediaProviderKey(ENV, "openai", "k") is CoreValueResult.Failure)
        assertEquals(120_000L, timeouts["/api/media-gen/providers/openai/key"])
    }

    private class StudioClient(val gate: CompletableDeferred<CoreValueResult<MediaGenerationResult>>) : GoatCoreClient by PreviewGoatCoreClient() {
        var started = 0
        var cancelled = false
        var lists = 0
        override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery): CoreValueResult<MediaLibraryPage> {
            lists += 1
            return CoreValueResult.Success(MediaLibraryPage(emptyList(), 0))
        }
        override suspend fun fetchMediaCapabilities(environmentId: String) = CoreValueResult.Success(
            MediaCapabilitiesResponse(
                providers = listOf(MediaProviderStatus("codex_cli", "Codex", MediaRouteKind.BYOS_CLI, detected = true, enabled = true, ready = true)),
                models = listOf(
                    MediaModelCapability(
                        provider = "codex_cli", modelId = "codex-image", displayName = "Codex Image", kind = MediaKind.IMAGE,
                        operations = listOf(MediaOperation.GENERATE_IMAGE), configured = true, routeKind = MediaRouteKind.BYOS_CLI, aspectRatios = listOf("1:1"),
                    ),
                ),
            ),
        )
        override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs): CoreValueResult<MediaGenerationResult> {
            started += 1
            return try { gate.await() } catch (e: CancellationException) { cancelled = true; throw e }
        }
    }

    @Test
    fun leavingMediaStudioKeepsThePictureThatIsBeingMade() {
        val machine = "host-mac-lan"
        val client = StudioClient(CompletableDeferred())
        MediaStudioDraftRegistry.prepareOpenDraft(machine, prompt = "A paper lantern")
        fun open() = Beta26Ui { MediaStudioDestination(GoatRoute.MediaStudio(machine), client) }.also { openUi = it }
        val first = open()
        first.click("Generate")
        assertEquals("${first.texts()}", 1, client.started)
        first.close()
        openUi = null
        assertFalse("Leaving the screen cancelled the picture", client.cancelled)
        val lists = client.lists
        val second = open()
        assertTrue("The running picture is still there: ${second.texts()}", second.canClick("Cancel"))
        assertTrue("The library is read again on return", client.lists > lists)
        client.gate.complete(CoreValueResult.Failure("The provider is busy"))
        second.settle()
        assertTrue("${second.texts()}", second.has("The provider is busy"))
    }

    // ---- P1-3: live view behind a Hub ----

    @Test
    fun openBrowserKeepsTheHubOfAThreadOnAnotherComputer() = runTest {
        val pc = Beta26Computer.start(this)
        pc.emit(
            JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")).put(
                "cards",
                JSONArray().put(
                    JSONObject().put("threadId", "thr-r").put("title", "Release").put("status", "idle").put("updatedAt", Beta26Computer.AT)
                        .put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")),
                ),
            ),
        )
        for (opened in listOf(GoatThreadRef(ENV, "goat2-remote:$REMOTE:thr-r"), GoatThreadRef(REMOTE, "thr-r"))) {
            val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.ThreadBrowserPreview) {} })
            val ui = Beta26Ui {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ThreadDetailScreen(threadId = opened.threadId, coreClient = pc.client, onNavigateBack = null, draftStore = ThreadDraftStore(persistence = null), threadRef = opened)
                }
            }.also { openUi = it }
            pc.pump()
            ui.settle()
            ui.click("Thread actions")
            ui.click("Open browser")
            assertEquals("Opened as $opened", GoatRoute.ThreadBrowserPreview(GoatThreadRef(ENV, "goat2-remote:$REMOTE:thr-r")), navigator.topRoute)
            ui.close()
            openUi = null
        }
    }

    @Test
    fun liveViewSkipsAHubThatIsAwayWhenTheComputerItselfIsConnected() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.connectMacmini(listOf("orchestration:read", "orchestration:operate"))
        val runtime = resolveLiveThreadRuntime(pc.client)
        val direct = GoatThreadRef(MINI, "thr-r")
        assertEquals(direct, liveViewThreadRef(GoatThreadRef("env-away", "goat2-remote:$MINI:thr-r"), direct, runtime))
        val throughHub = GoatThreadRef(ENV, "goat2-remote:$MINI:thr-r")
        assertEquals(throughHub, liveViewThreadRef(throughHub, direct, runtime))
    }

    // ---- P1-4: the bot page's computer ----

    @Test
    fun theBotPageListsOnlyTheBotsOfItsOwnComputer() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.connectMacmini(listOf("orchestration:read", "orchestration:operate"))
        val service = pc.client.settingsSuite
        pc.emit(
            JSONObject().put("type", "bot_changed").put("subId", "sub-cards")
                .put("bot", pc.bot { put("botId", "helper").put("role", "member").put("name", "Helper").put("sessionThreadId", "thr-helper") }),
        )
        suspend fun members() = (answered(pc) { service.loadSnapshot() } as M4CResult.Success).value.goatBot.members.map { it.id }
        answered(pc) { service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + ENV)) }
        assertEquals(listOf("helper"), members())
        answered(pc) { service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + MINI)) }
        assertEquals(emptyList<String>(), members())
    }

    @Test
    fun aModelPickedOnTheBotPageGoesToTheComputerThatPageShows() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.connectMacmini(listOf("orchestration:read", "orchestration:operate"))
        val service = pc.client.settingsSuite
        answered(pc) { service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + MINI)) }
        val snapshot = (answered(pc) { service.loadSnapshot() } as M4CResult.Success).value
        assertEquals(MINI, snapshot.goatBot.homeEnvironmentId)
        val changes = listOf(
            SettingsMutation.SelectBotModel("claude-haiku", "claude"),
            SettingsMutation.AddBackupModel("codex:gpt-5", "gpt-5", "codex"),
            SettingsMutation.RemoveBackupModel("codex:gpt-5"),
            SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + "goat", true),
        )
        for (change in changes) {
            val before = pc.bridge.sentRpcs.size
            answered(pc) { service.apply(change) }
            val sent = pc.bridge.sentRpcs.drop(before).filter { it.method == "update_bot" }
            assertEquals("$change", listOf(MINI), sent.map { it.environmentId })
        }
    }

    // ---- P1-5: pull request routing ----

    private val write = listOf("orchestration:read", "orchestration:operate", PullRequestPairingScopes.SOURCE_CONTROL_WRITE)
    private val ref = PullRequestRef(environmentId = ENV, projectId = "p-mac", repository = "acme/widgets", number = 7, host = "github.com")

    /** Both computers have the repository, and the one the pull request was opened on is away. */
    private fun TestScope.awayComputer(): Beta26Computer {
        val pc = Beta26Computer.start(this, scopes = write, pairsMacmini = true)
        pc.connectMacmini(write)
        fun projects(id: String) = JSONObject().put("type", "projects").put(
            "projects",
            JSONArray().put(
                JSONObject().put("id", id).put("title", "Widgets").put("workspaceRoot", "/work/$id")
                    .put("repositoryIdentity", JSONObject().put("canonicalKey", "github.com/acme/widgets")),
            ),
        )
        pc.emit(projects("p-mac"))
        pc.emit(projects("p-mini"), MINI)
        pc.bridge.emitChange(
            NativeClientChange(
                NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = pc.bridge.openedManagedSockets.last { it.first == ENV }.second.socketId,
                connected = false, attachmentEpoch = 1L, closeCode = 1006, revision = 2L,
            ),
        )
        pc.pump()
        return pc
    }

    private fun Beta26Computer.requests(method: String) = bridge.sentRpcs.filter { it.method == method }.map { it.environmentId }

    @Test
    fun pullRequestRoutingThatIsOffKeepsEveryRequestOnItsComputer() = runTest {
        val pc = awayComputer()
        val service = pc.client.settingsSuite
        suspend fun choose(machine: String, routing: SettingsPullRequestRouting) =
            assertTrue(answered(pc) { service.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + machine, routing.ordinal)) } is M4CResult.Success)

        assertTrue(answered(pc) { pc.client.commentOnPullRequest(ref, "Hello") } is CoreValueResult.Failure)
        assertEquals("Off is the default", emptyList<String>(), pc.requests("pull_request_comment"))
        assertTrue(answered(pc) { pc.client.loadPullRequestActivity(ref) } is CoreValueResult.Failure)
        assertEquals(emptyList<String>(), pc.requests("pull_request_timeline"))

        choose(ENV, SettingsPullRequestRouting.READ_WRITE)
        assertTrue(answered(pc) { pc.client.commentOnPullRequest(ref, "Hello") } is CoreValueResult.Failure)
        assertEquals("Both have to allow it", emptyList<String>(), pc.requests("pull_request_comment"))

        choose(MINI, SettingsPullRequestRouting.READ)
        answered(pc) { pc.client.loadPullRequestActivity(ref) }
        assertEquals(listOf(MINI), pc.requests("pull_request_timeline"))
        assertTrue(answered(pc) { pc.client.commentOnPullRequest(ref, "Hello") } is CoreValueResult.Failure)
        assertEquals("Reading is not acting", emptyList<String>(), pc.requests("pull_request_comment"))

        choose(MINI, SettingsPullRequestRouting.READ_WRITE)
        assertTrue(answered(pc) { pc.client.commentOnPullRequest(ref, "Hello") } is CoreValueResult.Success)
        assertEquals(listOf(MINI), pc.requests("pull_request_comment"))
    }

    @Test
    fun aPullRequestPageMovesToAnotherComputerOnlyWhenBothLetItWrite() = runTest {
        val pc = awayComputer()
        // Turned off, so nothing is waiting for it to come back.
        answered(pc) { pc.client.pairingHost.setEnvironmentEnabled(ENV, false) }
        val both = listOf(PullRequestRouting.OFF to ENV, PullRequestRouting.READ to ENV, PullRequestRouting.READ_WRITE to MINI)
        for ((routing, shownOn) in both) {
            listOf(ENV, MINI).forEach { assertEquals(CoreActionResult.Accepted, pc.client.pairingHost.setPullRequestRouting(it, routing)) }
            val before = pc.bridge.sentRpcs.size
            val page = PullRequestDetailViewModel(
                PullRequestTarget(ENV, "p-mac", "acme/widgets", 7, "github.com"), pc.client, ThreadDraftStore(persistence = null), backgroundScope, UnconfinedTestDispatcher(testScheduler),
            )
            repeat(5) { pc.pump(); testScheduler.advanceTimeBy(1_000L) }
            assertEquals("$routing", shownOn, page.state.value.target.environmentId)
            val asked = pc.bridge.sentRpcs.drop(before).filter { it.method.startsWith("pull_request") }.map { it.environmentId }.toSet()
            assertEquals("$routing", if (routing == PullRequestRouting.OFF) emptySet() else setOf(MINI), asked)
        }
    }

    @Test
    fun settingsAndConnectionsShowTheSamePullRequestRouting() = runTest {
        val pc = Beta26Computer.start(this)
        val service = pc.client.settingsSuite
        suspend fun inSettings() = (answered(pc) { service.loadSnapshot() } as M4CResult.Success).value.machines.single { it.id == ENV }.pullRequestRouting
        answered(pc) { service.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + ENV, SettingsPullRequestRouting.READ.ordinal)) }
        pc.await("Connections") { pc.client.pairingHost.connections.value.environments.single { it.environmentId == ENV }.pullRequestRouting == PullRequestRouting.READ }
        assertEquals(CoreActionResult.Accepted, pc.client.pairingHost.setPullRequestRouting(ENV, PullRequestRouting.OFF))
        assertEquals(SettingsPullRequestRouting.OFF, inSettings())
    }

    @Test
    fun aRoutingChosenInAnOlderVersionIsKept() = runTest {
        val old = SettingsLocalPrefsStore { RuntimeEnvironment.getApplication() }
        old.putChoice(PR_ROUTING_CONTROL_PREFIX + ENV, SettingsPullRequestRouting.READ_WRITE.ordinal)
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        val machines = (answered(pc) { pc.client.settingsSuite.loadSnapshot() } as M4CResult.Success).value.machines.associate { it.id to it.pullRequestRouting }
        assertEquals(SettingsPullRequestRouting.READ_WRITE, machines[ENV])
        assertEquals(SettingsPullRequestRouting.OFF, machines[MINI])
        pc.await("Connections") { pc.client.pairingHost.connections.value.environments.single { it.environmentId == ENV }.pullRequestRouting == PullRequestRouting.READ_WRITE }
        assertEquals(null, SettingsLocalPrefsStore { RuntimeEnvironment.getApplication() }.snapshot().second[PR_ROUTING_CONTROL_PREFIX + ENV])
    }

    // ---- P1-7: forms with typed text ----

    private val question = "Discard changes?"

    private fun assertAsksBeforeClosing(ui: Beta26Ui, close: String, closed: () -> Boolean) {
        ui.click(close)
        assertTrue("${ui.texts()}", ui.has(question))
        assertFalse(closed())
        ui.click("Keep editing")
        assertFalse(ui.has(question))
        assertFalse(closed())
        ui.click(close)
        ui.click("Discard")
        assertTrue(closed())
    }

    private fun editSheet(unchanged: Boolean, onClose: () -> Unit) = Beta26Ui {
        PullRequestEditSheetBody(
            state = PullRequestEditUiState(PullRequestTarget(ENV, "p", "acme/widgets", 7), PullRequestEditField.BODY, original = "Old", value = if (unchanged) "Old" else "New", allowed = true, unchanged = unchanged),
            mentionState = PullRequestMentionsUiState(), onClose = onClose, onValueChange = {}, onBlurInput = {}, onSelectMention = { null }, onSave = {},
        )
    }.also { openUi = it }

    @Test
    fun aPullRequestEditAsksBeforeItsTextIsThrownAway() {
        var closed = 0
        assertAsksBeforeClosing(editSheet(unchanged = false) { closed += 1 }, "Close") { closed == 1 }
    }

    @Test
    fun aPullRequestEditWithoutChangesClosesAtOnce() {
        var closed = 0
        editSheet(unchanged = true) { closed += 1 }.click("Close")
        assertEquals(1, closed)
    }

    @Test
    fun aCommitMessageAsksBeforeItIsThrownAway() {
        val route = GoatRoute.GitCommit(GoatThreadRef("host-mac-lan", "thread-m3b"))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.GitCommit) {} })
        navigator.push(route)
        val entry = navigator.stack.single().key
        val ui = Beta26Ui {
            CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalGoatEntryKey provides entry) { GitCommitDestination(route, PreviewGoatCoreClient()) }
        }.also { openUi = it }
        assertFalse("Nothing is typed yet", navigator.removalBlocked(entry))
        ui.type("Commit message", "Fix the lantern")
        assertTrue("A swipe or a tap outside is held too", navigator.removalBlocked(entry))
        ui.settle()
        ui.click("Keep editing")
        assertAsksBeforeClosing(ui, "Cancel commit") { navigator.stack.isEmpty() }
    }

    /** Inside a page, which hands its own Back down to everything it shows (GoatNavigationHost). */
    private fun profileSheet(onClose: () -> Unit) = Beta26Ui {
        val page = LocalLifecycleOwner.current
        val pageBack = remember {
            object : OnBackPressedDispatcherOwner {
                override val lifecycle = page.lifecycle
                override val onBackPressedDispatcher = OnBackPressedDispatcher {}
            }
        }
        CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides pageBack) {
            BotProfileEditorSheet(BotProfileDraft("GOAT"), ENV, null, onDismiss = onClose) { M4CResult.Success(Unit) }
        }
    }.also { openUi = it }

    private fun Beta26Ui.pressBack() {
        (ShadowDialog.getShownDialogs().last { it.isShowing } as ComponentDialog).onBackPressedDispatcher.onBackPressed()
        shadowOf(Looper.getMainLooper()).idle()
        repeat(4) { settle() }
    }

    @Test
    fun aBotProfileAsksBeforeItsEditsAreThrownAway() {
        var closed = 0
        val ui = profileSheet { closed += 1 }
        ui.type("Name", "Ada")
        ui.pressBack()
        assertTrue("Back asks too: ${ui.texts()}", ui.has(question))
        assertEquals(0, closed)
        ui.click("Keep editing")
        assertAsksBeforeClosing(ui, "Cancel") { closed == 1 }
    }

    @Test
    fun aBotProfileWithoutChangesClosesAtOnce() {
        var closed = 0
        profileSheet { closed += 1 }.click("Cancel")
        assertEquals(1, closed)
    }

    @Test
    fun backClosesABotProfileWithoutChanges() {
        var closed = 0
        profileSheet { closed += 1 }.pressBack()
        assertEquals(1, closed)
    }
}
