package si.goat.mobile

import android.graphics.Bitmap
import android.net.Uri
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.resolveBotComposerModelOption
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.app.CutoverMigrationState

/**
 * Red-first contract + Robolectric UI verification suite for Android TF3-A GOAT Bot real-device parity:
 * 1. Composer provider/model chip shows real active provider glyph and opens real Model/Effort Picker (never Routines/Home).
 * 2. Reliable live bot send on direct paired hub + remote Pool Hub (machine + expectedPoolOwner + raw threadId + attachments + optimistic reconciliation, zero false Not Delivered).
 * 3. Bot replies project strictly as .bot with full Markdown rendering (zero raw **) and clean single-row chat header.
 * 4. Real custom bot faces / avatars (preset shapes, colors, emojis, and Pen-cached custom photos) across BotSummary, Roster, Hero, Chat Header, Home Sheet, and Proactive rows.
 */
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

    @Test
    fun fix1_composerModelChipDisplaysRealProviderAndUpdatesBotModelWithEffort() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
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
        val loaded = svc.loadSnapshot() as M4CResult.Success
        val snap = loaded.value

        assertEquals("Main bot must resolve real roster name", "GOAT", snap.botName)
        assertNotNull("Live snapshot must populate active selectedModel", snap.selectedModel)
        assertEquals("claude-opus-4", snap.selectedModel!!.modelId)
        assertEquals("claude", snap.selectedModel!!.providerInstanceId)
        assertEquals("High", snap.selectedModel!!.effort)
        assertTrue("Available models must be populated", snap.availableModels.size >= 2)

        val resolvedOption = resolveBotComposerModelOption(snap.selectedModel!!, snap.availableModels)
        assertEquals(GoatProviderKind.CLAUDE, GoatProviderKind.resolve(resolvedOption.provider, snap.selectedModel!!.modelId))

        // Even before catalog arrives, providerInstanceId resolves the real provider (never generic CPU).
        val noCatalogOption = resolveBotComposerModelOption(
            ComposerSelection(modelId = "custom-slug", modelLabel = "Custom", providerInstanceId = "codex"),
            emptyList(),
        )
        assertEquals(GoatProviderKind.CODEX, GoatProviderKind.resolve(noCatalogOption.provider, "custom-slug"))

        val updated = svc.selectModel(
            ComposerSelection(
                modelId = "gpt-5",
                modelLabel = "GPT-5",
                effort = "High",
                providerInstanceId = "codex",
            ),
        ) as M4CResult.Success

        val updateRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val updateParams = JSONObject(updateRpc.paramsJson)
        assertEquals("Main bot update_bot must use real botId 'goat', never 'goat-bot'", "goat", updateParams.getString("botId"))
        val modelSel = updateParams.getJSONObject("defaultModelSelection")
        assertEquals("codex", modelSel.getString("instanceId"))
        assertEquals("gpt-5", modelSel.getString("model"))
        val options = modelSel.optJSONArray("options")
        assertNotNull("Reasoning effort option must be sent on update_bot", options)
        assertEquals("reasoningEffort", options!!.getJSONObject(0).getString("id"))
        assertEquals("high", options.getJSONObject(0).getString("value"))
        assertEquals("gpt-5", updated.value.selectedModel?.modelId)
        assertEquals("codex", updated.value.selectedModel?.providerInstanceId)
        assertEquals("High", updated.value.selectedModel?.effort)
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
                "list_bots" -> true to JSONObject().put(
                    "bots",
                    JSONArray().put(
                        JSONObject()
                            .put("botId", "goat")
                            .put("role", "main")
                            .put("name", "Pool GOAT")
                            .put("purpose", "Pooled main bot")
                            .put("sessionThreadId", "thr-pool-main")
                            .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                    ),
                ).toString()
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
        secBridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("v", 1)
                        .put("clusterId", "cls-pool-1")
                        .put("generation", "4")
                        .put("rosterRevision", "9")
                        .put("nodeId", "hub-mac-studio")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("hub-mac-studio/goat", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "hub-mac-studio"))
                .toString(),
        )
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
    fun fix4_customBotFacesAndPenAvatarCacheWorkEndToEnd() = runTest {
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

        // 1. BotSummary in workspace.bots carries full custom face + sessionThreadId + rosterEnvironmentId.
        val summaries = live.workspace.value.bots
        assertEquals(3, summaries.size)
        val mainBot = summaries.first { it.id == "goat" }
        assertTrue(mainBot.isMain)
        assertEquals("env-hub-1", mainBot.rosterEnvironmentId)
        assertEquals("thr-bot-main", mainBot.sessionThreadId)
        assertEquals(sampleAvatarPath, mainBot.avatarImageUrl)
        assertEquals("rounded", mainBot.avatarCrop)

        val shuffleBot = summaries.first { it.id == "bot-shuffle" }
        assertFalse(shuffleBot.isMain)
        assertEquals("cat", shuffleBot.avatar)
        assertEquals("#22C55E", shuffleBot.avatarColor)

        val ireneBot = summaries.first { it.id == "bot-irene" }
        assertEquals("🦊", ireneBot.avatar)
        assertEquals("#F59E0B", ireneBot.avatarColor)

        // 2. GoatBotFullSnapshot carries full custom face metadata.
        val shuffleSnap = (live.goatBotFull("bot-shuffle", "env-hub-1").loadSnapshot() as M4CResult.Success).value
        assertEquals("cat", shuffleSnap.avatar)
        assertEquals("#22C55E", shuffleSnap.avatarColor)
        val mainSnap = (live.goatBotFull(null, "env-hub-1").loadSnapshot() as M4CResult.Success).value
        assertEquals(sampleAvatarPath, mainSnap.avatarImageUrl)
        assertEquals("rounded", mainSnap.avatarCrop)

        // 3. Pen HTTP avatar cache fetches once per (env, path) and reuses cached bytes.
        val png = samplePngBytes()
        var httpCalls = 0
        val pairedHost = PersistedPairedHost(
            environmentId = "env-hub-1",
            label = "Mac Studio",
            nodeId = "node-mac-1",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-phone-1",
            relays = listOf("wss://relay.example"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { if (it == "env-hub-1") pairedHost else null },
            identityFor = { PenPhoneIdentityRecord("phone", "p", "s", "k") },
            socketFor = { "pen-env-hub-1-1" },
            execute = { req, _ ->
                httpCalls += 1
                val sink = File(req.getString("sinkPath"))
                sink.writeBytes(png)
                JSONObject().put("status", 200).put("bytesWritten", png.size)
            },
        )
        val cache = LiveBotAvatarCache()
        val first = cache.getOrFetch("env-hub-1", sampleAvatarPath) { penHttp.image("env-hub-1", sampleAvatarPath) }
        val second = cache.getOrFetch("env-hub-1", sampleAvatarPath) { penHttp.image("env-hub-1", sampleAvatarPath) }
        assertArrayEquals(png, first)
        assertArrayEquals(png, second)
        assertEquals("Cached avatar must only hit Pen HTTP once", 1, httpCalls)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun fix1_3_4_composeUiRendersMarkdownSingleRowHeaderCustomFacesAndRealModelPicker() {
        val png = samplePngBytes()
        val initial = GoatBotFullSnapshot(
            botName = "아이린",
            machineName = "Mac Studio",
            isOnline = true,
            isMember = true,
            chatTabsSupported = true,
            canFindInChat = true,
            avatar = "🦊",
            avatarColor = "#F59E0B",
            avatarImageUrl = null,
            avatarCrop = null,
            selectedModel = ComposerSelection(
                modelId = "claude-opus-4",
                modelLabel = "Claude Opus 4",
                effort = "High",
                providerInstanceId = "claude",
            ),
            availableModels = listOf(
                ComposerModelOption(
                    id = "claude-opus-4",
                    label = "Claude Opus 4",
                    provider = "Claude",
                    providerInstanceId = "claude",
                    efforts = listOf("Low", "Medium", "High"),
                    modes = listOf("Code", "Plan", "Auto"),
                ),
                ComposerModelOption(
                    id = "gpt-5",
                    label = "GPT-5",
                    provider = "Codex",
                    providerInstanceId = "codex",
                    efforts = listOf("Low", "Medium", "High"),
                    modes = listOf("Code", "Plan", "Auto"),
                ),
            ),
            entries = listOf(
                GoatBotEntry.User("u-1", "ㅎㅇ", 1_700_000_000_000L, GoatBotDelivery.SENT),
                GoatBotEntry.Bot(
                    id = "b-1",
                    text = "**12시 첫 타임 그대로 가서** 깔끔하게 끝내는 게 나아.",
                    createdAtMillis = 1_700_000_005_000L,
                    proactive = true,
                ),
            ),
            routines = emptyList(),
        )
        val svc = object : PreviewGoatBotFullService(initial) {
            override suspend fun loadAvatarImage(url: String): ByteArray = png
        }
        val vm = GoatBotFullViewModel(service = svc)
        vm.load()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme {
                GoatBotChatScreen(
                    viewModel = vm,
                    onBack = {},
                    onOpenArtifact = null,
                )
            }
        }
        repeat(6) { ShadowLooper.idleMainLooper() }

        fun allNodes(): List<SemanticsNode> {
            fun owners(view: View): List<ViewRootForTest> = when (view) {
                is ViewRootForTest -> listOf(view)
                is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
                else -> emptyList()
            }
            val decor = controller.get().window.decorView
            return owners(decor).flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
        }

        val nodes = allNodes()
        val texts = nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { s -> s.text } }

        // Fix 3a: Markdown rendered cleanly — rendered text contains the bold phrase WITHOUT raw `**` markers!
        assertTrue(
            "Bot reply must render Markdown text cleanly, got: $texts",
            texts.any { it.contains("12시 첫 타임 그대로 가서") && !it.contains("**") },
        )

        // Fix 4: Custom emoji face 🦊 renders in header + proactive update header!
        assertTrue(
            "Custom bot emoji face 🦊 must render in Chat Header / proactive row, got: $texts",
            texts.any { it.contains("🦊") },
        )

        // Fix 3b: Clean single-row header — Back, bot switcher chip, +, and Find share ONE horizontal row!
        val backNode = nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("Back") == true }
        val botChipNode = nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("아이린") == true }
        val newChatNode = nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("New chat") == true }
        val findNode = nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("Find in chat") == true }
        assertNotNull("Back button must exist", backNode)
        assertNotNull("Bot switcher chip must exist", botChipNode)
        assertNotNull("New chat button must exist", newChatNode)
        assertNotNull("Find button must exist", findNode)
        val backCenterY = (backNode!!.boundsInRoot.top + backNode.boundsInRoot.bottom) / 2f
        val chipCenterY = (botChipNode!!.boundsInRoot.top + botChipNode.boundsInRoot.bottom) / 2f
        val newChatCenterY = (newChatNode!!.boundsInRoot.top + newChatNode.boundsInRoot.bottom) / 2f
        val findCenterY = (findNode!!.boundsInRoot.top + findNode.boundsInRoot.bottom) / 2f
        assertTrue("Header must be ONE inline row (backY=$backCenterY, chipY=$chipCenterY)", kotlin.math.abs(backCenterY - chipCenterY) < 24f)
        assertTrue("Header must be ONE inline row (chipY=$chipCenterY, newChatY=$newChatCenterY)", kotlin.math.abs(chipCenterY - newChatCenterY) < 24f)
        assertTrue("Header must be ONE inline row (chipY=$chipCenterY, findY=$findCenterY)", kotlin.math.abs(chipCenterY - findCenterY) < 24f)

        // Fix 1: Tapping the REAL composer model trigger opens ComposerModelPickerSheet and NEVER Home/Routines!
        val modelChipNode = nodes.firstOrNull { node ->
            val desc = node.config.getOrNull(SemanticsProperties.ContentDescription)?.joinToString(" ").orEmpty()
            desc.contains("Claude Opus 4", ignoreCase = true)
        }
        assertNotNull("Composer model trigger must be rendered with active model description", modelChipNode)
        modelChipNode!!.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
        repeat(4) { ShadowLooper.idleMainLooper() }
        assertTrue("Tapping composer model trigger must open modelPickerOpen", vm.uiState.value.modelPickerOpen)
        assertFalse("Tapping composer model trigger must NEVER open Home/Routines sheet", vm.uiState.value.homeSheetOpen)
        vm.closeModelPicker()

        // Home/Routines opens exclusively from the header bot chip.
        botChipNode.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
        repeat(4) { ShadowLooper.idleMainLooper() }
        assertTrue("Tapping header chip must open Home/Routines sheet", vm.uiState.value.homeSheetOpen)
        assertFalse("Tapping header chip must not open Model Picker", vm.uiState.value.modelPickerOpen)

        controller.pause().stop().destroy()

        // Fix 4b: Custom photo avatar renders bot-avatar-image inside GoatBotChatScreen!
        val photoSnap = initial.copy(
            botName = "GOAT",
            isMember = false,
            avatar = "goat",
            avatarColor = null,
            avatarImageUrl = sampleAvatarPath,
            avatarCrop = "rounded",
        )
        val photoSvc = object : PreviewGoatBotFullService(photoSnap) {
            override suspend fun loadAvatarImage(url: String): ByteArray = png
        }
        val photoVm = GoatBotFullViewModel(service = photoSvc)
        photoVm.load()
        val photoController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        photoController.get().setContent {
            GoatNativeTheme {
                GoatBotChatScreen(viewModel = photoVm, onBack = {}, onOpenArtifact = null)
            }
        }
        var photoShown = false
        // A slow CI machine needs longer than a moment to decode the picture in the background.
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!photoShown && System.nanoTime() < deadline) {
            ShadowLooper.idleMainLooper()
            Thread.sleep(10) // discipline-allow: test-fixed-sleep short UI settle for Dispatchers.IO BitmapFactory decode
            val photoNodes = run {
                fun owners(view: View): List<ViewRootForTest> = when (view) {
                    is ViewRootForTest -> listOf(view)
                    is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
                    else -> emptyList()
                }
                owners(photoController.get().window.decorView)
                    .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
            }
            photoShown = photoNodes.any { it.config.getOrNull(SemanticsProperties.TestTag) == "bot-avatar-image" }
        }
        assertTrue("Custom avatar photo must render bot-avatar-image in GoatBotChatScreen", photoShown)
        photoController.pause().stop().destroy()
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
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_bots" -> true to JSONObject().put(
                    "bots",
                    JSONArray().put(
                        JSONObject()
                            .put("botId", "goat")
                            .put("role", "main")
                            .put("name", "Pool GOAT")
                            .put("purpose", "Pooled main bot")
                            .put("sessionThreadId", "thr-pool-main")
                            .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                    ),
                ).toString()
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val secClient = attachLiveHub(bridge, dispatcher, envId = "env-sec", label = "MacBook Air")
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("v", 1)
                        .put("clusterId", "cls-pool-1")
                        .put("generation", "4")
                        .put("rosterRevision", "9")
                        .put("nodeId", "hub-mac-studio")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("hub-mac-studio/goat", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "hub-mac-studio"))
                .toString(),
        )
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

        // 2. Streaming delta (VISIBLE_THREAD_DELTA) must also trigger observeUpdates() even though streamingDeltaFlows started empty!
        val beforeDeltaUpdates = observedUpdates
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "hub-mac-studio",
                threadId = "thr-pool-main",
                itemId = "stream-item-1",
                text = "Streaming chunk...",
                isFinal = false,
            ),
        )
        runCurrent()
        assertTrue("observeUpdates() must emit on lazily-created streamingDeltaFlows", observedUpdates > beforeDeltaUpdates)
        val afterDelta = (remoteSvc.refreshFromLocalState() as M4CResult.Success).value
        assertTrue(afterDelta.entries.filterIsInstance<GoatBotEntry.Bot>().any { it.text.contains("Streaming chunk...") })

        // 3. Reconnect with a new socketId must re-subscribe subscribe_thread and re-fetch read_page.
        val subsBeforeReconnect = bridge.sentSubscriptions.count { it.topic == "subscribe_thread" }
        val pagesBeforeReconnect = bridge.sentRpcs.count { it.method == "read_page" }
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-sec",
                socketId = "pen-env-sec-2",
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        runCurrent()
        remoteSvc.loadSnapshot()
        runCurrent()
        assertTrue("Reconnect must re-subscribe remote subscribe_thread", bridge.sentSubscriptions.count { it.topic == "subscribe_thread" } > subsBeforeReconnect)
        assertTrue("Reconnect must re-fetch remote read_page", bridge.sentRpcs.count { it.method == "read_page" } > pagesBeforeReconnect)

        collector.cancel()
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
