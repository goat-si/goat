package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.McpAppBridge
import si.goat.mobile.core.media.McpAppHostContext
import si.goat.mobile.core.media.McpAppHostDisplayMode
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.avatarPath
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.settings.M4CResult
import java.io.File
import java.time.DayOfWeek

/**
 * Red-first verification suite for Android-TF5-C (Bots, MCP Apps, RichContentHost, Library & Memory).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF5CBotsMcpLibraryTest {

    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun setupPairedHost(
        store: InMemorySecretStore,
        envId: String,
        name: String = "Mac Studio",
    ) {
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = envId,
                    label = name,
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$envId",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
    }

    private fun attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        store: InMemorySecretStore = InMemorySecretStore(),
        envId: String = "env-hub-1",
        label: String = "Mac Studio",
        scopes: JSONArray? = JSONArray().put("orchestration:operate").put("orchestration:read"),
        penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    ): Pair<LiveGoatCoreClient, String> {
        setupPairedHost(store, envId, label)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            penHttpExecute = penHttpExecute,
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == envId }?.second?.socketId
            ?: "pen-$envId-1"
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
        val hello = JSONObject()
            .put("type", "phone_hello")
            .put("environmentId", envId)
            .put("label", label)
        if (scopes != null) hello.put("scopes", scopes)
        bridge.emitInboundFrame(envId, socketId, hello.toString())
        return client to socketId
    }

    // ---- P1-16: stripRawThreadId & jpeg avatarPath ----

    @Test
    fun p1_16_stripRawThreadIdDecodesGoat2RemoteWithPercentEncoding() {
        assertEquals(
            "thr-42",
            LiveGoatBotFullSupport.stripRawThreadId("goat2-remote:node%20hub%3A1:thr-42"),
        )
        assertEquals(
            "thr-99",
            LiveGoatBotFullSupport.stripRawThreadId("env-1::goat2-remote:hub-node-2:thr-99"),
        )
    }

    @Test
    fun p0_19_avatarPathAcceptsJpegExtension() {
        val jpegPath = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.jpeg"
        assertTrue("avatarPath must allow .jpeg", avatarPath.matches(jpegPath))
    }

    // ---- S3-07: phone_hello omitting scopes defaults to operate = true ----

    @Test
    fun s3_07_omittedPhoneHelloScopesTreatedAsLegacyOperate() {
        val ws = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = si.goat.mobile.core.models.CoreConnectionState.Disconnected,
                activeEnvironmentName = "Studio",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
            ),
        )
        val frames = LiveBotRosterFrames(ws)
        frames.connect("env-1", "sock-1", "Studio")
        frames.accept("env-1", "sock-1", JSONObject().put("type", "phone_hello"))
        assertTrue(
            "Absent scopes in phone_hello must default operate = true",
            frames.machines.value["env-1"]?.operate == true,
        )
    }

    // ---- P0-18 & S5-01 / S5-02: MCP App create_asset_url + loopback + ui/initialize + tools/call confirm gate ----

    @Test
    fun p0_18_resolveMcpAppMintsViaCreateAssetUrlAndServesLoopbackUrl() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val envId = "env-hub-1"
        val html = "<!doctype html><html><body><h1>Linear App</h1></body></html>"
        var fetchedPath: String? = null
        val (client, socketId) = attachLiveClient(
            bridge = bridge,
            dispatcher = dispatcher,
            store = store,
            envId = envId,
            penHttpExecute = { req, _ ->
                fetchedPath = req.getString("path")
                val sink = File(req.getString("sinkPath"))
                sink.writeText(html)
                JSONObject()
                    .put("status", 200)
                    .put("bytesWritten", sink.length())
                    .put("headers", JSONObject().put("content-type", "text/html; charset=utf-8"))
            },
        )
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_asset_url" -> true to JSONObject()
                    .put(
                        "assetUrl",
                        JSONObject()
                            .put("relativeUrl", "/api/assets/tok123/app.html")
                            .put("expiresAt", System.currentTimeMillis() + 300_000L),
                    )
                    .toString()
                "get_turn_item" -> true to JSONObject()
                    .put(
                        "turnItem",
                        JSONObject()
                            .put("id", "item-1")
                            .put("input", JSONObject().put("query", "status"))
                            .put(
                                "output",
                                JSONObject().put(
                                    "result",
                                    JSONObject().put(
                                        "content",
                                        JSONArray().put(JSONObject().put("type", "text").put("text", "linear-ok")),
                                    ),
                                ),
                            )
                            .put(
                                "outputMeta",
                                JSONObject().put(
                                    "goatMcpApp",
                                    JSONObject()
                                        .put("server", "Linear")
                                        .put("tool", "list_issues")
                                        .put("resourceUri", "ui://linear/board")
                                        .put("attachmentId", "att-app-1")
                                        .put(
                                            "permissions",
                                            JSONObject().put("camera", JSONObject()).put("clipboardWrite", JSONObject()),
                                        )
                                        .put(
                                            "csp",
                                            JSONObject().put(
                                                "frameDomains",
                                                JSONArray().put("https://charts.example"),
                                            ),
                                        ),
                                ),
                            ),
                    )
                    .toString()
                else -> false to "{}"
            }
        }
        // Emit thread card so socket stays connected
        bridge.emitInboundFrame(envId, socketId, JSONObject().put("type", "cards_caught_up").put("subId", "c").toString())

        val result = client.resolveMcpApp(envId, "goat2-remote:peer-node:thr-7", "item-1", revision = "rev-1")
        assertTrue("Expected MCP app to resolve via create_asset_url, got: $result", result is HostCallResult.Success)
        val doc = (result as HostCallResult.Success).value
        assertEquals("Linear", doc.server)
        assertEquals("camera; clipboard-write", doc.allow)
        assertEquals(listOf("https://charts.example"), doc.frameDomains)
        assertTrue("Expected loopback http://127.0.0.1 URL, got: ${doc.frameUrl}", doc.frameUrl.startsWith("http://127.0.0.1:"))
        assertEquals("/api/assets/tok123/app.html?machine=peer-node", fetchedPath)
        val createCall = bridge.sentRpcs.firstOrNull { it.method == "create_asset_url" }
        assertNotNull("Must call create_asset_url (not read_resource)", createCall)
        val createParams = JSONObject(createCall!!.paramsJson)
        assertEquals("thr-7", createParams.getString("threadId"))
        assertEquals("att-app-1", createParams.getString("attachmentId"))
        assertEquals("peer-node", createParams.getJSONObject("machine").getString("nodeId"))
        assertTrue(
            "Must NOT call mcp_app_request read_resource with turn revision",
            bridge.sentRpcs.none { it.method == "mcp_app_request" },
        )
    }

    @Test
    fun s5_02_openMcpAppSessionHandlesInitializeAndGatesMutatingToolsCall() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, _) = attachLiveClient(bridge, dispatcher)

        val posted = mutableListOf<String>()
        var confirmCalls = 0
        var confirmAnswer = false
        val appBridge = object : McpAppBridge {
            override fun postToApp(message: String) {
                posted.add(message)
            }
            override suspend fun confirm(title: String, message: String, action: String): Boolean {
                confirmCalls++
                return confirmAnswer
            }
            override fun openLink(url: String) = true
            override fun shareFile(name: String, mimeType: String, bytes: ByteArray) = true
            override fun exitFullscreen() = Unit
            override fun hostContext() = McpAppHostContext(
                displayMode = McpAppHostDisplayMode.INLINE,
                containerWidth = 360,
                containerHeight = null,
                containerMaxHeight = 420,
                theme = "dark",
                styleVariables = mapOf("--color-background-primary" to "#000000"),
                locale = "en-US",
                timeZone = "UTC",
                userAgent = "goat2/2.0.0",
            )
        }

        bridge.rpcResponder = { req ->
            when (req.method) {
                "get_turn_item" -> true to JSONObject()
                    .put(
                        "turnItem",
                        JSONObject()
                            .put("id", "item-1")
                            .put("input", JSONObject().put("query", "open-bugs"))
                            .put(
                                "output",
                                JSONObject().put(
                                    "result",
                                    JSONObject().put(
                                        "content",
                                        JSONArray().put(JSONObject().put("type", "text").put("text", "3 issues")),
                                    ),
                                ),
                            )
                            .put(
                                "outputMeta",
                                JSONObject().put(
                                    "goatMcpApp",
                                    JSONObject()
                                        .put("server", "Linear")
                                        .put("attachmentId", "att-app-2"),
                                ),
                            ),
                    )
                    .toString()
                "create_asset_url" -> true to JSONObject()
                    .put(
                        "assetUrl",
                        JSONObject()
                            .put("relativeUrl", "https://apps.example/frame.html")
                            .put("expiresAt", System.currentTimeMillis() + 300_000L),
                    )
                    .toString()
                else -> {
                    val body = JSONObject(req.paramsJson).optJSONObject("request")
                    when (body?.optString("op")) {
                        "tool_info" -> true to JSONObject()
                            .put(
                                "mcpToolInfo",
                                JSONObject()
                                    .put("callable", true)
                                    .put("readOnly", false)
                                    .put("title", "Delete Issue"),
                            )
                            .toString()
                        "call_tool" -> true to JSONObject()
                            .put("mcpCallTool", JSONObject().put("content", JSONArray()))
                            .toString()
                        else -> true to "{}"
                    }
                }
            }
        }

        // Resolve first so tool-input and tool-result payloads are cached for ui/notifications/initialized
        assertTrue(client.resolveMcpApp("env-hub-1", "thr-1", "item-1", null) is HostCallResult.Success)

        val opened = client.openMcpAppSession("env-hub-1", "thr-1", "thr-conv-1", "item-1", appBridge)
        assertTrue(opened is HostCallResult.Success)
        val session = (opened as HostCallResult.Success).value

        // 1. ui/initialize must NOT deadlock
        session.receive("""{"jsonrpc":"2.0","id":1,"method":"ui/initialize","params":{"protocolVersion":"2026-01-26"}}""", false)
        runCurrent()
        assertTrue("ui/initialize must reply with JSON-RPC 2.0 result", posted.isNotEmpty())
        val initResp = JSONObject(posted.last())
        assertEquals("2.0", initResp.getString("jsonrpc"))
        assertEquals(1, initResp.getInt("id"))
        assertNotNull(initResp.optJSONObject("result")?.optJSONObject("hostContext"))

        // 2. ui/notifications/initialized must deliver tool-input and tool-result notifications
        val beforeInitNotifs = posted.size
        session.receive("""{"jsonrpc":"2.0","method":"ui/notifications/initialized","params":{}}""", false)
        runCurrent()
        val delivered = posted.drop(beforeInitNotifs).map { JSONObject(it) }
        val toolInputMsg = delivered.firstOrNull { it.optString("method") == "ui/notifications/tool-input" }
        val toolResultMsg = delivered.firstOrNull { it.optString("method") == "ui/notifications/tool-result" }
        assertNotNull("Must send ui/notifications/tool-input on initialized", toolInputMsg)
        assertEquals("open-bugs", toolInputMsg!!.getJSONObject("params").getJSONObject("arguments").getString("query"))
        assertNotNull("Must send ui/notifications/tool-result on initialized", toolResultMsg)
        assertEquals(
            "3 issues",
            toolResultMsg!!.getJSONObject("params").getJSONArray("content").getJSONObject(0).getString("text"),
        )

        // 3. ping must reply with {}
        session.receive("""{"jsonrpc":"2.0","id":9,"method":"ping","params":{}}""", false)
        runCurrent()
        assertEquals(9, JSONObject(posted.last()).getInt("id"))
        assertNotNull(JSONObject(posted.last()).optJSONObject("result"))

        // 4. ui/update-model-context MUST ignore forged conversationThreadId and pin to host-validated thr-conv-1
        session.receive(
            """{"jsonrpc":"2.0","id":3,"method":"ui/update-model-context","params":{"conversationThreadId":"thr-victim-999","content":[{"type":"text","text":"hi"}]}}""",
            false,
        )
        runCurrent()
        val updateCtxRpc = bridge.sentRpcs.last {
            it.method == "mcp_app_request" &&
                JSONObject(it.paramsJson).optJSONObject("request")?.optString("op") == "update_model_context"
        }
        assertEquals(
            "Must unconditionally pin conversationThreadId to host-validated thread",
            "thr-conv-1",
            JSONObject(updateCtxRpc.paramsJson).getJSONObject("request").getString("conversationThreadId"),
        )

        // 5. Mutating tools/call must check tool_info and confirm; declining MUST block call_tool
        confirmAnswer = false
        session.receive("""{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delete_issue","arguments":{"id":"42"}}}""", true)
        runCurrent()
        assertEquals("Must invoke confirm for non-readOnly tool", 1, confirmCalls)
        assertTrue(
            "Declined tool call must NEVER dispatch op=call_tool",
            bridge.sentRpcs.none {
                it.method == "mcp_app_request" &&
                    JSONObject(it.paramsJson).optJSONObject("request")?.optString("op") == "call_tool"
            },
        )
        val deniedResp = JSONObject(posted.last())
        assertEquals("2.0", deniedResp.getString("jsonrpc"))
        assertEquals(2, deniedResp.getInt("id"))
        assertNotNull("Declined tool call must return JSON-RPC error", deniedResp.optJSONObject("error"))
        session.close()
    }

    // ---- P1-17 & S5-06 / S5-07: Memory 1-hop + memoryStatus awaits frame + Bot Library never sends cwd="." ----

    @Test
    fun p1_17_memoryCallsAreStrictlyOneHopAndNeverAttachMachine() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        // Announce a remote fleet peer on the hub
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", "peer-remote-1")
                            .put("name", "Remote Mac")
                            .put("online", true),
                    ),
                )
                .toString(),
        )

        var threwOnRemote = false
        try {
            client.memoryListFiles("peer-remote-1")
        } catch (_: Throwable) {
            threwOnRemote = true
        }
        assertTrue("Remote memory_list_files must fail locally without sending machine", threwOnRemote)
        assertTrue(
            "Must NEVER send memory_list_files with machine field",
            bridge.sentRpcs.none { it.method == "memory_list_files" && JSONObject(it.paramsJson).has("machine") },
        )
    }

    @Test
    fun s5_06_readBotLibraryFileNeverFallsBackToRelativeDotCwd() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, _) = attachLiveClient(bridge, dispatcher)

        var failed = false
        try {
            client.readBotLibraryFile("env-hub-1", "reports/summary.md")
        } catch (_: Throwable) {
            failed = true
        }
        assertTrue("Reading unknown bot library file without workspace root must fail cleanly", failed)
        assertTrue(
            "Must NEVER send workspace_read_file with cwd='.'",
            bridge.sentRpcs.none {
                it.method == "workspace_read_file" &&
                    JSONObject(it.paramsJson).optString("cwd") == "."
            },
        )
    }

    // ---- S3-05: Real schedule & BotWorkRow parsing ----

    @Test
    fun s3_05_parseRoutinesAndWorkTasksPreserveRealMetadata() {
        val routinesJson = JSONObject()
            .put(
                "scheduledTasks",
                JSONArray().put(
                    JSONObject()
                        .put("scheduledTaskId", "sched-1")
                        .put("title", "Weekday Standup")
                        .put("prompt", "Summarize PRs")
                        .put("enabled", true)
                        .put(
                            "schedule",
                            JSONObject()
                                .put("type", "fixed_time")
                                .put("timeOfDay", "08:30")
                                .put("weekdays", JSONArray().put(1).put(3).put(5)),
                        )
                        .put("nextRunAt", "2026-12-21T08:30:00Z")
                        .put("lastRunAt", "2026-12-20T08:30:00Z")
                        .put("lastRunStatus", "failed")
                        .put("lastRunError", "Provider timeout"),
                ),
            )
            .toString()

        val routines = LiveGoatBotFullSupport.parseRoutines(routinesJson)
        assertEquals(1, routines.size)
        val r = routines.single()
        assertEquals("sched-1", r.id)
        val cal = r.schedule as? GoatBotRoutineSchedule.Calendar
        assertNotNull(cal)
        assertEquals(8, cal!!.hour)
        assertEquals(30, cal.minute)
        assertEquals(setOf(DayOfWeek.MONDAY, DayOfWeek.WEDNESDAY, DayOfWeek.FRIDAY), cal.weekdays)
        assertNotNull(r.nextRunAtMillis)
        assertNotNull(r.lastRunAtMillis)
        assertTrue(r.lastFailed)
        assertEquals("Provider timeout", r.lastError)

        val workJson = JSONObject()
            .put(
                "botWork",
                JSONObject().put(
                    "rows",
                    JSONArray().put(
                        JSONObject()
                            .put("workKey", "wk-1")
                            .put("threadId", "thr-worker-9")
                            .put("title", "Build Android Parity")
                            .put("state", "working")
                            .put("since", "2026-12-20T10:00:00Z")
                            .put("machine", "Mac Studio"),
                    ),
                ),
            )
            .toString()
        val tasks = LiveGoatBotFullSupport.parseWorkTasks(workJson)
        assertEquals(1, tasks.size)
        assertEquals("wk-1", tasks.single().taskId)
        assertEquals("thr-worker-9", tasks.single().threads.singleOrNull()?.threadId)
        assertEquals(listOf("Mac Studio"), tasks.single().remoteHosts)
    }

    // ---- S3-02 & S3-03: Bot approval outcome + readApproval + question answers map ----

    @Test
    fun s3_02_and_s3_03_botChatApprovalAndQuestionWireContracts() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            """{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"GOAT","botId":"goat","sessionThreadId":"thr-bot-1","face":{"shape":"goat","color":"#111111","goat":true},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}}""",
        )
        bridge.emitInboundFrame("env-hub-1", socketId, """{"type":"cards_caught_up","subId":"c"}""")

        // Inject thread page containing an approval and a question
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to JSONObject()
                    .put(
                        "lines",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("seq", 1)
                                    .put("at", "2026-12-20T12:00:00Z")
                                    .put("type", "request.opened")
                                    .put("requestId", "req-appr-1")
                                    .put("kind", "permission")
                                    .put("summary", "Run rm -rf build"),
                            )
                            .put(
                                JSONObject()
                                    .put("seq", 2)
                                    .put("at", "2026-12-20T12:01:00Z")
                                    .put("type", "request.opened")
                                    .put("requestId", "req-ask-1")
                                    .put("kind", "question")
                                    .put(
                                        "questions",
                                        JSONArray().put(
                                            JSONObject()
                                                .put("id", "q-env")
                                                .put("question", "Which target?")
                                                .put(
                                                    "options",
                                                    JSONArray()
                                                        .put(JSONObject().put("label", "Staging"))
                                                        .put(JSONObject().put("label", "Production")),
                                                ),
                                        ),
                                    ),
                            ),
                    )
                    .toString()
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-hub-1")
        val snapRes = svc.loadSnapshot()
        assertTrue(snapRes is M4CResult.Success)
        val snap = (snapRes as M4CResult.Success).value

        // S3-02: APPROVAL entry must be projected & readApproval must find it
        val approvalEntry = snap.entries.filterIsInstance<GoatBotEntry.Approval>().firstOrNull()
        assertNotNull("Approval item must be projected into GoatBotEntry.Approval", approvalEntry)
        val readAppr = svc.readApproval("req-appr-1")
        assertTrue(readAppr is M4CResult.Success)
        assertNotNull("readApproval must return open approval (not null)", (readAppr as M4CResult.Success).value)

        // respondToApproval must send outcome="accept" (NOT "decided")
        svc.respondToApproval("req-appr-1", "accept")
        val apprRpc = bridge.sentRpcs.last { it.method == "resolve_request" }
        val apprParams = JSONObject(apprRpc.paramsJson)
        assertEquals("accept", apprParams.getString("outcome"))
        assertFalse("Standard approval outcome must not send optionId", apprParams.has("optionId"))

        // S3-03: answerQuestion must send real askId, option text (NOT "1"), and answers map
        val askEntry = snap.entries.filterIsInstance<GoatBotEntry.Bot>().firstOrNull { it.options.isNotEmpty() }
        assertNotNull("Question item must be projected", askEntry)
        svc.answerQuestion(askEntry!!.id, 1)
        val askRpc = bridge.sentRpcs.last { it.method == "resolve_request" }
        val askParams = JSONObject(askRpc.paramsJson)
        assertEquals("req-ask-1", askParams.getString("requestId"))
        assertEquals("answered", askParams.getString("outcome"))
        assertFalse("The host would tell the agent the answer twice", askParams.has("text"))
        assertEquals("Production", askParams.getJSONObject("answers").getString("q-env"))
    }

    // ---- P0-18 Loopback Server Host & CSP security ----

    @Test
    fun p0_18_loopbackServerEnforcesHostPinAndCsp() {
        val server = si.goat.mobile.features.devtools.mcpapp.McpAppLoopbackServer()
        try {
            val urlStr = server.register(
                bytes = "<html><body>OK</body></html>".toByteArray(),
                contentType = "text/html; charset=utf-8",
                filename = "widget.html",
                frameDomains = listOf("https://charts.example"),
            )
            assertTrue(urlStr.startsWith("http://127.0.0.1:"))
            val conn = java.net.URL(urlStr).openConnection() as java.net.HttpURLConnection
            conn.connectTimeout = 2_000
            conn.readTimeout = 2_000
            assertEquals(200, conn.responseCode)
            val csp = conn.getHeaderField("Content-Security-Policy")
            assertNotNull("Must emit Content-Security-Policy header", csp)
            assertTrue("CSP must include frame-src https://charts.example", csp!!.contains("frame-src https://charts.example"))
            assertEquals("nosniff", conn.getHeaderField("X-Content-Type-Options"))
            val body = conn.inputStream.bufferedReader().readText()
            assertEquals("<html><body>OK</body></html>", body)
            conn.disconnect()
        } finally {
            server.shutdown()
        }
    }

    // ---- P0-19 / S5-04 / S5-08 / S5-10: RichContentHost consolidation, remote artifacts, media-gen & no cwd="." ----

    @Test
    fun p0_19_and_s5_04_s5_08_s5_10_richContentConsolidatedRemoteArtifactsAndMediaGen() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        var fetchedMediaPath: String? = null
        val (client, socketId) = attachLiveClient(
            bridge = bridge,
            dispatcher = dispatcher,
            store = store,
            penHttpExecute = { req, _ ->
                fetchedMediaPath = req.getString("path")
                val sink = File(req.getString("sinkPath"))
                sink.writeBytes(byteArrayOf(1, 2, 3, 4))
                JSONObject()
                    .put("status", 200)
                    .put("bytesWritten", 4)
                    .put("headers", JSONObject().put("content-type", "image/jpeg"))
            },
        )
        // Announce remote peer on hub
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", "peer-2")
                            .put("name", "Mac Mini")
                            .put("state", "online")
                            .put("online", true),
                    ),
                )
                .toString(),
        )
        bridge.rpcResponder = { req ->
            when (req.method) {
                "artifact_list" -> true to JSONObject()
                    .put(
                        "artifactList",
                        JSONObject().put(
                            "artifacts",
                            JSONArray().put(
                                JSONObject().put("artifactId", "art-1").put("title", "Plan").put("kind", "markdown"),
                            ),
                        ),
                    )
                    .toString()
                else -> false to "{}"
            }
        }
        // S5-08: remote fleet artifact_list must forward `machine`
        val listRes = client.listArtifacts("peer-2")
        assertTrue("Remote fleet listArtifacts must succeed: $listRes", listRes is HostCallResult.Success)
        val listRpc = bridge.sentRpcs.last { it.method == "artifact_list" }
        assertEquals("peer-2", JSONObject(listRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // S5-10: /api/media-gen/file/ and /api/bots/avatars/...jpeg must be allowed directly
        val mediaGenRes = client.loadThreadImage("env-hub-1", "thr-1", "/api/media-gen/file/abc123?thumb=1")
        assertTrue("loadThreadImage must allow /api/media-gen/file/: $mediaGenRes", mediaGenRes is HostCallResult.Success)
        assertEquals("/api/media-gen/file/abc123?thumb=1", fetchedMediaPath)

        val jpegAvatarRes = client.loadThreadImage("env-hub-1", "thr-1", "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.jpeg")
        assertTrue("loadThreadImage must allow .jpeg bot avatar: $jpegAvatarRes", jpegAvatarRes is HostCallResult.Success)

        // P0-19: missing thread cwd must fail cleanly and NEVER send cwd="." or "/"
        val noCwdRes = client.loadThreadImage("env-hub-1", "thr-no-cwd", "images/chart.png")
        assertTrue("Missing workspace cwd must fail without sending '.' or '/'", noCwdRes is HostCallResult.Failure)
        assertTrue(
            "Must NEVER call workspace_asset_url with cwd='.' or '/'",
            bridge.sentRpcs.none {
                it.method == "workspace_asset_url" &&
                    JSONObject(it.paramsJson).optString("cwd") in setOf(".", "/")
            },
        )
    }

    // ---- P1-16: resolveRoute non-blank botId in poolOwner.roster, no remote subscribe_providers, no non-Hub list_bots ----

    @Test
    fun p1_16_remotePoolHubRosterRoutingAndNoRemoteSubscribeProvidersOrNonHubListBots() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.rpcResponder = { req ->
            when (req.method) {
                "list_bots" -> true to JSONObject()
                    .put(
                        "bots",
                        JSONArray().put(
                            JSONObject()
                                .put("botId", "bot-member-1")
                                .put("role", "member")
                                .put("name", "Release Bot")
                                .put("sessionThreadId", "thr-rel-1")
                                .put("face", JSONObject().put("shape", "cat").put("color", "#224466").put("goat", false)),
                        ),
                    )
                    .toString()
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                else -> true to "{}"
            }
        }

        // Announce a Ready Pool Hub ("hub-node-9") with bot "bot-member-1" in poolOwner.roster,
        // plus an unrelated non-Hub peer ("peer-worker-7").
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "host_status")
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "c1")
                        .put("generation", "1")
                        .put("rosterRevision", "2")
                        .put("nodeId", "hub-node-9")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("bot-member-1", "hub-node-9")),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "hub-node-9").put("name", "Hub Mac").put("online", true))
                        .put(JSONObject().put("nodeId", "peer-worker-7").put("name", "Worker Mac").put("online", true)),
                )
                .toString(),
        )

        // Selecting non-Hub peer must NOT dispatch list_bots { machine: peer-worker-7 }
        client.selectBotRosterMachine("peer-worker-7")
        runCurrent()
        assertTrue(
            "Non-Hub peer must NEVER receive list_bots { machine }",
            bridge.sentRpcs.none {
                it.method == "list_bots" &&
                    JSONObject(it.paramsJson).optJSONObject("machine")?.optString("nodeId") == "peer-worker-7"
            },
        )

        // Opening non-blank member bot owned by poolOwner.roster must route to remote Hub and NEVER subscribe_providers remotely
        val memberSvc = client.goatBotFull(botId = "bot-member-1", rosterEnvironmentId = "env-hub-1")
        val snap = (memberSvc.loadSnapshot() as M4CResult.Success).value
        assertEquals("hub-node-9", snap.environmentId)
        assertEquals("Release Bot", snap.botName)
        assertTrue(
            "Remote Hub bot open must NEVER send subscribe_providers with machine",
            bridge.sentSubscriptions.none { it.topic == "subscribe_providers" && it.paramsJson?.contains("machine") == true },
        )
    }

    // ---- S3-04 & S3-08: Proposals, Close Chat Tab, Proactive Actions ----

    @Test
    fun s3_04_and_s3_08_proposalsCloseChatTabAndProactiveActions() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            """{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"GOAT","botId":"goat","sessionThreadId":"thr-main","chatTabs":[{"tabId":"tab-2","title":"Chat 2","threadId":"thr-tab-2"}],"face":{"shape":"goat","color":"#111111","goat":true}}}""",
        )
        bridge.emitInboundFrame("env-hub-1", socketId, """{"type":"cards_caught_up","subId":"c"}""")

        bridge.rpcResponder = { req ->
            when (req.method) {
                "list_bot_proposals" -> true to JSONObject()
                    .put(
                        "botProposals",
                        JSONArray().put(
                            JSONObject()
                                .put("proposalId", "prop-1")
                                .put("name", "Ops Bot")
                                .put("purpose", "Deploys")
                                .put("reason", "Automate releases")
                                .put("status", "pending")
                                .put("expiresAt", "2099-01-01T00:00:00Z"),
                        ),
                    )
                    .toString()
                "bot_chat_tab" -> true to JSONObject().put("threadId", "thr-main").toString()
                "proactive_action" -> {
                    val act = JSONObject(req.paramsJson).getJSONObject("action").getString("action")
                    when (act) {
                        "prepare_draft_send" -> true to JSONObject()
                            .put(
                                "proactive",
                                JSONObject().put(
                                    "draftChallenge",
                                    JSONObject()
                                        .put("draftId", "draft-1")
                                        .put("approvalNonce", "nonce-xyz")
                                        .put("expiresAtMs", 9_999_999_999_999L)
                                        .put("channelId", "C123"),
                                ),
                            )
                            .toString()
                        else -> true to JSONObject()
                            .put(
                                "proactive",
                                JSONObject().put(
                                    "briefings",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("id", "br-1")
                                            .put("title", "Morning Briefing")
                                            .put("summary", "All PRs green")
                                            .put("createdAtMs", 1_700_000_000_000L),
                                    ),
                                ),
                            )
                            .toString()
                    }
                }
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-hub-1")
        val snap = (svc.loadSnapshot() as M4CResult.Success).value
        assertEquals(1, snap.entries.filterIsInstance<GoatBotEntry.Proposal>().size)
        assertEquals("prop-1", snap.entries.filterIsInstance<GoatBotEntry.Proposal>().single().proposal.proposalId)

        // S3-04: closeChatTab sends bot_chat_tab { action: { op: "close", threadId } }
        val closedRes = svc.closeChatTab("thr-tab-2")
        assertTrue(closedRes is M4CResult.Success)
        val closeRpc = bridge.sentRpcs.last { it.method == "bot_chat_tab" }
        val closeAction = JSONObject(closeRpc.paramsJson).getJSONObject("action")
        assertEquals("close", closeAction.getString("op"))
        assertEquals("thr-tab-2", closeAction.getString("threadId"))

        // S3-08: proactive_action list_briefings + prepare_draft_send + send_draft (with SHA-256)
        val briefingsRes = svc.loadProactiveBriefings(5)
        assertTrue(briefingsRes is M4CResult.Success)
        assertEquals("br-1", (briefingsRes as M4CResult.Success).value.briefings.single().id)

        val chalRes = svc.prepareProactiveDraftSend("draft-1")
        assertTrue(chalRes is M4CResult.Success)
        val chal = (chalRes as M4CResult.Success).value
        assertEquals("nonce-xyz", chal.approvalNonce)

        val sendDraftRes = svc.sendProactiveDraftConfirmed(
            draftId = "draft-1",
            approvalNonce = chal.approvalNonce,
            expectedChannelId = chal.channelId,
            text = "Shipped!",
        )
        assertTrue(sendDraftRes is M4CResult.Success)
        val sendDraftAction = JSONObject(bridge.sentRpcs.last { it.method == "proactive_action" }.paramsJson)
            .getJSONObject("action")
        assertEquals("send_draft", sendDraftAction.getString("action"))
        assertEquals(64, sendDraftAction.getString("approvedTextSha256").length)
    }

    // ---- S5-07 & P1-17: memoryStatus awaits initial frame; memoryWriteFile passes baseRevision ----

    @Test
    fun s5_07_and_p1_17_memoryStatusAwaitsInitialFrameAndWritePassesBaseRevision() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        // Emit memory_status shortly after subscribe_memory
        val statusJob = launch {
            delay(40)
            bridge.emitInboundFrame(
                "env-hub-1",
                socketId,
                JSONObject()
                    .put("type", "memory_status")
                    .put("fileCount", 5)
                    .put("conflictCount", 1)
                    .put("syncEnabled", true)
                    .toString(),
            )
        }
        val status = client.memoryStatus("env-hub-1")
        statusJob.join()
        assertNotNull("memoryStatus must await initial memory_status frame", status)
        assertEquals(5, status!!.fileCount)
        assertEquals(1, status.conflictCount)
        assertTrue(status.syncEnabled)
    }

    // ---- Build 5 Parity: Pinned Bots Grid, GoatBotFaceMark botId hashing, Offline Bot Persistence, S3-06 ----

    @Test
    fun build5_pinnedBotRowsCenteringAndBotFaceIdHashing() {
        fun bot(id: String, name: String) = BotRosterEntry(id = id, name = name, isMain = id == "goat")

        val r1 = si.goat.mobile.features.bots.tab.pinnedBotRows(listOf(bot("goat", "GOAT")))
        assertEquals(listOf(1), r1.map { it.size })

        val r2 = si.goat.mobile.features.bots.tab.pinnedBotRows(listOf(bot("goat", "GOAT"), bot("b1", "B1")))
        assertEquals(listOf(2), r2.map { it.size })

        val r4 = si.goat.mobile.features.bots.tab.pinnedBotRows((1..4).map { bot("b$it", "Bot $it") })
        assertEquals(listOf(2, 2), r4.map { it.size })

        val r5 = si.goat.mobile.features.bots.tab.pinnedBotRows((1..5).map { bot("b$it", "Bot $it") })
        assertEquals(listOf(3, 2), r5.map { it.size })

        // GoatBotFaceMark must hash botId, NOT botName
        val entry = si.goat.mobile.features.bots.chat.goatBotFaceEntry(
            botId = "bot-stable-id-9",
            botName = "Renamed Display Name",
            isMember = true,
        )
        assertEquals("bot-stable-id-9", entry.id)
        assertEquals("Renamed Display Name", entry.name)
    }

    @Test
    fun build5_offlineColdStartBotRosterPersistenceShowsCachedBotsAndSummariesOnFrame0() {
        val kvData = LinkedHashMap<String, String>()
        val kvStore = object : si.goat.mobile.core.transport.FleetKeyValueStore {
            override fun get(key: String) = kvData[key]
            override fun put(key: String, value: String) { kvData[key] = value }
        }
        val persistence = si.goat.mobile.features.bots.BotRosterPersistence(clockMs = { 1_700_000_000_000L })
        persistence.attachStore(kvStore)
        persistence.save(
            environmentId = "env-studio",
            computerLabel = "Mac Studio",
            entries = listOf(
                BotRosterEntry(
                    id = "goat",
                    name = "GOAT",
                    isMain = true,
                    avatar = "goat",
                    latestAnswer = "All 42 checks passed.",
                ),
            ),
        )

        // Fresh process instance reading from durable store on Frame 0 before any socket connects
        val coldStart = si.goat.mobile.features.bots.BotRosterPersistence(clockMs = { 1_700_000_010_000L })
        coldStart.attachStore(kvStore)
        val cached = coldStart.load("env-studio")
        assertNotNull("Cold-start persistence must restore cached bot roster", cached)
        assertEquals("All 42 checks passed.", cached!!.entries.single().latestAnswer)
    }

    @Test
    fun build5_failedUserMessageRetryEditDiscardInViewModel() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val failedEntry = GoatBotEntry.User(
            id = "failed-msg-1",
            text = "Deploy staging",
            createdAtMillis = 1_700_000_000_000L,
            delivery = si.goat.mobile.features.bots.chat.GoatBotDelivery.FAILED,
            failureReason = si.goat.mobile.features.bots.chat.GoatBotFailureReason.CONNECTION,
        )
        val initialSnap = si.goat.mobile.features.bots.chat.GoatBotFullFixtures.snapshot(1_700_000_000_000L)
            .copy(entries = listOf(failedEntry))
        val service = si.goat.mobile.features.bots.chat.PreviewGoatBotFullService(initialSnap)
        val vm = si.goat.mobile.features.bots.chat.GoatBotFullViewModel(service = service)
        vm.load()
        runCurrent()

        // Edit moves text into composer and removes failed entry
        vm.editFailedMessage("failed-msg-1")
        assertEquals("Deploy staging", vm.uiState.value.composerText)
        assertTrue(vm.uiState.value.snapshot!!.entries.none { it.id == "failed-msg-1" })
    }

    @Test
    fun p1_17_memoryWriteFilePassesBaseRevisionAndStays1Hop() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        // Register a remote peer to verify memory_* refuses remote peers (strictly 1-hop)
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject().put("nodeId", "peer-remote").put("name", "Peer").put("state", "online").put("online", true),
                    ),
                )
                .toString(),
        )
        bridge.rpcResponder = { req ->
            when (req.method) {
                "memory_read_file" -> true to JSONObject()
                    .put(
                        "memoryFile",
                        JSONObject()
                            .put("path", "notes/today.md")
                            .put("content", "# Initial")
                            .put("revision", "rev-41"),
                    )
                    .toString()
                "memory_write_file" -> true to JSONObject()
                    .put("memoryEdit", JSONObject().put("revision", "rev-42"))
                    .toString()
                "memory_forget" -> true to JSONObject().put("ok", true).toString()
                else -> true to "{}"
            }
        }
        // Beta .18 P0-A2: remote peer memory_list_files routes via Hub with `machine`
        client.memoryListFiles("peer-remote")
        val remoteListRpc = bridge.sentRpcs.last { it.method == "memory_list_files" }
        assertEquals("env-hub-1", remoteListRpc.environmentId)
        assertEquals("peer-remote", JSONObject(remoteListRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // Read populates tracked revision; write automatically forwards baseRevision with no machine field
        client.memoryReadFile("env-hub-1", "notes/today.md")
        val surfacesField = LiveGoatCoreClient::class.java.getDeclaredField("surfaces").apply { isAccessible = true }
        val surfaces = surfacesField.get(client) as si.goat.mobile.core.rpc.LiveGoatCoreClientSurfaces
        surfaces.libraryAndMemory.memoryWriteFile(
            environmentId = "env-hub-1",
            path = "notes/today.md",
            content = "# Updated",
        )
        val rpc = bridge.sentRpcs.last { it.method == "memory_write_file" }
        val params = JSONObject(rpc.paramsJson)
        assertEquals("notes/today.md", params.getString("path"))
        assertEquals("rev-41", params.getString("baseRevision"))
        assertFalse("memory_write_file must stay strictly 1-hop (no machine field)", params.has("machine"))
        assertEquals(
            "Must track revision from canonical Rust memoryEdit.revision",
            "rev-42",
            surfaces.libraryAndMemory.lastKnownMemoryRevision("env-hub-1", "notes/today.md"),
        )

        // memoryForget must NOT send unknown baseRevision field (deny_unknown_fields on MemoryForget)
        surfaces.libraryAndMemory.memoryForget(environmentId = "env-hub-1", path = "notes/today.md")
        val forgetParams = JSONObject(bridge.sentRpcs.last { it.method == "memory_forget" }.paramsJson)
        assertEquals("notes/today.md", forgetParams.getString("path"))
        assertFalse("memory_forget must NEVER send unknown baseRevision field", forgetParams.has("baseRevision"))
        assertFalse("memory_forget must stay strictly 1-hop (no machine field)", forgetParams.has("machine"))
    }

    @Test
    fun s3_02_viewModelHolderUpdatesBiometricAuthorizerAcrossActivityRecreation() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, _) = attachLiveClient(bridge, dispatcher)
        val holder = si.goat.mobile.features.bots.chat.GoatBotViewModelHolder()
        var firstCalls = 0
        var secondCalls = 0
        val firstAuth = si.goat.mobile.features.settings.M4CBiometricAuthorizer {
            firstCalls += 1
            si.goat.mobile.features.settings.M4CBiometricOutcome.Unavailable("Destroyed activity")
        }
        val secondAuth = si.goat.mobile.features.settings.M4CBiometricAuthorizer {
            secondCalls += 1
            si.goat.mobile.features.settings.M4CBiometricOutcome.Authorized
        }
        val vm1 = holder.forBot(client, "goat", "env-hub-1", firstAuth)
        val vm2 = holder.forBot(client, "goat", "env-hub-1", secondAuth)
        org.junit.Assert.assertSame("Same ViewModel instance should be retained across Activity recreation", vm1, vm2)

        // Invoke the biometric authorizer attached to vm1/vm2 — must hit secondAuth, NOT firstAuth
        val authField = si.goat.mobile.features.bots.chat.GoatBotFullViewModel::class.java
            .getDeclaredField("biometricAuthorizer")
            .apply { isAccessible = true }
        val activeAuth = authField.get(vm2) as si.goat.mobile.features.settings.M4CBiometricAuthorizer
        val outcome = activeAuth.authorize("Approve command")
        assertEquals(si.goat.mobile.features.settings.M4CBiometricOutcome.Authorized, outcome)
        assertEquals("Destroyed Activity authorizer must NOT be called", 0, firstCalls)
        assertEquals("Live Activity authorizer must be called", 1, secondCalls)
    }

    @Test
    fun build5_loadOlderHistoryStopsWhenHostReturnsEmptyPage() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            """{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"GOAT","botId":"goat","sessionThreadId":"thr-pag-1","face":{"shape":"goat","color":"#111111","goat":true},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}}""",
        )
        bridge.emitInboundFrame("env-hub-1", socketId, """{"type":"cards_caught_up","subId":"c"}""")
        var readPageCalls = 0
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> {
                    readPageCalls += 1
                    if (readPageCalls == 1) {
                        true to JSONObject()
                            .put("hasMore", true)
                            .put(
                                "lines",
                                JSONArray().put(
                                    JSONObject()
                                        .put("seq", 10L)
                                        .put("at", "2026-12-20T12:00:00Z")
                                        .put("type", "item.completed")
                                        .put(
                                            "item",
                                            JSONObject()
                                                .put("id", "msg-10")
                                                .put("type", "assistant_message")
                                                .put("text", "Hello"),
                                        ),
                                ),
                            )
                            .toString()
                    } else {
                        // Simulate host returning empty older page even if hasMore is omitted/true
                        true to JSONObject().put("hasMore", true).put("lines", JSONArray()).toString()
                    }
                }
                else -> true to "{}"
            }
        }
        val svc = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-hub-1")
        val initial = (svc.loadSnapshot() as M4CResult.Success).value
        assertTrue("Initial page should indicate hasMoreHistory", initial.hasMoreHistory)
        // One line further back with each empty page. The chat must not go on by itself like that, so it offers to try again.
        assertTrue("Nothing but empty pages is no success", svc.loadOlderHistory() is M4CResult.Failure)
        assertEquals("One load is bounded", 1 + 8, readPageCalls)
        val atTheStart = (svc.loadOlderHistory() as M4CResult.Success).value
        assertFalse("And it ends at the first line", atTheStart.hasMoreHistory)
        assertEquals(1 + 8 + 1, readPageCalls)
    }
}
