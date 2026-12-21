package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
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
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveNewTaskAndHistoryCalls
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.threads.CodexHookStateUpdateSpec
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.WorktreeRemoveTarget
import si.goat.mobile.features.threads.resolveExtendedThreadOperationsClient

/**
 * Red-first regression suite for Android Beta .18 P0 Lane (board seq 802):
 * - [P0-A1] 8 RPCs in LibraryParityRpcExtensions.kt route with remote `machine` instead of dropping/refusing.
 * - [P0-A2] Remote machine drops fixed across subscribe_memory, memory_list_files (+ memory_*),
 *   subscribe_artifacts (+ unsubscribe), create_bot (standalone fleet peer), and search_threads fleet routing.
 * - [P1-A5] & [P1-A7] Wire checkpoint_restore, checkpoint_redo, codex_hooks, cancel_project_clone,
 *   remove_worktree, open_machine, locate_thread, subscribe_storage_cleanup, and run_storage_cleanup.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta18RemoteDropsOpsTest {

    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private data class Harness(
        val bridge: FakeNativeClientBridge,
        val client: LiveGoatCoreClient,
        val richHost: LiveGoatRichContentHost,
        val library: LiveLibraryAndMemoryClients,
        val hubSocketId: String,
    )

    private fun TestScope.createHarness(
        seedRemoteProviders: Boolean = true,
    ): Harness {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = HUB_NAME,
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = ApprovalCodec.encode(ByteArray(32) { 0x11 }),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.test"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = RuntimeEnvironment.getApplication(),
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", HUB_ENV)
                .put("label", HUB_NAME)
                .put(
                    "scopes",
                    JSONArray()
                        .put("orchestration:read")
                        .put("orchestration:operate")
                        .put("filesystem:read")
                        .put("filesystem:write")
                        .put("source-control:write")
                        .put("settings:write")
                        .put("memory:read")
                        .put("memory:write"),
                )
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("capabilities", JSONArray().put("host_memory").put("artifacts")),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "online")
                            .put("running", 1),
                    ),
                )
                .toString(),
        )
        if (seedRemoteProviders) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "providers")
                    .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                    .put(
                        "providers",
                        JSONArray().put(
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("driver", "codex")
                                .put("displayName", "Codex")
                                .put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "gpt-6.1-terra")
                                            .put("name", "GPT-6.1 Terra"),
                                    ),
                                ),
                        ),
                    )
                    .toString(),
            )
        }
        runCurrent()
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { null },
            identityFor = {
                PenPhoneIdentityRecord(
                    nodeId = "node-phone",
                    noisePubB64 = ApprovalCodec.encode(ByteArray(32) { 0x33 }),
                    signPubB64 = ApprovalCodec.encode(ByteArray(32) { 0x44 }),
                    noiseKeyB64 = ApprovalCodec.encode(ByteArray(32) { 0x22 }),
                )
            },
            socketFor = { socketId },
            ioDispatcher = dispatcher,
            execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
        )
        val richHost = LiveGoatRichContentHost.forRuntime(client.runtime, penHttp)
        val library = LiveLibraryAndMemoryClients(client.runtime, LiveRichContentHost(client.runtime, penHttp))
        return Harness(bridge, client, richHost, library, socketId)
    }

    // -------------------------------------------------------------------------
    // [P0-A1 AND] 8 RPCs in LibraryParityRpcExtensions route remote machine
    // -------------------------------------------------------------------------

    @Test
    fun p0_a1_eightLibraryParityRpcsRouteRemoteMachineAndKeepLocalOnlyGuarded() = runTest {
        val h = createHarness()
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "forge_providers" -> """{"forgeProviders":[{"kind":"github","status":"ready","auth":{"status":"authenticated","account":"octocat","host":"github.com"}}]}"""
                "browse_directory" -> """{"directoryBrowse":{"parentPath":"/srv/linux","entries":[{"name":"repo","fullPath":"/srv/linux/repo","isGitRepo":true}]}}"""
                "computer_use_permissions" -> """{"computerUsePermissions":{"platform":"linux","state":"granted"}}"""
                "list_computer_use_apps" -> """{"computerUseApps":{"threadId":"thr-r1","apps":[{"app":"Firefox","bundleId":"org.mozilla.firefox"}]}}"""
                "resume_computer_use" -> """{"computerUseState":{"emergencyStopped":false}}"""
                "revoke_computer_use_app" -> """{"computerUseApps":{"threadId":"thr-r1","apps":[]}}"""
                "rescan_global_skills" -> """{"globalSkills":{"skills":[{"name":"goat-docs","scope":"builtin"}]}}"""
                "git_delete_branch" -> """{"gitDeleteBranch":{"branch":"feat/old","deleted":true}}"""
                else -> "{}"
            }
        }

        // 1. forge_providers (threadless Settings > Source Control): must route with machine and omit cwd
        val forgeRes = h.library.listForgeProviders(REMOTE_NODE, cwd = "/srv/linux/repo", threadId = null)
        assertTrue("Remote threadless forge_providers must succeed: $forgeRes", forgeRes is CoreValueResult.Success)
        val forgeRpc = h.bridge.sentRpcs.last { it.method == "forge_providers" }
        assertEquals(HUB_ENV, forgeRpc.environmentId)
        val forgeParams = JSONObject(forgeRpc.paramsJson)
        assertEquals(REMOTE_NODE, forgeParams.getJSONObject("machine").getString("nodeId"))
        assertFalse("Remote threadless forge_providers must omit cwd (skills_mcp_refusal)", forgeParams.has("cwd"))

        // 2. browse_directory
        val browseRes = h.library.browseDirectory(REMOTE_NODE, partialPath = "/srv/linux", cwd = "/srv")
        assertTrue("Remote browse_directory must succeed: $browseRes", browseRes is CoreValueResult.Success)
        val browseRpc = h.bridge.sentRpcs.last { it.method == "browse_directory" }
        assertEquals(HUB_ENV, browseRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(browseRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // 3. computer_use_permissions
        val permsRes = h.library.computerUsePermissions(REMOTE_NODE)
        assertTrue("Remote computer_use_permissions must succeed: $permsRes", permsRes is CoreValueResult.Success)
        val permsRpc = h.bridge.sentRpcs.last { it.method == "computer_use_permissions" }
        assertEquals(HUB_ENV, permsRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(permsRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // 4. list_computer_use_apps (also strips host-scoped threadId prefix)
        val listAppsRes = h.library.listComputerUseApps(REMOTE_NODE, "$REMOTE_NODE::thr-r1")
        assertTrue("Remote list_computer_use_apps must succeed: $listAppsRes", listAppsRes is CoreValueResult.Success)
        val listAppsRpc = h.bridge.sentRpcs.last { it.method == "list_computer_use_apps" }
        assertEquals(HUB_ENV, listAppsRpc.environmentId)
        val listAppsParams = JSONObject(listAppsRpc.paramsJson)
        assertEquals("thr-r1", listAppsParams.getString("threadId"))
        assertEquals(REMOTE_NODE, listAppsParams.getJSONObject("machine").getString("nodeId"))

        // 5. resume_computer_use
        val resumeRes = h.library.resumeComputerUse(REMOTE_NODE)
        assertTrue("Remote resume_computer_use must succeed: $resumeRes", resumeRes is CoreValueResult.Success)
        val resumeRpc = h.bridge.sentRpcs.last { it.method == "resume_computer_use" }
        assertEquals(HUB_ENV, resumeRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(resumeRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // 6. revoke_computer_use_app
        val revokeRes = h.library.revokeComputerUseApp(REMOTE_NODE, "$REMOTE_NODE::thr-r1", "Firefox")
        assertTrue("Remote revoke_computer_use_app must succeed: $revokeRes", revokeRes is CoreValueResult.Success)
        val revokeRpc = h.bridge.sentRpcs.last { it.method == "revoke_computer_use_app" }
        assertEquals(HUB_ENV, revokeRpc.environmentId)
        val revokeParams = JSONObject(revokeRpc.paramsJson)
        assertEquals("thr-r1", revokeParams.getString("threadId"))
        assertEquals("Firefox", revokeParams.getString("app"))
        assertEquals(REMOTE_NODE, revokeParams.getJSONObject("machine").getString("nodeId"))

        // 7. rescan_global_skills (threadless Settings > Skills & MCP: must route with machine and omit cwd)
        val skillsRes = h.library.rescanGlobalSkills(REMOTE_NODE, threadId = null, cwd = "/srv/linux/repo", includeBuiltIn = true)
        assertTrue("Remote threadless rescan_global_skills must succeed: $skillsRes", skillsRes is CoreValueResult.Success)
        val skillsRpc = h.bridge.sentRpcs.last { it.method == "rescan_global_skills" }
        assertEquals(HUB_ENV, skillsRpc.environmentId)
        val skillsParams = JSONObject(skillsRpc.paramsJson)
        assertEquals(REMOTE_NODE, skillsParams.getJSONObject("machine").getString("nodeId"))
        assertFalse("Remote rescan_global_skills must omit cwd", skillsParams.has("cwd"))

        // 8. git_delete_branch
        val delRes = h.library.gitDeleteBranch(REMOTE_NODE, cwd = "/srv/linux/repo", branch = "feat/old", force = false, threadId = "$REMOTE_NODE::thr-r1")
        assertTrue("Remote git_delete_branch must succeed: $delRes", delRes is CoreValueResult.Success)
        val delRpc = h.bridge.sentRpcs.last { it.method == "git_delete_branch" }
        assertEquals(HUB_ENV, delRpc.environmentId)
        val delParams = JSONObject(delRpc.paramsJson)
        assertEquals("/srv/linux/repo", delParams.getString("cwd"))
        assertEquals("feat/old", delParams.getString("branch"))
        assertEquals("thr-r1", delParams.getString("threadId"))
        assertEquals(REMOTE_NODE, delParams.getJSONObject("machine").getString("nodeId"))

        // Truly local-only RPCs still fail closed honestly on remote peer
        val appearanceRemote = h.library.readAppearance(REMOTE_NODE)
        assertTrue("read_appearance has no remote machine field and must fail closed", appearanceRemote is CoreValueResult.Failure)
        val webhookRemote = h.library.listWebhookDeliveries(REMOTE_NODE, "sched-1")
        assertTrue("list_webhook_deliveries is local-only and must fail closed", webhookRemote is CoreValueResult.Failure)
        assertEquals("local_ui_only", (webhookRemote as CoreValueResult.Failure).errorCode)
    }

    // -------------------------------------------------------------------------
    // [P0-A2 AND] Remote drops: memory, artifacts sub, create_bot, search_threads
    // -------------------------------------------------------------------------

    @Test
    fun p0_a2_remoteMemorySubscribeAndListFilesRouteViaHubWithMachine() = runTest {
        val h = createHarness()
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "memory_list_files" -> """{"memoryFiles":[{"path":"MEMORY.md","bytes":42,"title":"Memory"}]}"""
                "memory_read_file" -> """{"memoryFile":{"path":"MEMORY.md","content":"# Remote","bytes":8,"revision":"rev-1"}}"""
                else -> "{}"
            }
        }

        // subscribe_memory via memoryStatus on remote peer must send subscribe_memory { machine } over HUB_ENV
        // and demux inbound memory_status frames by subId to REMOTE_NODE without overwriting HUB_ENV.
        val hubStatusFrame = JSONObject()
            .put("type", "memory_status")
            .put("subId", "sub-hub-local")
            .put("status", JSONObject().put("fileCount", 3).put("conflictCount", 0).put("syncEnabled", true))
        h.library.handleMemoryStatusFrame(HUB_ENV, hubStatusFrame)

        val remoteStatusDeferred = async { h.library.memoryStatus(REMOTE_NODE) }
        runCurrent()
        val memSub = h.bridge.sentSubscriptions.lastOrNull { it.topic == "subscribe_memory" }
        assertNotNull("Remote memoryStatus must send subscribe_memory", memSub)
        assertEquals(HUB_ENV, memSub!!.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(memSub.paramsJson!!).getJSONObject("machine").getString("nodeId"))
        val assignedMemSubId = "sub-${memSub.scopeId}"
        val remoteStatusFrame = JSONObject()
            .put("type", "memory_status")
            .put("subId", assignedMemSubId)
            .put("status", JSONObject().put("fileCount", 9).put("conflictCount", 1).put("syncEnabled", false))
        val demuxed = h.library.handleMemoryStatusFrame(HUB_ENV, remoteStatusFrame)
        assertEquals(REMOTE_NODE, demuxed?.first)
        runCurrent()
        val remoteStatus = remoteStatusDeferred.await()
        assertNotNull("Demuxed remote memoryStatus must resolve without 1.5s timeout", remoteStatus)
        assertEquals(9, remoteStatus!!.fileCount)
        assertEquals(1, remoteStatus.conflictCount)
        assertEquals(3, h.library.memoryStatus(HUB_ENV)?.fileCount)
        h.library.unsubscribeMemoryStatus(REMOTE_NODE)
        assertTrue(
            "unsubscribeMemoryStatus must unsubscribe on HUB_ENV socket",
            h.bridge.sentRawTextFrames.any { (sock, raw) ->
                sock == h.hubSocketId && JSONObject(raw).optString("subId") == assignedMemSubId
            },
        )

        // memory_list_files, memory_read_file & memory_search (stripping host-scoped threadId) route via HUB_ENV with machine
        val files = h.library.memoryListFiles(REMOTE_NODE)
        assertEquals(1, files.size)
        assertEquals("MEMORY.md", files.single().path)
        val listRpc = h.bridge.sentRpcs.last { it.method == "memory_list_files" }
        assertEquals(HUB_ENV, listRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(listRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        val doc = h.library.memoryReadFile(REMOTE_NODE, "MEMORY.md")
        assertEquals("# Remote", doc.content)
        val readRpc = h.bridge.sentRpcs.last { it.method == "memory_read_file" }
        assertEquals(HUB_ENV, readRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(readRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        h.library.memorySearch(REMOTE_NODE, "deploy", threadId = "$REMOTE_NODE::thr-mem-1")
        val searchRpc = h.bridge.sentRpcs.last { it.method == "memory_search" }
        assertEquals(HUB_ENV, searchRpc.environmentId)
        val searchParams = JSONObject(searchRpc.paramsJson)
        assertEquals("thr-mem-1", searchParams.getString("threadId"))
        assertEquals(REMOTE_NODE, searchParams.getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun p0_a2_remoteSubscribeArtifactsAndUnsubscribeRouteViaHubWithMachine() = runTest {
        val h = createHarness()

        val subId = h.richHost.subscribeArtifacts(REMOTE_NODE)
        assertNotNull("Remote subscribeArtifacts must return a subscription id", subId)
        val sub = h.bridge.sentSubscriptions.last { it.topic == "subscribe_artifacts" }
        assertEquals(HUB_ENV, sub.environmentId)
        val machine = JSONObject(sub.paramsJson!!).getJSONObject("machine")
        assertEquals(REMOTE_NODE, machine.getString("nodeId"))
        assertEquals(REMOTE_NAME, machine.getString("name"))

        // Remote artifact_updated (carries subId, NO machine) must demux back to REMOTE_NODE, not HUB_ENV
        val updatedFrame = JSONObject()
            .put("type", "artifact_updated")
            .put("subId", subId)
            .put(
                "artifact",
                JSONObject()
                    .put("artifactId", "art_0123456789abcdef0123456789abcdef")
                    .put("title", "Remote Spec")
                    .put("kind", "markdown")
                    .put("latestVersion", 2),
            )
        val invalidation = h.richHost.handleArtifactUpdatedFrame(HUB_ENV, updatedFrame)
        assertNotNull("Remote artifact_updated must produce invalidation event", invalidation)
        assertEquals("Remote artifact_updated must attribute to REMOTE_NODE, never HUB_ENV", REMOTE_NODE, invalidation!!.environmentId)

        // Unsubscribe must target HUB_ENV socket where the subscription lives
        h.richHost.unsubscribeArtifacts(REMOTE_NODE, subId!!)
        assertTrue(
            "unsubscribeArtifacts must unsubscribe the remote subId on HUB_ENV socket",
            h.bridge.sentRawTextFrames.any { (sock, raw) ->
                sock == h.hubSocketId && JSONObject(raw).optString("subId") == subId
            },
        )
    }

    @Test
    fun p0_a2_remoteStandalonePeerCreateBotRoutesViaHubWithMachine() = runTest {
        val h = createHarness(seedRemoteProviders = true)
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "create_bot" -> """{"bot":{"botId":"bot-linux-1","sessionThreadId":"thr-bot-linux-1"}}"""
                else -> "{}"
            }
        }

        val created = h.client.createBotWithProfile(
            environmentId = REMOTE_NODE,
            profile = BotCreationProfile(
                name = "Linux Ops",
                purpose = "Watch CI",
                avatar = "bean",
                modelId = "gpt-6.1-terra",
            ),
            requestId = "req-remote-bot-1",
        )
        assertTrue("Standalone remote peer createBotWithProfile must succeed: $created", created is CoreValueResult.Success)
        val result = (created as CoreValueResult.Success).value
        assertEquals("bot-linux-1", result.id)
        assertEquals("thr-bot-linux-1", result.sessionThreadId)
        val rpc = h.bridge.sentRpcs.last { it.method == "create_bot" }
        assertEquals(HUB_ENV, rpc.environmentId)
        val params = JSONObject(rpc.paramsJson)
        assertEquals(REMOTE_NODE, params.getJSONObject("machine").getString("nodeId"))
        assertEquals(REMOTE_NAME, params.getJSONObject("machine").getString("name"))
        assertEquals("codex", params.getJSONObject("modelSelection").getString("instanceId"))
        assertEquals("gpt-6.1-terra", params.getJSONObject("modelSelection").getString("model"))
    }

    @Test
    fun p0_a2_searchThreadsFleetRoutingSendsHostsForRemotePeerAndHandlesNullHost() = runTest {
        val h = createHarness()
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "search_threads" -> JSONObject().put(
                    "searchThreads",
                    JSONObject().put(
                        "matches",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("host", REMOTE_NODE)
                                    .put("threadId", "thr-r1")
                                    .put("messageId", "msg-1")
                                    .put("source", "assistant")
                                    .put("snippet", "remote deploy log"),
                            )
                            .put(
                                JSONObject()
                                    .put("host", JSONObject.NULL)
                                    .put("threadId", "thr-local")
                                    .put("messageId", "msg-2")
                                    .put("source", "user")
                                    .put("snippet", "local deploy log"),
                            ),
                    ),
                ).toString()
                else -> "{}"
            }
        }

        // 1. Explicit remote peer search -> must pass `hosts: [REMOTE_NODE]` to HUB_ENV and filter to REMOTE_NODE
        val remoteOnly = h.client.searchThreadMessages(listOf(REMOTE_NODE), "deploy")
        assertTrue(remoteOnly is CoreValueResult.Success)
        val remoteRpc = h.bridge.sentRpcs.last { it.method == "search_threads" }
        assertEquals(HUB_ENV, remoteRpc.environmentId)
        val remoteParams = JSONObject(remoteRpc.paramsJson)
        val hostsArr = remoteParams.optJSONArray("hosts")
        assertNotNull("Remote-only search_threads must send hosts filter", hostsArr)
        assertEquals(1, hostsArr!!.length())
        assertEquals(REMOTE_NODE, hostsArr.getString(0))
        val remoteHits = (remoteOnly as CoreValueResult.Success).value
        assertEquals(listOf(REMOTE_NODE), remoteHits.map { it.environmentId })

        // 2. Fleet-wide search (empty environmentIds) -> omits hosts, preserves both remote hit and null->HUB_ENV hit
        val allRes = h.client.searchThreadMessages(emptyList(), "deploy")
        assertTrue(allRes is CoreValueResult.Success)
        val allRpc = h.bridge.sentRpcs.last { it.method == "search_threads" }
        assertFalse("Fleet-wide search_threads must omit hosts", JSONObject(allRpc.paramsJson).has("hosts"))
        val allHits = (allRes as CoreValueResult.Success).value
        assertEquals(2, allHits.size)
        assertTrue("Null JSON host must map to HUB_ENV, never literal 'null'", allHits.any { it.environmentId == HUB_ENV })
        assertTrue(allHits.any { it.environmentId == REMOTE_NODE })
    }

    // -------------------------------------------------------------------------
    // [P1-A5 AND] checkpoint_restore, checkpoint_redo, codex_hooks
    // -------------------------------------------------------------------------

    @Test
    fun p1_a5_checkpointRestoreRedoAndCodexHooksMatchExactContractSchemas() = runTest {
        val h = createHarness()
        val planHash = "1".repeat(64)
        val redoId = "4".repeat(40)
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "checkpoint_restore" -> JSONObject()
                    .put("type", "checkpoint_restore")
                    .put("threadId", "thr-1")
                    .put(
                        "answer",
                        JSONObject()
                            .put("status", "planned")
                            .put(
                                "plan",
                                JSONObject()
                                    .put("planHash", planHash)
                                    .put("created", JSONArray().put(JSONObject().put("path", "src/new.rs")))
                                    .put("modified", JSONArray())
                                    .put("deleted", JSONArray()),
                            ),
                    )
                    .toString()
                "checkpoint_redo" -> JSONObject()
                    .put("type", "checkpoint_redo")
                    .put("threadId", "thr-1")
                    .put(
                        "answer",
                        JSONObject()
                            .put("status", "restored")
                            .put("redoId", redoId)
                            .put("created", 1)
                            .put("modified", 2)
                            .put("deleted", 0),
                    )
                    .toString()
                "codex_hooks" -> JSONObject()
                    .put("codexHooks", JSONObject().put("status", "ok").put("entries", JSONArray()))
                    .toString()
                else -> "{}"
            }
        }

        // 1. checkpoint_restore dryRun=true & dryRun=false (clientRequestId MUST be null, NO machine)
        val dryRes = h.library.checkpointRestore(HUB_ENV, "$HUB_ENV::thr-1", "turn:1", dryRun = true)
        assertTrue("Direct checkpoint_restore dryRun must succeed: $dryRes", dryRes is CoreValueResult.Success)
        assertEquals(planHash, (dryRes as CoreValueResult.Success).value.planHash)
        val dryRpc = h.bridge.sentRpcs.last { it.method == "checkpoint_restore" }
        assertNull("checkpoint_restore contract omits clientRequestId", dryRpc.clientRequestId)
        val dryParams = JSONObject(dryRpc.paramsJson)
        assertEquals("thr-1", dryParams.getString("threadId"))
        assertEquals("turn:1", dryParams.getString("checkpointId"))
        assertTrue(dryParams.getBoolean("dryRun"))
        assertFalse(dryParams.has("expectedPlanHash"))
        assertFalse(dryParams.has("machine"))

        val applyRes = h.library.checkpointRestore(HUB_ENV, "thr-1", "turn:1", dryRun = false, expectedPlanHash = planHash)
        assertTrue(applyRes is CoreValueResult.Success)
        val applyParams = JSONObject(h.bridge.sentRpcs.last { it.method == "checkpoint_restore" }.paramsJson)
        assertFalse(applyParams.getBoolean("dryRun"))
        assertEquals(planHash, applyParams.getString("expectedPlanHash"))

        // Negative cases: missing expectedPlanHash on dryRun=false, bad checkpointId, remote peer
        assertTrue(h.library.checkpointRestore(HUB_ENV, "thr-1", "turn:1", dryRun = false, expectedPlanHash = null) is CoreValueResult.Failure)
        assertTrue(h.library.checkpointRestore(HUB_ENV, "thr-1", "bad:id", dryRun = true) is CoreValueResult.Failure)
        assertTrue(h.library.checkpointRestore(REMOTE_NODE, "thr-1", "turn:1", dryRun = true) is CoreValueResult.Failure)

        // 2. checkpoint_redo (direct valid, remote refused, bad redoId refused)
        val redoRes = h.library.checkpointRedo(HUB_ENV, "$HUB_ENV::thr-1", redoId)
        assertTrue("Direct checkpoint_redo must succeed: $redoRes", redoRes is CoreValueResult.Success)
        val redoRpc = h.bridge.sentRpcs.last { it.method == "checkpoint_redo" }
        assertNull("checkpoint_redo contract omits clientRequestId", redoRpc.clientRequestId)
        val redoParams = JSONObject(redoRpc.paramsJson)
        assertEquals("thr-1", redoParams.getString("threadId"))
        assertEquals(redoId, redoParams.getString("redoId"))
        assertFalse(redoParams.has("machine"))
        assertTrue(h.library.checkpointRedo(HUB_ENV, "thr-1", "not-hex") is CoreValueResult.Failure)
        assertTrue(h.library.checkpointRedo(REMOTE_NODE, "thr-1", redoId) is CoreValueResult.Failure)

        // 3. codex_hooks list (direct w/ cwd vs remote threadless omitting cwd) & update
        val hooksDirect = h.library.codexHooks(HUB_ENV, CodexHooksRequestSpec.List(instanceId = "codex", cwd = "/workspace/app"))
        assertTrue(hooksDirect is CoreValueResult.Success)
        val directHooksParams = JSONObject(h.bridge.sentRpcs.last { it.method == "codex_hooks" }.paramsJson)
        assertEquals("list", directHooksParams.getJSONObject("request").getString("op"))
        assertEquals("/workspace/app", directHooksParams.getJSONObject("request").getString("cwd"))
        assertFalse(directHooksParams.has("machine"))

        val hooksRemote = h.library.codexHooks(REMOTE_NODE, CodexHooksRequestSpec.List(instanceId = "codex", cwd = "/workspace/app"))
        assertTrue(hooksRemote is CoreValueResult.Success)
        val remoteHooksRpc = h.bridge.sentRpcs.last { it.method == "codex_hooks" }
        assertEquals(HUB_ENV, remoteHooksRpc.environmentId)
        val remoteHooksParams = JSONObject(remoteHooksRpc.paramsJson)
        assertEquals(REMOTE_NODE, remoteHooksParams.getJSONObject("machine").getString("nodeId"))
        assertFalse("Remote threadless codex_hooks must omit cwd", remoteHooksParams.getJSONObject("request").has("cwd"))

        val hooksUpdate = h.library.codexHooks(
            HUB_ENV,
            CodexHooksRequestSpec.Update(
                instanceId = "codex",
                updates = listOf(CodexHookStateUpdateSpec(hookId = "hk-1", trustedHash = "sha256:abc", enabled = true)),
            ),
        )
        assertTrue(hooksUpdate is CoreValueResult.Success)
        val updReq = JSONObject(h.bridge.sentRpcs.last { it.method == "codex_hooks" }.paramsJson).getJSONObject("request")
        assertEquals("update", updReq.getString("op"))
        assertEquals("hk-1", updReq.getJSONArray("updates").getJSONObject(0).getString("hookId"))
        assertTrue(h.library.codexHooks(HUB_ENV, CodexHooksRequestSpec.Update(updates = emptyList())) is CoreValueResult.Failure)
    }

    // -------------------------------------------------------------------------
    // [P1-A7 AND] cancel_project_clone, remove_worktree, open_machine, locate_thread,
    //             subscribe_storage_cleanup, run_storage_cleanup + Extended dispatcher
    // -------------------------------------------------------------------------

    @Test
    fun p1_a7_projectCloneWorktreeMachineLocateAndStorageCleanupMatchContracts() = runTest {
        val h = createHarness()
        h.bridge.rpcResponder = { sent ->
            true to when (sent.method) {
                "cancel_project_clone" -> "{}"
                "remove_worktree" -> """{"removed":true}"""
                "open_machine" -> "{}"
                "locate_thread" -> """{"threadLocation":{"threadId":"thr-77","machine":{"nodeId":"$REMOTE_NODE","name":"$REMOTE_NAME"}}}"""
                "run_storage_cleanup" -> """{"storageCleanupRun":{"runId":"run-1","state":"running"}}"""
                else -> "{}"
            }
        }

        // 1. cancel_project_clone (direct ok, remote refused, blank refused)
        assertTrue(h.library.cancelProjectClone(HUB_ENV, "clone-1") is CoreValueResult.Success)
        val cancelParams = JSONObject(h.bridge.sentRpcs.last { it.method == "cancel_project_clone" }.paramsJson)
        assertEquals("clone-1", cancelParams.getString("cloneId"))
        assertFalse(cancelParams.has("machine"))
        assertTrue(h.library.cancelProjectClone(REMOTE_NODE, "clone-1") is CoreValueResult.Failure)
        assertTrue(h.library.cancelProjectClone(HUB_ENV, "   ") is CoreValueResult.Failure)

        // 2. remove_worktree strict oneOf: path (direct only, no threadId/machine) vs threadId (remote ok w/ machine, no path)
        assertTrue(h.library.removeWorktree(HUB_ENV, WorktreeRemoveTarget.Path("/repo/wt"), force = true) is CoreValueResult.Success)
        val rmPathParams = JSONObject(h.bridge.sentRpcs.last { it.method == "remove_worktree" }.paramsJson)
        assertEquals("/repo/wt", rmPathParams.getString("path"))
        assertTrue(rmPathParams.getBoolean("force"))
        assertFalse(rmPathParams.has("threadId"))
        assertFalse(rmPathParams.has("machine"))
        assertTrue("remove_worktree by path on remote peer must fail closed", h.library.removeWorktree(REMOTE_NODE, WorktreeRemoveTarget.Path("/repo/wt")) is CoreValueResult.Failure)

        assertTrue(
            h.library.removeWorktree(REMOTE_NODE, WorktreeRemoveTarget.Thread("$REMOTE_NODE::thr-9"), deleteBranch = true) is CoreValueResult.Success,
        )
        val rmThreadRpc = h.bridge.sentRpcs.last { it.method == "remove_worktree" }
        assertEquals(HUB_ENV, rmThreadRpc.environmentId)
        val rmThreadParams = JSONObject(rmThreadRpc.paramsJson)
        assertEquals("thr-9", rmThreadParams.getString("threadId"))
        assertTrue(rmThreadParams.getBoolean("deleteBranch"))
        assertFalse(rmThreadParams.has("path"))
        assertEquals(REMOTE_NODE, rmThreadParams.getJSONObject("machine").getString("nodeId"))

        // 3. open_machine routes to Hub transport with machine ref
        assertTrue(h.library.openMachine(HUB_ENV, REMOTE_NODE, REMOTE_NAME) is CoreValueResult.Success)
        val openRpc = h.bridge.sentRpcs.last { it.method == "open_machine" }
        assertEquals(HUB_ENV, openRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(openRpc.paramsJson).getJSONObject("machine").getString("nodeId"))
        assertEquals(REMOTE_NAME, JSONObject(openRpc.paramsJson).getJSONObject("machine").getString("name"))

        // 4. locate_thread sends raw threadId to Hub without machine and parses threadLocation
        val locRes = h.library.locateThread(HUB_ENV, "$REMOTE_NODE::thr-77")
        assertTrue(locRes is CoreValueResult.Success)
        val loc = (locRes as CoreValueResult.Success).value
        assertEquals("thr-77", loc.threadId)
        assertEquals(REMOTE_NODE, loc.machineNodeId)
        assertEquals(REMOTE_NAME, loc.machineName)
        val locParams = JSONObject(h.bridge.sentRpcs.last { it.method == "locate_thread" }.paramsJson)
        assertEquals("thr-77", locParams.getString("threadId"))
        assertFalse("locate_thread closed schema omits machine", locParams.has("machine"))

        // 5. subscribe_storage_cleanup (direct omits machine; remote routes via Hub with machine + clean close)
        val directCleanupSub = h.library.subscribeStorageCleanup(HUB_ENV)
        assertNotNull(directCleanupSub)
        val directSubRec = h.bridge.sentSubscriptions.last { it.topic == "subscribe_storage_cleanup" }
        assertEquals(HUB_ENV, directSubRec.environmentId)
        assertNull("Direct subscribe_storage_cleanup omits params", directSubRec.paramsJson)
        directCleanupSub!!.close()

        val remoteCleanupSub = h.library.subscribeStorageCleanup(REMOTE_NODE)
        assertNotNull(remoteCleanupSub)
        val remoteSubRec = h.bridge.sentSubscriptions.last { it.topic == "subscribe_storage_cleanup" }
        assertEquals(HUB_ENV, remoteSubRec.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(remoteSubRec.paramsJson!!).getJSONObject("machine").getString("nodeId"))
        remoteCleanupSub!!.close()

        // 6. run_storage_cleanup (direct omits background when false; remote forces background=true + machine)
        assertTrue(h.library.runStorageCleanup(HUB_ENV, background = false) is CoreValueResult.Success)
        val directRunParams = JSONObject(h.bridge.sentRpcs.last { it.method == "run_storage_cleanup" }.paramsJson)
        assertFalse("Direct run_storage_cleanup omits background when false", directRunParams.has("background"))
        assertFalse(directRunParams.has("machine"))

        assertTrue(h.library.runStorageCleanup(REMOTE_NODE, background = false) is CoreValueResult.Success)
        val remoteRunRpc = h.bridge.sentRpcs.last { it.method == "run_storage_cleanup" }
        assertEquals(HUB_ENV, remoteRunRpc.environmentId)
        val remoteRunParams = JSONObject(remoteRunRpc.paramsJson)
        assertTrue("Remote run_storage_cleanup sends background=true", remoteRunParams.getBoolean("background"))
        assertEquals(REMOTE_NODE, remoteRunParams.getJSONObject("machine").getString("nodeId"))

        // 7. ExtendedThreadOperationsClient dispatcher via LiveGoatCoreClient (no reflection)
        val extended = resolveExtendedThreadOperationsClient(h.client)
        assertNotNull("LiveGoatCoreClient must resolve ExtendedThreadOperationsClient", extended)
        assertEquals(CoreActionResult.Accepted, extended!!.openMachine(HUB_ENV, REMOTE_NODE, REMOTE_NAME))
        assertEquals(CoreActionResult.Accepted, extended.cancelProjectClone(HUB_ENV, "clone-2"))
        assertTrue(extended.locateThread(HUB_ENV, "thr-77") is CoreValueResult.Success)
    }

    // -------------------------------------------------------------------------
    // C-Gate R1 Hardening Regressions (P1-3, P1-4, P1-5, P2-7)
    // -------------------------------------------------------------------------

    @Test
    fun cgateR1_hardeningOfflineBotPeerSearchScopesAndHostScopedThreadRouting() = runTest {
        val h = createHarness(seedRemoteProviders = true)
        h.bridge.rpcResponder = { true to "{}" }

        // P1-3: Offline remote fleet peer must fail closed for bot creation
        h.bridge.emitInboundFrame(
            HUB_ENV,
            h.hubSocketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 2)
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME)).put("state", "online").put("running", 1))
                        .put(JSONObject().put("machine", JSONObject().put("nodeId", "node-offline").put("name", "Offline Box")).put("state", "offline").put("running", 0)),
                )
                .toString(),
        )
        runCurrent()
        assertFalse("Offline remote peer must report canCreate=false", h.client.botCreationAvailability("node-offline").canCreate)
        val offlineCreate = h.client.createBotWithProfile(
            "node-offline",
            BotCreationProfile("Offline Bot", "Test", "bean", modelId = "gpt-6.1-terra"),
            "req-offline-1",
        )
        assertTrue("Offline remote peer createBotWithProfile must fail closed", offlineCreate is CoreValueResult.Failure)

        // P1-4: search_threads scope=thread/subtree without threadId or targeting remote peer must fail closed (zero RPCs)
        val searchCalls = LiveNewTaskAndHistoryCalls(
            runtime = h.client.runtime,
            actions = LiveGoatCoreClientActions(
                runtime = h.client.runtime,
                bridge = h.bridge,
                workspaceFlow = h.client.runtime.workspaceFlow,
                threadFlows = h.client.runtime.threadFlows,
                allHostsProvider = { emptyList() },
                clockMs = h.client.runtime.clockMs,
            ),
        )
        val searchCountBefore = h.bridge.sentRpcs.size
        val missingTid = searchCalls.searchThreadMessagesScoped(listOf(REMOTE_NODE), "deploy", scope = "thread", threadId = null)
        assertTrue("scope=thread without threadId must fail closed", missingTid is CoreValueResult.Failure)
        assertEquals("invalid_request", (missingTid as CoreValueResult.Failure).errorCode)

        val remoteThreadScope = searchCalls.searchThreadMessagesScoped(emptyList(), "deploy", scope = "thread", threadId = "$REMOTE_NODE::thr-r1")
        assertTrue("scope=thread on remote peer must fail closed instead of querying Hub local cards", remoteThreadScope is CoreValueResult.Failure)
        assertEquals("not_available", (remoteThreadScope as CoreValueResult.Failure).errorCode)
        assertEquals("Invalid/remote thread-scoped search must send zero RPCs", searchCountBefore, h.bridge.sentRpcs.size)

        // P1-5: Host-scoped threadId prefix respected across checkpointRestore, checkpointRedo, codexHooks, removeWorktree
        assertTrue(
            "checkpointRestore with HUB_ENV + remote host-scoped threadId must fail closed",
            h.library.checkpointRestore(HUB_ENV, "$REMOTE_NODE::thr-r1", "turn:1", dryRun = true) is CoreValueResult.Failure,
        )
        assertTrue(
            "checkpointRedo with HUB_ENV + remote host-scoped threadId must fail closed",
            h.library.checkpointRedo(HUB_ENV, "$REMOTE_NODE::thr-r1", "4".repeat(40)) is CoreValueResult.Failure,
        )
        val extended = resolveExtendedThreadOperationsClient(h.client)!!
        assertTrue(
            extended.codexHooks(null, CodexHooksRequestSpec.List(threadId = "$REMOTE_NODE::thr-r1")) is CoreValueResult.Success,
        )
        val hooksSent = h.bridge.sentRpcs.last { it.method == "codex_hooks" }
        assertEquals(HUB_ENV, hooksSent.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(hooksSent.paramsJson).getJSONObject("machine").getString("nodeId"))
        assertEquals("thr-r1", JSONObject(hooksSent.paramsJson).getJSONObject("request").getString("threadId"))

        assertTrue(
            h.library.removeWorktree(HUB_ENV, WorktreeRemoveTarget.Thread("$REMOTE_NODE::thr-r9")) is CoreValueResult.Success,
        )
        val rmSent = h.bridge.sentRpcs.last { it.method == "remove_worktree" }
        assertEquals(HUB_ENV, rmSent.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(rmSent.paramsJson).getJSONObject("machine").getString("nodeId"))

        // P2-7: openMachine resolves environmentId's Hub transport when machineNodeId is unlisted
        assertEquals(CoreActionResult.Accepted, extended.openMachine(REMOTE_NODE, "node-unlisted", "Unlisted Box"))
        val openUnlisted = h.bridge.sentRpcs.last { it.method == "open_machine" }
        assertEquals("Unlisted machineNodeId with remote envId must resolve HUB_ENV", HUB_ENV, openUnlisted.environmentId)
        assertEquals("node-unlisted", JSONObject(openUnlisted.paramsJson).getJSONObject("machine").getString("nodeId"))
    }

    companion object {
        private const val HUB_ENV = "env-hub-1"
        private const val HUB_NAME = "Mac Studio"
        private const val REMOTE_NODE = "node-remote-linux"
        private const val REMOTE_NAME = "Linux Box"
    }
}
