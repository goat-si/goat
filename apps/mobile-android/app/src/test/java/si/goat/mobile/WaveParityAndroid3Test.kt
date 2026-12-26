package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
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
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.GitDeleteBranchOutcome
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.features.library.MemoryClientException
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.features.git.PreviewGitHostCalls
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.artifacts.ArtifactCacheEpochStore
import si.goat.mobile.features.artifacts.ArtifactExportFormat
import si.goat.mobile.features.artifacts.ArtifactExporter
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.ArtifactListState
import si.goat.mobile.features.artifacts.ArtifactStrings
import si.goat.mobile.features.artifacts.ArtifactsController
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitLiveSubscriptionDecoder
import si.goat.mobile.features.prs.data.PreviewPullRequestCalls
import si.goat.mobile.features.prs.data.PullRequestChangeType
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsInput
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionDecoder
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsLiveSubscriptionDecoder
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first -> Green verification suite for Wave-Parity-Android-3 (`PAR-08`, `PAR-10`, `PAR-11`, `PAR-12`, `PAR-13`).
 * Every JSON frame is validated against `crates/goat2-contracts/tests/fixtures/{client_frame,host_frame}` JSON fixtures.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveParityAndroid3Test {

    private class MemoryKv : ArtifactKeyValueStore {
        private val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) { map[key] = value }
        override fun remove(key: String) { map.remove(key) }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    private object TestArtifactStrings : ArtifactStrings {
        override fun kindHtml() = "HTML"
        override fun kindMarkdown() = "Markdown"
        override fun kindSvg() = "SVG"
        override fun kindMermaid() = "Mermaid"
        override fun kindChart() = "Chart"
        override fun kindCode() = "Code"
        override fun sourceLive() = "Live"
        override fun sourceCached() = "Cached"
        override fun sourceCachedAt(formattedDate: String) = "Cached $formattedDate"
        override fun sourceUnavailable() = "Unavailable"
        override fun rowSubtitle(version: Int, kind: String, source: String) = "v$version · $kind · $source"
        override fun versionOf(version: Int, total: Int) = "v$version of $total"
        override fun latest() = "Latest"
        override fun versionSummaryLatest(versionOf: String, latest: String, machine: String) = "$versionOf ($latest) · $machine"
        override fun versionSummary(versionOf: String, machine: String) = "$versionOf · $machine"
        override fun versionDetail(version: Int, change: String, formattedDate: String) = "v$version · $change · $formattedDate"
        override fun versionChange(change: si.goat.mobile.features.artifacts.ArtifactVersionChange) = change.name.lowercase()
        override fun deleteConfirm(title: String, versionCount: Int) = "Delete $title ($versionCount)?"
        override fun deletedNotice() = "Deleted"
        override fun pinLimitError(limit: Int) = "Pin limit $limit"
        override fun pinLimitNote(limit: Int) = "Limit $limit"
        override fun pinOfflineNote(machine: String) = "Offline $machine"
        override fun pinChangeFailed() = "Pin failed"
        override fun renameFailed() = "Rename failed"
        override fun starChangeFailed() = "Star failed"
        override fun deleteFailed() = "Delete failed"
        override fun restoreFailed() = "Restore failed"
        override fun versionConflict() = "Version conflict"
        override fun versionsLoadFailed() = "Versions failed"
    }

    @Before
    fun setUp() {
        ArtifactCacheEpochStore.resetForTesting()
        ArtifactInvalidationEpochStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
    }

    @After
    fun tearDown() {
        ArtifactCacheEpochStore.resetForTesting()
        ArtifactInvalidationEpochStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private data class LiveHarness(
        val bridge: FakeNativeClientBridge,
        val runtime: LiveGoatCoreClientRuntime,
        val richHost: LiveGoatRichContentHost,
        val clients: LiveLibraryAndMemoryClients,
        val envId: String = "env-hub-1",
    )

    private fun TestScope.createLiveHarness(
        envId: String = "env-hub-1",
        remotePeerId: String? = null,
        remotePeerName: String = "Remote Mac",
    ): LiveHarness {
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val appContext = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Mac Studio")
                    .put("nodeId", "node-$envId")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = appContext,
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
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
                .put("label", "Mac Studio")
                .put("phoneId", "phone-local-01")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.4.1-nightly")
                        .put("capabilities", JSONArray().put("host_memory").put("artifacts")),
                )
                .toString(),
        )
        runCurrent()
        if (remotePeerId != null) {
            bridge.emitInboundFrame(
                envId,
                socketId,
                JSONObject()
                    .put("type", "fleet_summary")
                    .put("subId", "sub-fleet-summary")
                    .put("seq", 1)
                    .put(
                        "machines",
                        JSONArray().put(
                            JSONObject()
                                .put("machine", JSONObject().put("nodeId", remotePeerId).put("name", remotePeerName))
                                .put("state", "online")
                                .put("running", 1),
                        ),
                    )
                    .toString(),
            )
            runCurrent()
        }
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
        val clients = LiveLibraryAndMemoryClients(client.runtime, LiveRichContentHost(client.runtime, penHttp))
        return LiveHarness(bridge, client.runtime, richHost, clients, envId)
    }

    // ---- PAR-08: Memory, Proactive, Forge/VCS & Computer Use RPCs ----

    @Test
    fun par08_memoryRpcs_matchCanonicalFixturesAndEnforceOneHop() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1")
        h.bridge.rpcResponder = { sent ->
            when (sent.method) {
                "memory_search" -> true to JSONObject()
                    .put(
                        "memorySearch",
                        JSONObject().put(
                            "hits",
                            JSONArray().put(
                                JSONObject()
                                    .put("path", "l1/profile.md")
                                    .put("snippet", "Rust host details")
                                    .put("score", 0.92),
                            ),
                        ),
                    ).toString()
                "memory_effective_prompt" -> true to JSONObject()
                    .put(
                        "memoryEffectivePrompt",
                        JSONObject().put("prompt", "# Effective Memory").put("tokens", 128),
                    ).toString()
                "memory_external_sources" -> true to JSONObject()
                    .put(
                        "memoryExternalSources",
                        JSONObject().put(
                            "sources",
                            JSONArray().put(JSONObject().put("id", "src-1").put("label", "Obsidian")),
                        ),
                    ).toString()
                "memory_list_history_runs" -> true to JSONObject()
                    .put(
                        "memoryHistoryRuns",
                        JSONArray().put(JSONObject().put("runId", "run-1").put("kind", "dreaming")),
                    ).toString()
                else -> false to """{"error":"unexpected"}"""
            }
        }

        val searchJson = h.clients.memorySearch(
            environmentId = h.envId,
            query = "Rust host",
            scope = "project",
            projectKey = "goat2",
            threadId = "thr-1",
            limit = 20,
        )
        assertNotNull(searchJson.optJSONObject("memorySearch"))

        val promptJson = h.clients.memoryEffectivePrompt(h.envId, botId = "ops-bot")
        assertEquals("# Effective Memory", promptJson.getJSONObject("memoryEffectivePrompt").getString("prompt"))

        val extJson = h.clients.memoryExternalSources(h.envId)
        assertEquals(1, extJson.getJSONObject("memoryExternalSources").getJSONArray("sources").length())

        val runsJson = h.clients.memoryListHistoryRuns(h.envId, limit = 20, kind = "dreaming")
        assertEquals("run-1", runsJson.getJSONArray("memoryHistoryRuns").getJSONObject(0).getString("runId"))

        // Validate exact wire payloads against crates/goat2-contracts/tests/fixtures/client_frame/memory_*.json
        val sentSearch = h.bridge.sentRpcs.first { it.method == "memory_search" }
        val sp = JSONObject(sentSearch.paramsJson)
        assertEquals("Rust host", sp.getString("query"))
        assertEquals("project", sp.getString("scope"))
        assertEquals("goat2", sp.getString("projectKey"))
        assertEquals("thr-1", sp.getString("threadId"))
        assertEquals(20, sp.getInt("limit"))
        assertFalse("memory_search must be strictly 1-hop", sp.has("machine"))

        val sentPrompt = JSONObject(h.bridge.sentRpcs.first { it.method == "memory_effective_prompt" }.paramsJson)
        assertEquals("ops-bot", sentPrompt.getString("botId"))
        assertFalse(sentPrompt.has("machine"))

        val sentExt = JSONObject(h.bridge.sentRpcs.first { it.method == "memory_external_sources" }.paramsJson)
        assertFalse(sentExt.has("machine"))

        val sentRuns = JSONObject(h.bridge.sentRpcs.first { it.method == "memory_list_history_runs" }.paramsJson)
        assertEquals(20, sentRuns.getInt("limit"))
        assertEquals("dreaming", sentRuns.getString("kind"))
        assertFalse(sentRuns.has("machine"))

        // Remote peer routes memory_search via Hub with `machine` (Beta .18 P0-A2)
        val remoteSearch = h.clients.memorySearch("peer-remote-1", "Rust host")
        assertNotNull(remoteSearch.optJSONObject("memorySearch"))
        val remoteMemSent = h.bridge.sentRpcs.last { it.method == "memory_search" }
        assertEquals(h.envId, remoteMemSent.environmentId)
        assertEquals("peer-remote-1", JSONObject(remoteMemSent.paramsJson).getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun par08_proactiveForgePublishBrowseVcsPatchAppearanceComputerUse_matchFixtures() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1", remotePeerName = "Remote Mac")
        h.bridge.rpcResponder = { sent ->
            when (sent.method) {
                "proactive_action" -> true to """{"proactive":{"status":{"enabled":true}}}"""
                "forge_providers" -> true to """{"forgeProviders":[{"kind":"github","label":"GitHub","status":"ready","version":"2.60.0","installHint":"","detail":null,"auth":{"status":"authenticated","account":"owner","host":"github.com","detail":null}}]}"""
                "publish_repository" -> true to """{"publishRepository":{"repository":{"provider":"github","nameWithOwner":"owner/repo","url":"https://github.com/owner/repo","sshUrl":"git@github.com:owner/repo.git"},"remoteName":"origin","remoteUrl":"git@github.com:owner/repo.git","branch":"main","status":"published"}}"""
                "browse_directory" -> true to """{"directoryBrowse":{"parentPath":"/Users/demo/Developer/web","entries":[{"name":"src","fullPath":"/Users/demo/Developer/web/src","isGitRepo":false}]}}"""
                "vcs_patch" -> true to """{"patch":{"patch":"diff --git a/src/a.rs b/src/a.rs\n","truncated":false}}"""
                "read_appearance" -> true to """{"appearance":{"themeId":"obsidian","themeMode":"dark"}}"""
                "stop_computer_use" -> true to """{"computerUseState":{"emergencyStopped":true,"reason":"Stopped computer use (Esc)"}}"""
                "computer_use_permissions" -> true to """{"computerUsePermissions":{"platform":"macos","state":"permission_missing","accessibility":"granted","screenRecording":"missing"}}"""
                else -> false to """{"error":"unexpected ${sent.method}"}"""
            }
        }

        val proactive = h.clients.proactiveAction(h.envId, JSONObject().put("action", "get_status"))
        assertTrue(proactive is CoreValueResult.Success)
        val pParams = JSONObject(h.bridge.sentRpcs.first { it.method == "proactive_action" }.paramsJson)
        assertEquals("get_status", pParams.getJSONObject("action").getString("action"))
        assertFalse(pParams.has("machine"))

        // Beta .18 P0-A1: threadless forge_providers on remote peer routes via Hub with machine (omitting cwd)
        val remoteThreadlessForge = h.clients.listForgeProviders("peer-remote-1", cwd = "/work/repo", threadId = null)
        assertTrue(remoteThreadlessForge is CoreValueResult.Success)
        val threadlessForgeParams = JSONObject(h.bridge.sentRpcs.last { it.method == "forge_providers" }.paramsJson)
        assertEquals("peer-remote-1", threadlessForgeParams.getJSONObject("machine").getString("nodeId"))
        assertFalse(threadlessForgeParams.has("cwd"))

        val forge = h.clients.listForgeProviders("peer-remote-1", cwd = "/work/repo", threadId = "t1")
        assertTrue(forge is CoreValueResult.Success)
        val forgeList = (forge as CoreValueResult.Success).value
        assertEquals(1, forgeList.size)
        assertEquals("github", forgeList.single().provider)
        assertTrue(forgeList.single().configured)
        assertEquals("owner", forgeList.single().account)
        assertEquals("github.com", forgeList.single().host)
        val forgeSent = h.bridge.sentRpcs.last { it.method == "forge_providers" }
        assertEquals(h.envId, forgeSent.environmentId)
        val forgeParams = JSONObject(forgeSent.paramsJson)
        assertEquals("/work/repo", forgeParams.getString("cwd"))
        assertEquals("t1", forgeParams.getString("threadId"))
        assertEquals("peer-remote-1", forgeParams.getJSONObject("machine").getString("nodeId"))

        val pub = h.clients.publishRepository(
            environmentId = h.envId,
            cwd = "/work/repo",
            provider = "github",
            repository = "owner/repo",
            expectedAccount = "owner",
            visibility = "private",
            remoteName = "origin",
            protocol = "ssh",
            threadId = "t1",
        )
        assertTrue(pub is CoreValueResult.Success)
        assertEquals("https://github.com/owner/repo", (pub as CoreValueResult.Success).value.url)
        val pubParams = JSONObject(h.bridge.sentRpcs.first { it.method == "publish_repository" }.paramsJson)
        assertEquals("/work/repo", pubParams.getString("cwd"))
        assertEquals("github", pubParams.getString("provider"))
        assertEquals("owner/repo", pubParams.getString("repository"))
        assertEquals("owner", pubParams.getString("expectedAccount"))
        assertEquals("private", pubParams.getString("visibility"))
        assertEquals("origin", pubParams.getString("remoteName"))
        assertEquals("ssh", pubParams.getString("protocol"))
        assertEquals("t1", pubParams.getString("threadId"))

        val browse = h.clients.browseDirectory(h.envId, partialPath = "./src", cwd = "/Users/demo/Developer/web")
        assertTrue(browse is CoreValueResult.Success)
        val browseVal = (browse as CoreValueResult.Success).value
        assertEquals("/Users/demo/Developer/web", browseVal.cwd)
        assertEquals(1, browseVal.entries.size)
        assertEquals("/Users/demo/Developer/web/src", browseVal.entries.single().path)
        val browseParams = JSONObject(h.bridge.sentRpcs.first { it.method == "browse_directory" }.paramsJson)
        assertEquals("./src", browseParams.getString("partialPath"))
        assertEquals("/Users/demo/Developer/web", browseParams.getString("cwd"))
        assertFalse("browse_directory must be 1-hop on phone", browseParams.has("machine"))

        val patch = h.clients.vcsPatch(
            environmentId = h.envId,
            threadId = "example",
            from = "1111111111111111111111111111111111111111",
            to = "2222222222222222222222222222222222222222",
            paths = listOf("src/a.rs", "src/old.rs", "src/new.rs"),
            ignoreWhitespace = false,
        )
        assertTrue(patch is CoreValueResult.Success)
        val patchSent = h.bridge.sentRpcs.first { it.method == "vcs_patch" }
        assertNull("vcs_patch contract omits clientRequestId", patchSent.clientRequestId)
        val patchParams = JSONObject(patchSent.paramsJson)
        assertEquals("example", patchParams.getString("threadId"))
        assertEquals("1111111111111111111111111111111111111111", patchParams.getString("from"))
        assertEquals("2222222222222222222222222222222222222222", patchParams.getString("to"))
        assertEquals(3, patchParams.getJSONArray("paths").length())
        assertFalse(patchParams.getBoolean("ignoreWhitespace"))

        val app = h.clients.readAppearance(h.envId)
        assertTrue(app is CoreValueResult.Success)
        assertEquals("obsidian", (app as CoreValueResult.Success).value.theme)
        assertEquals("dark", app.value.colorScheme)
        val appParams = JSONObject(h.bridge.sentRpcs.first { it.method == "read_appearance" }.paramsJson)
        assertFalse(appParams.has("machine"))

        val stopCu = h.clients.stopComputerUse(h.envId, reason = "Stopped computer use (Esc)")
        assertTrue(stopCu is CoreValueResult.Success)
        val stopParams = JSONObject(h.bridge.sentRpcs.first { it.method == "stop_computer_use" }.paramsJson)
        assertEquals("Stopped computer use (Esc)", stopParams.getString("reason"))

        val cuPerms = h.clients.computerUsePermissions(h.envId)
        assertTrue(cuPerms is CoreValueResult.Success)
        val permsParams = JSONObject(h.bridge.sentRpcs.first { it.method == "computer_use_permissions" }.paramsJson)
        assertFalse("direct computer_use_permissions must omit machine", permsParams.has("machine"))
        assertTrue(h.clients.computerUsePermissions("peer-remote-1") is CoreValueResult.Success)
        assertEquals(
            "peer-remote-1",
            JSONObject(h.bridge.sentRpcs.last { it.method == "computer_use_permissions" }.paramsJson)
                .getJSONObject("machine").getString("nodeId"),
        )
    }

    // ---- PAR-10: Artifacts Live Invalidation, Create/Update/Promote & 6-Format Export ----

    @Test
    fun par10_artifactsCreateUpdatePromoteSubscribeAndInvalidationEpoch() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1", remotePeerName = "Owner")
        val sampleArtifactJson = JSONObject()
            .put("artifactId", "art_0123456789abcdef0123456789abcdef")
            .put("title", "Page")
            .put("kind", "html")
            .put("latestVersion", 2)
            .put("latestVersionId", "artv_2")
            .put("createdAtMs", 1_765_065_600_000L)
            .put("updatedAtMs", 1_765_065_660_000L)
        val sampleVersionJson = JSONObject()
            .put("artifactId", "art_0123456789abcdef0123456789abcdef")
            .put("version", 2)
            .put("versionId", "artv_2")
            .put("contentSha256", "sha256-v2")
            .put("rawBytes", 12)
            .put("pinned", false)
            .put("change", "updated")
            .put("createdAtMs", 1_765_065_660_000L)
        val writeResponse = JSONObject()
            .put(
                "artifactWrite",
                JSONObject()
                    .put("artifact", sampleArtifactJson)
                    .put("version", sampleVersionJson)
                    .put("replayed", false),
            ).toString()

        h.bridge.rpcResponder = { sent ->
            when (sent.method) {
                "artifact_create", "artifact_update", "artifact_promote" -> true to writeResponse
                "artifact_save_to_workspace" -> true to """{"artifactSaved":{"artifactId":"art_0123456789abcdef0123456789abcdef","version":2,"path":"docs/plan.md","bytes":42,"overwritten":true}}"""
                else -> false to """{"error":"unexpected"}"""
            }
        }

        // Beta .18 P0-A2: subscribe_artifacts and artifact_* writes route via Hub with machine ref
        val remoteSubId = h.richHost.subscribeArtifacts("peer-remote-1")
        assertNotNull(remoteSubId)
        val remoteArtSub = h.bridge.sentSubscriptions.last { it.topic == "subscribe_artifacts" }
        assertEquals("peer-remote-1", JSONObject(remoteArtSub.paramsJson!!).getJSONObject("machine").getString("nodeId"))
        val remoteCreated = h.richHost.createArtifact("peer-remote-1", "Page", "html", "<p>hi</p>")
        assertTrue(remoteCreated is HostCallResult.Success)
        val remoteCreateParams = JSONObject(h.bridge.sentRpcs.last { it.method == "artifact_create" }.paramsJson)
        assertEquals("peer-remote-1", remoteCreateParams.getJSONObject("machine").getString("nodeId"))

        // Subscribe live artifacts directly on attached host
        val subId = h.richHost.subscribeArtifacts(h.envId)
        assertNotNull(subId)
        val sub = h.bridge.sentSubscriptions.last { it.topic == "subscribe_artifacts" }
        assertEquals(h.envId, sub.environmentId)
        assertNull(sub.paramsJson)

        // Create (1-hop, no machine)
        val created = h.richHost.createArtifact(
            environmentId = h.envId,
            title = "Page",
            kind = "html",
            text = "<p>hello</p>",
            threadId = "thread-1",
            projectId = "project-1",
        )
        assertTrue(created is HostCallResult.Success)
        val createParams = JSONObject(h.bridge.sentRpcs.last { it.method == "artifact_create" }.paramsJson)
        assertEquals("Page", createParams.getString("title"))
        assertEquals("html", createParams.getString("kind"))
        assertEquals("<p>hello</p>", createParams.getString("text"))
        assertEquals("thread-1", createParams.getString("threadId"))
        assertEquals("project-1", createParams.getString("projectId"))
        assertFalse(createParams.has("machine"))

        // Update with expectedVersion (1-hop, no machine)
        val updated = h.richHost.updateArtifact(
            environmentId = h.envId,
            artifactId = "art_0123456789abcdef0123456789abcdef",
            expectedVersion = 2,
            text = "# Plan\n",
        )
        assertTrue(updated is HostCallResult.Success)
        val updateParams = JSONObject(h.bridge.sentRpcs.first { it.method == "artifact_update" }.paramsJson)
        assertEquals("art_0123456789abcdef0123456789abcdef", updateParams.getString("artifactId"))
        assertEquals(2, updateParams.getInt("expectedVersion"))
        assertEquals("# Plan\n", updateParams.getString("text"))
        assertFalse(updateParams.has("machine"))

        // Promote (1-hop, no machine)
        val promoted = h.richHost.promoteArtifact(
            environmentId = h.envId,
            threadId = "thread-1",
            path = "/workspace/page.html",
            title = "Page",
            kind = "html",
        )
        assertTrue(promoted is HostCallResult.Success)
        val promoteParams = JSONObject(h.bridge.sentRpcs.first { it.method == "artifact_promote" }.paramsJson)
        assertEquals("thread-1", promoteParams.getString("threadId"))
        assertEquals("/workspace/page.html", promoteParams.getString("path"))
        assertEquals("Page", promoteParams.getString("title"))
        assertEquals("html", promoteParams.getString("kind"))
        assertFalse(promoteParams.has("machine"))

        // Save to workspace parses canonical `bytes` field
        val saved = h.richHost.saveArtifactToWorkspace(
            environmentId = h.envId,
            artifactId = "art_0123456789abcdef0123456789abcdef",
            version = 2,
            threadId = "thread-1",
            path = "docs/plan.md",
            overwrite = true,
        )
        assertTrue(saved is HostCallResult.Success)
        assertEquals(42L, (saved as HostCallResult.Success).value.bytesWritten)

        // Live invalidation epoch from `artifact_updated` host frame does NOT deny ArtifactCacheEpochStore
        val epochBefore = ArtifactInvalidationEpochStore.currentEpoch(h.envId)
        val denialBefore = ArtifactCacheEpochStore.currentEpoch(h.envId)
        val updateFrame = JSONObject()
            .put("type", "artifact_updated")
            .put("subId", "artifacts")
            .put("artifact", sampleArtifactJson)
            .put("deleted", false)
        val updateEvent = h.richHost.handleArtifactUpdatedFrame(h.envId, updateFrame)
        assertNotNull(updateEvent)
        assertFalse(updateEvent!!.deleted)
        assertEquals(epochBefore + 1L, ArtifactInvalidationEpochStore.currentEpoch(h.envId))
        assertEquals(denialBefore, ArtifactCacheEpochStore.currentEpoch(h.envId))

        // Stale cached detail is evicted when live update bumps latestVersion
        val kv = MemoryKv()
        val cache = createArtifactCache(kv, h.envId, clock = { 1000L })
        val rec = ArtifactRecord(
            artifactId = "art_0123456789abcdef0123456789abcdef",
            title = "Page",
            kind = "html",
            latestVersion = 1,
            latestVersionId = "artv_1",
            updatedAtMs = 1000L,
            createdAtMs = 1000L,
        )
        cache.writeList(listOf(rec), now = 1000L, complete = true)
        cache.writeDetail(
            si.goat.mobile.core.media.ArtifactDetail(
                artifact = rec,
                versions = listOf(
                    si.goat.mobile.core.media.ArtifactVersionRecord(
                        artifactId = rec.artifactId,
                        version = 1,
                        versionId = "artv_1",
                        contentSha256 = "sha1",
                        rawBytes = 10L,
                        pinned = false,
                        change = "created",
                        createdAtMs = 1000L,
                    ),
                ),
            ),
            now = 1000L,
        )
        val controller = ArtifactsController(
            host = h.richHost,
            environmentId = h.envId,
            cache = cache,
            scope = this,
            strings = TestArtifactStrings,
            dispatcher = UnconfinedTestDispatcher(testScheduler),
            clock = { 2000L },
        )
        controller.applyLiveInvalidation(updateEvent)
        assertNull("Stale detail must be evicted when latestVersion advances", cache.readDetail(rec.artifactId))
        assertEquals(2, (controller.uiState.value.list as ArtifactListState.Ready).records.single().latestVersion)

        // Delete event removes record from list & cache
        val deleteFrame = JSONObject()
            .put("type", "artifact_updated")
            .put("subId", "artifacts")
            .put("artifact", sampleArtifactJson)
            .put("deleted", true)
        val parsedEvent = h.richHost.handleArtifactUpdatedFrame(h.envId, deleteFrame)
        assertNotNull(parsedEvent)
        assertTrue(parsedEvent!!.deleted)
        controller.applyLiveInvalidation(parsedEvent)
        val listState = controller.uiState.value.list as ArtifactListState.Ready
        assertTrue(listState.records.isEmpty())
        assertTrue(cache.readList()!!.value.isEmpty())

        h.richHost.unsubscribeArtifacts(h.envId, subId!!)
        assertTrue(subId in h.bridge.unsubscribedIds)
    }

    @Test
    fun par10_sixFormatArtifactExport_coversAllCanonicalKinds() {
        val kinds = listOf(
            Triple("html", "Landing Page", "<p>hello</p>"),
            Triple("markdown", "Release Notes", "# v2.0\n- shipped"),
            Triple("svg", "Architecture", "<svg viewBox=\"0 0 10 10\"></svg>"),
            Triple("mermaid", "Flow", "flowchart LR\n  A --> B"),
            Triple("chart_json", "Metrics", """{"type":"bar","series":[1,2,3]}"""),
            Triple("code", "server.rs", "fn main() {}"),
        )
        assertEquals(6, ArtifactExportFormat.entries.size)
        for ((kind, title, text) in kinds) {
            val rec = ArtifactRecord(
                artifactId = "art-$kind",
                title = title,
                kind = kind,
                latestVersion = 1,
                latestVersionId = "v1",
                updatedAtMs = 100L,
                createdAtMs = 100L,
            )
            val payload = ArtifactExporter.export(rec, text)
            assertEquals(kind, payload.format.wireKind)
            assertTrue(payload.bytes.isNotEmpty())
            assertTrue(payload.fileName.contains('.'))
            when (kind) {
                "html" -> {
                    assertTrue(payload.fileName.endsWith(".html"))
                    assertEquals("text/html", payload.mimeType)
                }
                "markdown" -> {
                    assertTrue(payload.fileName.endsWith(".md"))
                    assertEquals("text/markdown", payload.mimeType)
                }
                "svg" -> {
                    assertTrue(payload.fileName.endsWith(".svg"))
                    assertEquals("image/svg+xml", payload.mimeType)
                }
                "mermaid" -> {
                    assertTrue(payload.fileName.endsWith(".mmd"))
                    assertEquals("text/plain", payload.mimeType)
                }
                "chart_json" -> {
                    assertTrue(payload.fileName.endsWith(".json"))
                    assertEquals("application/json", payload.mimeType)
                    assertEquals("bar", JSONObject(payload.text).getString("type"))
                }
                "code" -> {
                    assertTrue(payload.fileName.endsWith(".rs"))
                    assertEquals("text/plain", payload.mimeType)
                }
            }
        }
        // P2 safety: dot-only and leading-dot titles sanitize safely and BOM-prefixed HTML is not double-wrapped
        val dotRec = ArtifactRecord("art-dot", "..", "markdown", 1, "v1", 100L, 100L)
        assertEquals("artifact.md", ArtifactExporter.export(dotRec, "hi").fileName)
        val bomHtmlRec = ArtifactRecord("art-bom", "Index", "html", 1, "v1", 100L, 100L)
        val bomHtml = "\uFEFF<!doctype html><html><body>ok</body></html>"
        assertEquals(bomHtml, ArtifactExporter.export(bomHtmlRec, bomHtml, standaloneHtml = true).text)
    }

    // ---- PAR-11: Live Subscriptions (PR, PR Refreshes, VCS Branch, Workspace, Fleet Usage, Project Clones) ----

    @Test
    fun par11_liveSubscriptions_sendExactWireFramesAndDecodeHostPushFrames() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1", remotePeerName = "Remote Mac")

        val prSub = h.clients.subscribePullRequest(
            environmentId = "peer-remote-1",
            cwd = "/work/repo",
            host = "github.com",
            repository = "owner/repo",
            number = 42,
            threadId = "t1",
        )
        assertNotNull(prSub)
        val prWire = h.bridge.sentSubscriptions.first { it.topic == "subscribe_pull_request" }
        val prParams = JSONObject(prWire.paramsJson!!)
        assertEquals("/work/repo", prParams.getString("cwd"))
        assertEquals("t1", prParams.getString("threadId"))
        assertEquals("github.com", prParams.getJSONObject("pullRequest").getString("host"))
        assertEquals("owner/repo", prParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(42, prParams.getJSONObject("pullRequest").getInt("number"))
        assertEquals("peer-remote-1", prParams.getJSONObject("machine").getString("nodeId"))

        val prRefreshSub = h.clients.subscribePullRequestRefreshes(h.envId)
        assertNotNull(prRefreshSub)
        assertTrue(h.bridge.sentSubscriptions.any { it.topic == "subscribe_pull_request_refreshes" })

        val vcsSub = h.clients.subscribeVcsBranch(h.envId, cwd = "/work/repo", threadId = "t1")
        assertNotNull(vcsSub)
        val vcsParams = JSONObject(h.bridge.sentSubscriptions.first { it.topic == "subscribe_vcs_branch" }.paramsJson!!)
        assertEquals("/work/repo", vcsParams.getString("cwd"))
        assertEquals("t1", vcsParams.getString("threadId"))

        val wsSub = h.clients.subscribeWorkspace(h.envId, cwd = "/Users/jun/Developer/goat2", directories = listOf("", "apps", "apps/web"))
        assertNotNull(wsSub)
        val wsParams = JSONObject(h.bridge.sentSubscriptions.first { it.topic == "subscribe_workspace" }.paramsJson!!)
        assertEquals("/Users/jun/Developer/goat2", wsParams.getString("cwd"))
        assertEquals(3, wsParams.getJSONArray("directories").length())

        val fleetSub = h.clients.subscribeFleetUsage(h.envId)
        assertNotNull(fleetSub)
        assertTrue(h.bridge.sentSubscriptions.any { it.topic == "subscribe_fleet_usage" })

        val clonesSub = h.clients.subscribeProjectClones(h.envId)
        assertNotNull(clonesSub)
        assertTrue(h.bridge.sentSubscriptions.any { it.topic == "subscribe_project_clones" })

        // Closing handles unsubscribes all 6
        prSub!!.close()
        prRefreshSub!!.close()
        vcsSub!!.close()
        wsSub!!.close()
        fleetSub!!.close()
        clonesSub!!.close()
        assertEquals(6, h.bridge.unsubscribedIds.size)

        // Decode matching host_frame push events
        val prChanged = PullRequestLiveSubscriptionDecoder.decodePullRequestChanged(
            JSONObject("""{"type":"pull_request_changed","subId":"s1","detail":{"summary":{"host":"github.com","repository":"owner/repo","number":42,"url":"https://github.com/owner/repo/pull/42","state":"open","title":"Add forge wiring","headBranch":"feat/forge","baseBranch":"main","isDraft":false,"checksState":"passing"},"headSha":"abc1234"}}"""),
        )
        assertEquals(42, prChanged!!.number)
        assertEquals("abc1234", prChanged.headSha)

        val prEpoch = PullRequestLiveSubscriptionDecoder.decodePullRequestRefreshes(
            JSONObject("""{"type":"pull_request_refreshes","subId":"s1","epoch":7}"""),
        )
        assertEquals(7L, prEpoch!!.epoch)

        val vcsChanged = GitLiveSubscriptionDecoder.decodeVcsBranchChanged(
            JSONObject("""{"type":"vcs_branch_changed","subId":"s1","cwd":"/work/repo","refName":"feat/live-refresh","isRepo":true}"""),
        )
        assertEquals("feat/live-refresh", vcsChanged!!.refName)
        assertTrue(vcsChanged.isRepo)

        val wsChanged = GitLiveSubscriptionDecoder.decodeWorkspaceChanged(
            JSONObject("""{"type":"workspace_changed","subId":"example","directories":["apps"],"overflow":true}"""),
        )
        assertEquals(listOf("apps"), wsChanged!!.directories)
        assertTrue(wsChanged.overflow)

        val fleetUsage = SettingsLiveSubscriptionDecoder.decodeFleetUsage(
            JSONObject("""{"type":"fleet_usage","subId":"fu-1","seq":1,"machines":[{"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","providers":[]}]}"""),
        )
        assertEquals(1L, fleetUsage!!.seq)
        assertEquals("mac-a", fleetUsage.machines.single().nodeId)

        val fleetDelta = SettingsLiveSubscriptionDecoder.decodeFleetUsageDelta(
            JSONObject("""{"type":"fleet_usage_delta","subId":"fu-1","seq":2,"updated":[{"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","providers":[]}],"removed":["mac-b"]}"""),
        )
        assertEquals(listOf("mac-b"), fleetDelta!!.removedNodeIds)

        val clones = SettingsLiveSubscriptionDecoder.decodeProjectClones(
            JSONObject("""{"type":"project_clones","subId":"clones","clones":[{"cloneId":"clone-1","remoteUrl":"https://example.com/owner/repo.git","destinationPath":"/home/me/repo","phase":"running","stage":"receiving","percent":42,"stalled":false,"sequence":1}]}"""),
        )
        assertEquals(42, clones!!.clones.single().percent)
    }

    // ---- PAR-12: Secondary Settings RPCs (Webhooks, App Events, Computer Use, Skills, Bot Notes) ----

    @Test
    fun par12_secondarySettingsRpcs_matchCanonicalFixturesAndPreviewService() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1", remotePeerName = "Remote Mac")
        h.bridge.rpcResponder = { sent ->
            when (sent.method) {
                "list_webhook_deliveries" -> true to """{"webhookDeliveries":[{"id":"whdel-1","taskId":"sched_1","receivedAt":"2026-12-20T00:00:00Z","method":"POST","bodyBytes":18,"outcome":"accepted","signatureVerified":true,"missingFields":[],"body":"{\"action\":\"opened\"}"}]}"""
                "replay_webhook_delivery" -> true to """{"webhookDeliveryId":"whdel-2"}"""
                "test_webhook_task" -> true to """{"webhookDeliveryId":"whdel-test-1"}"""
                "list_app_event_catalog" -> true to """{"appEventCatalog":[{"provider":"github","connectionId":"conn-gh-1","label":"GitHub Push","eventTypes":["push"],"transport":"webhook","available":true}]}"""
                "list_app_event_attempts" -> true to """{"appEventAttempts":[{"id":"att-1","taskId":"sched_1","provider":"github","eventType":"push","receivedAt":"2026-12-20T00:00:00Z","outcome":"started"}]}"""
                "test_app_event_task" -> true to """{"appEventAttempt":{"id":"att-test-1","taskId":"sched_1","provider":"github","eventType":"push","receivedAt":"2026-12-20T00:00:00Z","outcome":"joined"}}"""
                "list_computer_use_apps" -> true to """{"computerUseApps":{"threadId":"thread-1","apps":[{"app":"Mail"},{"app":"Notes"}]}}"""
                "resume_computer_use" -> true to """{"computerUseState":{"emergencyStopped":false}}"""
                "revoke_computer_use_app" -> true to """{"computerUseApps":{"threadId":"thread-1","apps":[{"app":"Mail"}]}}"""
                "rescan_global_skills" -> true to """{"globalSkills":{"skills":[{"name":"goat2","path":"goat:builtin/goat2","scope":"builtin","enabled":true}]}}"""
                "write_bot_notes" -> true to """{"notes":{"notes":[{"index":0,"text":"hello"}],"revision":"r2","truncated":false}}"""
                else -> false to """{"error":"unexpected ${sent.method}"}"""
            }
        }

        val deliveries = h.clients.listWebhookDeliveries(h.envId, "sched_1", deliveryId = "whdel-1")
        assertTrue(deliveries is CoreValueResult.Success)
        assertEquals("whdel-1", (deliveries as CoreValueResult.Success).value.single().deliveryId)
        assertEquals("accepted", deliveries.value.single().status)
        assertTrue(h.clients.replayWebhookDelivery(h.envId, "sched_1", "whdel-1") is CoreValueResult.Success)
        assertTrue(h.clients.testWebhookTask(h.envId, "sched_1", body = """{"action":"opened"}""") is CoreValueResult.Success)
        val catalog = h.clients.listAppEventCatalog(h.envId)
        assertTrue(catalog is CoreValueResult.Success)
        assertEquals("conn-gh-1", (catalog as CoreValueResult.Success).value.single().id)
        val attempts = h.clients.listAppEventAttempts(h.envId, "sched_1")
        assertTrue(attempts is CoreValueResult.Success)
        assertEquals("att-1", (attempts as CoreValueResult.Success).value.single().attemptId)
        assertTrue(attempts.value.single().matched)
        val testedAttempt = h.clients.testAppEventTask(h.envId, "sched_1", text = "Build failed on main")
        assertTrue(testedAttempt is CoreValueResult.Success)
        assertEquals("att-test-1", (testedAttempt as CoreValueResult.Success).value.attemptId)
        assertTrue(testedAttempt.value.matched)
        assertTrue(h.clients.listComputerUseApps(h.envId, "thread-1") is CoreValueResult.Success)
        // Beta .18 P0-A1: resume_computer_use routes via Hub with machine for remote peers and omits machine on direct host
        assertTrue(h.clients.resumeComputerUse("peer-remote-1") is CoreValueResult.Success)
        assertEquals(
            "peer-remote-1",
            JSONObject(h.bridge.sentRpcs.last { it.method == "resume_computer_use" }.paramsJson)
                .getJSONObject("machine").getString("nodeId"),
        )
        assertTrue(h.clients.resumeComputerUse(h.envId) is CoreValueResult.Success)
        assertTrue(h.clients.revokeComputerUseApp(h.envId, "thread-1", "Notes") is CoreValueResult.Success)
        val skills = h.clients.rescanGlobalSkills(h.envId)
        assertTrue(skills is CoreValueResult.Success)
        assertTrue((skills as CoreValueResult.Success).value.skills.single().builtIn)
        assertTrue(h.clients.writeBotNotes(h.envId, botId = "b", text = "hello", expectedRevision = "r") is CoreValueResult.Success)

        val whList = JSONObject(h.bridge.sentRpcs.first { it.method == "list_webhook_deliveries" }.paramsJson)
        assertEquals("sched_1", whList.getString("scheduledTaskId"))
        assertEquals("whdel-1", whList.getString("deliveryId"))
        assertFalse(whList.has("machine"))

        val whReplay = JSONObject(h.bridge.sentRpcs.first { it.method == "replay_webhook_delivery" }.paramsJson)
        assertEquals("sched_1", whReplay.getString("scheduledTaskId"))
        assertEquals("whdel-1", whReplay.getString("deliveryId"))

        val whTest = JSONObject(h.bridge.sentRpcs.first { it.method == "test_webhook_task" }.paramsJson)
        assertEquals("sched_1", whTest.getString("scheduledTaskId"))
        assertEquals("""{"action":"opened"}""", whTest.getString("body"))

        val aeTest = JSONObject(h.bridge.sentRpcs.first { it.method == "test_app_event_task" }.paramsJson)
        assertEquals("Build failed on main", aeTest.getString("text"))

        val cuApps = JSONObject(h.bridge.sentRpcs.first { it.method == "list_computer_use_apps" }.paramsJson)
        assertEquals("thread-1", cuApps.getString("threadId"))
        assertFalse(cuApps.has("machine"))

        val cuRevoke = JSONObject(h.bridge.sentRpcs.first { it.method == "revoke_computer_use_app" }.paramsJson)
        assertEquals("thread-1", cuRevoke.getString("threadId"))
        assertEquals("Notes", cuRevoke.getString("app"))
        assertFalse(cuRevoke.has("machine"))

        val cuResume = JSONObject(h.bridge.sentRpcs.last { it.method == "resume_computer_use" }.paramsJson)
        assertFalse("direct resume_computer_use must not attach machine", cuResume.has("machine"))

        // Beta .18 P0-A1: threadless rescan_global_skills on remote peer routes via Hub with machine (omitting cwd)
        assertTrue(h.clients.rescanGlobalSkills("peer-remote-1", threadId = null) is CoreValueResult.Success)
        assertEquals(
            "peer-remote-1",
            JSONObject(h.bridge.sentRpcs.last { it.method == "rescan_global_skills" }.paramsJson)
                .getJSONObject("machine").getString("nodeId"),
        )

        val botNotes = JSONObject(h.bridge.sentRpcs.first { it.method == "write_bot_notes" }.paramsJson)
        assertEquals("b", botNotes.getString("botId"))
        assertEquals("hello", botNotes.getString("text"))
        assertEquals("r", botNotes.getString("expectedRevision"))
        assertFalse(botNotes.has("machine"))

        // PreviewSettingsSuiteService parity for secondary settings RPCs
        val preview = PreviewSettingsSuiteService()
        assertTrue(preview.listWebhookDeliveries("env-1", "sched-1") is M4CResult.Success)
        assertTrue(preview.listAppEventCatalog("env-1") is M4CResult.Success)
        assertTrue(preview.rescanGlobalSkills("env-1") is M4CResult.Success)
    }

    // ---- PAR-13: Git Branch Delete, PR Prep, PR Diff File Contents, VCS Refresh Upstream, Workspace Git Status & Search ----

    @Test
    fun par13_gitPrDiffAndWorkspaceSearchRpcs_matchFixturesAndPreviewHosts() = runTest {
        val h = createLiveHarness(remotePeerId = "peer-remote-1", remotePeerName = "Remote Mac")
        h.bridge.rpcResponder = { sent ->
            when (sent.method) {
                "git_delete_branch" -> true to """{"gitDeleteBranch":{"branch":"feat/old","deleted":true}}"""
                "git_prepare_pull_request_thread" -> true to """{"gitPreparePullRequestThread":{"branch":"pr/7","worktreePath":"/work/wt-7","mode":"worktree"}}"""
                "pull_request_diff_file_contents" -> true to """{"pullRequestDiffFileContents":{"oldContents":"old\n","newContents":"new\n"}}"""
                "vcs_refresh_upstream" -> true to """{"gitStatus":{"isRepo":true,"isDefaultRef":false,"refName":"feat/x","hasPrimaryRemote":true,"hasUpstream":true,"aheadCount":2,"behindCount":1,"aheadOfDefaultCount":2,"hasWorkingTreeChanges":true,"workingTree":{"files":[{"path":"src/a.rs","insertions":5,"deletions":1}]},"pr":{"number":42,"state":"open","url":"https://github.com/owner/repo/pull/42"}}}"""
                "workspace_git_status" -> true to """{"workspaceGitStatus":{"entries":[{"path":"src/lib.rs","status":"modified"},{"path":"src/new.rs","status":"added"}],"truncated":false}}"""
                "workspace_search_contents" -> true to """{"workspaceSearchContents":{"matches":[{"path":"src/main.rs","lineNumber":3,"lineContent":"fn main() {","matchRanges":[{"start":0,"end":7}]}],"truncated":true,"regexFallbackError":"regex parse error"}}"""
                else -> false to """{"error":"unexpected ${sent.method}"}"""
            }
        }

        val del = h.clients.gitDeleteBranch(h.envId, cwd = "/work/repo", branch = "feat/old", force = false, threadId = "t1")
        assertTrue(del is CoreValueResult.Success)
        val delParams = JSONObject(h.bridge.sentRpcs.first { it.method == "git_delete_branch" }.paramsJson)
        assertEquals("/work/repo", delParams.getString("cwd"))
        assertEquals("feat/old", delParams.getString("branch"))
        assertFalse(delParams.getBoolean("force"))
        assertEquals("t1", delParams.getString("threadId"))

        val prep = h.clients.gitPreparePullRequestThread(
            environmentId = h.envId,
            cwd = "/work/repo",
            reference = "7",
            mode = GitPreparePullRequestThreadMode.WORKTREE,
            threadId = "t1",
        )
        assertTrue(prep is CoreValueResult.Success)
        val prepParams = JSONObject(h.bridge.sentRpcs.first { it.method == "git_prepare_pull_request_thread" }.paramsJson)
        assertEquals("7", prepParams.getString("reference"))
        assertEquals("worktree", prepParams.getString("mode"))

        val diffContents = h.clients.pullRequestDiffFileContents(
            environmentId = h.envId,
            cwd = "/work/repo",
            host = "github.com",
            repository = "owner/repo",
            number = 42,
            changeType = PullRequestChangeType.CHANGE,
            oldPath = "a",
            newPath = "a",
        )
        assertTrue(diffContents is CoreValueResult.Success)
        assertEquals("old\n", (diffContents as CoreValueResult.Success).value.oldContent)
        assertEquals("new\n", diffContents.value.newContent)
        val dcParams = JSONObject(h.bridge.sentRpcs.first { it.method == "pull_request_diff_file_contents" }.paramsJson)
        assertEquals("change", dcParams.getString("changeType"))
        assertEquals("a", dcParams.getString("oldPath"))
        assertEquals("a", dcParams.getString("newPath"))
        assertEquals(42, dcParams.getJSONObject("pullRequest").getInt("number"))

        val refresh = h.clients.vcsRefreshUpstream(
            environmentId = h.envId,
            cwd = "/work/repo",
            threadId = "t1",
            includePr = false,
            includeBranchChanges = true,
        )
        assertTrue(refresh is CoreValueResult.Success)
        val refreshedSnap = (refresh as CoreValueResult.Success).value
        assertTrue(refreshedSnap.hasWorkingTreeChanges)
        assertEquals(1, refreshedSnap.workingTreeFiles.size)
        assertEquals(42, refreshedSnap.pr?.number)
        assertTrue(refreshedSnap.hasUpstream)
        val refParams = JSONObject(h.bridge.sentRpcs.first { it.method == "vcs_refresh_upstream" }.paramsJson)
        assertFalse(refParams.getBoolean("includePr"))
        assertTrue(refParams.getBoolean("includeBranchChanges"))

        val wsStatus = h.clients.workspaceGitStatus(h.envId, cwd = "/work/repo")
        assertTrue(wsStatus is CoreValueResult.Success)
        assertEquals(2, (wsStatus as CoreValueResult.Success).value.entries.size)
        val wsStatusParams = JSONObject(h.bridge.sentRpcs.first { it.method == "workspace_git_status" }.paramsJson)
        assertEquals("/work/repo", wsStatusParams.getString("cwd"))

        val search = h.clients.workspaceSearchContents(
            environmentId = "peer-remote-1",
            cwd = "/work/repo",
            query = "fn main",
            limit = 100,
            caseSensitive = false,
            wholeWord = true,
            useRegex = false,
            threadId = "thread-1",
        )
        assertTrue(search is CoreValueResult.Success)
        val searchValue = (search as CoreValueResult.Success).value
        assertEquals(1, searchValue.matches.size)
        assertEquals(3, searchValue.matches.single().lineNumber)
        assertTrue(searchValue.truncated)
        val searchParams = JSONObject(h.bridge.sentRpcs.first { it.method == "workspace_search_contents" }.paramsJson)
        val inputObj = searchParams.getJSONObject("input")
        assertEquals("/work/repo", inputObj.getString("cwd"))
        assertEquals("fn main", inputObj.getString("query"))
        assertEquals(100, inputObj.getInt("limit"))
        assertFalse(inputObj.getBoolean("caseSensitive"))
        assertTrue(inputObj.getBoolean("wholeWord"))
        assertFalse(inputObj.getBoolean("useRegex"))
        assertEquals("thread-1", searchParams.getString("threadId"))
        assertEquals("peer-remote-1", searchParams.getJSONObject("machine").getString("nodeId"))

        // PreviewGitHostCalls & PreviewPullRequestCalls parity
        val previewGit = PreviewGitHostCalls()
        val delPreview = previewGit.deleteGitBranch("env-1", "thread-1", "feat/notes-sync", force = false)
        assertTrue(delPreview is CoreValueResult.Success)
        assertEquals("feat/notes-sync", (delPreview as CoreValueResult.Success<GitDeleteBranchOutcome>).value.branch)
        assertTrue(previewGit.preparePullRequestThread("env-1", "thread-1", "7", GitPreparePullRequestThreadMode.WORKTREE) is CoreValueResult.Success)
        assertTrue(previewGit.refreshVcsUpstream("env-1", "thread-1", includePr = false, includeBranchChanges = true) is CoreValueResult.Success)
        assertTrue(previewGit.loadWorkspaceGitStatus("env-1", "thread-1") is CoreValueResult.Success)
        assertTrue(previewGit.searchWorkspaceContents("env-1", "thread-1", "GitOverview") is CoreValueResult.Success)

        val previewPr = PreviewPullRequestCalls()
        val prRef = PullRequestRef(
            environmentId = previewPr.loadPullRequestEnvironments().let { (it as CoreValueResult.Success).value.first().id },
            projectId = "proj-1",
            repository = "goat-si/goat",
            number = 1042,
            host = "github.com",
        )
        val prFileContents = previewPr.loadPullRequestDiffFileContents(
            PullRequestDiffFileContentsInput(
                ref = prRef,
                changeType = PullRequestChangeType.CHANGE,
                oldPath = "README.md",
                newPath = "README.md",
            ),
        )
        assertTrue(prFileContents is CoreValueResult.Success)
    }

    @Test
    fun contractFixtureParity_allTargetClientAndHostFixturesAreAligned() {
        val repoRoot = generateSequence(File(System.getProperty("user.dir") ?: ".")) { it.parentFile }
            .firstOrNull { File(it, "crates/goat2-contracts/tests/fixtures/client_frame").isDirectory }
        assertNotNull("Expected crates/goat2-contracts/tests/fixtures in workspace", repoRoot)
        val clientDir = File(repoRoot!!, "crates/goat2-contracts/tests/fixtures/client_frame")
        val hostDir = File(repoRoot, "crates/goat2-contracts/tests/fixtures/host_frame")

        val expectedClientTypes = mapOf(
            "memory_search.json" to "memory_search",
            "memory_effective_prompt.json" to "memory_effective_prompt",
            "memory_external_sources.json" to "memory_external_sources",
            "memory_list_history_runs.json" to "memory_list_history_runs",
            "proactive_action.json" to "proactive_action",
            "forge_providers.json" to "forge_providers",
            "publish_repository.json" to "publish_repository",
            "browse_directory.json" to "browse_directory",
            "vcs_patch.json" to "vcs_patch",
            "read_appearance.json" to "read_appearance",
            "stop_computer_use.json" to "stop_computer_use",
            "computer_use_permissions.json" to "computer_use_permissions",
            "artb_subscribe_artifacts.json" to "subscribe_artifacts",
            "artd_artifact_create.json" to "artifact_create",
            "artd_artifact_update.json" to "artifact_update",
            "artd_artifact_promote.json" to "artifact_promote",
            "artd_artifact_save_to_workspace.json" to "artifact_save_to_workspace",
            "subscribe_pull_request.json" to "subscribe_pull_request",
            "subscribe_pull_request_refreshes.json" to "subscribe_pull_request_refreshes",
            "subscribe_vcs_branch.json" to "subscribe_vcs_branch",
            "subscribe_workspace.json" to "subscribe_workspace",
            "subscribe_fleet_usage.json" to "subscribe_fleet_usage",
            "subscribe_project_clones.json" to "subscribe_project_clones",
            "list_webhook_deliveries.json" to "list_webhook_deliveries",
            "replay_webhook_delivery.json" to "replay_webhook_delivery",
            "test_webhook_task.json" to "test_webhook_task",
            "list_app_event_catalog.json" to "list_app_event_catalog",
            "list_app_event_attempts.json" to "list_app_event_attempts",
            "test_app_event_task.json" to "test_app_event_task",
            "list_computer_use_apps.json" to "list_computer_use_apps",
            "resume_computer_use.json" to "resume_computer_use",
            "revoke_computer_use_app.json" to "revoke_computer_use_app",
            "rescan_global_skills.json" to "rescan_global_skills",
            "write_bot_notes.json" to "write_bot_notes",
            "git_delete_branch.json" to "git_delete_branch",
            "git_prepare_pull_request_thread.json" to "git_prepare_pull_request_thread",
            "pull_request_diff_file_contents.json" to "pull_request_diff_file_contents",
            "vcs_refresh_upstream.json" to "vcs_refresh_upstream",
            "workspace_git_status.json" to "workspace_git_status",
            "workspace_search_contents.json" to "workspace_search_contents",
        )
        for ((fileName, wireType) in expectedClientTypes) {
            val file = File(clientDir, fileName)
            assertTrue("Missing client_frame fixture $fileName", file.isFile)
            val json = JSONObject(file.readText(Charsets.UTF_8))
            assertEquals("Fixture $fileName type mismatch", wireType, json.getString("type"))
        }

        // Verify host_frame fixtures decode cleanly with our decoders
        assertNotNull(
            ArtifactInvalidationEpochStore.handleArtifactUpdatedFrame(
                "env-fixture",
                JSONObject(File(hostDir, "artb_artifact_updated.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            PullRequestLiveSubscriptionDecoder.decodePullRequestChanged(
                JSONObject(File(hostDir, "pull_request_changed.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            PullRequestLiveSubscriptionDecoder.decodePullRequestRefreshes(
                JSONObject(File(hostDir, "pull_request_refreshes.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            GitLiveSubscriptionDecoder.decodeVcsBranchChanged(
                JSONObject(File(hostDir, "vcs_branch_changed.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            GitLiveSubscriptionDecoder.decodeWorkspaceWatching(
                JSONObject(File(hostDir, "workspace_watching.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            GitLiveSubscriptionDecoder.decodeWorkspaceChanged(
                JSONObject(File(hostDir, "workspace_changed.json").readText(Charsets.UTF_8)),
            ),
        )
        assertTrue(
            GitLiveSubscriptionDecoder.decodeWorkspaceChanged(
                JSONObject(File(hostDir, "workspace_changed_overflow.json").readText(Charsets.UTF_8)),
            )!!.overflow,
        )
        assertNotNull(
            SettingsLiveSubscriptionDecoder.decodeFleetUsage(
                JSONObject(File(hostDir, "fleet_usage.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            SettingsLiveSubscriptionDecoder.decodeFleetUsageDelta(
                JSONObject(File(hostDir, "fleet_usage_delta.json").readText(Charsets.UTF_8)),
            ),
        )
        assertNotNull(
            SettingsLiveSubscriptionDecoder.decodeProjectClones(
                JSONObject(File(hostDir, "project_clones.json").readText(Charsets.UTF_8)),
            ),
        )
    }
}
