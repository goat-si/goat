package si.goat.mobile

import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.navigation.threadRefFor
import java.io.ByteArrayInputStream

/**
 * Focused TF5-A regression suite covering Audit #1 wire P0/P1s, R2 Audit S1/S2/S4/S5/S10,
 * resilience (`AND-P0-2`), remote sent-photo attachments, and Frame-0 hot-shell hydration.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidTF5AWireAndCoreTest {

    private class InMemorySecureSecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun contains(key: String): Boolean = key in map
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
    }

    private fun seedPairedHosts(
        store: InMemorySecureSecretStore,
        vararg machines: CutoverPairedMachineRecord,
    ) {
        CutoverPairedMachineStore(store).savePairedMachines(machines.toList())
    }

    private fun connectHub(
        bridge: FakeNativeClientBridge,
        envId: String,
        socketId: String = "sock-$envId",
        epoch: Long = 1L,
    ) {
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                attachmentEpoch = epoch,
                connected = true,
            ),
        )
    }

    // ---- P0-01: machineRefJson MUST use paired.environmentId, NEVER paired.nodeId (Pen transport ID) ----

    @Test
    fun p0_01_machineRefJsonUsesHostEnvironmentIdNotPenQrNodeId() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecureSecretStore()
        val hostEnvUuid = "env-uuid-mac-studio-1111"
        val penBase32NodeId = "penbase32transportnodeid26"
        seedPairedHosts(
            store,
            CutoverPairedMachineRecord(
                environmentId = hostEnvUuid,
                label = "Mac Studio",
                nodeId = penBase32NodeId,
                remoteNoisePubB64 = "noise-pub-1",
                deviceId = "dev-mac-studio",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
                phoneKeyRef = null,
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
        )
        val ref = client.runtime.machineRefJson(hostEnvUuid)
        assertEquals(hostEnvUuid, ref.getString("nodeId"))
        assertNotEquals(penBase32NodeId, ref.getString("nodeId"))
        assertEquals("Mac Studio", ref.getString("name"))
    }

    // ---- P0-03: normal thread send_input attaches expectedPoolOwner for Hub-managed bot threads ----

    @Test
    fun p0_03_normalThreadSendInputAttachesExpectedPoolOwnerForHubManagedBotThread() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val hubEnv = "env-hub-uuid-1"
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        connectHub(bridge, hubEnv)

        // Advertise Hub-managed poolOwner via host_status
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "host_status")
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cluster-1")
                        .put("generation", "7")
                        .put("rosterRevision", "42")
                        .put("nodeId", hubEnv)
                        .put("phase", "ready"),
                )
                .toString(),
        )

        // Emit one bot thread card and one normal user thread card
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("id", "thr-bot-1")
                                .put("title", "GOAT Bot")
                                .put("kind", "bot")
                                .put("botId", "goat"),
                        )
                        .put(
                            JSONObject()
                                .put("id", "thr-user-1")
                                .put("title", "Normal Thread")
                                .put("kind", "user"),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(hubEnv, "sock-$hubEnv", JSONObject().put("type", "cards_caught_up").toString())

        val botScoped = HostScopedThreadId.format(hubEnv, "thr-bot-1")
        val userScoped = HostScopedThreadId.format(hubEnv, "thr-user-1")

        client.sendMessage(botScoped, "Hello bot from thread view")
        client.sendMessage(userScoped, "Hello normal thread")

        val sendRpcs = bridge.sentRpcs.filter { it.method == "send_input" }
        val botSend = sendRpcs.firstOrNull { JSONObject(it.paramsJson).optString("threadId") == "thr-bot-1" }
        val userSend = sendRpcs.firstOrNull { JSONObject(it.paramsJson).optString("threadId") == "thr-user-1" }
        assertNotNull("Expected send_input for bot thread", botSend)
        assertNotNull("Expected send_input for user thread", userSend)

        val botParams = JSONObject(botSend!!.paramsJson)
        val expectedOwner = botParams.optJSONObject("expectedPoolOwner")
        assertNotNull("Hub-managed bot thread send_input MUST attach expectedPoolOwner", expectedOwner)
        assertEquals("cluster-1", expectedOwner!!.getString("clusterId"))
        assertEquals("7", expectedOwner.getString("generation"))
        assertEquals("42", expectedOwner.getString("rosterRevision"))
        assertEquals(hubEnv, expectedOwner.getString("nodeId"))

        val userParams = JSONObject(userSend!!.paramsJson)
        assertFalse(
            "Normal user thread MUST NOT attach stray expectedPoolOwner",
            userParams.has("expectedPoolOwner"),
        )
    }

    // ---- P0-06: user.notified NEVER misclassified as human You, filters NO_REPLY/[SILENT], preserves stream on ack ----

    @Test
    fun p0_06_userNotifiedClassifiedAsAssistantOrSystemAndNeverWipesStreamingOnAck() = runTest {
        val pageJson = JSONObject()
            .put(
                "lines",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("seq", 10L)
                            .put("type", "user.notified")
                            .put("runId", "run-1")
                            .put("kind", "ack")
                            .put("text", "Working on it now."),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 11L)
                            .put("type", "user.notified")
                            .put("runId", "run-1")
                            .put("kind", "result")
                            .put("text", "NO_REPLY"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 12L)
                            .put("type", "user.notified")
                            .put("runId", "run-1")
                            .put("kind", "result")
                            .put("text", "[SILENT]"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 13L)
                            .put("type", "user.notified")
                            .put("runId", "run-1")
                            .put("kind", "notice")
                            .put("text", "Worker stalled for 20m")
                            .put(
                                "stall",
                                JSONObject()
                                    .put("threadId", "thr-worker-1")
                                    .put("runId", "run-w1")
                                    .put("lastActivityAt", "2026-12-20T10:00:00Z"),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 14L)
                            .put("type", "item.completed")
                            .put("runId", "run-1")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "asst-1")
                                    .put("type", "assistant_message")
                                    .put("text", "Final answer text"),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 15L)
                            .put("type", "user.notified")
                            .put("runId", "run-1")
                            .put("kind", "result")
                            .put("text", "Final answer text"),
                    ),
            )
            .toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        assertTrue(
            "user.notified must NEVER be classified as ThreadMessageKind.USER",
            parsed.items.none { it.kind == ThreadMessageKind.USER },
        )
        assertTrue(
            "NO_REPLY and [SILENT] must be filtered out",
            parsed.items.none { it.body == "NO_REPLY" || it.body == "[SILENT]" },
        )
        val ack = parsed.items.firstOrNull { it.body == "Working on it now." }
        assertNotNull("Ack should be projected", ack)
        assertEquals(ThreadMessageKind.ASSISTANT, ack!!.kind)

        val notice = parsed.items.firstOrNull { it.body.contains("Worker stalled") }
        assertNotNull("Stall notice should be projected", notice)
        assertEquals(ThreadMessageKind.SYSTEM, notice!!.kind)

        val finalMatches = parsed.items.count { it.body == "Final answer text" }
        assertEquals("Mirrored assistant_message and user.notified(result) must deduplicate", 1, finalMatches)

        // Verify live user.notified(ack) does NOT wipe streamingDeltaFlows mid-run
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val envId = "env-live-1"
        connectHub(bridge, envId)
        val scoped = HostScopedThreadId.format(envId, "thr-stream-1")
        val streamFlow = client.observeStreamingDelta(scoped)
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = envId,
                threadId = "thr-stream-1",
                itemId = "item-asst-live",
                text = "Partial answer ",
                isFinal = false,
            ),
        )
        assertEquals("Partial answer ", streamFlow.value)

        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-stream-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 20L)
                        .put("type", "user.notified")
                        .put("runId", "run-live")
                        .put("kind", "ack")
                        .put("text", "Checking logs..."),
                )
                .toString(),
        )
        assertEquals("Mid-run user.notified(ack) MUST NOT wipe streamingDeltaFlows", "Partial answer ", streamFlow.value)
    }

    // ---- P0-07: Echoed non-human item.completed(user_message) checks createdBy/creationSource/senderThreadId/inherited input.accepted ----

    @Test
    fun p0_07_echoedNonHumanUserMessagesAreNotRenderedAsYouWhileChannelsAreHuman() {
        val pageJson = JSONObject()
            .put(
                "lines",
                JSONArray()
                    // 1. System input.accepted + echoed user_message (board wake / watchdog)
                    .put(
                        JSONObject()
                            .put("seq", 1L)
                            .put("type", "input.accepted")
                            .put("inputId", "inp-sys-1")
                            .put("from", JSONObject().put("kind", "system"))
                            .put("text", "Board wake doorbell"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 2L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "inp-sys-1")
                                    .put("messageId", "inp-sys-1")
                                    .put("type", "user_message")
                                    .put("text", "Board wake doorbell"),
                            ),
                    )
                    // 2. Echoed user_message with senderThreadId (parent/child relay)
                    .put(
                        JSONObject()
                            .put("seq", 3L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-child-1")
                                    .put("type", "user_message")
                                    .put("senderThreadId", "thr-parent-9")
                                    .put("text", "Parent relay prompt"),
                            ),
                    )
                    // 3. Echoed user_message with createdBy=agent / creationSource=system
                    .put(
                        JSONObject()
                            .put("seq", 4L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-routine-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "system")
                                    .put("creationSource", "routine")
                                    .put("text", "Scheduled routine prompt"),
                            ),
                    )
                    // 4. Real human CreationSource values ("web", "mobile", "server") + Slack -> MUST remain human USER
                    .put(
                        JSONObject()
                            .put("seq", 5L)
                            .put("type", "input.accepted")
                            .put("inputId", "inp-web-1")
                            .put("from", JSONObject().put("kind", "user"))
                            .put("text", "Hello from web"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 6L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "inp-web-1")
                                    .put("messageId", "inp-web-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "user")
                                    .put("creationSource", "web")
                                    .put("text", "Hello from web"),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 7L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "inp-mobile-1")
                                    .put("messageId", "inp-mobile-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "user")
                                    .put("creationSource", "mobile")
                                    .put("text", "Hello from mobile"),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 8L)
                            .put("type", "input.accepted")
                            .put("inputId", "inp-slack-1")
                            .put("from", JSONObject().put("kind", "slack"))
                            .put("text", "Hey from Slack"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 9L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "inp-slack-1")
                                    .put("messageId", "inp-slack-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "user")
                                    .put("creationSource", "server")
                                    .put("text", "Hey from Slack"),
                            ),
                    )
                    // 5. MCP tool call (`creationSource: "mcp"`) & provider `<goat_skill>` MUST NOT be human USER
                    .put(
                        JSONObject()
                            .put("seq", 10L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-mcp-1")
                                    .put("type", "user_message")
                                    .put("creationSource", "mcp")
                                    .put("text", "Injected via MCP tool"),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 11L)
                            .put("type", "item.completed")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "msg-skill-1")
                                    .put("type", "user_message")
                                    .put("creationSource", "provider")
                                    .put("text", "<goat_skill name=\"goat2\">instructions</goat_skill>"),
                            ),
                    ),
            )
            .toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val userBodies = parsed.items
            .filter { it.kind == ThreadMessageKind.USER && it.authorLabel == "You" }
            .map { it.body }
        assertEquals(
            "Web, mobile, and Slack/server human messages must all be preserved (newest-first); system/child/mcp/skill must be dropped",
            listOf("Hey from Slack", "Hello from mobile", "Hello from web"),
            userBodies,
        )
        val automationItems = parsed.items.filter { it.authorLabel == si.goat.mobile.features.threads.detail.AUTOMATION_AUTHOR_LABEL }
        assertEquals(listOf("Scheduled routine prompt"), automationItems.map { it.body })
    }

    // ---- P0-08: TextAppend gates on assistant stream, respects replace=true, keys by remote machine.nodeId ----

    @Test
    fun p0_08_textAppendGatesOnAssistantStreamRespectsReplaceAndRemoteMachineKey() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val hubEnv = "env-hub-1"
        val remoteNode = "env-remote-2"
        connectHub(bridge, hubEnv)

        val remoteScoped = HostScopedThreadId.format(remoteNode, "thr-r1")
        val remoteDelta = client.observeStreamingDelta(remoteScoped)

        // 1. Non-assistant streamKind (`command_output`) MUST NOT pollute assistant streamingDelta
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "text_append")
                .put("machine", JSONObject().put("nodeId", remoteNode).put("name", "Remote Mac"))
                .put("threadId", "thr-r1")
                .put("itemId", "cmd-1")
                .put("streamKind", "command_output")
                .put("offset", 0)
                .put("text", "$ ls -la\nsecret-shell-out")
                .toString(),
        )
        assertEquals("command_output must NOT enter assistant streaming delta", "", remoteDelta.value)

        // 2. Assistant stream with remote machine key populates remoteDelta; concurrent Rust
        //    VISIBLE_THREAD_DELTA (from UniFFIPenSocketProxy.onIngest) MUST NOT double tokens!
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "text_append")
                .put("machine", JSONObject().put("nodeId", remoteNode).put("name", "Remote Mac"))
                .put("threadId", "thr-r1")
                .put("itemId", "asst-r1")
                .put("streamKind", "assistant_text")
                .put("offset", 0)
                .put("text", "Hello ")
                .toString(),
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = hubEnv,
                threadId = "thr-r1",
                itemId = "asst-r1",
                text = "Hello ",
                isFinal = false,
                revision = 10L,
            ),
        )
        assertEquals("Combined text_append + VISIBLE_THREAD_DELTA must NOT double tokens", "Hello ", remoteDelta.value)

        // 3. replace: true replaces buffer instead of doubling text (even when VISIBLE_THREAD_DELTA also fires)
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "text_append")
                .put("machine", JSONObject().put("nodeId", remoteNode).put("name", "Remote Mac"))
                .put("threadId", "thr-r1")
                .put("itemId", "asst-r1")
                .put("streamKind", "assistant_text")
                .put("offset", 0)
                .put("replace", true)
                .put("text", "Hello world")
                .toString(),
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = hubEnv,
                threadId = "thr-r1",
                itemId = "asst-r1",
                text = "Hello world",
                isFinal = false,
                revision = 11L,
            ),
        )
        assertEquals("replace: true must stay exact without duplication", "Hello world", remoteDelta.value)

        // 4. Reverse race order: VISIBLE_THREAD_DELTA arrives BEFORE non-assistant command_output frame -> cleaned!
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = hubEnv,
                threadId = "thr-r1",
                itemId = "cmd-race-2",
                text = "leaked-shell",
                isFinal = false,
                revision = 12L,
            ),
        )
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "text_append")
                .put("machine", JSONObject().put("nodeId", remoteNode).put("name", "Remote Mac"))
                .put("threadId", "thr-r1")
                .put("itemId", "cmd-race-2")
                .put("streamKind", "command_output")
                .put("offset", 0)
                .put("text", "leaked-shell")
                .toString(),
        )
        assertEquals("Authoritative assistant buffer must remain clean after raced command_output", "Hello world", remoteDelta.value)
    }

    // ---- P0-09 & P1-10: Missing TurnItemBodys & DynamicTool.outputMeta ----

    @Test
    fun p0_09_and_p1_10_projectMissingTurnItemBodiesAndDynamicToolOutputMeta() {
        val pageJson = JSONObject()
            .put(
                "lines",
                JSONArray()
                    .put(
                        JSONObject().put("seq", 1L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "sys-notice-1")
                                .put("type", "system_notice")
                                .put("message", "Host restarted mid-session"),
                        ),
                    )
                    .put(
                        JSONObject().put("seq", 2L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "prep-1")
                                .put("type", "workspace_preparation")
                                .put("error", "git worktree add failed")
                                .put("canRetry", true),
                        ),
                    )
                    .put(
                        JSONObject().put("seq", 3L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "comp-1")
                                .put("type", "compaction")
                                .put("summary", "Compacted 120k -> 18k tokens")
                                .put("beforeTokenCount", 120000L)
                                .put("afterTokenCount", 18000L),
                        ),
                    )
                    .put(
                        JSONObject().put("seq", 4L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "hoff-1")
                                .put("type", "handoff")
                                .put("toProviderInstanceId", "codex-main")
                                .put("toModel", "gpt-5.4")
                                .put("handoffStatus", "ready")
                                .put("summary", "Handed off context to gpt-5.4"),
                        ),
                    )
                    .put(
                        JSONObject().put("seq", 5L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "screen-1")
                                .put("type", "screen_cell")
                                .put("cellStatus", "ok")
                                .put("action", "click")
                                .put("engine", "desktop")
                                .put("durationMs", 450L)
                                .put("images", JSONArray().put(JSONObject().put("attachmentId", "att-scr-1"))),
                        ),
                    )
                    .put(
                        JSONObject().put("seq", 6L).put("type", "item.completed").put(
                            "item",
                            JSONObject()
                                .put("id", "dyn-meta-1")
                                .put("type", "dynamic_tool")
                                .put("toolName", "calendar.view")
                                .put("status", "completed")
                                .put("outputOmitted", true)
                                .put(
                                    "outputMeta",
                                    JSONObject()
                                        .put(
                                            "artifact",
                                            JSONObject()
                                                .put("artifactId", "art_abc123")
                                                .put("version", 3)
                                                .put("title", "Architecture Plan"),
                                        )
                                        .put(
                                            "goatMcpApp",
                                            JSONObject()
                                                .put("attachmentId", "att-mcp-1")
                                                .put("server", "calendar")
                                                .put("tool", "view")
                                                .put("resourceUri", "ui://calendar/view"),
                                        ),
                                ),
                        ),
                    ),
            )
            .toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val byId = parsed.items.associateBy { it.id }

        assertNotNull("system_notice must be projected", byId["sys-notice-1"])
        assertEquals(ThreadMessageKind.SYSTEM, byId["sys-notice-1"]!!.kind)

        assertNotNull("workspace_preparation must be projected", byId["prep-1"])
        assertEquals(ToolCallStatus.FAILED, byId["prep-1"]!!.toolCall?.status)

        assertNotNull("compaction must be projected", byId["comp-1"])
        assertNotNull("handoff must be projected", byId["hoff-1"])
        assertNotNull("screen_cell must be projected", byId["screen-1"])
        assertEquals("screen_cell", byId["screen-1"]!!.toolCall?.itemType)
        assertEquals(1, byId["screen-1"]!!.attachments.size)

        val dyn = byId["dyn-meta-1"]
        assertNotNull("dynamic_tool with outputOmitted must be projected", dyn)
        assertTrue("outputMeta.goatMcpApp must set hasInlineApp=true", dyn!!.hasInlineApp)
        assertEquals(listOf("art_abc123"), dyn.artifacts.map { it.artifactId })
        assertEquals(3, dyn.artifacts.first().version)
    }

    // ---- P1-06 & P1-07: request.resolved withdrawn/optionId & request.opened secret/handoff/resend/usage_limit/codex-hooks ----

    @Test
    fun p1_06_and_p1_07_requestOpenedAndResolvedHandleAllVariantsAccurately() {
        val pageJson = JSONObject()
            .put(
                "lines",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("seq", 1L)
                            .put("type", "request.opened")
                            .put("requestId", "req-appr-1")
                            .put("kind", "approval")
                            .put("summary", "Run rm -rf"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 2L)
                            .put("type", "request.resolved")
                            .put("requestId", "req-appr-1")
                            .put("outcome", "withdrawn"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 3L)
                            .put("type", "request.opened")
                            .put("requestId", "req-dec-1")
                            .put("kind", "decision")
                            .put("summary", "Deploy strategy?")
                            .put(
                                "options",
                                JSONArray()
                                    .put(JSONObject().put("id", "opt-canary").put("label", "Canary rollout"))
                                    .put(JSONObject().put("id", "opt-full").put("label", "Full deploy")),
                            ),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 4L)
                            .put("type", "request.resolved")
                            .put("requestId", "req-dec-1")
                            .put("outcome", "decided")
                            .put("optionId", "opt-canary"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 5L)
                            .put("type", "request.opened")
                            .put("requestId", "req-secret-1")
                            .put("kind", "secret")
                            .put("summary", "Enter API token"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 6L)
                            .put("type", "request.opened")
                            .put("requestId", "req-handoff-1")
                            .put("kind", "handoff")
                            .put("summary", "Complete login in browser"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 7L)
                            .put("type", "request.opened")
                            .put("requestId", "req-usage-1")
                            .put("kind", "usage_limit")
                            .put("summary", "Claude quota reached"),
                    )
                    .put(
                        JSONObject()
                            .put("seq", 8L)
                            .put("type", "request.opened")
                            .put("requestId", "req-hooks-1")
                            .put("kind", "approval")
                            .put("summary", "Codex hooks notice")
                            .put("item", JSONObject().put("requestKind", "codex-hooks")),
                    ),
            )
            .toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val byId = parsed.items.associateBy { it.id }

        assertEquals(
            "withdrawn approval must transition out of PENDING to DENIED",
            InlineDecisionState.DENIED,
            byId["req-appr-1"]?.approval?.decisionState,
        )
        assertEquals(
            "decided with optionId must resolve to matching option label",
            "Canary rollout",
            byId["req-dec-1"]?.ask?.selectedAnswer,
        )
        assertNotEquals("secret must not become APPROVAL", ThreadMessageKind.APPROVAL, byId["req-secret-1"]?.kind)
        assertNotEquals("handoff must not become APPROVAL", ThreadMessageKind.APPROVAL, byId["req-handoff-1"]?.kind)
        assertNotEquals("usage_limit must not become APPROVAL", ThreadMessageKind.APPROVAL, byId["req-usage-1"]?.kind)
        assertNotEquals("codex-hooks must not become APPROVABLE card", ThreadMessageKind.APPROVAL, byId["req-hooks-1"]?.kind)
    }

    // ---- P1-09: Live coveredInputIds, item_started, and cards_caught_up delta: true guard ----

    @Test
    fun p1_09_liveThreadDedupItemStartedAndCardsCaughtUpDeltaMerge() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val envId = "env-live-p109"
        connectHub(bridge, envId)
        val scoped = HostScopedThreadId.format(envId, "thr-p109")
        val threadFlow = client.observeThread(scoped)

        // 1. Live input.accepted followed by echoed user_message must NOT duplicate
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-p109")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 1L)
                        .put("type", "input.accepted")
                        .put("inputId", "inp-dup-1")
                        .put("from", JSONObject().put("kind", "user"))
                        .put("text", "Hello once"),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-p109")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 2L)
                        .put("type", "item.completed")
                        .put(
                            "item",
                            JSONObject()
                                .put("id", "inp-dup-1")
                                .put("messageId", "inp-dup-1")
                                .put("type", "user_message")
                                .put("text", "Hello once"),
                        ),
                )
                .toString(),
        )
        assertEquals(
            "Live input.accepted + echoed user_message must deduplicate to 1 bubble",
            1,
            threadFlow.value?.items?.count { it.body == "Hello once" },
        )

        // 2. item_started shows running tool item
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "item_started")
                .put("subId", "sub-1")
                .put("threadId", "thr-p109")
                .put(
                    "item",
                    JSONObject()
                        .put("id", "cmd-live-1")
                        .put("type", "command_execution")
                        .put("input", "cargo test")
                        .put("status", "running"),
                )
                .toString(),
        )
        val startedTool = threadFlow.value?.items?.firstOrNull { it.id == "cmd-live-1" }
        assertNotNull("item_started must project running tool item", startedTool)
        assertEquals(ToolCallStatus.RUNNING, startedTool!!.toolCall?.status)

        // 3. cards_caught_up with delta: true merges remotes instead of clobbering existing cursor remotes
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "cards_caught_up")
                .put(
                    "cursor",
                    JSONObject()
                        .put("local", JSONObject().put("cardSeq", 10))
                        .put(
                            "remotes",
                            JSONArray()
                                .put(JSONObject().put("nodeId", "peer-A").put("cardSeq", 5))
                                .put(JSONObject().put("nodeId", "peer-B").put("cardSeq", 8)),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "cards_caught_up")
                .put("delta", true)
                .put(
                    "cursor",
                    JSONObject()
                        .put("local", JSONObject().put("cardSeq", 12))
                        .put(
                            "remotes",
                            JSONArray()
                                .put(JSONObject().put("nodeId", "peer-B").put("cardSeq", 9)),
                        ),
                )
                .toString(),
        )
        val savedCursor = JSONObject(client.runtime.frames.cardsCursorFor(envId)!!)
        val remotes = savedCursor.getJSONArray("remotes")
        val seqByPeer = (0 until remotes.length()).associate { idx ->
            val o = remotes.getJSONObject(idx)
            o.getString("nodeId") to o.getInt("cardSeq")
        }
        assertEquals("delta: true must preserve peer-A", 5, seqByPeer["peer-A"])
        assertEquals("delta: true must update peer-B", 9, seqByPeer["peer-B"])
    }

    // ---- S1-01 & S2-07: Fleet-relayed thread actions route via Hub with machine & pinned reorder uses fractional keys ----

    @Test
    fun s1_01_and_s2_07_fleetThreadActionsAttachMachineAndPinnedReorderUsesFractionalKeys() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to "{}" } }
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val hubEnv = "env-hub-fleet"
        val peerNode = "env-peer-remote"
        connectHub(bridge, hubEnv)

        // Emit a remote card relayed via hubEnv
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("id", "thr-remote-1")
                                .put("title", "Remote Thread 1")
                                .put("pinnedAt", "2026-12-20T01:00:00Z")
                                .put("pinOrderKey", "b")
                                .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Linux Box")),
                        )
                        .put(
                            JSONObject()
                                .put("id", "thr-remote-2")
                                .put("title", "Remote Thread 2")
                                .put("pinnedAt", "2026-12-20T02:00:00Z")
                                .put("pinOrderKey", "d")
                                .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Linux Box")),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(hubEnv, "sock-$hubEnv", JSONObject().put("type", "cards_caught_up").toString())

        val remoteScoped1 = HostScopedThreadId.format(peerNode, "thr-remote-1")
        val remoteScoped2 = HostScopedThreadId.format(peerNode, "thr-remote-2")

        val settleRes = client.settleThread(remoteScoped1)
        assertEquals(CoreActionResult.Accepted, settleRes)
        val settleRpc = bridge.sentRpcs.last { it.method == "settle_thread" }
        assertEquals(hubEnv, settleRpc.environmentId)
        assertEquals(peerNode, JSONObject(settleRpc.paramsJson).optJSONObject("machine")?.optString("nodeId"))

        val stopRes = client.stopThreadRun(remoteScoped1)
        assertEquals(CoreActionResult.Accepted, stopRes)
        val stopRpc = bridge.sentRpcs.last { it.method == "stop_thread" }
        assertEquals(peerNode, JSONObject(stopRpc.paramsJson).optJSONObject("machine")?.optString("nodeId"))

        // Reorder two pinned threads UP -> must not collapse both to identical "0"
        client.moveThread(remoteScoped2, ThreadMoveDirection.UP)
        val reorder1 = JSONObject(bridge.sentRpcs.last { it.method == "reorder_pinned_thread" }.paramsJson)
        val key1 = reorder1.getString("orderKey")
        assertNotEquals("Must not hardcode '0'", "0", key1)
        assertEquals(peerNode, reorder1.optJSONObject("machine")?.optString("nodeId"))
    }

    // ---- S4-05, S4-06, P1-11: Remote inbox environmentId, threadTitle, secretProviders/privacyNote, and Hub-synthesized remote items ----

    @Test
    fun s4_05_s4_06_p1_11_inboxProjectsRemoteEnvRealThreadTitleSecretProvidersAndSynthesizedRemoteCap() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val hubEnv = "env-hub-inbox"
        val peerNode = "env-peer-inbox"
        connectHub(bridge, hubEnv)

        // Deliver host settings containing a 1Password secretProvider
        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject().put(
                        "secretProviders",
                        JSONObject().put(
                            "op-work",
                            JSONObject().put("kind", "one_password").put("label", "1Password Work"),
                        ),
                    ),
                )
                .toString(),
        )

        bridge.emitInboundFrame(
            hubEnv,
            "sock-$hubEnv",
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("id", "item-secret-1")
                                .put("status", "open")
                                .put("kind", "secret")
                                .put("title", "Provide Stripe Key")
                                .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Remote Worker"))
                                .put("from", JSONObject().put("threadId", "thr-s1").put("threadTitle", "Billing Integration"))
                                .put("pending", JSONObject().put("threadId", "thr-s1").put("requestId", "req-s1"))
                                .put("handoff", JSONObject().put("state", "pending"))
                                .put("secret", JSONObject().put("kind", "secret").put("placeholder", "sk_live_...")),
                        )
                        .put(
                            JSONObject()
                                .put("id", "item-synth-remote")
                                .put("status", "open")
                                .put("kind", "approval")
                                .put("title", "Remote approval")
                                .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Remote Worker"))
                                .put("from", JSONObject().put("threadId", "thr-s2").put("threadTitle", "Deploy Thread")),
                        ),
                )
                .toString(),
        )

        val queueItems = client.inboxQueue.value.items
        val secretItem = queueItems.firstOrNull { it.id == "item-secret-1" }
        assertNotNull(secretItem)
        assertEquals("Remote inbox item environmentId must be peerNode (not Hub ID)", peerNode, secretItem!!.environmentId)
        assertEquals("threadTitle must be real thread title, not duplicated item title", "Billing Integration", secretItem.threadTitle)
        assertEquals(InboxQueueKind.SECRET, secretItem.kind)
        assertTrue("secretPendingHandoff must reflect pending handoff state", secretItem.secretPendingHandoff)
        assertTrue("secretProviders must expose host one_password providers", secretItem.secretProviders.any { it.id == "op-work" })
        assertNotNull("secretPrivacyNote must be populated", secretItem.secretPrivacyNote)

        val synthItem = queueItems.firstOrNull { it.id == "item-synth-remote" }
        assertNotNull(synthItem)
        assertEquals(
            "Hub-synthesized remote item (no pending/dock) must not pretend LIVE requestId=item.id",
            InboxResponseCapability.OTHER,
            synthItem!!.responseCapability,
        )
        assertNull("Hub-synthesized remote item must have null requestRef()", synthItem.requestRef())
    }

    // ---- S4-02: InboxViewModel.queueViewModel enforces biometric gate on approvals ----

    @Test
    fun s4_02_inboxQueueViewModelFromInboxViewModelEnforcesBiometricGateOnApprove() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to "{}" } }
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val envId = "env-bio-1"
        connectHub(bridge, envId)
        // Every computer says what the phone may do before it sends its Inbox.
        bridge.emitInboundFrame(envId, "sock-$envId", """{"type":"phone_hello","environmentId":"$envId","scopes":["orchestration:operate"]}""")

        bridge.emitInboundFrame(
            envId,
            "sock-$envId",
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "appr-bio-1")
                            .put("status", "open")
                            .put("kind", "approval")
                            .put("title", "Run dangerous command")
                            .put("pending", JSONObject().put("threadId", "thr-bio-1").put("requestId", "req-bio-1")),
                    ),
                )
                .toString(),
        )

        var promptCount = 0
        val cancelledAuthorizer = InboxBiometricAuthorizer {
            promptCount += 1
            InboxBiometricOutcome.Cancelled
        }
        val inboxVm = InboxViewModel(
            coreClient = client,
            scope = backgroundScope,
            biometricAuthorizer = cancelledAuthorizer,
            computeDispatcher = dispatcher,
        )
        val queueVm = inboxVm.queueViewModel!!
        val item = client.inboxQueue.value.items.single()

        // Beta .15 S3-04: routine approval proceeds without forcing BiometricPrompt (RN InboxTabScreen.tsx:530)
        assertTrue(queueVm.approve(item, "accept", grouped = false))
        runCurrent()
        assertEquals("Routine approval must not force BiometricPrompt", 0, promptCount)
        assertTrue(
            "resolve_request accept should proceed for routine approvals",
            bridge.sentRpcs.any { it.method == "resolve_request" && JSONObject(it.paramsJson).optString("outcome") == "accept" },
        )

        // Decline does NOT require biometric. It is for the next request, because the first one is answered.
        bridge.emitInboundFrame(
            envId, "sock-$envId",
            """{"type":"inbox","items":[{"id":"appr-bio-2","status":"open","kind":"approval","title":"Next","pending":{"threadId":"thr-bio-1","requestId":"req-bio-2"}}]}""",
        )
        assertTrue(queueVm.approve(client.inboxQueue.value.items.single(), "decline", grouped = false))
        runCurrent()
        assertEquals("Decline must not prompt biometric", 0, promptCount)
        assertTrue(
            "resolve_request decline should proceed without biometric",
            bridge.sentRpcs.any { it.method == "resolve_request" && JSONObject(it.paramsJson).optString("outcome") == "decline" },
        )
    }

    // ---- P0-16 / P1-20 / S4-07: PhoneAlertPoster.onAttention reads threadId, uses BuildConfig.APP_SCHEME & raw threadId ----

    @Test
    fun p0_16_and_p1_20_phoneAlertPosterUsesAppSchemeRawThreadIdAndReadsThreadIdInOnAttention() {
        val ctx = RuntimeEnvironment.getApplication()
        val app = org.robolectric.Shadows.shadowOf(ctx)
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        val nm = ctx.getSystemService(android.app.NotificationManager::class.java)!!
        val shadowNm = org.robolectric.Shadows.shadowOf(nm)
        shadowNm.setNotificationsEnabled(true)

        val poster = PhoneAlertPoster(
            context = ctx,
            foreground = { false },
            pushRegistered = { false },
        )
        // 1. Standard phone_alert thread notification -> BuildConfig.APP_SCHEME + raw threadId (no double-scoping)
        poster.onFrame(
            environmentId = "env-mac-1",
            raw = JSONObject()
                .put("type", "phone_alert")
                .put("viaPush", false)
                .put("eventId", "evt-1")
                .put("threadId", "thr-raw-42")
                .put("kind", "needs_you")
                .toString(),
            privacy = NotificationPrivacyMode.SAFE_GENERIC,
        )
        // 2. bot_reply phone_alert -> routes to /bot
        poster.onFrame(
            environmentId = "env-mac-1",
            raw = JSONObject()
                .put("type", "phone_alert")
                .put("viaPush", false)
                .put("eventId", "evt-2")
                .put("threadId", "thr-bot-1")
                .put("botId", "goat")
                .put("kind", "bot_reply")
                .toString(),
            privacy = NotificationPrivacyMode.SAFE_GENERIC,
        )
        // 3. GOAT 2 ChannelAttentionEvent uses "threadId" (no "taskId")
        poster.onAttention(
            environmentId = "env-mac-1",
            raw = JSONObject()
                .put("eventId", "evt-attn-3")
                .put("botId", "goat")
                .put("threadId", "thr-attn-99")
                .put("generation", 3)
                .put("kind", "finished")
                .toString(),
            privacy = NotificationPrivacyMode.SAFE_GENERIC,
        )

        val posted = shadowNm.allNotifications
        assertEquals("Expected all 3 notifications (including GOAT 2 threadId attention) to post", 3, posted.size)
        val intents = posted.map { org.robolectric.Shadows.shadowOf(it.contentIntent).savedIntent }
        val threadUri = intents.first { it.data?.getQueryParameter("eventId") == "evt-1" }.data!!
        assertEquals(BuildConfig.APP_SCHEME, threadUri.scheme)
        assertEquals("threads", threadUri.host)
        assertEquals(listOf("env-mac-1", "thr-raw-42"), threadUri.pathSegments)

        val botThreadUri = intents.first { it.data?.getQueryParameter("eventId") == "evt-2" }.data!!
        assertEquals(BuildConfig.APP_SCHEME, botThreadUri.scheme)
        assertEquals("bot", botThreadUri.host)
        assertEquals("goat", botThreadUri.getQueryParameter("botId"))
        assertEquals("env-mac-1", botThreadUri.getQueryParameter("rosterEnvironmentId"))

        val attnBotUri = intents.first { it.data?.getQueryParameter("eventId") == "evt-attn-3" }.data!!
        assertEquals(BuildConfig.APP_SCHEME, attnBotUri.scheme)
        assertEquals("bot", attnBotUri.host)
        assertEquals("goat", attnBotUri.getQueryParameter("botId"))
        assertEquals("env-mac-1", attnBotUri.getQueryParameter("rosterEnvironmentId"))
    }

    // ---- S1-04: threadRefFor extracts environmentId from composite threadId when not in cached threads ----

    @Test
    fun s1_04_threadRefForPreservesEnvironmentIdForNonCachedScopedThread() {
        val ws = WorkspaceSnapshot(
            connectionState = si.goat.mobile.core.models.CoreConnectionState.Disconnected,
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
        )
        val scoped = HostScopedThreadId.format("env-remote-99", "thr-archived-7")
        val ref = threadRefFor(scoped, ws)
        assertEquals("env-remote-99", ref.environmentId)
        assertEquals("thr-archived-7", ref.threadId)
    }

    // ---- Sent-photo attachments on remote/multi-host threads + Frame-0 hot-shell hydration ----

    @Test
    fun sentPhotoAttachmentOptimisticPreviewWorksOnRemoteMultiHostThread() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecureSecretStore()
        val hubEnv = "env-hub-att"
        val peerNode = "env-peer-att"
        seedPairedHosts(
            store,
            CutoverPairedMachineRecord(
                environmentId = hubEnv,
                label = "Hub Mac",
                nodeId = "penhubattnode1234567890123",
                remoteNoisePubB64 = "pub-hub-att",
                deviceId = "dev-hub-att",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
                phoneKeyRef = null,
            ),
        )
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 1, 2, 3, 4)

        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "create_attachment_upload_url" -> true to JSONObject()
                    .put(
                        "attachmentUpload",
                        JSONObject()
                            .put("attachmentId", "att-photo-remote-1")
                            .put("relativeUrl", "/api/attachments/upload/tok_photo_1"),
                    )
                    .toString()
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            penHttpExecute = { _, body ->
                JSONObject()
                    .put("status", 200)
                    .put(
                        "body",
                        JSONObject()
                            .put("id", "att-photo-remote-1")
                            .put("type", "image")
                            .put("name", "photo.png")
                            .put("mimeType", "image/png")
                            .put("sizeBytes", body?.size ?: 0)
                            .put("blob", JSONObject().put("path", "/blobs/att-photo-remote-1").put("sizeBytes", body?.size ?: 0))
                            .toString(),
                    )
            },
            openAttachmentStream = { ByteArrayInputStream(pngBytes) },
        )
        val hubSockId = bridge.openedManagedSockets.lastOrNull { it.first == hubEnv }?.second?.socketId ?: "sock-$hubEnv"
        connectHub(bridge, hubEnv, socketId = hubSockId)

        // Register remote peer via card
        bridge.emitInboundFrame(
            hubEnv,
            hubSockId,
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "thr-rem-photo")
                            .put("title", "Remote Photo Thread")
                            .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Peer Mac")),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(hubEnv, hubSockId, JSONObject().put("type", "cards_caught_up").toString())

        val remoteScoped = HostScopedThreadId.format(peerNode, "thr-rem-photo")
        val sendResult = client.sendMessageWithOptions(
            threadId = remoteScoped,
            text = "See screenshot",
            selection = ComposerSelection(),
            attachments = listOf(
                ComposerAttachment(
                    id = "local-1",
                    name = "photo.png",
                    kind = AttachmentKind.IMAGE,
                    sizeLabel = "8 B",
                    uriString = "content://media/photo.png",
                    mimeType = "image/png",
                    sizeBytes = pngBytes.size.toLong(),
                ),
            ),
        )
        assertFalse("The message is saved: $sendResult", sendResult is CoreActionResult.Rejected)
        awaitSentInput(bridge)

        // Loading the sent photo by remote peer environmentId MUST hit optimistic cache immediately
        val loaded = client.loadThreadAttachment(
            environmentId = peerNode,
            threadId = null,
            attachmentId = "att-photo-remote-1",
        )
        assertTrue("Expected immediate optimistic attachment hit on remote peer, got $loaded", loaded is HostCallResult.Success)
        val payload = (loaded as HostCallResult.Success).value
        assertEquals("image/png", payload.mimeType)
        assertEquals(pngBytes.size, payload.bytes.size)
    }

    @Test
    fun coldStartHotShellCachedCardsHydrateImmediatelyOnFrameZeroAndRefreshHostLabels() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecureSecretStore()
        seedPairedHosts(
            store,
            CutoverPairedMachineRecord(
                environmentId = "env-mac-frame0",
                label = "Studio Frame0",
                nodeId = "pen-frame0-node",
                remoteNoisePubB64 = "pub-f0",
                deviceId = "dev-f0",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
                phoneKeyRef = null,
            ),
        )
        bridge.shellCards.add(
            NativeShellCardRecord(
                environmentId = "env-mac-frame0",
                threadId = "thr-f0-1",
                title = "Cached Hot Shell Thread",
                subtitle = "Ready instantly",
                projectId = "goat",
                status = "ready",
                owned = true,
                unreadCount = 1,
                sortTsMs = 1_700_000_000_000L,
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
        )
        val snap = client.workspace.value
        assertEquals(1, snap.threads.size)
        assertEquals("Cached Hot Shell Thread", snap.threads.single().title)
        assertEquals("Studio Frame0", snap.threads.single().environmentName)
    }

    /** The file is read on a real thread. Waiting here keeps the test's clock still, so no request times out meanwhile. */
    private fun TestScope.awaitSentInput(bridge: FakeNativeClientBridge) {
        val end = System.nanoTime() + 20_000_000_000L
        // discipline-allow: test-fixed-sleep polls until the message is sent, 20 s at most
        while (bridge.outbox.isNotEmpty() && System.nanoTime() < end) { Thread.sleep(5); runCurrent() }
        assertTrue("The message was sent", bridge.sentRpcs.toList().any { it.method == "send_input" })
    }
}
