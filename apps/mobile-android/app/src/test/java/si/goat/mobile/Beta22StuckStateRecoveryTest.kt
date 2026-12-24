package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveHostRpcSessionCoordinator
import si.goat.mobile.core.rpc.ReplayedHostSubscription
import si.goat.mobile.core.rpc.RustRpcFfiAdapter
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.git.GitLiveSubscriptionController
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.threads.list.ThreadGroupsAndAttentionController
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/** States that used to last until the app was killed: each one now recovers while the app keeps running. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta22StuckStateRecoveryTest {
    private class Store(vararg ids: String, private val keyRef: String? = null) : SecureSecretStore {
        val map = ConcurrentHashMap<String, String>()
        val broken: MutableSet<String> = ConcurrentHashMap.newKeySet()
        val writes = CopyOnWriteArrayList<String>()
        init { map[HOSTS] = JSONArray(ids.map(::host)).toString() }
        private fun host(id: String) = JSONObject().put("environmentId", id).put("label", "Host " + id)
            .put("nodeId", "node-" + id).put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
            .put("deviceId", "dev").put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray())
            .apply { keyRef?.let { put("phoneKeyRef", it) } }
        override fun getString(key: String): String? { check(key !in broken) { "keystore busy" }; return map[key] }
        override fun putString(key: String, value: String): Boolean { writes += key; map[key] = value; return true }
        override fun remove(key: String) = map.remove(key) != null
        override fun contains(key: String) = map.containsKey(key)
        fun savedIds() = JSONArray(map.getValue(HOSTS)).let { all -> (0 until all.length()).map { all.getJSONObject(it).getString("environmentId") } }
    }

    private class RetryBridge(val fake: FakeNativeClientBridge) : NativeClientBridge by fake {
        @Volatile var deadline: Long? = null
        val deadlineReads = CopyOnWriteArrayList<String>()
        override fun nextOutboxRetryDeadlineMs(environmentId: String): Long? { deadlineReads += environmentId; return deadline }
        val lastIdByTopic = ConcurrentHashMap<String, String>()
        private val subSeq = AtomicInteger()

        /** Like the Rust client: every subscribe gets an id of its own. */
        override fun subscribeStream(
            scopeId: String, environmentId: String, socketId: String, attachmentEpoch: Long,
            topic: String, paramsJson: String?, cursor: String?, sendViaPen: Boolean,
        ): NativeRpcOutboundFrame {
            val id = "sub-" + subSeq.incrementAndGet()
            lastIdByTopic[topic] = id
            return fake.subscribeStream(scopeId, environmentId, socketId, attachmentEpoch, topic, paramsJson, cursor, sendViaPen)
                .copy(subscriptionId = id)
        }
    }

    private inner class Phone(val scope: TestScope, val store: Store) {
        val bridge = FakeNativeClientBridge()
        val retry = RetryBridge(bridge)
        private var revision = 0L
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = retry, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), clockMs = { START_MS + scope.testScheduler.currentTime },
        )

        fun dials(id: String = HUB) = bridge.openedManagedSockets.count { it.first == id }
        private fun state(id: String, socketId: String, connected: Boolean) {
            revision += 1L
            bridge.emitChange(
                NativeClientChange(kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id, socketId = socketId,
                    connected = connected, attachmentEpoch = if (connected) revision else 0L, closeCode = if (connected) null else 1006, revision = revision),
            )
            scope.runCurrent()
        }
        fun connect(id: String = HUB): String =
            bridge.openedManagedSockets.last { it.first == id }.second.socketId.also { state(id, it, true) }
        fun drop(socketId: String, id: String = HUB) = state(id, socketId, false)
        fun pairing() = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.DEV, secretStore = store, onPairingState = {}, onHostPaired = {},
            onOpenManagedSocket = { _, _ -> }, ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler),
        )
    }

    private fun phoneTest(store: Store = Store(HUB), body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this, store)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.client.workspace.value.hosts.forEach { phone.client.disconnectHost(it.id) }
        }
    }

    // ---- SL-03: the saved computers could not be read at launch ----

    private fun lockedStore() = Store(HUB, OTHER).apply { broken += HOSTS }

    @Test
    fun savedComputersAreReadAgainAfterAFailedLaunch() = phoneTest(lockedStore()) { phone ->
        assertTrue(phone.client.workspace.value.connectionState is CoreConnectionState.Error)
        phone.store.broken.clear()
        advanceTimeBy(1_500L)
        runCurrent()
        assertEquals(setOf(HUB, OTHER), phone.client.workspace.value.hosts.map { it.id }.toSet())
        assertEquals(1, phone.dials())
        advanceTimeBy(20_000L)
        runCurrent()
        assertEquals("the launch dials run once", 1, phone.bridge.openedManagedSockets.map { it.second.socketId }.count { it.startsWith("pen-" + OTHER) })
    }

    @Test
    fun openingTheAppAndPullingReadTheSavedComputersAgain() {
        for (trigger in listOf<suspend (LiveGoatCoreClient) -> Unit>({ it.didBecomeActive() }, { it.refreshWorkspace() })) {
            phoneTest(lockedStore()) { phone ->
                advanceTimeBy(120_000L) // every automatic attempt has failed
                runCurrent()
                phone.store.broken.clear()
                val done = async { trigger(phone.client) }
                runCurrent()
                assertEquals(1, phone.dials())
                done.cancel()
            }
        }
    }

    @Test
    fun aNewComputerNeverReplacesAListThatCouldNotBeRead() = phoneTest(lockedStore()) { phone ->
        val pairing = phone.pairing()
        fun add() = pairing.upsertCloudAdmittedHost("new", "node-new", "New", "KEY", "dev", listOf("wss://relay.example.test"), emptyList())
        assertThrows(HostStorageFailure::class.java) { add() }
        assertEquals("nothing was overwritten", listOf(HUB, OTHER), phone.store.savedIds())
        phone.store.broken.clear()
        add()
        assertEquals(listOf(HUB, OTHER, "new"), phone.store.savedIds())
    }

    // ---- SL-07: the restored key could not be read for a moment ----

    @Test
    fun aBusyKeystoreIsRetriedAndNeverAsksToPairAgain() = phoneTest(Store(HUB, keyRef = KEY).apply { map[KEY] = "key"; broken += KEY }) { phone ->
        assertEquals(0, phone.dials())
        assertFalse(phone.client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        phone.store.broken.clear()
        advanceTimeBy(5_000L)
        runCurrent()
        assertEquals(1, phone.dials())
    }

    @Test
    fun aMissingRestoredKeyStillAsksToPairAgain() = phoneTest(Store(HUB, keyRef = KEY)) { phone ->
        assertTrue(phone.client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        advanceTimeBy(120_000L)
        assertEquals(0, phone.dials())
    }

    // ---- SL-02: a message whose delivery failed for a moment ----

    @Test
    fun aDeferredMessageIsSentAgainOnTheSameHealthyConnection() = phoneTest { phone ->
        phone.retry.deadline = START_MS + 20_000L
        phone.connect()
        val attempts = phone.bridge.outboxTakeReadyGenerations.size
        advanceTimeBy(10_000L)
        runCurrent()
        assertEquals("not before its time", attempts, phone.bridge.outboxTakeReadyGenerations.size)
        phone.retry.deadline = null
        advanceTimeBy(10_500L)
        runCurrent()
        assertEquals(attempts + 1, phone.bridge.outboxTakeReadyGenerations.size)
        advanceTimeBy(20_000L)
        runCurrent()
        assertEquals("nothing left to retry", attempts + 1, phone.bridge.outboxTakeReadyGenerations.size)
    }

    @Test
    fun aRetryNeverRunsOnAClosedConnectionOrInATightLoop() = phoneTest { phone ->
        phone.retry.deadline = START_MS // always overdue
        val socket = phone.connect()
        val before = phone.bridge.outboxTakeReadyGenerations.size
        advanceTimeBy(5_000L)
        runCurrent()
        assertTrue(phone.bridge.outboxTakeReadyGenerations.size - before in 1..5)
        phone.retry.deadline = START_MS + 8_000L
        advanceTimeBy(1_100L)
        phone.drop(socket)
        val closed = phone.bridge.outboxTakeReadyGenerations.size
        advanceTimeBy(10_000L)
        runCurrent()
        assertEquals(closed, phone.bridge.outboxTakeReadyGenerations.size)
    }

    // ---- SL-10: a Git screen opened while the machine was away ----

    @Test
    fun aGitScreenOpenedOfflineStartsUpdatingOnceTheMachineIsBack() = phoneTest { phone ->
        val git = GitLiveSubscriptionController()
        git.start(phone.client, HUB, "/repo", null)
        assertTrue(git.isRunning)
        assertTrue(phone.bridge.sentSubscriptions.isEmpty())
        val socket = phone.connect()
        val topics = phone.bridge.sentSubscriptions.filter { it.socketId == socket }.map { it.topic }
        assertEquals(1, topics.count { it == "subscribe_vcs_branch" })
        assertEquals(1, topics.count { it == "subscribe_workspace" })

        git.stop()
        phone.drop(socket)
        advanceTimeBy(2_000L)
        runCurrent()
        val next = phone.connect()
        assertTrue("a closed screen is not subscribed again",
            phone.bridge.sentSubscriptions.none { it.socketId == next && it.topic == "subscribe_vcs_branch" })
    }

    @Test
    fun aGitScreenClosedBeforeTheMachineIsBackNeverSubscribes() = phoneTest { phone ->
        val git = GitLiveSubscriptionController()
        git.start(phone.client, HUB, "/repo", null)
        git.stop()
        phone.connect()
        assertTrue(phone.bridge.sentSubscriptions.none { it.topic == "subscribe_vcs_branch" })
    }

    @Test
    fun aSingleQuestionStillFailsAtOnceWhileOffline() = phoneTest { phone ->
        assertNull(phone.client.runtime.subscribeOnHostWithId("ws:settings:once", HUB, "subscribe_settings", null))
        assertNull(phone.client.runtime.subscribeOnHostWithId("vcs:x", "unknown", "subscribe_vcs_status", null))
    }

    // ---- Screens that only take frames with the subscription id they first got ----

    private fun groups(sub: String, name: String) = JSONObject().put("type", "thread_groups").put("subId", sub).put(
        "groups",
        JSONArray().put(
            JSONObject().put("groupId", name).put("id", name).put("name", name).put("title", name).put("position", 1)
                .put("createdAt", "2026-12-22T00:00:00Z").put("updatedAt", "2026-12-22T00:00:00Z"),
        ),
    ).toString()

    private fun TestScope.pull(phone: Phone, socket: String) {
        val refresh = async { phone.client.refreshWorkspace() }
        runCurrent()
        val question = JSONObject(phone.bridge.sentRawTextFrames.last { "link-check" in it.second }.second).getString("subId")
        phone.bridge.emitInboundFrame(HUB, socket, JSONObject().put("type", "host_status").put("subId", question).toString())
        runCurrent()
        assertTrue(refresh.isCompleted)
    }

    @Test
    fun threadGroupsKeepUpdatingAfterAPullAndAfterAReconnect() = phoneTest { phone ->
        val first = phone.connect()
        val screen = ThreadGroupsAndAttentionController(phone.client, HUB, backgroundScope)
        screen.start()
        val held = phone.retry.lastIdByTopic.getValue("subscribe_thread_groups")
        pull(phone, first)
        val afterPull = phone.retry.lastIdByTopic.getValue("subscribe_thread_groups")
        assertTrue("a hub may have ended the stream, so a pull asks again", afterPull != held && held in phone.bridge.unsubscribedIds)
        phone.bridge.emitInboundFrame(HUB, first, groups(afterPull, "a"))
        assertEquals(listOf("a"), screen.groupsState.value.groups.map { it.groupId })

        phone.drop(first)
        advanceTimeBy(2_000L)
        runCurrent()
        val second = phone.connect()
        val replayed = phone.retry.lastIdByTopic.getValue("subscribe_thread_groups")
        assertTrue(replayed != held)
        phone.bridge.emitInboundFrame(HUB, second, groups(replayed, "b"))
        assertEquals(listOf("b"), screen.groupsState.value.groups.map { it.groupId })
        screen.stop()
        assertTrue("closing ends the subscription the host has now", replayed in phone.bridge.unsubscribedIds)
    }

    /** The coordinator's own counter and the bridge's both make "sub-N", and a reconnect lets them drift apart. */
    @Test
    fun closingAScreenEndsOnlyItsOwnStreamWhenTheTwoCountersDiffer() {
        val endedInRust = mutableListOf<String>()
        val rust = object : RustRpcFfiAdapter {
            private var next = 1
            override fun configuredMaxPendingPerEnv() = 128
            override fun attachSocket(environmentId: String, socketId: String) = 1L
            override fun clearRevocation(environmentId: String) = false
            override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?) = false
            override fun subscribe(
                scopeId: String, environmentId: String, socketId: String, attachmentEpoch: Long,
                topic: String, paramsJson: String?, cursor: String?,
            ) = ReplayedHostSubscription("sub-" + ++next, scopeId, environmentId, topic, paramsJson, cursor, null, true)
            override fun unsubscribe(subscriptionId: String): String? { endedInRust += subscriptionId; return null }
            override fun replaySubscriptionsForEnvironment(environmentId: String, socketId: String, attachmentEpoch: Long) =
                emptyList<ReplayedHostSubscription>()
        }
        val coordinator = LiveHostRpcSessionCoordinator(ffiAdapter = rust)
        coordinator.attachSocket(HUB, "s")
        for ((index, scope) in listOf("thread:t", "git:branch", "git:status").withIndex()) {
            coordinator.registerSubscription(scope, HUB, "s", null, "subscribe_x", null, null)
            coordinator.bindSubscriptionId(HUB, scope, "sub-" + (index + 1))
        }
        assertEquals("sub-2", coordinator.unregisterSubscription(HUB, "sub-2"))
        assertEquals("the thread stays", "sub-1", coordinator.subscriptionIdForScope(HUB, "thread:t"))
        assertNull(coordinator.subscriptionIdForScope(HUB, "git:branch"))
        assertEquals("Rust ends the branch by its own id", listOf("sub-3"), endedInRust)

        // Leaving a thread forgets its scope first and then ends the id: nothing else may match it.
        coordinator.removeScope(HUB, "git:status")
        endedInRust.clear()
        assertEquals("sub-2", coordinator.unregisterSubscription(HUB, "sub-2"))
        assertEquals("sub-1", coordinator.subscriptionIdForScope(HUB, "thread:t"))
        assertTrue(endedInRust.isEmpty())
    }

    @Test
    fun aPullAsksAgainForAnOpenGitScreen() = phoneTest { phone ->
        val socket = phone.connect()
        phone.client.runtime.subscribeOnHostWithId("git:x", HUB, "subscribe_vcs_status", null)
        val old = phone.retry.lastIdByTopic.getValue("subscribe_vcs_status")
        pull(phone, socket)
        val now = phone.retry.lastIdByTopic.getValue("subscribe_vcs_status")
        assertTrue(now != old && old in phone.bridge.unsubscribedIds)
        assertEquals(now, phone.client.runtime.rpcCoordinator.subscriptionIdForScope(HUB, "git:x"))
    }

    @Test
    fun aPullReplacesTheSharedListsInsteadOfAddingCopies() = phoneTest { phone ->
        val socket = phone.connect()
        val old = phone.retry.lastIdByTopic.getValue("subscribe_inbox")
        pull(phone, socket)
        assertTrue(phone.retry.lastIdByTopic.getValue("subscribe_inbox") != old)
        assertTrue(old in phone.bridge.unsubscribedIds)
    }

    @Test
    fun twoScreensOpenedOfflineOnOneScopeDoNotEndEachOther() = phoneTest { phone ->
        fun open() = phone.client.runtime.subscribeOnHostWithId("pr:x", HUB, "subscribe_pull_request", null)!!
        val first = open()
        open()
        phone.client.runtime.unsubscribeOnHost(HUB, first)
        phone.connect()
        assertEquals(1, phone.bridge.sentSubscriptions.count { it.topic == "subscribe_pull_request" })
    }

    @Test
    fun aDamagedListIsKeptAsideAndPairingWorks() = phoneTest(Store().apply { map[HOSTS] = "[{" }) { phone ->
        phone.pairing().upsertCloudAdmittedHost("new", "node-new", "New", "KEY", "dev", listOf("wss://relay.example.test"), emptyList())
        assertEquals(listOf("new"), phone.store.savedIds())
        assertEquals("[{", phone.store.map["$HOSTS.unreadable"])
    }

    // ---- SL-08: browser tabs of a session that is over ----

    private class TabsClient(val live: GoatCoreClient, override val workspace: MutableStateFlow<WorkspaceSnapshot>) : GoatCoreClient by live

    private fun owner(tab: String, sub: String) = JSONObject().put("type", "browser_tab_owner").put("threadId", "t").put("tabId", tab).put("subId", sub)
    private fun caughtUp(sub: String, epoch: String) =
        JSONObject().put("type", "browser_tab_owners_caught_up").put("threadId", "t").put("subId", sub).put("ownerEpoch", epoch).put("tabsComplete", true)

    @Test
    fun aNewListOfBrowserTabsReplacesTheOldOne() = phoneTest { phone ->
        phone.connect()
        val services = LiveWave11FThreadServices(phone.client)
        val tabs = services.browserTabs(HUB, "t")
        listOf(owner("a", "s1"), owner("b", "s1"), caughtUp("s1", "e1")).forEach { services.onBrowserTabOwnerFrame(HUB, it) }
        assertEquals(listOf("a", "b"), tabs.value.map { it.tabId })
        services.onBrowserTabOwnerFrame(HUB, owner("c", "s1"))
        assertEquals(listOf("a", "b", "c"), tabs.value.map { it.tabId })
        listOf(owner("b", "s2"), caughtUp("s2", "e2")).forEach { services.onBrowserTabOwnerFrame(HUB, it) }
        assertEquals(listOf("b"), tabs.value.map { it.tabId })
        services.close()
    }

    @Test
    fun browserTabsGoAwayWithTheConnection() = phoneTest { phone ->
        phone.connect()
        val snapshot = phone.client.workspace.value
        val client = TabsClient(phone.client, MutableStateFlow(snapshot))
        val services = LiveWave11FThreadServices(client)
        val tabs = services.browserTabs(HUB, "t")
        services.onBrowserTabOwnerFrame(HUB, owner("a", "s1"))
        assertEquals(1, tabs.value.size)
        client.workspace.value = snapshot.copy(hosts = snapshot.hosts.map { it.copy(isOnline = false) })
        assertEquals(0, tabs.value.size)
        client.workspace.value = snapshot
        assertEquals("gone until the host lists them again", 0, tabs.value.size)
        assertNotNull(services)
        services.close()
    }

    private companion object {
        const val START_MS = 1_766_000_000_000L
        const val HUB = "hub"
        const val OTHER = "other"
        const val KEY = "goat.pen.key.test"
        const val HOSTS = LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS
    }
}
