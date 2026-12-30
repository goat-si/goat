package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotTargetRoute
import si.goat.mobile.features.bots.LiveGoatBotThreadPages
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotChatBarePagesHistoryTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean): Pair<Long, String>? = null
                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean): Long = seq
            }
        }
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
    }

    @After
    fun tearDown() {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = null
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        Dispatchers.resetMain()
    }

    @Test
    fun openingBotChatBridgesAcrossTwelvePagesOfHiddenAuditLogsToShowVisibleMessage() = runTest {
        val log = buildList {
            add(userMessage(1, "19:16 보고 내용 확인해줘"))
            add(assistantMessage(2, "19:16 보고 내용: 백업과 감사 준비 완료."))
            // 12+ pages (620 lines) of hidden tool calls, watchdog wakes, and NO_REPLY endings after seq 2.
            for (seq in 3..622) {
                add(
                    when (seq % 4) {
                        0 -> silentAssistant(seq)
                        1 -> watchdogNotice(seq)
                        else -> toolLine(seq)
                    },
                )
            }
        }
        val rig = startRig(log)
        val pages = LiveGoatBotThreadPages(rig.client.runtime, ConcurrentHashMap(), ConcurrentHashMap())
        val route = BotTargetRoute(ENV, targetNodeId = null, isRemoteHub = false, expectedPoolOwner = null, hostStatus = null)
        val scopedKey = HostScopedThreadId.format(ENV, THREAD)

        launch { pages.open(route, THREAD, forceReadPage = true) }
        rig.pump()

        val items = rig.client.runtime.threadFlows[scopedKey]?.value?.items.orEmpty()
        assertTrue(
            "Opening a bot chat buried under 620 hidden lines must auto-bridge to the visible 19:16 message; items=${items.size}",
            items.any { it.kind == ThreadMessageKind.ASSISTANT && it.body.contains("19:16 보고 내용") },
        )
        val limits = rig.readPageLimits()
        assertTrue("Page limit should escalate up to 500 across bare pages, got $limits", limits.any { it >= 400 })
    }

    @Test
    fun loadingOlderBotHistoryBridgesAcrossTwelvePagesOfHiddenLogsInOneCallWithoutFalseError() = runTest {
        val log = buildList {
            add(userMessage(1, "Earlier question"))
            add(assistantMessage(2, "19:16 보고 내용: 이전 보고입니다."))
            // 650 hidden tool/watchdog/silent lines between the two visible conversations.
            for (seq in 3..652) {
                add(if (seq % 3 == 0) silentAssistant(seq) else toolLine(seq))
            }
            add(userMessage(653, "Latest question"))
            add(assistantMessage(654, "Latest reply"))
        }
        val rig = startRig(log)
        val pages = LiveGoatBotThreadPages(rig.client.runtime, ConcurrentHashMap(), ConcurrentHashMap())
        val route = BotTargetRoute(ENV, targetNodeId = null, isRemoteHub = false, expectedPoolOwner = null, hostStatus = null)
        val scopedKey = HostScopedThreadId.format(ENV, THREAD)

        launch { pages.open(route, THREAD, forceReadPage = true) }
        rig.pump()

        var result: Boolean? = null
        launch { result = pages.loadOlder(route, THREAD, scopedKey) }
        rig.pump()

        assertEquals("Single loadOlder across 650 hidden lines should succeed without false offline error", true, result)
        val items = rig.client.runtime.threadFlows[scopedKey]?.value?.items.orEmpty()
        assertTrue(
            "Visible 19:16 message must be loaded in one loadOlder burst",
            items.any { it.kind == ThreadMessageKind.ASSISTANT && it.body.contains("19:16 보고 내용") },
        )
        val limits = rig.readPageLimits()
        assertTrue("Page limit should escalate across bare pages, got $limits", limits.any { it >= 400 })
    }

    private inner class Rig(val log: List<JSONObject>, val scope: TestScope) {
        val bridge = FakeNativeClientBridge()
        lateinit var client: LiveGoatCoreClient
        var socketId: String = ""
        private val answered = HashSet<String>()

        fun readPageLimits(): List<Int> =
            bridge.sentRpcs.filter { it.method == "read_page" }.map { JSONObject(it.paramsJson).getInt("limit") }

        fun pump() {
            scope.runCurrent()
            while (true) {
                val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered } ?: return
                answered += next.requestId
                val answer = if (next.method == "read_page") {
                    val params = JSONObject(next.paramsJson)
                    val before = params.getLong("before")
                    val limit = params.getInt("limit").coerceAtMost(500)
                    val older = log.filter { it.getLong("seq") < before }
                    val slice = older.takeLast(limit)
                    JSONObject()
                        .put("threadId", THREAD)
                        .put("hasMore", older.size > slice.size)
                        .put("lines", JSONArray(slice))
                        .toString()
                } else {
                    "{}"
                }
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                        environmentId = next.environmentId,
                        requestId = next.requestId,
                        method = next.method,
                        ok = true,
                        resultJson = answer,
                        revision = 1_000L + answered.size,
                    ),
                )
                scope.runCurrent()
            }
        }
    }

    private fun TestScope.startRig(log: List<JSONObject>): Rig {
        val rig = Rig(log, this)
        val store = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        rig.client = LiveGoatCoreClient(
            PenChannel.DEV,
            rig.bridge,
            store,
            UnconfinedTestDispatcher(testScheduler),
            clockMs = { NOW_MS + testScheduler.currentTime },
        )
        runCurrent()
        rig.socketId = rig.bridge.openedManagedSockets.last().second.socketId
        rig.bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = ENV,
                socketId = rig.socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        rig.bridge.emitInboundFrame(
            ENV,
            rig.socketId,
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-1")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))).toString(),
        )
        rig.pump()
        return rig
    }

    private fun line(seq: Int, type: String) = JSONObject()
        .put("seq", seq)
        .put("type", type)
        .put("at", java.time.Instant.ofEpochMilli(NOW_MS - 10_000_000L + seq * 1_000L).toString())

    private fun userMessage(seq: Int, text: String) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "u-$seq").put("type", "user_message").put("status", "completed").put("text", text).put("createdBy", "user"))

    private fun assistantMessage(seq: Int, text: String) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "a-$seq").put("type", "assistant_message").put("status", "completed").put("text", text))

    private fun silentAssistant(seq: Int) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "s-$seq").put("type", "assistant_message").put("status", "completed").put("text", "NO_REPLY"))

    private fun watchdogNotice(seq: Int) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "w-$seq").put("type", "user_message").put("status", "completed").put("text", "[GOAT watchdog: BACKUP_AUDIT] ok").put("createdBy", "system"))

    private fun toolLine(seq: Int) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "t-$seq").put("type", "command_execution").put("input", "audit --step $seq").put("status", "completed"))

    private companion object {
        const val ENV = "env-studio"
        const val THREAD = "thr-bot"
        const val NOW_MS = 1_797_768_000_000L
    }
}
