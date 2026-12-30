package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.BackgroundSocketClose
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.testsupport.InMemorySecretStore

/** In the background a connection stays only as long as its alerts have no other way to the phone. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class BackgroundSocketCloseTest {
    private inner class Phone(private val scope: TestScope) {
        val bridge = FakeNativeClientBridge().apply { pushRegisterHandler = { _, _, _, _, _, _, _, _ -> pushRelayAccepts } }
        var pushRelayAccepts = true
        private var revision = 0L
        private val store = InMemorySecretStore().apply {
            val hosts = listOf(HUB, OTHER).map { id ->
                JSONObject().put("environmentId", id).put("label", id).put("nodeId", "node-" + id)
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev").put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray())
            }
            putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, JSONArray(hosts).toString())
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), clockMs = { 1_000_000L + scope.testScheduler.currentTime },
            alertContext = ApplicationProvider.getApplicationContext<Context>(),
        )

        fun dials(id: String = HUB) = bridge.openedManagedSockets.count { it.first == id }
        fun socket(id: String = HUB) = bridge.openedManagedSockets.last { it.first == id }.second.socketId
        fun isConnected(id: String = HUB) = client.runtime.isConnected(id)

        fun connect(id: String = HUB, capabilities: List<String> = listOf("phone_alerts/1")) {
            revision += 1L
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id, socketId = socket(id),
                    connected = true, attachmentEpoch = revision, closeCode = null, revision = revision,
                ),
            )
            val hello = JSONObject().put("type", "phone_hello").put("environmentId", id).put("label", id).put("phoneId", "phone")
                .put("hello", JSONObject().put("capabilities", JSONArray(capabilities)))
                .put("push", JSONObject().put("baseUrl", "https://push.example").put("accountId", "acct").put("entitlement", "ent"))
            bridge.emitInboundFrame(id, socket(id), hello.toString())
            scope.runCurrent()
        }

        suspend fun registerPush(token: String = "fcm-token") = (client as PushRegistrationClient).registerFcmPushToken(token)
        suspend fun stop() = client.workspace.value.hosts.forEach { client.disconnectHost(it.id) }
    }

    private fun phoneTest(body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.stop()
        }
    }

    @Test
    fun aConnectionWithPushClosesAfterHalfAMinuteAndComesBackWithTheApp() = phoneTest { phone ->
        phone.connect()
        assertEquals(CoreActionResult.Accepted, phone.registerPush())
        val first = phone.socket()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS - 1_000L)
        runCurrent()
        assertTrue("a short look at another app costs no new connection", phone.isConnected())
        advanceTimeBy(1_500L)
        runCurrent()
        assertFalse(phone.isConnected())
        assertTrue(phone.bridge.closedSocketIds.any { it.first == first })
        val dials = phone.dials()
        advanceTimeBy(60 * 60_000L)
        assertEquals("nothing is dialled in the background", dials, phone.dials())

        phone.client.willEnterForeground()
        phone.client.didBecomeActive()
        runCurrent()
        assertEquals("the app dials at once", dials + 1, phone.dials())
        phone.connect()
        assertTrue(phone.isConnected())
        assertTrue(
            "the new connection asks for what it missed",
            phone.bridge.sentSubscriptions.any { it.socketId == phone.socket() && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS },
        )
    }

    @Test
    fun aConnectionWithoutPushStays() = phoneTest { phone ->
        phone.connect()
        phone.pushRelayAccepts = false
        assertTrue(phone.registerPush() is CoreActionResult.Unavailable)
        phone.client.didEnterBackground()
        advanceTimeBy(60 * 60_000L)
        runCurrent()
        assertTrue("its alerts have no other way", phone.isConnected())
        // The relay takes the token later, still in the background.
        phone.pushRelayAccepts = true
        phone.registerPush()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertFalse(phone.isConnected())
    }

    @Test
    fun aComputerThatSendsNoPhoneAlertsKeepsItsConnection() = phoneTest { phone ->
        phone.connect(capabilities = emptyList())
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(10 * 60_000L)
        runCurrent()
        assertTrue("the app makes these alerts from what comes over the connection", phone.isConnected())
    }

    @Test
    fun comingBackInTimeKeepsTheConnection() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        val dials = phone.dials()
        phone.client.didEnterBackground()
        advanceTimeBy(20_000L)
        phone.client.willEnterForeground()
        phone.client.didBecomeActive()
        advanceTimeBy(20_000L)
        runCurrent()
        assertTrue(phone.bridge.closedSocketIds.none { it.third == "background" })
        assertEquals(dials, phone.dials())
    }

    /** Approve, Deny and Reply on a notification while its connection is closed. */
    @Test
    fun anAnswerFromANotificationConnectsFirstAndRestsAgain() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertFalse(phone.isConnected())
        val dials = phone.dials()

        val ready = async { phone.client.withConnectionForAnswer(HUB, 7_000L) {} }
        runCurrent()
        assertEquals(dials + 1, phone.dials())
        assertFalse("it waits for the connection", ready.isCompleted)
        phone.connect()
        assertTrue(ready.isCompleted)
        phone.bridge.rpcResponder = { true to "{}" }
        assertEquals(CoreActionResult.Accepted, phone.client.respondToInlineApproval(HUB + "::t", "r1", approve = true))

        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertFalse("and closes again", phone.isConnected())
    }

    @Test
    fun anAnswerForAComputerThatIsAwayGivesUpInTime() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        val ready = async { phone.client.withConnectionForAnswer(HUB, 7_000L) {} }
        advanceTimeBy(6_900L)
        assertFalse(ready.isCompleted)
        advanceTimeBy(200L)
        runCurrent()
        assertTrue(ready.isCompleted)
    }

    /** The app keeps some connections in the background, and nobody notices there that one of them died. */
    @Test
    fun anAnswerOverASocketThatDiedInTheBackgroundGetsANewOneFirst() = phoneTest { phone ->
        phone.connect()
        phone.client.didEnterBackground()
        runCurrent()
        val dead = phone.socket()
        val dials = phone.dials()
        phone.bridge.answersLinkQuestions = false
        var sent = 0
        val ready = async { phone.client.withConnectionForAnswer(HUB, 7_000L) { sent += 1 } }
        runCurrent()
        assertEquals("Not over a socket nobody checked", 0, sent)
        advanceTimeBy(3_200L)
        runCurrent()
        assertTrue(phone.bridge.closedSocketIds.any { it.first == dead })
        assertEquals(dials + 1, phone.dials())
        assertEquals(0, sent)
        phone.connect()
        runCurrent()
        assertTrue(ready.isCompleted)
        advanceTimeBy(20_000L)
        assertEquals("Sent once", 1, sent)
        assertEquals("One dial", dials + 1, phone.dials())
    }

    @Test
    fun anAnswerOverASocketThatWorksIsSentAtOnce() = phoneTest { phone ->
        phone.connect()
        phone.client.didEnterBackground()
        runCurrent()
        val dials = phone.dials()
        val questions = phone.bridge.sentRawTextFrames.count { "link-check-" in it.second }
        var sent = 0
        val ready = async { phone.client.withConnectionForAnswer(HUB, 7_000L) { sent += 1 } }
        runCurrent()
        advanceTimeBy(200L)
        assertTrue(ready.isCompleted)
        assertEquals(1, sent)
        assertTrue("The computer was asked", phone.bridge.sentRawTextFrames.count { "link-check-" in it.second } > questions)
        assertEquals(dials, phone.dials())
    }

    @Test
    fun anAnswerForAComputerThatDiedIsSentOnceAndInTime() = phoneTest { phone ->
        phone.connect()
        phone.client.didEnterBackground()
        runCurrent()
        val dials = phone.dials()
        phone.bridge.answersLinkQuestions = false
        var sent = 0
        val ready = async { phone.client.withConnectionForAnswer(HUB, 7_000L) { sent += 1 } }
        advanceTimeBy(6_900L)
        assertEquals(0, sent)
        advanceTimeBy(300L)
        runCurrent()
        assertTrue(ready.isCompleted)
        assertEquals(1, sent)
        assertEquals("One dial, however long it takes", dials + 1, phone.dials())
    }

    /** Nobody knows what became of an answer whose socket was closed under it. */
    @Test
    fun aSecondAnswerDoesNotCloseTheSocketOfTheFirst() = phoneTest { phone ->
        phone.connect()
        phone.client.didEnterBackground()
        runCurrent()
        val socket = phone.socket()
        val reply = CompletableDeferred<Unit>()
        val first = async { phone.client.withConnectionForAnswer(HUB, 7_000L) { reply.await() } }
        advanceTimeBy(200L)
        phone.bridge.answersLinkQuestions = false
        val second = async { phone.client.withConnectionForAnswer(HUB, 7_000L) {} }
        advanceTimeBy(3_500L)
        assertTrue(second.isCompleted)
        assertFalse(phone.bridge.closedSocketIds.any { it.first == socket })
        reply.complete(Unit)
        runCurrent()
        assertTrue(first.isCompleted)
    }

    private suspend fun TestScope.closedInBackground(phone: Phone) {
        phone.connect()
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertFalse(phone.isConnected())
    }

    @Test
    fun onlyTheComputerWithPushIsClosed() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.client.reconnectNewTaskEnvironment(OTHER)
        runCurrent()
        phone.connect(OTHER)
        phone.client.didEnterBackground()
        advanceTimeBy(10 * 60_000L)
        runCurrent()
        assertFalse(phone.isConnected())
        assertTrue("nobody registered this phone there", phone.isConnected(OTHER))
    }

    /** Google gives the phone a new token: the relay of a closed computer would send to the old one. */
    @Test
    fun aNewTokenOpensAClosedConnectionUntilTheRelayHasIt() = phoneTest { phone ->
        closedInBackground(phone)
        val dials = phone.dials()
        assertTrue(phone.registerPush("new-token") is CoreActionResult.Unavailable)
        runCurrent()
        assertEquals(dials + 1, phone.dials())
        phone.connect()
        advanceTimeBy(10 * 60_000L)
        runCurrent()
        assertTrue("alerts have no other way yet", phone.isConnected())
        assertEquals(CoreActionResult.Accepted, phone.registerPush("new-token"))
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertFalse(phone.isConnected())
    }

    @Test
    fun aRegistrationThatFailsLaterKeepsTheConnection() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.pushRelayAccepts = false
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(10 * 60_000L)
        runCurrent()
        assertTrue(phone.isConnected())
    }

    @Test
    fun anAnswerForAMachineBehindAHubConnectsTheHub() = phoneTest { phone ->
        phone.connect()
        val machine = JSONObject().put("nodeId", "remote").put("name", "remote").put("state", "online").put("path", "relay")
        phone.bridge.emitInboundFrame(
            HUB, phone.socket(), JSONObject().put("type", "fleet_summary").put("machines", JSONArray().put(machine)).toString(),
        )
        runCurrent()
        closedInBackground(phone)
        val dials = phone.dials()
        val ready = async { phone.client.withConnectionForAnswer("remote", 7_000L) {} }
        runCurrent()
        assertEquals(dials + 1, phone.dials())
        phone.connect()
        assertTrue(ready.isCompleted)
    }

    @Test
    fun theConnectionStaysWhileAnAnswerIsOnItsWay() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS - 1_000L)
        val answered = CompletableDeferred<Unit>()
        val answer = async { phone.client.withConnectionForAnswer(HUB, 7_000L) { answered.await() } }
        advanceTimeBy(5_000L)
        runCurrent()
        assertTrue(phone.isConnected())
        answered.complete(Unit)
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 1_000L)
        runCurrent()
        assertTrue(answer.isCompleted)
        assertFalse(phone.isConnected())
    }

    @Test
    fun theConnectionStaysWhileARequestWaitsForItsAnswer() = phoneTest { phone ->
        phone.connect()
        phone.registerPush()
        phone.bridge.rpcResponder = null
        val params = JSONObject().put("threadId", "t").put("checkpointId", "c")
        val restore = async { phone.client.runtime.rpc.performCanonicalRpc(HUB, "checkpoint_restore", params, "restore-1") }
        runCurrent()
        phone.client.didEnterBackground()
        advanceTimeBy(BackgroundSocketClose.DELAY_MS + 5_000L)
        runCurrent()
        assertFalse(restore.isCompleted)
        assertTrue(phone.isConnected())
        advanceTimeBy(5 * 60_000L)
        runCurrent()
        assertTrue(restore.isCompleted)
        assertFalse(phone.isConnected())
    }

    @Test
    fun openingTheAppAfterAnAnswerDialsNoSecondConnection() = phoneTest { phone ->
        closedInBackground(phone)
        val answer = async { phone.client.withConnectionForAnswer(HUB, 7_000L) {} }
        runCurrent()
        phone.connect()
        assertTrue(answer.isCompleted)
        val dials = phone.dials()
        phone.client.willEnterForeground()
        phone.client.didBecomeActive()
        advanceTimeBy(1_000L)
        runCurrent()
        assertEquals(dials, phone.dials())
        assertTrue(phone.isConnected())
    }

    @Test
    fun aBotChatOnScreenIsTheThreadTheNativeSideWatches() = phoneTest { phone ->
        val screen = Any()
        phone.client.enterThread(HUB, "bot-chat", screen)
        assertEquals(NativeClientSurface.Thread(HUB, "bot-chat"), phone.bridge.activeSurfaces.last())
        phone.client.leaveThread(HUB, "bot-chat", screen)
        assertEquals(NativeClientSurface.Workspace, phone.bridge.activeSurfaces.last())
    }

    /** A back gesture shows the page below for a moment. When it is cancelled, only that page leaves. */
    @Test
    fun aCancelledBackGestureKeepsTheThreadWatched() = phoneTest { phone ->
        val (below, above) = Any() to Any()
        phone.client.enterThread(HUB, "above", above)
        phone.client.enterThread(HUB, "below", below)
        phone.client.leaveThread(HUB, "below", below)
        assertEquals(NativeClientSurface.Thread(HUB, "above"), phone.bridge.activeSurfaces.last())
        phone.client.leaveThread(HUB, "above", above)
        assertEquals(NativeClientSurface.Workspace, phone.bridge.activeSurfaces.last())
    }

    /** A link to a thread names its machine by the node, and the frames come from the paired computer. */
    @Test
    fun aThreadOpenedByTheNodeOfItsMachineIsWatchedOnThePairedComputer() = phoneTest { phone ->
        phone.connect()
        val screen = Any()
        phone.client.enterThread("node-" + HUB, "t", screen)
        assertEquals(NativeClientSurface.Thread(HUB, "t"), phone.bridge.activeSurfaces.last())
        phone.client.leaveThread("node-" + HUB, "t", screen)
        assertEquals(NativeClientSurface.Workspace, phone.bridge.activeSurfaces.last())
    }

    /** What a push starts dials nothing by itself, also not the active computer. */
    @Test
    fun onlyWhatSomebodyAskedForIsDialledInTheBackground() = phoneTest { phone ->
        closedInBackground(phone)
        val dials = phone.dials()
        phone.client.runtime.dialHost(requireNotNull(phone.client.runtime.hostLookup(HUB)))
        runCurrent()
        assertEquals(dials, phone.dials())
    }

    private companion object {
        const val HUB = "hub"
        const val OTHER = "other"
    }
}
