package si.goat.mobile

import android.graphics.Bitmap
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.GoatBotStreamingTailSource
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.app.CutoverMigrationState

/** Bot sends, attachments, updates and avatars go to the right hub or remote machine, and nothing is shown as undelivered by mistake. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class LiveTF3AndroidGoatBotParityTest {

    private val sampleAvatarPath = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"

    private fun samplePngBytes(): ByteArray {
        val bmp = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888)
        val out = ByteArrayOutputStream()
        bmp.compress(Bitmap.CompressFormat.PNG, 100, out)
        bmp.recycle()
        return out.toByteArray()
    }

    private fun attachLiveHub(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-hub-1",
        label: String = "Mac Studio",
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        val socketId = "pen-$envId-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", label)
                .put("scopes", JSONArray().put("orchestration:operate").put("orchestration:read"))
                .toString(),
        )
        return client
    }

    private fun emitBotRosterAndProviders(
        bridge: FakeNativeClientBridge,
        envId: String = "env-hub-1",
        socketId: String = "pen-$envId-1",
    ) {
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("instanceId", "claude")
                                .put("driver", "claude")
                                .put("displayName", "Claude")
                                .put("enabled", true)
                                .put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "claude-opus-4")
                                            .put("name", "Claude Opus 4")
                                            .put("capabilities", JSONObject().put("supportsReasoning", true)),
                                    ),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("driver", "codex")
                                .put("displayName", "Codex")
                                .put("enabled", true)
                                .put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "gpt-5")
                                            .put("name", "GPT-5")
                                            .put("capabilities", JSONObject().put("supportsReasoning", true)),
                                    ),
                                ),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("purpose", "Main assistant")
                        .put("sessionThreadId", "thr-bot-main")
                        .put(
                            "face",
                            JSONObject()
                                .put("shape", "goat")
                                .put("color", "#64748B")
                                .put("goat", true)
                                .put("imageUrl", sampleAvatarPath)
                                .put("imageCrop", "rounded"),
                        )
                        .put(
                            "defaultModelSelection",
                            JSONObject()
                                .put("instanceId", "claude")
                                .put("model", "claude-opus-4")
                                .put(
                                    "options",
                                    JSONArray().put(
                                        JSONObject().put("id", "reasoningEffort").put("value", "high"),
                                    ),
                                ),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "bot-shuffle")
                        .put("role", "member")
                        .put("name", "셔플")
                        .put("purpose", "Merge coordinator")
                        .put("sessionThreadId", "thr-bot-shuffle")
                        .put(
                            "face",
                            JSONObject()
                                .put("shape", "cat")
                                .put("color", "#22C55E")
                                .put("goat", false),
                        )
                        .put(
                            "defaultModelSelection",
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("model", "gpt-5"),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "bot-irene")
                        .put("role", "member")
                        .put("name", "아이린")
                        .put("purpose", "Design reviewer")
                        .put("sessionThreadId", "thr-bot-irene")
                        .put(
                            "face",
                            JSONObject()
                                .put("shape", "🦊")
                                .put("color", "#F59E0B")
                                .put("goat", false),
                        )
                        .put(
                            "defaultModelSelection",
                            JSONObject()
                                .put("instanceId", "claude")
                                .put("model", "claude-opus-4"),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject().put("type", "cards_caught_up").put("subId", "cards-1").toString(),
        )
    }

    private val poolRoster = JSONObject().put("bots", JSONArray().put(
        JSONObject().put("botId", "goat").put("role", "main").put("name", "Pool GOAT")
            .put("purpose", "Pooled main bot").put("sessionThreadId", "thr-pool-main")
            .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
    )).toString()

    private fun poolStatus(generation: String = "4"): String {
        val owner = JSONObject().put("v", 1).put("clusterId", "cls-pool-1").put("generation", generation)
            .put("rosterRevision", "9").put("nodeId", "hub-mac-studio").put("phase", "ready")
            .put("roster", JSONObject().put("hub-mac-studio/goat", "goat"))
        return JSONObject().put("type", "host_status").put("contractsVersion", 2).put("poolOwner", owner)
            .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "hub-mac-studio")).toString()
    }

    @Test
    fun fix2_directAndRemotePoolHubBotSendReconcilesOptimisticallyWithoutFalseNotDelivered() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "send_input" -> true to JSONObject().put("inputId", "inp-direct-1").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveHub(bridge, dispatcher)
        emitBotRosterAndProviders(bridge)
        runCurrent()

        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = "env-hub-1")
        val afterLoad = svc.loadSnapshot() as M4CResult.Success
        assertTrue("Direct bot load must call read_page for its session thread", bridge.sentRpcs.any {
            it.method == "read_page" && JSONObject(it.paramsJson).optString("threadId") == "thr-bot-main"
        })
        assertTrue(afterLoad.value.entries.isEmpty())

        val afterSend = svc.sendMessage("ㅎㅇ") as M4CResult.Success
        val sendRpc = bridge.sentRpcs.last { it.method == "send_input" }
        val sendParams = JSONObject(sendRpc.paramsJson)
        assertFalse("Must never fall back to start_thread when sessionThreadId exists", bridge.sentRpcs.any { it.method == "start_thread" })
        assertEquals("thr-bot-main", sendParams.getString("threadId"))
        assertEquals("ㅎㅇ", sendParams.getString("text"))
        assertEquals("followup", sendParams.getString("mode"))

        // Optimistic user entry is visible immediately as SENT (zero false Not Delivered).
        val sentUsers = afterSend.value.entries.filterIsInstance<GoatBotEntry.User>()
        assertEquals(1, sentUsers.size)
        assertEquals("ㅎㅇ", sentUsers.single().text)
        assertEquals(GoatBotDelivery.SENT, sentUsers.single().delivery)

        // Live thread_event with user_message + assistant_message reconciles optimistic entry without duplicates.
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "thread_event_batch")
                .put("threadId", "thr-bot-main")
                .put(
                    "lines",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("seq", 10L)
                                .put("type", "item.completed")
                                .put("at", "2026-12-20T08:10:00Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-u1")
                                        .put("messageId", "inp-direct-1")
                                        .put("type", "user_message")
                                        .put("text", "ㅎㅇ"),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("seq", 11L)
                                .put("type", "item.completed")
                                .put("at", "2026-12-20T08:10:02Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-a1")
                                        .put("type", "assistant_message")
                                        .put("text", "**12시 첫 타임 그대로 가서** 끝내는 게 나아."),
                                ),
                        ),
                )
                .toString(),
        )
        runCurrent()

        val reconciled = (svc.loadSnapshot() as M4CResult.Success).value
        assertEquals("Optimistic user entry must deduplicate with authoritative user_message", 1, reconciled.entries.filterIsInstance<GoatBotEntry.User>().size)
        val botReplies = reconciled.entries.filterIsInstance<GoatBotEntry.Bot>()
        assertEquals("Bot reply must project strictly as GoatBotEntry.Bot", 1, botReplies.size)
        assertEquals("**12시 첫 타임 그대로 가서** 끝내는 게 나아.", botReplies.single().text)

        // Remote Pool Hub routing: secondary connected host relays to hub-remote with machine + expectedPoolOwner.
        val secBridge = FakeNativeClientBridge()
        secBridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_bots" -> true to poolRoster
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "send_input" -> true to JSONObject().put("inputId", "inp-pool-1").toString()
                "update_bot" -> true to JSONObject().put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "Pool GOAT")
                        .put("purpose", "Pooled main bot")
                        .put("sessionThreadId", "thr-pool-main")
                        .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                        .put("defaultModelSelection", JSONObject(rpc.paramsJson).getJSONObject("defaultModelSelection")),
                ).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val secClient = attachLiveHub(secBridge, dispatcher, envId = "env-sec", label = "MacBook Air")
        secBridge.emitInboundFrame("env-sec", "pen-env-sec-1", poolStatus())
        runCurrent()

        val remoteSvc = secClient.goatBotFull(botId = null, rosterEnvironmentId = "hub-mac-studio")
        val remoteSnap = (remoteSvc.loadSnapshot() as M4CResult.Success).value
        assertEquals("Pool GOAT", remoteSnap.botName)
        assertTrue(secBridge.sentRpcs.any {
            it.method == "list_bots" &&
                JSONObject(it.paramsJson).optJSONObject("machine")?.optString("nodeId") == "hub-mac-studio"
        })

        val remoteSend = remoteSvc.sendMessage("ping pool") as M4CResult.Success
        assertEquals(1, remoteSend.value.entries.filterIsInstance<GoatBotEntry.User>().size)
        val remoteSendParams = JSONObject(secBridge.sentRpcs.last { it.method == "send_input" }.paramsJson)
        assertEquals("thr-pool-main", remoteSendParams.getString("threadId"))
        assertEquals("hub-mac-studio", remoteSendParams.getJSONObject("machine").getString("nodeId"))
        val expectedOwner = remoteSendParams.getJSONObject("expectedPoolOwner")
        assertEquals("cls-pool-1", expectedOwner.getString("clusterId"))
        assertEquals("hub-mac-studio", expectedOwner.getString("nodeId"))
        assertEquals("4", expectedOwner.getString("generation"))
        assertEquals("9", expectedOwner.getString("rosterRevision"))

        remoteSvc.selectModel(ComposerSelection(modelId = "gpt-5", modelLabel = "GPT-5", providerInstanceId = "codex"))
        val remoteUpdateParams = JSONObject(secBridge.sentRpcs.last { it.method == "update_bot" }.paramsJson)
        assertEquals("hub-mac-studio", remoteUpdateParams.getJSONObject("machine").getString("nodeId"))
        assertEquals("cls-pool-1", remoteUpdateParams.getJSONObject("expectedPoolOwner").getString("clusterId"))
    }

    @Test
    fun fix2_botAttachmentsUploadOverSignedUrlAndSendOnSendInput() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val pngBytes = samplePngBytes()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "create_attachment_upload_url" -> true to JSONObject().put(
                    "attachmentUpload",
                    JSONObject()
                        .put("attachmentId", "att-bot-1")
                        .put("relativeUrl", "/api/attachments/upload/tok_bot_1"),
                ).toString()
                "send_input" -> true to JSONObject().put("inputId", "inp-att-1").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveHub(bridge, dispatcher)
        emitBotRosterAndProviders(bridge)
        runCurrent()

        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = "env-hub-1")
        svc.loadSnapshot()

        // Attachment with pre-uploaded metadata (no content URI) sends cleanly through sendMessageWithAttachments.
        val draft = GoatBotDraftAttachment(
            id = "att-pre-1",
            name = "shot.png",
            mimeType = "image/png",
            sizeBytes = pngBytes.size.toLong(),
            uriString = null,
            isImage = true,
        )
        val uploaded = svc.uploadAttachments(listOf(draft))
        assertTrue("uploadAttachments must succeed for valid attachment metadata: $uploaded", uploaded is M4CResult.Success)
        val sent = svc.sendMessageWithAttachments("see screenshot", (uploaded as M4CResult.Success).value)
        assertTrue("sendMessageWithAttachments must succeed: $sent", sent is M4CResult.Success)
        val sendParams = JSONObject(bridge.sentRpcs.last { it.method == "send_input" }.paramsJson)
        val atts = sendParams.optJSONArray("attachments")
        assertNotNull("send_input must carry attachments array", atts)
        assertEquals(1, atts!!.length())
        assertEquals("image", atts.getJSONObject(0).getString("type"))
        assertEquals("shot.png", atts.getJSONObject(0).getString("name"))
    }

    @Test
    fun fix2_liveThreadUpdatesRefreshFromLocalStateWithZeroExtraMetadataRpcs() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveHub(bridge, dispatcher)
        emitBotRosterAndProviders(bridge)
        runCurrent()

        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = "env-hub-1")
        svc.loadSnapshot()
        val notesRpcsAfterLoad = bridge.sentRpcs.count { it.method == "list_bot_notes" }

        // Inbound live reply arrives -> refreshFromLocalState() projects it with ZERO extra RPCs!
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-bot-main")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 20L)
                        .put("type", "item.completed")
                        .put("at", "2026-12-20T08:12:00Z")
                        .put(
                            "item",
                            JSONObject()
                                .put("id", "msg-live-reply")
                                .put("type", "assistant_message")
                                .put("text", "**Live reply** over thread_event"),
                        ),
                )
                .toString(),
        )
        runCurrent()

        val refreshed = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals(notesRpcsAfterLoad, bridge.sentRpcs.count { it.method == "list_bot_notes" })
        val replies = refreshed.entries.filterIsInstance<GoatBotEntry.Bot>()
        assertEquals(1, replies.size)
        assertEquals("**Live reply** over thread_event", replies.single().text)
    }

    @Test
    fun cutoverGatedClientForwardsBotAvatarAndUpdatesAfterCutover() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val preview = PreviewGoatCoreClient()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutover,
            underlyingProvider = { preview },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        assertEquals(null, gated.goatBotFull(null, null).loadAvatarImage(sampleAvatarPath))
        cutover.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        assertTrue(gated.goatBotFull(null, null).loadSnapshot() is M4CResult.Success)
    }

    @Test
    fun r1_directPoolHubUpdateBotAndResetOmitExpectedPoolOwnerWhileSendInputIncludesIt() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "send_input" -> true to JSONObject().put("inputId", "inp-direct-pool-1").toString()
                "bot_chat_tab" -> true to JSONObject().put("threadId", "thr-bot-tab-2").toString()
                "reset_bot_memory" -> true to JSONObject().put("ok", true).toString()
                "update_bot" -> true to JSONObject().put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("purpose", "Main assistant")
                        .put("sessionThreadId", "thr-bot-main")
                        .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                        .put("defaultModelSelection", JSONObject(rpc.paramsJson).getJSONObject("defaultModelSelection")),
                ).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveHub(bridge, dispatcher, envId = "env-hub-1")
        emitBotRosterAndProviders(bridge, envId = "env-hub-1", socketId = "pen-env-hub-1-1")
        // Directly-paired Pool Hub emits host_status where poolOwner.nodeId == env-hub-1.
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("v", 1)
                        .put("clusterId", "cls-direct-1")
                        .put("generation", "7")
                        .put("rosterRevision", "12")
                        .put("nodeId", "env-hub-1")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("env-hub-1/goat", "goat")),
                )
                .toString(),
        )
        runCurrent()

        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = "env-hub-1")
        svc.loadSnapshot()

        // 1. Direct Pool Hub send_input MUST include expectedPoolOwner (and omit machine).
        assertTrue(svc.sendMessage("direct pool send") is M4CResult.Success)
        val sendParams = JSONObject(bridge.sentRpcs.last { it.method == "send_input" }.paramsJson)
        assertFalse("Direct Pool Hub send_input must omit machine", sendParams.has("machine"))
        assertEquals("cls-direct-1", sendParams.getJSONObject("expectedPoolOwner").getString("clusterId"))

        // 2. Direct Pool Hub update_bot MUST omit expectedPoolOwner (avoid host stray_expected_owner).
        assertTrue(svc.selectModel(ComposerSelection(modelId = "gpt-5", modelLabel = "GPT-5", effort = "High", providerInstanceId = "codex")) is M4CResult.Success)
        val updateParams = JSONObject(bridge.sentRpcs.last { it.method == "update_bot" }.paramsJson)
        assertFalse("Direct Pool Hub update_bot must omit machine", updateParams.has("machine"))
        assertFalse("Direct Pool Hub update_bot must omit expectedPoolOwner", updateParams.has("expectedPoolOwner"))

        // 3. Direct Pool Hub reset_bot_memory and bot_chat_tab MUST omit expectedPoolOwner.
        assertTrue(svc.resetBotMemory() is M4CResult.Success)
        val resetParams = JSONObject(bridge.sentRpcs.last { it.method == "reset_bot_memory" }.paramsJson)
        assertFalse("Direct Pool Hub reset_bot_memory must omit expectedPoolOwner", resetParams.has("expectedPoolOwner"))

        assertTrue(svc.openNewChat() is M4CResult.Success)
        val tabParams = JSONObject(bridge.sentRpcs.last { it.method == "bot_chat_tab" }.paramsJson)
        assertFalse("Direct Pool Hub bot_chat_tab must omit expectedPoolOwner", tabParams.has("expectedPoolOwner"))
    }

    @Test
    fun r1_crossProviderModelPickerSwitchResolvesNewProviderAndNeverRevertsAfterBotChanged() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put(
                    "lines",
                    JSONArray().put(
                        JSONObject()
                            .put("seq", 1L)
                            .put("type", "thread.created")
                            .put(
                                "engine",
                                JSONObject().put(
                                    "modelSelection",
                                    JSONObject().put("instanceId", "claude").put("model", "claude-opus-4"),
                                ),
                            ),
                    ),
                ).toString()
                "list_bot_notes" -> true to JSONObject().put("notes", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "list_scheduled_tasks" -> true to JSONObject().put("tasks", JSONArray()).toString()
                "update_bot" -> true to JSONObject().put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("purpose", "Main assistant")
                        .put("sessionThreadId", "thr-bot-main")
                        .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                        .put("defaultModelSelection", JSONObject(rpc.paramsJson).getJSONObject("defaultModelSelection")),
                ).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveHub(bridge, dispatcher)
        emitBotRosterAndProviders(bridge)
        runCurrent()

        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = "env-hub-1")
        val initial = (svc.loadSnapshot() as M4CResult.Success).value
        assertEquals("claude", initial.selectedModel?.providerInstanceId)
        assertEquals("claude-opus-4", initial.selectedModel?.modelId)

        // Drive real ModelPickerState across providers (Claude -> Codex): chooseModel resolves providerInstanceId="codex",
        // and LiveGoatBotFullService.selectModel also defends against callers passing a stale providerInstanceId="claude".
        val codexOption = initial.availableModels.first { it.id == "gpt-5" }
        val pickerSelection = ModelPickerState(original = initial.selectedModel!!, draft = initial.selectedModel!!)
            .chooseModel(codexOption)
            .committedSelection()!!
        assertEquals("codex", pickerSelection.providerInstanceId)
        assertEquals("gpt-5", pickerSelection.modelId)

        val updated = svc.selectModel(pickerSelection.copy(providerInstanceId = "claude")) as M4CResult.Success
        val sentModel = JSONObject(bridge.sentRpcs.last { it.method == "update_bot" }.paramsJson)
            .getJSONObject("defaultModelSelection")
        assertEquals("Cross-provider switch MUST resolve owning providerInstanceId='codex'", "codex", sentModel.getString("instanceId"))
        assertEquals("gpt-5", sentModel.getString("model"))
        assertEquals("codex", updated.value.selectedModel?.providerInstanceId)

        // Host emits matching bot_changed -> clears localModelOverride; MUST NOT revert to stale thread.created claude-opus-4!
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("purpose", "Main assistant")
                        .put("sessionThreadId", "thr-bot-main")
                        .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                        .put(
                            "defaultModelSelection",
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("model", "gpt-5")
                                .put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", "high"))),
                        ),
                )
                .toString(),
        )
        runCurrent()

        val afterBotChanged = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals("Model must stay gpt-5 after bot_changed clears localModelOverride", "gpt-5", afterBotChanged.selectedModel?.modelId)
        assertEquals("Provider must stay codex after bot_changed", "codex", afterBotChanged.selectedModel?.providerInstanceId)
    }

    @Test
    fun r1_remotePoolHubRoutesLiveThreadEventsStreamingDeltasReconnectAndAvoidsForbiddenMachineOnClosedRpcs() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val lines = JSONArray()
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_bots" -> true to poolRoster
                "read_page" -> true to JSONObject().put("lines", lines).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val secClient = attachLiveHub(bridge, dispatcher, envId = "env-sec", label = "MacBook Air")
        bridge.emitInboundFrame("env-sec", "pen-env-sec-1", poolStatus())
        runCurrent()

        val remoteSvc = secClient.goatBotFull(botId = null, rosterEnvironmentId = "hub-mac-studio")
        var observedUpdates = 0
        val collector = backgroundScope.launch(dispatcher) {
            remoteSvc.observeUpdates().collect { observedUpdates += 1 }
        }
        runCurrent()

        remoteSvc.loadSnapshot()
        runCurrent()

        // Closed-schema RPCs (list_scheduled_tasks / list_bot_notes / list_bot_work) and subscribe_providers MUST NOT be sent with machine (Audit #1 P1-16)!
        assertFalse("Must never send list_scheduled_tasks on remote Hub", bridge.sentRpcs.any { it.method == "list_scheduled_tasks" })
        assertFalse("Must never send list_bot_notes on remote Hub", bridge.sentRpcs.any { it.method == "list_bot_notes" })
        assertFalse("Must never send list_bot_work on remote Hub", bridge.sentRpcs.any { it.method == "list_bot_work" })
        assertFalse("P1-16: Remote Hub load must NOT send subscribe_providers with machine", bridge.sentSubscriptions.any {
            it.topic == "subscribe_providers" &&
                it.paramsJson?.let { raw -> JSONObject(raw).optJSONObject("machine")?.optString("nodeId") } == "hub-mac-studio"
        })

        // 1. Forwarded remote Pool Hub thread_event with `machine: { nodeId: "hub-mac-studio" }` must land in hub-mac-studio::thr-pool-main and fire observeUpdates().
        val beforeEventUpdates = observedUpdates
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-pool-main")
                .put("machine", JSONObject().put("nodeId", "hub-mac-studio"))
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 40L)
                        .put("type", "item.completed")
                        .put("at", "2026-12-20T09:00:00Z")
                        .put(
                            "item",
                            JSONObject()
                                .put("id", "msg-pool-reply-1")
                                .put("type", "assistant_message")
                                .put("text", "**Remote Pool Hub reply** delivered!"),
                        ),
                )
                .toString(),
        )
        runCurrent()

        assertTrue("observeUpdates() must emit on remote Pool Hub thread_event", observedUpdates > beforeEventUpdates)
        val afterEvent = (remoteSvc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals(1, afterEvent.entries.filterIsInstance<GoatBotEntry.Bot>().size)
        assertEquals("**Remote Pool Hub reply** delivered!", afterEvent.entries.filterIsInstance<GoatBotEntry.Bot>().single().text)

        // 2. Streaming delta (VISIBLE_THREAD_DELTA) must also reach the streaming entry and trigger observeUpdates() even though streamingDeltaFlows started empty!
        val beforeDeltaUpdates = observedUpdates
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "hub-mac-studio",
                threadId = "thr-pool-main", itemId = "stream-item-1",
                text = "Streaming chunk...",
                isFinal = false,
            ),
        )
        runCurrent()
        assertTrue("observeUpdates() must emit on lazily-created streamingDeltaFlows", observedUpdates > beforeDeltaUpdates)
        assertEquals("Streaming chunk...", (remoteSvc as GoatBotStreamingTailSource).observeStreamingEntry().first()?.text)

        collector.cancel()
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val chat = GoatBotFullViewModel(remoteSvc)
        try {
            chat.load()
            runCurrent()
            assertTrue(chat.uiState.value.snapshot!!.isOnline)
            val pages = bridge.sentRpcs.count { it.method == "read_page" }
            val next = "pen-env-sec-2"
            bridge.emitChange(NativeClientChange(
                revision = 3L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-sec",
                socketId = next, attachmentEpoch = 2L, connected = true,
            ))
            // The fresh status can arrive before the screen has rendered a disconnected state.
            launch(dispatcher) {
                bridge.emitInboundFrame("env-sec", next, """{"type":"phone_hello","environmentId":"env-sec"}""")
                assertTrue(bridge.sentSubscriptions.any { it.socketId == next && it.topic == "subscribe_host_status" })
                assertTrue(remoteSvc.sendMessage("Too soon") is M4CResult.Failure)
                assertTrue(bridge.outbox.isEmpty() && bridge.sentRpcs.none { it.method == "send_input" })
                assertEquals(pages, bridge.sentRpcs.count { it.method == "read_page" })
                lines.put(JSONObject("""{"seq":41,"type":"item.completed","item":{"id":"missed","type":"assistant_message","text":"While away"}}"""))
                bridge.emitInboundFrame("env-sec", next, poolStatus("5"))
            }
            advanceTimeBy(250)
            runCurrent()
            assertTrue(bridge.sentSubscriptions.any {
                it.topic == "subscribe_thread" && it.socketId == next && JSONObject(it.paramsJson!!).getString("threadId") == "thr-pool-main"
            })
            val fetched = bridge.sentRpcs.filter { it.method == "read_page" }.drop(pages)
            assertTrue("The open chat must fetch its missing page without a manual reload", fetched.isNotEmpty())
            val page = JSONObject(fetched.first().paramsJson)
            assertEquals("thr-pool-main", page.getString("threadId"))
            assertEquals("hub-mac-studio", page.getJSONObject("machine").getString("nodeId"))
            assertTrue(chat.uiState.value.snapshot!!.entries.any { it is GoatBotEntry.Bot && it.text == "While away" })
            assertTrue(remoteSvc.sendMessage("Back online") is M4CResult.Success)
            val sent = JSONObject(bridge.sentRpcs.single { it.method == "send_input" }.paramsJson)
            assertEquals("thr-pool-main", sent.getString("threadId"))
            assertEquals("hub-mac-studio", sent.getJSONObject("machine").getString("nodeId"))
            assertEquals("5", sent.getJSONObject("expectedPoolOwner").getString("generation"))
        } finally {
            chat.viewModelScope.cancel()
            Dispatchers.resetMain()
        }
    }

    @Test
    fun r1_remotePoolHubAvatarFetchAppendsMachineQueryParam() = runTest {
        val png = samplePngBytes()
        val host = PersistedPairedHost(
            environmentId = "env-sec",
            label = "MacBook Air",
            nodeId = "node-sec",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-phone-1",
            relays = listOf("wss://relay.example.test"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val identity = PenPhoneIdentityRecord("phone", "p", "s", "k")
        val requestedPaths = mutableListOf<String>()
        val http = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { if (it == "env-sec") host else null },
            identityFor = { identity },
            socketFor = { if (it == "env-sec") "sock-sec" else null },
            execute = { req, _ ->
                requestedPaths.add(req.getString("path"))
                File(req.getString("sinkPath")).writeBytes(png)
                JSONObject().put("status", 200).put("bytesWritten", png.size.toLong())
            },
        )
        val fetched = http.image("env-sec", sampleAvatarPath, machineNodeId = "hub-mac-studio")
        assertArrayEquals(png, fetched)
        assertEquals(
            "$sampleAvatarPath?machine=hub-mac-studio",
            requestedPaths.single(),
        )
    }
}
