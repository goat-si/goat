package si.goat.mobile

import androidx.activity.BackEventCompat
import androidx.activity.OnBackPressedCallback
import androidx.compose.animation.core.exponentialDecay
import androidx.compose.animation.core.spring
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.AnchoredDraggableState
import androidx.compose.foundation.gestures.DraggableAnchors
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.Velocity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import java.io.ByteArrayInputStream
import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.threads.attach.isComposerImageAttachment
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.ThreadLinkTarget
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.markdown.resolveThreadLink
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.navigation.GoatBackRouter
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.SheetAnchor
import si.goat.mobile.navigation.sheetNestedScroll
import si.goat.mobile.features.adaptive.SplitBackRouter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadFeedState
import si.goat.mobile.features.threads.detail.ThreadHeaderAction
import si.goat.mobile.features.threads.detail.ThreadHeaderIcon
import si.goat.mobile.features.threads.detail.ThreadActionsMenuItem
import si.goat.mobile.features.threads.detail.mergeAndroidHeaderOverflowMenu
import si.goat.mobile.features.threads.detail.pickerModelListNestedScroll
import si.goat.mobile.features.threads.detail.splitThreadHeaderPillActions
import si.goat.mobile.navigation.WorkspaceHomeBackRouter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.app.CutoverMigrationState

/**
 * Red-first live-host TF2 parity suite covering all 10 Android live-host defects + Bug 8b
 * against real `goat2-host-ws` frame/RPC wire payloads.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF2AndroidParityTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun contains(key: String) = map.containsKey(key)
        override fun getString(key: String) = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String) = map.remove(key) != null
    }

    private class InMemoryFleetStore : FleetKeyValueStore {
        private val map = LinkedHashMap<String, String>()
        override fun get(key: String) = map[key]
        override fun put(key: String, value: String) { map[key] = value }
    }

    private fun seedHosts(store: SecureSecretStore, vararg envIds: String) {
        CutoverPairedMachineStore(store).savePairedMachines(
            envIds.mapIndexed { idx, id ->
                CutoverPairedMachineRecord(
                    environmentId = id,
                    label = "Host $id",
                    nodeId = "node-${idx + 1}-${id.padEnd(18, 'a')}",
                    remoteNoisePubB64 = "pub-${idx + 1}-${id.padEnd(36, 'b')}",
                    deviceId = "dev-$id",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                )
            },
        )
    }

    private fun connectEnv(bridge: FakeNativeClientBridge, envId: String, rev: Long = 1L): String {
        val sock = bridge.openedManagedSockets.last { it.first == envId }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = sock,
                attachmentEpoch = 1L,
                connected = true,
                revision = rev,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            sock,
            """{"type":"phone_hello","environmentId":"$envId","label":"Host $envId","scopes":["orchestration:read","orchestration:operate","settings:write"]}""",
        )
        return sock
    }

    // ---- Bug 1: Multi-Machine Fleet + Multi-Connect + NewTaskCatalog ----

    @Test
    fun bug1_fleetFramesMergeIntoWorkspaceHostsAndNewTaskCatalogWhileKeepingMultiConnect() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp", "env-studio")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gate = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        val gated = CutoverGatedGoatCoreClient(PenChannel.DEV, gate, { live }, backgroundScope, dispatcher)
        runCurrent()

        val mbpSock = connectEnv(bridge, "env-mbp", 1L)
        val studioSock = connectEnv(bridge, "env-studio", 2L)
        runCurrent()

        // Both paired machines stay connected simultaneously.
        assertEquals(2, gated.workspace.value.hosts.count { it.isOnline })

        // Real HostFrame::Fleet + FleetDelta from mbp hub introduces a fleet peer `node-lidge`.
        bridge.emitInboundFrame(
            "env-mbp",
            mbpSock,
            """{
              "type":"fleet",
              "subId":"ws:fleet:env-mbp",
              "snapshot":{
                "machines":[
                  {
                    "status":{"machine":{"nodeId":"env-mbp","name":"Host env-mbp"},"state":"online","path":"local"},
                    "work":{"running":2,"attention":1}
                  },
                  {
                    "status":{"machine":{"nodeId":"node-lidge","name":"lidge"},"state":"online","path":"direct","directRoute":{"address":"100.64.0.9:8443"},"link":{"connected":true}},
                    "penNodeId":"pen-lidge-0000000000000001",
                    "work":{"running":3,"attention":0}
                  }
                ]
              }
            }""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            mbpSock,
            """{
              "type":"fleet_delta",
              "subId":"ws:fleet:env-mbp",
              "seq":2,
              "updated":[
                {"machine":{"nodeId":"node-gpu","name":"gpu-box"},"state":"online","path":"relay","running":1,"waiting":2}
              ]
            }""",
        )
        runCurrent()

        val hostsById = gated.workspace.value.hosts.associateBy { it.id }
        assertTrue("Expected paired env-mbp online", hostsById["env-mbp"]?.isOnline == true)
        assertTrue("Expected paired env-studio still online", hostsById["env-studio"]?.isOnline == true)
        assertTrue("Expected fleet peer node-lidge merged", hostsById["node-lidge"]?.isOnline == true)
        assertEquals(ConnectionRouteKind.TAILSCALE, hostsById["node-lidge"]?.routeKind)
        assertTrue("Expected fleet_delta peer node-gpu merged", hostsById["node-gpu"]?.isOnline == true)
        assertEquals(3, hostsById["node-lidge"]?.activeThreadCount)

        // NewTask catalog must expose ALL paired + fleet environments (not empty notAttachedFlow).
        val newTaskEnvIds = gated.newTaskCatalog.value.environments.map { it.environmentId }.toSet()
        assertTrue("NewTaskCatalog must contain env-mbp, got $newTaskEnvIds", "env-mbp" in newTaskEnvIds)
        assertTrue("NewTaskCatalog must contain env-studio, got $newTaskEnvIds", "env-studio" in newTaskEnvIds)
        assertTrue("NewTaskCatalog must contain fleet peer node-lidge, got $newTaskEnvIds", "node-lidge" in newTaskEnvIds)
        assertTrue("NewTaskCatalog must contain fleet peer node-gpu, got $newTaskEnvIds", "node-gpu" in newTaskEnvIds)

        // Keep studioSock referenced so compiler doesn't warn.
        assertTrue(studioSock.isNotEmpty())
    }

    // ---- Bug 2: Live Bots (subscribe_cards + refresh preservation + fleet/hub bots) ----

    @Test
    fun bug2_liveBotsRenderFromSubscribeCardsSurviveRefreshAndSupportFleetHubBots() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val sock = connectEnv(bridge, "env-mbp", 1L)
        runCurrent()

        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"cards_reset","subId":"sub-cards","reason":"initial","epoch":"e1"}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"bot-main","role":"main","name":"GOAT Bot","purpose":"Primary assistant","sessionThreadId":"thr-bot-main","face":{"goat":true,"shape":"goat","color":"#111111"},"defaultModelSelection":{"instanceId":"inst-1","model":"gemini-4-neon"}}}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"bot_changed","subId":"sub-cards","bot":{"botId":"bot-design","role":"member","name":"Design Reviewer","purpose":"Reviews UI","sessionThreadId":"thr-bot-design","face":{"shape":"squircle","color":"#2563EB"},"defaultModelSelection":{"instanceId":"inst-1","model":"gemini-4-neon"}}}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"cards_caught_up","subId":"sub-cards"}""",
        )
        runCurrent()

        assertEquals(BotRosterPhase.READY, live.botRoster.value.phase)
        assertEquals(listOf("bot-main", "bot-design"), live.botRoster.value.entries.map { it.id })
        assertEquals(2, live.workspace.value.bots.size)

        // Calling refreshWorkspace on the same socket must NOT wipe live bots to emptyList().
        val refresh = async { live.refreshWorkspace() }
        runCurrent()
        val question = JSONObject(bridge.sentRawTextFrames.last { "subscribe_host_status" in it.second }.second)
        bridge.emitInboundFrame("env-mbp", sock, """{"type":"host_status","subId":"${question.getString("subId")}"}""")
        assertEquals(CoreActionResult.Accepted, refresh.await())
        runCurrent()
        assertEquals(2, live.workspace.value.bots.size)
        assertEquals(BotRosterPhase.READY, live.botRoster.value.phase)

        // Fleet peer machine advertised via fleet + Ready Pool Hub host_status -> selecting it queries remote Hub list_bots with machine ref!
        bridge.rpcResponder = { req ->
            if (req.method == "list_bots") {
                true to """{"bots":[{"botId":"bot-hub-main","role":"main","name":"Hub GOAT Bot","purpose":"Hub orchestrator","sessionThreadId":"thr-hub-bot","face":{"goat":true,"shape":"goat"},"defaultModelSelection":{"instanceId":"inst-h","model":"gemini-4-neon"}}]}"""
            } else {
                true to "{}"
            }
        }
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"fleet","subId":"ws:fleet:env-mbp","snapshot":{"machines":[
              {"status":{"machine":{"nodeId":"node-hub","name":"mac-studio"},"state":"online","link":{"connected":true}},"penNodeId":"pen-hub-000000000000000001"}
            ]}}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"host_status","poolOwner":{"clusterId":"c-hub","generation":"1","rosterRevision":"1","nodeId":"node-hub","phase":"ready","roster":{"bot-hub-main":"node-hub"}}}""",
        )
        runCurrent()

        val selectResult = live.selectBotRosterMachine("node-hub")
        runCurrent()
        assertEquals(CoreActionResult.Accepted, selectResult)
        assertEquals(BotRosterPhase.READY, live.botRoster.value.phase)
        assertEquals(listOf("Hub GOAT Bot"), live.botRoster.value.entries.map { it.name })
        val listBotsRpc = bridge.sentRpcs.lastOrNull { it.method == "list_bots" }
        assertNotNull("Expected remote list_bots RPC with machine ref", listBotsRpc)
        assertEquals("node-hub", JSONObject(listBotsRpc!!.paramsJson).getJSONObject("machine").getString("nodeId"))
    }

    // ---- Bug 4: Fleet-relayed send_input + image-only message with attachment ----

    @Test
    fun bug4_fleetRelayedImageOnlySendMessageRoutesThroughHubWithMachineField() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_attachment_upload_url" ->
                    true to """{"attachmentUpload":{"attachmentId":"att_png_uploaded","relativeUrl":"/api/attachments/upload/tok_fleet_1"}}"""
                "send_input" -> true to """{"ok":true}"""
                else -> true to "{}"
            }
        }
        val fakePngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            penHttpExecute = { request, body ->
                assertEquals("POST", request.getString("method"))
                assertEquals("/api/attachments/upload/tok_fleet_1", request.getString("path"))
                val uploaded = body ?: request.optString("sourcePath").takeIf { it.isNotBlank() }?.let { java.io.File(it).readBytes() }
                assertArrayEquals(fakePngBytes, uploaded)
                JSONObject()
                    .put("status", 200)
                    .put(
                        "body",
                        """{"id":"att_png_uploaded","type":"image","name":"screen.png","mimeType":"image/png","sizeBytes":8,"blob":{"path":"blobs/att_png_uploaded.png","sizeBytes":8}}""",
                    )
            },
            openAttachmentStream = { ByteArrayInputStream(fakePngBytes) },
        )
        runCurrent()

        val sock = connectEnv(bridge, "env-mbp", 1L)
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"fleet","subId":"ws:fleet:env-mbp","snapshot":{"machines":[
              {"status":{"machine":{"nodeId":"node-lidge","name":"lidge"},"state":"online","link":{"connected":true}},"penNodeId":"pen-lidge-0000000000000001"}
            ]}}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-remote-1","machine":{"nodeId":"node-lidge","name":"lidge"},"title":"Remote build","status":"idle","updatedAt":"2026-12-20T06:00:00Z"}}""",
        )
        runCurrent()

        val localPickerPhoto = ComposerAttachment(
            id = "local_1",
            name = "screen.png",
            kind = AttachmentKind.IMAGE,
            sizeLabel = "8 B",
            uriString = "content://media/external/images/media/42",
            mimeType = "image/png",
            sizeBytes = 8L,
        )
        val result = live.sendMessageWithOptions(
            threadId = "node-lidge::thr-remote-1",
            text = "",
            selection = ComposerSelection(),
            attachments = listOf(localPickerPhoto),
        )
        assertFalse("The message is saved: $result", result is CoreActionResult.Rejected)
        // The file is read on a real thread. Waiting here keeps the test's clock still, so no request times out meanwhile.
        val end = System.nanoTime() + 20_000_000_000L
        // discipline-allow: test-fixed-sleep polls until the message is sent, 20 s at most
        while (bridge.outbox.isNotEmpty() && System.nanoTime() < end) { Thread.sleep(5); runCurrent() }
        val uploadRpc = bridge.sentRpcs.lastOrNull { it.method == "create_attachment_upload_url" }
        assertNotNull("Expected create_attachment_upload_url routed via hub env-mbp", uploadRpc)
        // Closed wire frame `closed_create_attachment_upload_url` forbids `machine` and omits remote `threadId` (unbound draft on hub).
        val uploadParams = JSONObject(uploadRpc!!.paramsJson)
        assertFalse("create_attachment_upload_url must not carry machine", uploadParams.has("machine"))
        assertFalse("fleet create_attachment_upload_url must omit remote threadId", uploadParams.has("threadId"))
        val sendRpc = bridge.sentRpcs.lastOrNull { it.method == "send_input" }
        assertNotNull("Expected send_input RPC routed via hub env-mbp", sendRpc)
        assertEquals("env-mbp", sendRpc!!.environmentId)
        val params = JSONObject(sendRpc.paramsJson)
        assertEquals("thr-remote-1", params.getString("threadId"))
        assertEquals("node-lidge", params.getJSONObject("machine").getString("nodeId"))
        val atts = params.getJSONArray("attachments")
        assertEquals(1, atts.length())
        assertEquals("att_png_uploaded", atts.getJSONObject(0).getString("id"))
        assertEquals("image", atts.getJSONObject(0).getString("type"))

        // P1 #4: loadThreadPage on a fleet-relayed thread must keep pending outbox items (logicalEnv == node-lidge).
        bridge.enqueueOutboxMessage(
            entryId = "outbox-fleet-keep",
            clientRequestId = "crq-fleet-keep",
            environmentId = "env-mbp",
            threadId = "thr-remote-1",
            payloadJson = """{"threadId":"thr-remote-1","text":"Queued on fleet","mode":"followup","machine":{"nodeId":"node-lidge","name":"lidge"}}""",
            nowMs = 1_000L,
            kind = si.goat.mobile.core.ffi.NativeOutboxKind.THREAD_MESSAGE,
        )
        val remoteFlow = live.observeThread("node-lidge::thr-remote-1")
        runCurrent()
        assertEquals(listOf("outbox-fleet-keep"), remoteFlow.value?.outbox?.map { it.id })
    }

    // ---- Bug 5 & Bug 6: Live Artifacts + Sent PNG Preview + Inline Markdown Workspace Media ----

    @Test
    fun bug6_liveArtifactsRpcsWiredThroughLiveAndCutoverGatedClient() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gate = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        val gated = CutoverGatedGoatCoreClient(PenChannel.DEV, gate, { live }, backgroundScope, dispatcher)
        runCurrent()

        connectEnv(bridge, "env-mbp", 1L)
        runCurrent()

        val sampleRecord = """{"artifactId":"art_1","title":"Design Spec","kind":"markdown","status":"active","latestVersion":2,"latestVersionId":"ver_2","starred":true,"versionCount":2,"pinnedCount":1,"createdAtMs":1000,"updatedAtMs":2000}"""
        val sampleVersion = """{"artifactId":"art_1","version":2,"versionId":"ver_2","contentSha256":"abc123","rawBytes":42,"storedBytes":20,"pinned":true,"change":"updated","createdAtMs":2000}"""
        bridge.rpcResponder = { req ->
            when (req.method) {
                "artifact_list" -> true to """{"artifactList":{"artifacts":[$sampleRecord]}}"""
                "artifact_get" -> true to """{"artifactDetail":{"artifact":$sampleRecord,"versions":[$sampleVersion]}}"""
                "artifact_read_text" -> true to """{"artifactText":{"artifact":$sampleRecord,"version":$sampleVersion,"text":"# Hello Artifact"}}"""
                "artifact_set_pinned" -> true to """{"artifactDetail":{"artifact":$sampleRecord,"versions":[$sampleVersion]}}"""
                "artifact_rename" -> true to """{"artifactDetail":{"artifact":{"artifactId":"art_1","title":"Renamed Spec","kind":"markdown","status":"active","latestVersion":2,"latestVersionId":"ver_2","createdAtMs":1000,"updatedAtMs":2500},"versions":[$sampleVersion]}}"""
                "artifact_set_starred" -> true to """{"artifactDetail":{"artifact":$sampleRecord,"versions":[$sampleVersion]}}"""
                "artifact_delete" -> true to """{"artifactDeleted":{"artifact":$sampleRecord,"replayed":false}}"""
                "artifact_restore" -> true to """{"artifactWrite":{"artifact":$sampleRecord,"version":$sampleVersion,"replayed":false}}"""
                else -> true to "{}"
            }
        }

        val listed = gated.listArtifacts("env-mbp")
        assertTrue("listArtifacts must succeed, got $listed", listed is HostCallResult.Success)
        assertEquals(listOf("art_1"), (listed as HostCallResult.Success).value.records.map { it.artifactId })
        assertTrue(listed.value.complete)

        val detail = gated.getArtifact("env-mbp", "art_1")
        assertTrue("getArtifact must succeed, got $detail", detail is HostCallResult.Success)
        assertEquals("Design Spec", (detail as HostCallResult.Success).value.artifact.title)

        val text = gated.readArtifactText("env-mbp", "art_1", 2)
        assertTrue("readArtifactText must succeed, got $text", text is HostCallResult.Success)
        assertEquals("# Hello Artifact", (text as HostCallResult.Success).value.text)

        val pinned = gated.setArtifactPinned("env-mbp", "art_1", 2, true)
        assertTrue("setArtifactPinned must succeed, got $pinned", pinned is HostCallResult.Success)

        val renamed = gated.renameArtifact("env-mbp", "art_1", "Renamed Spec")
        assertTrue("renameArtifact must succeed, got $renamed", renamed is HostCallResult.Success)
        assertEquals("Renamed Spec", (renamed as HostCallResult.Success).value.artifact.title)

        val starred = gated.setArtifactStarred("env-mbp", "art_1", true)
        assertTrue("setArtifactStarred must succeed, got $starred", starred is HostCallResult.Success)

        val restored = gated.restoreArtifactVersion("env-mbp", "art_1", 1, 2)
        assertTrue("restoreArtifactVersion must succeed, got $restored", restored is HostCallResult.Success)

        val deleted = gated.deleteArtifact("env-mbp", "art_1", 2)
        assertTrue("deleteArtifact must succeed, got $deleted", deleted is HostCallResult.Success)
    }

    // ---- Bug 7 + Bug 8b: Bold/Italic/Parens Thread Link & Inline Code inside Bold ----

    @Test
    fun bug7And8b_boldParenthesizedThreadLinksAndInlineCodeInsideBoldRenderCleanly() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

        val sample = "**Android ([android-keeper](goat-thread://v1/thr_5a2eefc3d3511a7d024aee8f850fa2d0), `mac-studio`):** 실서버 클라이언트 (**`LiveGoatCoreClient`**) 및 **실서버 클라이언트 (`LiveGoatCoreClient`)에는 아예 구현 자체가 빠져**"
        val annotated = inlineMarkdown(
            text = sample,
            colors = colors,
            canOpenThreadLink = { true },
        )

        val rendered = annotated.text
        assertFalse("Must not contain raw goat-thread:// markdown: $rendered", rendered.contains("goat-thread://"))
        assertFalse("Must not contain literal backticks inside bold: $rendered", rendered.contains("`"))
        assertFalse("Must not contain literal ** markers: $rendered", rendered.contains("**"))
        val links = annotated.getStringAnnotations(LINK_TAG, 0, annotated.length)
        assertEquals(listOf("goat-thread://v1/thr_5a2eefc3d3511a7d024aee8f850fa2d0"), links.map { it.item })

        // Backtick code span containing ** inside bold must not terminate bold prematurely.
        val tricky = "**Check `a**b` and ([ios-keeper](goat-thread://v1/thr_22c25db86e0d4c9998463ca8da0e9202)):**"
        val trickyAnnotated = inlineMarkdown(tricky, colors, canOpenThreadLink = { true })
        assertFalse("Must not leak raw markdown: ${trickyAnnotated.text}", trickyAnnotated.text.contains("goat-thread://"))
        assertFalse("Must not leak backticks: ${trickyAnnotated.text}", trickyAnnotated.text.contains("`"))
        assertEquals(
            listOf("goat-thread://v1/thr_22c25db86e0d4c9998463ca8da0e9202"),
            trickyAnnotated.getStringAnnotations(LINK_TAG, 0, trickyAnnotated.length).map { it.item },
        )
    }

    // ---- Bug 8: Cross-Machine goat-thread://v1/<id> Jump ----

    @Test
    fun bug8_crossMachineThreadLinkResolvesAcrossAllPairedAndFleetMachines() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp", "env-studio")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gate = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        val gated = CutoverGatedGoatCoreClient(PenChannel.DEV, gate, { live }, backgroundScope, dispatcher)
        runCurrent()

        val mbpSock = connectEnv(bridge, "env-mbp", 1L)
        val studioSock = connectEnv(bridge, "env-studio", 2L)
        bridge.emitInboundFrame(
            "env-mbp",
            mbpSock,
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-on-mbp","title":"MBP Thread","status":"idle","updatedAt":"2026-12-20T06:00:00Z"}}""",
        )
        bridge.emitInboundFrame(
            "env-studio",
            studioSock,
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-on-studio","title":"Studio Thread","status":"idle","updatedAt":"2026-12-20T06:01:00Z"}}""",
        )
        bridge.emitInboundFrame(
            "env-mbp",
            mbpSock,
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-on-lidge","machine":{"nodeId":"node-lidge","name":"lidge"},"title":"Lidge Thread","status":"idle","updatedAt":"2026-12-20T06:02:00Z"}}""",
        )
        runCurrent()

        val refs = gated.heldThreadRefs()
        assertTrue("heldThreadRefs must include env-studio thread, got $refs", refs.any { it.environmentId == "env-studio" && it.threadId == "thr-on-studio" })
        assertTrue("heldThreadRefs must include fleet node-lidge thread, got $refs", refs.any { it.environmentId == "node-lidge" && it.threadId == "thr-on-lidge" })

        val resolvedStudio = resolveThreadLink(
            environmentId = "env-mbp",
            threadId = "thr-on-studio",
            contextThreadId = "thr-on-mbp",
            refs = refs,
            placeTurnThread = null,
        )
        assertTrue("Expected cross-machine Thread target, got $resolvedStudio", resolvedStudio is ThreadLinkTarget.Thread)
        assertEquals("env-studio", (resolvedStudio as ThreadLinkTarget.Thread).ref.environmentId)
        assertEquals("thr-on-studio", resolvedStudio.ref.threadId)

        val resolvedLidge = resolveThreadLink(
            environmentId = "env-mbp",
            threadId = "thr-on-lidge",
            contextThreadId = "thr-on-mbp",
            refs = refs,
            placeTurnThread = null,
        )
        assertTrue("Expected fleet-machine Thread target, got $resolvedLidge", resolvedLidge is ThreadLinkTarget.Thread)
        assertEquals("node-lidge", (resolvedLidge as ThreadLinkTarget.Thread).ref.environmentId)
    }

    // ---- Bug 9: Live Folding (commentary vs final_answer) + Shelves + Header Pill ----

    @Test
    fun bug9_commentaryFoldsIntoWorkedForWhileFinalAnswerRemainsVisibleAndHeaderHasSingleOverflow() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectEnv(bridge, "env-mbp", 1L)
        val longCommentary = "Investigating the root cause across all Android and Rust layers. " +
            "Let me inspect LiveGoatCoreClient, LiveBotRoster, and host frames carefully:\n" +
            "- Checking fleet_summary and fleet_delta decoding\n" +
            "- Checking subscribe_cards bot frames\n" +
            "- Checking create_asset_url binary fetch and artifact RPCs"
        assertTrue(longCommentary.length >= 260)

        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to JSONObject().apply {
                    put("hasMore", false)
                    put(
                        "lines",
                        JSONArray().apply {
                            put(JSONObject("""{"v":1,"seq":1,"at":"2026-12-20T06:00:00Z","type":"item.completed","runId":"run-1","item":{"id":"u1","type":"user_message","text":"Fix all bugs"}}"""))
                            put(JSONObject("""{"v":1,"seq":2,"at":"2026-12-20T06:00:01Z","type":"run.started","runId":"run-1"}"""))
                            put(JSONObject().apply {
                                put("v", 1); put("seq", 3); put("at", "2026-12-20T06:00:04Z"); put("type", "item.completed"); put("runId", "run-1")
                                put("item", JSONObject().apply {
                                    put("id", "c1"); put("type", "assistant_message"); put("phase", "commentary"); put("text", longCommentary); put("streaming", false)
                                })
                            })
                            put(JSONObject("""{"v":1,"seq":4,"at":"2026-12-20T06:00:06Z","type":"item.completed","runId":"run-1","item":{"id":"t1","type":"command_execution","input":"./gradlew test","output":"BUILD SUCCESSFUL","exitCode":0,"status":"completed"}}"""))
                            put(JSONObject("""{"v":1,"seq":5,"at":"2026-12-20T06:00:13Z","type":"item.completed","runId":"run-1","item":{"id":"a1","type":"assistant_message","phase":"final_answer","text":"All fixes landed.","streaming":false}}"""))
                            put(JSONObject("""{"v":1,"seq":6,"at":"2026-12-20T06:00:13Z","type":"run.finished","runId":"run-1"}"""))
                        },
                    )
                }.toString()
            } else {
                true to "{}"
            }
        }

        val flow = live.observeThread("env-mbp::thr-fold")
        runCurrent()

        val snap = flow.value!!
        val source = ThreadFeedSourceResolver.resolve(snap)
        val feedState = ThreadFeedState()
        val collapsedRows = feedState.rows(source)
        val foldRow = collapsedRows.filterIsInstance<ThreadFeedRow.RunFold>().firstOrNull()
        assertNotNull("Expected Worked for 12s RunFold", foldRow)
        assertTrue("Expected Worked for 12s, got ${foldRow!!.fold.label}", foldRow.fold.label.startsWith("Worked for 12s"))
        // Long commentary MUST be folded (hidden) while final_answer remains visible.
        assertFalse(collapsedRows.any { it is ThreadFeedRow.Message && it.message.item.id == "c1" })
        assertTrue(collapsedRows.any { it is ThreadFeedRow.Message && it.message.item.id == "a1" })

        // Toggle expand -> commentary and tool row appear; toggle collapse -> hidden again.
        feedState.toggleRunFold(foldRow.fold.runId)
        val expandedRows = feedState.rows(source)
        assertTrue(expandedRows.any { it is ThreadFeedRow.Message && it.message.item.id == "c1" })
        feedState.toggleRunFold(foldRow.fold.runId)
        assertFalse(feedState.rows(source).any { it is ThreadFeedRow.Message && it.message.item.id == "c1" })

        // Shelves toggle cleanly.
        val filterStore = ThreadsFilterStore(InMemoryFleetStore())
        filterStore.toggleWorkingShelf()
        filterStore.toggleSnoozedShelf()
        filterStore.toggleSettledShelf()
        assertTrue(filterStore.shelfPreferences.workingShelfExpanded)
        assertTrue(filterStore.shelfPreferences.snoozedShelfExpanded)
        assertTrue(filterStore.shelfPreferences.settledShelfExpanded)

        // Thread header pill produces a single overflow menu (never duplicate ...).
        val actions = listOf(
            ThreadHeaderAction("terminal", "Open terminal", ThreadHeaderIcon.TERMINAL, {}),
            ThreadHeaderAction("files", "Open files", ThreadHeaderIcon.FILES, {}),
            ThreadHeaderAction("git", "Open git controls", ThreadHeaderIcon.GIT, {}),
        )
        val menuItems = listOf(
            ThreadActionsMenuItem("copy-thread", "Copy thread", {}),
            ThreadActionsMenuItem("find-in-thread", "Find in thread", {}),
        )
        val split = splitThreadHeaderPillActions(actions, widthDp = 360f, hasLeading = true, hasMenu = true)
        val merged = mergeAndroidHeaderOverflowMenu(split.overflowActions, menuItems = menuItems)
        assertNotNull(merged)
        assertTrue(split.visibleActions.none { it.accessibilityLabel.contains("More", ignoreCase = true) })
    }

    // ---- Bug 10: Scroll-up Older Thread History Pagination ----

    @Test
    fun bug10_loadOlderThreadHistoryPaginatesWithBeforeCursorAndDeduplicates() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gate = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        val gated = CutoverGatedGoatCoreClient(PenChannel.DEV, gate, { live }, backgroundScope, dispatcher)
        runCurrent()

        connectEnv(bridge, "env-mbp", 1L)
        val requestedBefores = mutableListOf<Long>()
        bridge.rpcResponder = { req ->
            // Beta .24 fills in 70 older lines by itself. When that fails, scrolling up must still load them.
            if (req.method == "read_page" && JSONObject(req.paramsJson).getInt("limit") == 70) {
                false to "busy"
            } else if (req.method == "read_page") {
                val before = JSONObject(req.paramsJson).getLong("before")
                requestedBefores += before
                if (requestedBefores.size == 1) {
                    true to """{
                      "hasMore":true,
                      "lines":[
                        {"v":1,"seq":51,"at":"2026-12-20T06:01:00Z","type":"item.completed","item":{"id":"m51","type":"user_message","text":"Recent question"}},
                        {"v":1,"seq":52,"at":"2026-12-20T06:01:05Z","type":"item.completed","item":{"id":"m52","type":"assistant_message","text":"Recent answer","streaming":false}}
                      ]
                    }"""
                } else {
                    true to """{
                      "hasMore":false,
                      "lines":[
                        {"v":1,"seq":10,"at":"2026-12-20T05:00:00Z","type":"item.completed","item":{"id":"m10","type":"user_message","text":"Earlier question"}},
                        {"v":1,"seq":11,"at":"2026-12-20T05:00:05Z","type":"item.completed","item":{"id":"m11","type":"assistant_message","text":"Earlier answer","streaming":false}}
                      ]
                    }"""
                }
            } else {
                true to "{}"
            }
        }

        val flow = gated.observeThread("env-mbp::thr-long")
        val collectJob = backgroundScope.launch { flow.collect {} }
        runCurrent()
        assertEquals(true, flow.value?.hasMoreHistory)
        assertEquals(listOf("m52", "m51"), flow.value?.items?.map { it.id })

        val olderResult = gated.loadOlderThreadHistory("env-mbp::thr-long")
        runCurrent()
        collectJob.cancel()

        assertEquals(CoreActionResult.Accepted, olderResult)
        assertEquals(2, requestedBefores.size)
        assertEquals(51L, requestedBefores[1])
        assertEquals(false, flow.value?.hasMoreHistory)
        // Newest-first: recent items stay at front (anchor preserved), older items appended at tail.
        assertEquals(listOf("m52", "m51", "m11", "m10"), flow.value?.items?.map { it.id })
    }

    // ---- Bug 3: Composer PNG/JPEG/HEIC Thumbnail Detection ----

    @Test
    fun bug3_composerDetectsPngJpegHeicImagesEvenWhenKindIsFile() {
        val pngAsFile = ComposerAttachment("1", "IMG_3493.PNG", AttachmentKind.FILE, "120 KB", "content://1", "image/png", 120_000L)
        val heicByExt = ComposerAttachment("2", "IMG_3493.heic", AttachmentKind.FILE, "90 KB", "content://2", null, 90_000L)
        val jpegByMime = ComposerAttachment("3", "photo", AttachmentKind.FILE, "80 KB", "content://3", "image/jpeg", 80_000L)
        val pdfFile = ComposerAttachment("4", "spec.pdf", AttachmentKind.FILE, "20 KB", "content://4", "application/pdf", 20_000L)
        assertTrue(isComposerImageAttachment(pngAsFile))
        assertTrue(isComposerImageAttachment(heicByExt))
        assertTrue(isComposerImageAttachment(jpegByMime))
        assertFalse(isComposerImageAttachment(pdfFile))
    }

    // ---- Bug 5: Sent PNG Preview (sizeBytes == 0 / Fleet) + Inline Markdown Workspace Media ----

    @Test
    fun bug5_sentPngAttachmentAndInlineWorkspaceImageDownloadViaPenHttp() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val pngBytes = byteArrayOf(
            0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        )
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            penHttpExecute = { request, _ ->
                val sinkPath = request.getString("sinkPath")
                File(sinkPath).writeBytes(pngBytes)
                JSONObject()
                    .put("status", 200)
                    .put("bytesWritten", pngBytes.size.toLong())
                    .put("headers", JSONObject().put("Content-Type", "image/png"))
            },
        )
        runCurrent()

        val sock = connectEnv(bridge, "env-mbp", 1L)
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"fleet","subId":"ws:fleet:env-mbp","snapshot":{"machines":[
              {"status":{"machine":{"nodeId":"node-lidge","name":"lidge"},"state":"online","link":{"connected":true}},"penNodeId":"pen-lidge-0000000000000001"}
            ]}}""",
        )
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_asset_url" ->
                    true to """{"assetUrl":{"relativeUrl":"/api/assets/tok1/att_0.png","mimeType":"image/png","sizeBytes":0}}"""
                "workspace_asset_url" ->
                    true to """{"assetUrl":{"relativeUrl":"/api/assets/tok2/ws_img.png","mimeType":"image/png"}}"""
                else -> true to "{}"
            }
        }
        runCurrent()

        val attRes = live.loadThreadAttachment("node-lidge", "thr-remote", "att_0")
        assertTrue("Expected attachment fetch success, got $attRes", attRes is HostCallResult.Success)
        assertArrayEquals(pngBytes, (attRes as HostCallResult.Success).value.bytes)
        val attRpc = bridge.sentRpcs.last { it.method == "create_asset_url" }
        assertEquals("node-lidge", JSONObject(attRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // Emit card with cwd so loadThreadImage resolves workspace relativePath cleanly.
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-local","title":"Local","cwd":"/Users/jun/repo","status":"idle","updatedAt":"2026-12-20T06:00:00Z"}}""",
        )
        runCurrent()

        val wsRes = live.loadThreadImage("env-mbp", "thr-local", "docs/screen.png")
        assertTrue("Expected workspace image fetch success, got $wsRes", wsRes is HostCallResult.Success)
        assertArrayEquals(pngBytes, (wsRes as HostCallResult.Success).value.bytes)
        val wsRpc = bridge.sentRpcs.last { it.method == "workspace_asset_url" }
        assertEquals("docs/screen.png", JSONObject(wsRpc.paramsJson).getString("relativePath"))
    }

    // ---- CEO-1: ModelPicker Scrolling UP & DOWN Without Bottom Sheet Swallowing Scroll ----

    @OptIn(ExperimentalFoundationApi::class)
    @Test
    fun ceo1_modelPickerAndDetentSheetPreserveUpAndDownListScrolling() = runTest {
        val listShield = pickerModelListNestedScroll()
        // Scroll UP (finger moves down -> positive Y) residual inside LazyColumn is absorbed so ModalBottomSheet never swallows it.
        val upConsumed = listShield.onPostScroll(
            consumed = Offset(0f, 40f),
            available = Offset(0f, 18f),
            source = NestedScrollSource.UserInput,
        )
        assertEquals(18f, upConsumed.y, 0.01f)
        // Scroll DOWN (finger moves up -> negative Y) residual also absorbed.
        val downConsumed = listShield.onPostScroll(
            consumed = Offset(0f, -40f),
            available = Offset(0f, -22f),
            source = NestedScrollSource.UserInput,
        )
        assertEquals(-22f, downConsumed.y, 0.01f)
        assertEquals(300f, listShield.onPostFling(Velocity.Zero, Velocity(0f, 300f)).y, 0.01f)

        // GoatDetentSheet: while resting at top anchor (offset == 100f), scrolling UP inside NewTaskModelPickerScreen
        // (consumed.y > 0f, available.y > 0f) must NOT drag or fling-dismiss the detent sheet.
        val detentState = AnchoredDraggableState<SheetAnchor>(
            initialValue = SheetAnchor.Detent(0),
            anchors = DraggableAnchors {
                SheetAnchor.Detent(0) at 100f
                SheetAnchor.Hidden at 900f
            },
            positionalThreshold = { it * 0.5f },
            velocityThreshold = { 125f },
            snapAnimationSpec = spring(),
            decayAnimationSpec = exponentialDecay(),
        )
        val conn = sheetNestedScroll(detentState)
        val midListScrollUp = conn.onPostScroll(
            consumed = Offset(0f, 60f),
            available = Offset(0f, 25f),
            source = NestedScrollSource.UserInput,
        )
        assertEquals(0f, midListScrollUp.y, 0.01f)
        assertEquals(100f, detentState.offset, 0.01f)
        val midListFling = conn.onPostFling(consumed = Velocity(0f, 200f), available = Velocity(0f, 400f))
        assertEquals(Velocity.Zero, midListFling)

        // Once resting at the very top of the list (consumed.y == 0f), a fresh pull down drags the sheet.
        val topPull = conn.onPostScroll(
            consumed = Offset.Zero,
            available = Offset(0f, 50f),
            source = NestedScrollSource.UserInput,
        )
        assertTrue("Expected pull-down from top to move sheet", topPull.y > 0f)
        assertTrue(detentState.offset > 100f)
    }

    // ---- CEO-2: System Back Routers Never Freeze on Stale Forwarding Callbacks ----

    @Test
    fun ceo2_backRoutersIgnoreStaleForwardingAndCleanlyUnwind() {
        val owner = object : LifecycleOwner {
            val registry = LifecycleRegistry(this).apply { currentState = Lifecycle.State.RESUMED }
            override val lifecycle: Lifecycle get() = registry
        }
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.GoatBot) {}
            register(GoatRouteName.Settings) {}
        }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        nav.push(GoatRoute.GoatBot("bot-main", "env-mbp"))
        val topKey = nav.stack.last().key

        val router = GoatBackRouter(nav, owner.lifecycle)
        var transientHandled = false
        val transientCallback = object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                transientHandled = true
            }
        }
        router.ownerFor(topKey).onBackPressedDispatcher.addCallback(owner, transientCallback)
        router.refreshEnabled()
        // Predictive gesture starts while transient callback is enabled, then callback disables mid-gesture.
        router.handleOnBackStarted(BackEventCompat(0f, 0f, 0.1f, BackEventCompat.EDGE_LEFT))
        transientCallback.isEnabled = false
        router.handleOnBackPressed()

        assertFalse("Disabled stale callback must not run", transientHandled)
        assertTrue("Back must cleanly pop detail route back to Home instead of freezing", nav.stack.isEmpty())

        // SplitBackRouter: stale forwarding never swallows Back either.
        nav.selectTab(WorkspaceTab.THREADS)
        nav.push(GoatRoute.GoatBot("bot-main", "env-mbp"))
        val splitKey = nav.stack.last().key
        val splitRouter = SplitBackRouter(nav, owner.lifecycle, railMenuOpen = { false }, closeRailMenu = {})
        val splitCb = object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {}
        }
        splitRouter.ownerFor(splitKey).onBackPressedDispatcher.addCallback(owner, splitCb)
        splitRouter.refreshEnabled()
        splitRouter.handleOnBackStarted(BackEventCompat(0f, 0f, 0.2f, BackEventCompat.EDGE_LEFT))
        splitCb.isEnabled = false
        splitRouter.handleOnBackPressed()
        assertTrue(nav.stack.isEmpty())

        // WorkspaceHomeBackRouter: stale forwarding falls back to Bots tab instead of freezing.
        val homeRouter = WorkspaceHomeBackRouter()
        var fallbackTab: WorkspaceTab? = null
        homeRouter.selectedTab = WorkspaceTab.THREADS
        homeRouter.onFallback = { fallbackTab = it }
        val paneCb = object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {}
        }
        homeRouter.paneOwner(WorkspaceTab.THREADS, owner).onBackPressedDispatcher.addCallback(owner, paneCb)
        homeRouter.refresh()
        homeRouter.handleOnBackStarted(BackEventCompat(0f, 0f, 0.15f, BackEventCompat.EDGE_LEFT))
        paneCb.isEnabled = false
        homeRouter.handleOnBackPressed()
        assertEquals(WorkspaceTab.BOTS, fallbackTab)
    }

    // ---- CEO-4 & Bug 10 (BotChat): Real Rust chatTabs (64+ tabs), closed-frame bot_chat_tab, & chronological pagination ----

    @Test
    fun ceo4AndBug10_liveBotSupports64ChatTabsAndPaginatesOlderBotHistory() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val sock = connectEnv(bridge, "env-mbp", 1L)
        // Real Rust BotChatTab wire shape (`bot.rs:488-550`): ONLY `{ threadId, closedAt? }`, and sessionThreadId is NOT inside chatTabs!
        val tabsJson = JSONArray()
        for (i in 2..64) {
            tabsJson.put(JSONObject().put("threadId", "thr_bot_$i"))
        }
        val botObj = JSONObject()
            .put("botId", "bot-main")
            .put("role", "main")
            .put("name", "GOAT Bot")
            .put("purpose", "Main assistant")
            .put("sessionThreadId", "thr_bot_1")
            .put("chatTabs", tabsJson)
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            JSONObject().put("type", "bot_changed").put("subId", "sc").put("bot", botObj).toString(),
        )
        bridge.emitInboundFrame("env-mbp", sock, """{"type":"cards_caught_up","subId":"sc"}""")
        runCurrent()

        val readPageBefores = mutableListOf<Long>()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> {
                    val before = JSONObject(req.paramsJson).getLong("before")
                    readPageBefores += before
                    if (readPageBefores.size == 1) {
                        true to """{"hasMore":true,"lines":[
                          {"v":1,"seq":20,"at":"2026-12-20T06:10:00Z","type":"item.completed","item":{"id":"b20","type":"user_message","text":"Latest bot prompt"}},
                          {"v":1,"seq":21,"at":"2026-12-20T06:10:05Z","type":"item.completed","item":{"id":"b21","type":"assistant_message","text":"Latest bot reply","streaming":false}}
                        ]}"""
                    } else {
                        // Omit `at` timestamp on older item to prove chronological prepend does NOT misorder via clockMs() fallback.
                        true to """{"hasMore":false,"lines":[
                          {"v":1,"seq":5,"type":"item.completed","item":{"id":"b5","type":"user_message","text":"Older bot prompt"}}
                        ]}"""
                    }
                }
                "bot_chat_tab" -> true to """{"threadId":"thr_bot_65"}"""
                else -> true to "{}"
            }
        }

        val botService = live.goatBotFull("bot-main", "env-mbp")
        val initial = botService.loadSnapshot()
        assertTrue("Expected live bot snapshot success, got $initial", initial is M4CResult.Success)
        val snap1 = (initial as M4CResult.Success).value
        assertEquals("sessionThreadId prepended + 63 extra wire tabs = 64 tabs (zero 32 cap)", 64, snap1.chatTabs.size)
        assertEquals("thr_bot_1", snap1.chatTabs.first().threadId)
        assertEquals("thr_bot_1", snap1.activeChatTabId)
        assertTrue(snap1.chatTabsSupported)
        assertTrue(snap1.hasMoreHistory)
        assertEquals(listOf("b20", "b21"), snap1.entries.map { it.id })

        val older = botService.loadOlderHistory()
        assertTrue(older is M4CResult.Success)
        val snap2 = (older as M4CResult.Success).value
        assertEquals(20L, readPageBefores[1])
        assertFalse(snap2.hasMoreHistory)
        assertEquals(listOf("b5", "b20", "b21"), snap2.entries.map { it.id })

        // P0 #2: `bot_chat_tab` sends closed-frame `{ botId, action: { op: "open" } }` (no top-level op/tabId/machine).
        val opened = botService.openNewChat()
        assertTrue(opened is M4CResult.Success)
        val tabRpc = bridge.sentRpcs.last { it.method == "bot_chat_tab" }
        val tabParams = JSONObject(tabRpc.paramsJson)
        assertEquals("bot-main", tabParams.getString("botId"))
        assertEquals("open", tabParams.getJSONObject("action").getString("op"))
        assertFalse(tabParams.has("op"))
        assertFalse(tabParams.has("tabId"))
        assertFalse(tabParams.has("machine"))
    }

    // ---- P1 #7 & P2: Artifact JSON-RPC Error Code Translation + Bold Inside Thread Link Label ----

    @Test
    fun p1AndP2_artifactJsonRpcErrorCodesTranslateAndFormattedThreadLinkLabelStripsBold() = runTest {
        val store = InMemorySecretStore()
        seedHosts(store, "env-mbp")
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()
        connectEnv(bridge, "env-mbp", 1L)
        runCurrent()

        suspend fun checkCode(numeric: Long, expectedPredicate: (si.goat.mobile.core.media.HostCallError) -> Boolean) {
            bridge.rpcResponder = null
            val rpcFuture = backgroundScope.launch {
                val res = live.getArtifact("env-mbp", "art_1")
                assertTrue(res is HostCallResult.Failure)
                assertTrue("Expected translated error for $numeric, got $res", expectedPredicate((res as HostCallResult.Failure).error))
            }
            runCurrent()
            val req = bridge.sentRpcs.last { it.method == "artifact_get" }
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = "env-mbp",
                    requestId = req.requestId,
                    method = req.method,
                    ok = false,
                    errorCode = numeric,
                ),
            )
            runCurrent()
            rpcFuture.join()
        }

        checkCode(-32001L) { it.isDenied }
        checkCode(-32004L) { it.isNotFound }
        checkCode(-32009L) { it.isVersionConflict }

        // P2: `[**Title**](goat-thread://v1/thr_1)` renders chip text without raw `**`.
        val rendered = inlineMarkdown(
            "[**Title**](goat-thread://v1/thr_1)",
            InlineMarkdownColors(Color.Blue, Color.DarkGray, Color.LightGray),
        )
        assertFalse("Formatted thread link label must not keep raw **", rendered.text.contains("**"))
        assertTrue(rendered.text.contains("Title"))
    }
}
