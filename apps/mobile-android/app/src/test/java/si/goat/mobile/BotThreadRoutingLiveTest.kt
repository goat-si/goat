// discipline-allow: test-bloat-ratio Messages to the wrong bot or computer, whose production files are in features/bots/ and core/rpc/.
package si.goat.mobile

import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import si.goat.mobile.testsupport.foregroundApplication
import si.goat.mobile.testsupport.pairedHostStore
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.chat.*
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.GoatWorkspaceApp

/** Bot chats opened by a thread, in the running app against a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h2000dp")
class BotThreadRoutingLiveTest {
    @get:org.junit.Rule val files = org.junit.rules.TemporaryFolder()
    private val bridge = FakeNativeClientBridge()
    private val navigation = GoatNavigationState()
    private lateinit var client: LiveGoatCoreClient
    private lateinit var socketId: String
    private var epoch = 0L
    private var ui: Ui? = null

    /** What the computer answers, by method. */
    private val answers = HashMap<String, (JSONObject) -> String>()

    /** The library keeps a cloud vault for the whole process and refuses it to the folder of the next test, so each test has its own. */
    @Before
    fun openAVaultOfItsOwn() {
        BotRosterPersistence.shared.clear(ENV)
        RustCloudAuthManagerAdapter.directOpener = { store, signer, config ->
            DirectCloudAuthUniFfi.openCloudAuthManager(store, signer, config.copy(vaultNamespace = "test.${System.nanoTime()}"))
        }
    }

    @After
    fun tearDown() {
        RustCloudAuthManagerAdapter.resetForTests()
        ThreadPendingJumps.requests.value.forEach { (thread, message) -> ThreadPendingJumps.finish(thread, message) }
    }

    // ---- Which chat the bot shows ----

    @Test
    fun aChatTheBotHasOpenIsShownAndAnyOtherKeepsTheCurrentOne() = appTest {
        attach()
        emitBot()
        val chat = client.goatBotFull("goat", ENV)
        assertEquals("thr-main", chat.loadSnapshot().shown().activeThreadId)
        assertEquals("thr-second", chat.openChat("thr-second").shown().activeThreadId)
        assertEquals("A closed chat", "thr-second", chat.openChat("thr-closed").shown().activeThreadId)
        assertEquals("A channel conversation", "thr-second", chat.openChat("thr-channel").shown().activeThreadId)
        assertEquals("thr-main", chat.openChat("thr-main").shown().activeThreadId)
    }

    @Test
    fun aChatAskedForBeforeTheBotArrivedIsShownOnceItDoes() = appTest {
        attach()
        val chat = client.goatBotFull("goat", ENV)
        chat.openChat("thr-second")
        emitBot()
        assertEquals("thr-second", chat.refreshFromLocalState().shown().activeThreadId)
        chat.selectChatTab("thr-main", "thr-main")
        assertEquals("The person's own choice wins from then on", "thr-main", chat.refreshFromLocalState().shown().activeThreadId)
    }

    private fun remoteChat(tabs: JSONArray = JSONArray(), generation: String = "2", phase: String = "ready"): GoatBotFullService {
        val hub = JSONObject().put("clusterId", "cls-1").put("generation", generation).put("rosterRevision", "4").put("nodeId", "hub-far").put("phase", phase)
            .put("roster", JSONObject().put("goat", "goat"))
        emit(
            JSONObject().put("type", "host_status").put("poolOwner", hub)
                .put("poolMain", JSONObject().put("nodeId", "hub-far").put("botId", "goat")).toString(),
        )
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "thr-hub").put("chatTabs", tabs)
        answers["list_bots"] = { JSONObject().put("bots", JSONArray().put(bot)).toString() }
        return client.goatBotFull("goat", "hub-far")
    }

    @Test
    fun aChatNewerThanWhatThisPhoneKnowsOfAHubIsShown() = appTest {
        attach()
        val tabs = JSONArray()
        val chat = remoteChat(tabs)
        assertEquals("thr-hub", chat.loadSnapshot().shown().activeThreadId)
        tabs.put(JSONObject().put("threadId", "thr-new"))
        assertEquals("Opened on the desktop meanwhile", "thr-new", chat.openChat("thr-new").shown().activeThreadId)
        assertEquals("thr-new", chat.loadSnapshot().shown().activeThreadId)
        assertEquals("The Hub does not have it open", "thr-new", chat.openChat("thr-gone").shown().activeThreadId)
    }

    @Test fun aPhotoReachesTheBotThroughThePairedComputer() = appTest {
        val bytes = byteArrayOf(0x89.toByte(), 0x50, 0x4e, 0x47)
        attach { request ->
            when (request.getString("path")) {
                "/api/attachments/upload/photo" -> {
                    assertEquals("POST", request.getString("method"))
                    assertArrayEquals(bytes, java.io.File(request.getString("sourcePath")).readBytes())
                    JSONObject().put("status", 200).put("body",
                        """{"id":"draft-a","type":"image","name":"photo.png","mimeType":"image/png","sizeBytes":4,"blob":{"path":"blobs/photo","sizeBytes":4}}""")
                }
                "/api/assets/owner/photo.png?machine=hub-far" -> {
                    java.io.File(request.getString("sinkPath")).writeBytes(bytes)
                    JSONObject().put("status", 200).put("bytesWritten", bytes.size)
                }
                else -> JSONObject().put("status", 404)
            }
        }
        fun request(method: String) = JSONObject(bridge.sentRpcs.single { it.method == method }
            .also { assertEquals(ENV, it.environmentId) }.paramsJson)
        val chat = remoteChat()
        val state = GoatBotFullUiState(GoatBotLoadState.Loaded(chat.loadSnapshot().shown()))
        val composer = buildGoatBotComposerRenderSlice(renderGoatBotUiState(state, 0, java.time.ZoneOffset.UTC, java.util.Locale.US), "GOAT")
        assertEquals(listOf("Photo Library", "Take Photo", "Choose Files"), composer.composerMenuActions.take(3).map { foregroundApplication().getString(it.label) })
        assertTrue("Image paste is available", composer.canAttach)
        answers["create_attachment_upload_url"] = { """{"attachmentUpload":{"relativeUrl":"/api/attachments/upload/photo","attachmentId":"draft-a"}}""" }
        val file = files.newFile("photo.png").apply { writeBytes(bytes) }
        val photo = GoatBotDraftAttachment("local", "photo.png", "image/png", 4, android.net.Uri.fromFile(file).toString())
        assertTrue(chat.uploadAttachments(List(9) { photo.copy(id = "photo-$it", sizeBytes = 9L * 1024 * 1024) }) is M4CResult.Failure)
        assertTrue(chat.uploadAttachments(listOf(photo.copy(uriString = null))) is M4CResult.Failure)
        val staged = (chat.uploadAttachments(listOf(photo)) as M4CResult.Success).value
        assertEquals(setOf("attachment"), request("create_attachment_upload_url").keys().asSequence().toSet())
        chat.sendMessageWithAttachments("", staged).shown()
        val params = request("send_input")
        assertEquals("thr-hub", params.getString("threadId"))
        assertEquals("hub-far", params.getJSONObject("machine").getString("nodeId"))
        assertEquals("2", params.getJSONObject("expectedPoolOwner").getString("generation"))
        assertEquals("draft-a", params.getJSONArray("attachments").getJSONObject(0).getString("id"))
        answers["create_asset_url"] = { """{"assetUrl":{"relativeUrl":"/api/assets/owner/photo.png"}}""" }
        assertArrayEquals(bytes, (client.loadThreadAttachment("hub-far", "thr-hub", "owner-b") as HostCallResult.Success).value.bytes)
        assertEquals("hub-far", request("create_asset_url").getJSONObject("machine").getString("nodeId"))
        assertTrue(chat.uploadAttachments(staged) is M4CResult.Success)
        remoteChat(generation = "3")
        assertTrue(chat.sendMessageWithAttachments("changed", staged) is M4CResult.Failure)
        assertTrue(remoteChat(phase = "preparing").refreshFromLocalState().shown().let { it.attachmentRelayUnavailable && !it.attachmentsSupported })
        assertTrue(chat.uploadAttachments(staged) is M4CResult.Failure)
        assertEquals(2, bridge.sentRpcs.count { it.method == "create_attachment_upload_url" })
        assertEquals(1, bridge.sentRpcs.count { it.method == "send_input" })
        assertTrue(remoteChat().refreshFromLocalState().shown().attachmentsSupported)
        client.disconnectHost(ENV)
        val offline = chat.refreshFromLocalState().shown()
        val unsent = listOf(photo.copy(id = "unsent"))
        assertTrue("Never queue a file on an unpaired computer", chat.sendMessageWithAttachments("", unsent) is M4CResult.Failure)
        assertTrue(bridge.outbox.isEmpty())
        assertTrue(chat.uploadAttachments(unsent) is M4CResult.Failure)
        assertTrue(offline.attachmentRelayUnavailable && !offline.attachmentsSupported)
    }

    @Test
    fun aRemoteMainDoesNotTakeOverALocalMemberChat() = appTest {
        attach()
        val main = JSONObject().put("nodeId", "other").put("botId", "goat")
        val status = JSONObject().put("type", "host_status").put("contractsVersion", 2).put("poolMain", main)
        emit(status.toString())
        val chat = client.goatBotFull("ops", ENV)
        assertTrue(chat.sendMessage("Before its profile") is M4CResult.Failure)
        emit("""{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"ops","role":"member","name":"Ops","sessionThreadId":"thr-ops"}}""")
        emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        assertTrue(chat.loadSnapshot().shown().isOnline)
        chat.sendMessage("Check the rollout").shown()
        val sent = bridge.sentRpcs.single { it.method == "send_input" }
        assertEquals(ENV, sent.environmentId)
        val params = JSONObject(sent.paramsJson)
        assertEquals("thr-ops", params.getString("threadId"))
        assertFalse(params.has("machine"))
        assertFalse(params.has("expectedPoolOwner"))

        // A bot link can name the pairing's node instead of the environment that has the socket.
        for (requested in listOf(null, "goat", "unknown")) {
            val link = client.goatBotFull(requested, "node-$ENV")
            assertTrue("A main or unknown link cannot send as Ops", link.sendMessage("Wrong chat") is M4CResult.Failure)
        }
        assertTrue(bridge.sentRpcs.none { it.method == "start_thread" })

        emit(status.put("poolOwner", JSONObject.NULL).toString())
        assertTrue(chat.sendMessage("Null owner") is M4CResult.Failure)
        val owner = JSONObject().put("nodeId", "other").put("clusterId", "cls-1").put("phase", "ready")
        emit(status.put("poolOwner", owner).toString())
        assertTrue(chat.sendMessage("Incomplete owner") is M4CResult.Failure)
        owner.put("generation", "2").put("rosterRevision", "4").put("roster", JSONObject().put("goat", "goat"))
        emit(status.toString())
        assertTrue(chat.sendMessage("Outside the roster") is M4CResult.Failure)
        assertEquals(1, bridge.sentRpcs.count { it.method == "send_input" })
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun aLinkWithoutABotNeverPicksAMember() = appTest {
        attach()
        emitMember()
        val chat = linkedChat(bot = null)
        assertNull(chat.loadSnapshot().shown().activeThreadId)
        assertTrue("This computer has named no main bot", chat.sendMessage("For GOAT") is M4CResult.Failure)
        assertEquals(emptyList<String>(), writes())

        emitRemoteMain()
        assertNull(chat.loadSnapshot().shown().activeThreadId)
        chat.sendMessage("For GOAT").shown()
        assertEquals("The main bot's computer takes it", listOf("start_thread other goat"), writes())
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun aLinkWithoutABotDropsAMainThatBecameAMember() = appTest {
        attach()
        emitMember(id = "goat", role = "main", tab = "thr-second")
        val first = linkedChat(bot = null)
        first.sendMessage("For GOAT").shown()
        val second = linkedChat(bot = null)
        second.selectChatTab("thr-second", "thr-second").shown()
        second.sendMessage("For GOAT's other chat").shown()
        assertEquals(listOf("send_input local thr-goat", "send_input local thr-second"), writes())

        // The main becomes a member before the status names the computer that took its place.
        emitMember(id = "goat", tab = "thr-second")
        suspend fun refusesEverything(state: String) {
            val before = bridge.sentRpcs.size
            for (chat in listOf(first, second)) {
                assertTrue(state, chat.sendMessage("For the new main") is M4CResult.Failure)
                assertTrue(state, chat.uploadAttachments(listOf(GoatBotDraftAttachment("a", "a.png", "image/png", 4))) is M4CResult.Failure)
                assertTrue(state, chat.openNewChat() is M4CResult.Failure)
                assertTrue(state, chat.closeChatTab("thr-second") is M4CResult.Failure)
                assertTrue(state, chat.resetSession() is M4CResult.Failure)
                assertTrue(state, chat.resetBotMemory() is M4CResult.Failure)
                assertTrue(state, chat.selectModel(ComposerSelection(modelId = "claude-opus")) is M4CResult.Failure)
                assertNull(state, chat.refreshFromLocalState().shown().activeThreadId)
            }
            assertEquals(state, before, bridge.sentRpcs.size)
            assertTrue(state, bridge.outbox.isEmpty())
        }
        refusesEverything("listed as a member")
        emit("""{"type":"cards_reset","subId":"sub-cards"}""")
        refusesEverything("the list is read again")
        client.disconnectHost(ENV)
        refusesEverything("the computer is away")
    }

    @Test
    fun aLinkWithoutABotWaitsForTheBotListBeforeItWrites() = appTest {
        attach()
        val card = JSONObject().put("id", "thr-goat").put("title", "GOAT").put("kind", "bot").put("botId", "goat").put("updatedAt", "2026-12-23T08:00:00Z")
        emit(JSONObject().put("type", "card_changed").put("subId", "sub-cards").put("card", card).toString())
        val chat = linkedChat(bot = null)
        fun sentNothing() = writes().isEmpty() && bridge.outbox.isEmpty()
        assertNull("A card does not say whether its bot is the main", chat.refreshFromLocalState().shown().activeThreadId)
        assertTrue(chat.sendMessage("Hello") is M4CResult.Failure && sentNothing())
        BotRosterPersistence.shared.save(ENV, "Mac Studio", listOf(BotRosterEntry(id = "goat", name = "GOAT", isMain = true)))
        assertEquals("The saved list names the main", "thr-goat", chat.refreshFromLocalState().shown().activeThreadId)
        assertTrue("The computer has not confirmed it", chat.sendMessage("Hello") is M4CResult.Failure && sentNothing())
        emit("""{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"goat","role":"member","name":"goat","sessionThreadId":"thr-goat"}}""")
        assertNull("The computer says it is a member now", chat.refreshFromLocalState().shown().activeThreadId)
        reconnect {
            assertNull(chat.refreshFromLocalState().shown().activeThreadId)
            assertTrue("Nothing waits for a member", chat.sendMessage("Hello") is M4CResult.Failure && sentNothing())
        }
        emitMember(id = "goat", role = "main")
        chat.sendMessage("Hello").shown()
        assertEquals(listOf("send_input local thr-goat"), writes())
    }

    @Test
    fun aLinkWithoutABotLeavesTheChatsOfAFormerMain() = appTest {
        attach()
        emitMember(id = "goat", role = "main", tab = "thr-second")
        val chat = linkedChat(bot = null)
        assertEquals("thr-second", chat.selectChatTab("thr-second", "thr-second").shown().activeThreadId)
        emitMember(id = "goat", tab = "thr-second")
        emitMember(id = "nova", role = "main")
        assertEquals("thr-nova", chat.refreshFromLocalState().shown().activeThreadId)
        chat.sendMessage("For the new main").shown()
        assertEquals(listOf("send_input local thr-nova"), writes())
    }

    @Test
    fun aLinkWithoutABotChangesNothingOnAHubThatHasNotNamedItsMain() = appTest {
        attach()
        val owner = JSONObject().put("nodeId", "hub-far").put("clusterId", "cls-1").put("phase", "ready").put("generation", "2").put("rosterRevision", "4")
            .put("roster", JSONObject().put("far/goat", "goat").put("far/nova", "nova"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2).put("poolOwner", owner).toString())
        val chat = linkedChat(bot = null)
        val changes = setOf("bot_chat_tab", "reset_bot_memory", "update_bot", "send_input", "start_thread")
        assertTrue(chat.openNewChat() is M4CResult.Failure)
        assertTrue(chat.resetBotMemory() is M4CResult.Failure)
        assertTrue(chat.selectModel(ComposerSelection(modelId = "claude-opus")) is M4CResult.Failure)
        assertTrue(chat.sendMessage("Hello") is M4CResult.Failure)
        assertEquals(emptyList<String>(), bridge.sentRpcs.map { it.method }.filter { it in changes })
    }

    @Test
    fun aNamedBotCanBeWrittenToWhenTheBotListBreaks() = appTest {
        attach()
        emitMember()
        val chat = linkedChat("ops")
        assertEquals("thr-ops", chat.loadSnapshot().shown().activeThreadId)
        emit("""{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"new","role":"from-a-newer-host","name":"New","sessionThreadId":"thr-new"}}""")
        chat.sendMessage("Still there?").shown()
        assertEquals(listOf("send_input local thr-ops"), writes())
    }

    @Test
    fun anOpenMemberChatComesBackOverANewConnectionInEitherOrder() = appTest {
        attach()
        emitRemoteMain()
        emitMember()
        answers["read_page"] = { page(1..2, hasMore = false) }
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val service = linkedChat("ops")
        val chat = GoatBotFullViewModel(service)
        try {
            chat.load()
            runCurrent()
            for ((round, statusFirst) in listOf(true, false).withIndex()) {
                fun pages() = bridge.sentRpcs.count { it.method == "read_page" && JSONObject(it.paramsJson).getString("threadId") == "thr-ops" }
                val before = pages()
                reconnect()
                assertTrue(service.sendMessage("Too soon") is M4CResult.Failure)
                if (statusFirst) {
                    emitRemoteMain()
                    assertTrue("The bot list is still missing", service.sendMessage("Still too soon") is M4CResult.Failure)
                    emitMember()
                } else {
                    emitMember()
                    emitRemoteMain()
                }
                advanceTimeBy(300)
                runCurrent()
                assertTrue("The open chat asks for what it missed, order $round", pages() > before)
                assertTrue(chat.uiState.value.snapshot!!.isOnline)
                service.sendMessage("Back").shown()
                assertEquals(List(round + 1) { "send_input local thr-ops" }, writes())
            }
            assertTrue(bridge.outbox.isEmpty())
        } finally {
            chat.viewModelScope.cancel()
            Dispatchers.resetMain()
        }
    }

    @Test
    fun aLinkToTheMainBotNeverWritesToThisComputerWhenTheMainIsElsewhere() = appTest {
        attach()
        emitRemoteMain()
        emitMember()
        emitMember(id = "studio-main", role = "main")
        linkedChat("goat").sendMessage("For GOAT").shown()
        assertEquals(listOf("start_thread other goat"), writes())
        val former = linkedChat("studio-main")
        assertFalse(former.loadSnapshot().shown().isOnline)
        assertTrue(former.sendMessage("For the former main") is M4CResult.Failure)
        emitMember(id = "goat")
        val byNode = client.goatBotFull("goat", "node-$ENV")
        assertTrue("A member with the main's id does not take its messages", byNode.sendMessage("For GOAT") is M4CResult.Failure)
        assertEquals(1, writes().size)
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun aLinkToAnUnknownBotWritesToNobody() = appTest {
        attach()
        emitRemoteMain()
        emitMember()
        val chat = linkedChat("ghost")
        val shown = chat.loadSnapshot().shown()
        assertFalse(shown.isOnline)
        assertNull(shown.activeThreadId)
        assertTrue(chat.sendMessage("Anyone there?") is M4CResult.Failure)
        assertEquals(emptyList<String>(), writes())
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun aLinkToAMemberWritesOnlyWhileThisComputerListsIt() = appTest {
        attach()
        emitRemoteMain()
        val chat = linkedChat("ops")
        val links = mutableListOf<GoatBotLink>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { chat.observeLink().collect(links::add) }
        assertTrue("The bot list has not arrived", chat.sendMessage("Too early") is M4CResult.Failure)
        assertEquals(0L, links.last().connection)
        emitMember()
        assertTrue("An open chat hears that the member can be reached", links.last().connection > 0L)
        assertTrue(chat.loadSnapshot().shown().isOnline)
        chat.sendMessage("Check the rollout").shown()
        assertEquals(listOf("send_input local thr-ops"), writes())

        emit("""{"type":"bot_removed","subId":"sub-cards","botId":"ops"}""")
        assertTrue("The bot is gone", chat.sendMessage("Still there?") is M4CResult.Failure)
        assertEquals(1, writes().size)
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun aMessageGoesToTheChatOnScreen() = appTest {
        attach()
        val chat = client.goatBotFull("goat", ENV)
        assertEquals("thr-other", chat.openChat("thr-other").shown().activeThreadId)
        // The bot arrives, and the screen has not caught up yet.
        emitBot()
        assertTrue(chat.sendMessage("Hello") is M4CResult.Success)
        val sent = bridge.sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson).optString("threadId") }
        assertEquals(listOf("thr-other"), sent)
    }

    // ---- The whole app ----

    @Test
    fun aNotificationForATabOpensTheBotOnThatTab() = appTest {
        attach()
        emitBot()
        render()
        navigation.deliverLink("goat2://threads/$ENV/thr-second?prompt=Ship%20it")
        await("the bot's chat") { navigation.stack.map { it.route } == listOf(GoatRoute.GoatBot("goat", ENV)) }
        await("the tab") { shownChat() == "thr-second" }
        await("the link's prompt") { has("Ship it") }
        assertNull("Taken once", navigation.botChatRequest)
    }

    @Test
    fun onlyTheScreenThatOpenedTakesTheRequest() = appTest {
        attach()
        emitBot()
        render()
        navigation.deliverLink("goat2://bot")
        await("GOAT's chat") { navigation.stack.map { it.route } == listOf<GoatRoute>(GoatRoute.GoatBot()) && has("GOAT") }
        val registry = GoatDestinationRegistry().apply { listOf(GoatRouteName.Thread, GoatRouteName.GoatBot).forEach { name -> register(name) {} } }
        GoatNavigator(navigation, registry).push(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(ENV, "thr-second"))))
        await("the tab in the new screen") { shownChat() == "thr-second" }
        val covered = client.goatBotFull(null, null).refreshFromLocalState().shown()
        assertEquals("The screen below keeps its chat", "thr-main", covered.activeThreadId)
    }

    @Test
    fun aNotificationThatStartsTheAppFollowsToTheBotsChat() = appTest {
        attach()
        render()
        navigation.deliverLink("goat2://threads/$ENV/thr-second")
        await("the page") { navigation.stack.isNotEmpty() }
        assertTrue("No bot is known yet", navigation.stack.single().route is GoatRoute.Thread)
        emitBot()
        await("the bot's chat") { navigation.stack.map { it.route } == listOf(GoatRoute.GoatBot("goat", ENV)) }
        await("the tab") { shownChat() == "thr-second" }
    }

    @Test
    fun aMessageThatWasSearchedForIsLookedUpInTheBotsChat() = appTest {
        attach()
        emitBot()
        render()
        ThreadPendingJumps.request("thr-second", "i1")
        // The message is on the second page of two.
        answers["read_page"] = { params ->
            if (params.getString("threadId") != "thr-second") "{}"
            else if (params.getLong("before") > 200L) page(101..200, hasMore = true) else page(1..100, hasMore = false)
        }
        navigation.deliverLink("goat2://threads/$ENV/thr-second")
        await("the message, far above the newest one") { has("Needle") }
        await("the end of the jump") { ThreadPendingJumps.requests.value.isEmpty() }
    }

    // ---- Harness ----

    /** Closes the page before the test ends: an open thread asks its computer for devices for as long as virtual time runs. */
    private fun appTest(body: suspend TestScope.() -> Unit) = runTest {
        try {
            body()
        } finally {
            ui?.close()
        }
    }

    private fun M4CResult<GoatBotFullSnapshot>.shown() = (this as M4CResult.Success).value

    private var service: GoatBotFullService? = null

    private fun shownChat(): String? {
        val chat = service ?: client.goatBotFull("goat", ENV).also { service = it }
        return kotlinx.coroutines.runBlocking { chat.refreshFromLocalState().shown().activeThreadId }
    }

    private fun emit(json: String) = bridge.emitInboundFrame(ENV, socketId, json)

    /** Opens the chat that a link to [bot] on this computer opens. Without [bot] the link names only the computer. */
    private fun linkedChat(bot: String?): GoatBotFullService = client.goatBotFull(bot, ENV)

    /** The main bot moved to the computer "other". The status of this computer says so. */
    private fun emitRemoteMain() = emit("""{"type":"host_status","contractsVersion":2,"poolMain":{"nodeId":"other","botId":"goat"}}""")

    private fun emitMember(id: String = "ops", role: String = "member", tab: String? = null) {
        val tabs = tab?.let { ""","chatTabs":[{"threadId":"$it"}]""" }.orEmpty()
        emit("""{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"$id","role":"$role","name":"$id","sessionThreadId":"thr-$id"$tabs}}""")
        emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
    }

    /** Every message sent, as its method, the computer it is for and the chat or bot it names. */
    private fun writes() = bridge.sentRpcs.filter { it.method == "send_input" || it.method == "start_thread" }.map { rpc ->
        val params = JSONObject(rpc.paramsJson)
        val machine = params.optJSONObject("machine")?.getString("nodeId") ?: "local"
        "${rpc.method} $machine ${params.optString("threadId").ifEmpty { params.optString("botId") }}"
    }

    private fun emitBot() {
        val tabs = JSONArray().put(JSONObject().put("threadId", "thr-second"))
            .put(JSONObject().put("threadId", "thr-closed").put("closedAt", "2026-12-23T08:00:00Z"))
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", "thr-main")
            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).put("chatTabs", tabs)
        emit("""{"type":"cards_reset","subId":"sub-cards"}""")
        emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
        emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
    }

    /** Answers with the ids i1, i2 and so on. The first one says "Needle". */
    private fun page(seqs: IntRange, hasMore: Boolean): String {
        val lines = JSONArray()
        for (seq in seqs) {
            val item = JSONObject().put("id", "i$seq").put("type", "assistant_message").put("text", if (seq == 1) "Needle" else "Line $seq")
            lines.put(JSONObject().put("seq", seq).put("type", "item.completed").put("at", "2026-12-23T08:00:00Z").put("item", item))
        }
        return JSONObject().put("lines", lines).put("hasMore", hasMore).toString()
    }

    private fun TestScope.attach(http: (JSONObject) -> JSONObject = { JSONObject().put("status", 404).put("body", "{}").put("bytesWritten", 2L) }) {
        bridge.rpcResponder = { rpc -> true to (answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: "{}") }
        client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = pairedHostStore(ENV, "Mac Studio"),
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = foregroundApplication(),
            penHttpExecute = { request, _ -> http(request) },
        )
        runCurrent()
        connect(bridge.openedManagedSockets.last().second.socketId)
    }

    /** Ends the connection and answers the one the app opens next. */
    private suspend fun TestScope.reconnect(whileAway: suspend () -> Unit = {}) {
        val ended = socketId
        bridge.emitChange(
            NativeClientChange(
                revision = ++epoch, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = ended, attachmentEpoch = epoch, connected = false,
            ),
        )
        whileAway()
        advanceTimeBy(5_000)
        runCurrent()
        val next = bridge.openedManagedSockets.last().second.socketId
        assertTrue("The app opens a new connection", next != ended)
        connect(next)
        assertEquals(next, client.runtime.attachedSockets[ENV]?.socketId)
    }

    private fun TestScope.connect(socket: String) {
        socketId = socket
        bridge.emitChange(
            NativeClientChange(
                revision = ++epoch, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = socketId, attachmentEpoch = epoch, connected = true,
            ),
        )
        emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-local-01")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))).toString(),
        )
        runCurrent()
    }

    private fun render() {
        ui = Ui { GoatWorkspaceApp(coreClient = client, navigation = navigation) }
    }

    private fun has(text: String) = ui!!.texts().any { it.contains(text) }

    private fun await(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ready()) {
            if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what, at ${navigation.stack.map { it.route }}: ${ui!!.texts()}")
            Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
            ui!!.settle()
        }
    }

    /** The page with its own recomposer: Compose's shared one stays bound to the first Robolectric test's looper. */
    private class Ui(content: @androidx.compose.runtime.Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val job = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            frameClock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: View) {
                if (v is ViewRootForTest) add(v)
                if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        fun texts(): List<String> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }.flatMap { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text)
        }

        fun close() {
            view.disposeComposition()
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val ENV = "env-studio"
    }
}
