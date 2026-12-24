package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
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
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitStackedAction
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxUndoClock
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.app.CutoverMigrationState

/**
 * Red-first contract suite for Android TF4-C:
 * 1. All 6 missing core live interfaces on [LiveGoatCoreClient] and [CutoverGatedGoatCoreClient].
 * 2. Runtime subscription & connection hygiene (`includeRemote`, `subscribe_settings`,
 *    `subscribe_fleet_summary`, direct-only zero-relay dial, reconnect cursor resume, zombie probe).
 * 3. Inbox queue fixes (`responseCapability = LIVE`, `questions`, kind classification for
 *    `handoff`/`secret`/`signin`/`resend`, `openInboxSecret`, remote `machine` routing).
 * 4. Systemic `CommandValue` & direct `HostFrame` unwrap sweep matching `crates/goat2-contracts`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF4AndroidInterfacesInboxCommandValueTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean {
            map.remove(key)
            return true
        }
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private fun attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-hub-1",
        secretStore: SecureSecretStore? = null,
        clockMs: () -> Long = { 1_750_000_000_000L },
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = dispatcher,
            clockMs = clockMs,
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = "pen-$envId-1",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            "pen-$envId-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .put(
                    "hello",
                    JSONObject().put(
                        "capabilities",
                        JSONArray()
                            .put("host_memory")
                            .put("secret_requests")
                            .put("fleet_thread_pages/1"),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            "pen-$envId-1",
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "proj-goat")
                            .put("title", "goat")
                            .put("workspaceRoot", "/Users/jun/Developer/goat"),
                    ),
                )
                .toString(),
        )
        return client
    }

    // ---- Pillar 1: All 6 Missing Core Live Interfaces ----

    @Test
    fun liveAndCutoverGatedClientsImplementAllSixCoreInterfaces() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live: GoatCoreClient = attachLiveClient(bridge, dispatcher)
        runCurrent()

        assertTrue("LiveGoatCoreClient must implement ThreadsListClient", live is ThreadsListClient)
        assertTrue("LiveGoatCoreClient must implement FleetHubClient", live is FleetHubClient)
        assertTrue("LiveGoatCoreClient must implement GoatLibraryClient", live is GoatLibraryClient)
        assertTrue("LiveGoatCoreClient must implement GoatMemoryClient", live is GoatMemoryClient)
        assertTrue("LiveGoatCoreClient must implement GoatBotLibraryClient", live is GoatBotLibraryClient)
        assertTrue("LiveGoatCoreClient must implement GoatRemoteMachinesSource", live is GoatRemoteMachinesSource)

        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val gated: GoatCoreClient = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = { PreviewGoatCoreClient() },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        assertTrue("CutoverGatedGoatCoreClient must implement ThreadsListClient", gated is ThreadsListClient)
        assertTrue("CutoverGatedGoatCoreClient must implement FleetHubClient", gated is FleetHubClient)
        assertTrue("CutoverGatedGoatCoreClient must implement GoatLibraryClient", gated is GoatLibraryClient)
        assertTrue("CutoverGatedGoatCoreClient must implement GoatMemoryClient", gated is GoatMemoryClient)
        assertTrue("CutoverGatedGoatCoreClient must implement GoatBotLibraryClient", gated is GoatBotLibraryClient)
        assertTrue("CutoverGatedGoatCoreClient must implement GoatRemoteMachinesSource", gated is GoatRemoteMachinesSource)

        // While gated: fail closed on write/read calls
        assertTrue((gated as FleetHubClient).setFleetHub("host-mac-lan") is CoreActionResult.Unavailable)
        assertTrue((gated as ThreadsListClient).markThreadsRead(listOf("t1"), 1L) is CoreActionResult.Unavailable)

        // After cutover settles: delegates to underlying
        cutoverState.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        assertEquals(CoreActionResult.Accepted, (gated as FleetHubClient).setFleetHub("host-mac-lan"))
        assertTrue((gated as GoatLibraryClient).libraryProjects.value.isNotEmpty())
        assertTrue((gated as GoatRemoteMachinesSource).remoteMachines.value.isNotEmpty())
        assertTrue((gated as GoatMemoryClient).memoryListFiles("host-mac-lan").isNotEmpty())
        assertTrue((gated as GoatBotLibraryClient).listBotLibraryFiles("host-mac-lan").files.isNotEmpty())
    }

    private fun hubSecretStore() = InMemorySecretStore().apply {
        putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", "env-hub-1")
                    .put("label", "Mac Studio")
                    .put("nodeId", "node-hub-1")
                    .put("remoteNoisePubB64", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                    .put("deviceId", "dev-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
    }

    /** mark_read_many: one command for all threads of the host, a missing thread fails alone, an older machine gets single marks. */
    @Test
    fun markThreadsReadSendsOneBatchReportsPartialFailureAndFallsBackToSingleMarks() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher, secretStore = hubSecretStore())
        runCurrent()
        val ids = (1..600).map { "env-hub-1::t-$it" }
        fun marks(method: String) = bridge.sentRpcs.filter { it.method == method }
        fun entries(paramsJson: String) = JSONObject(paramsJson).getJSONArray("entries")
        bridge.rpcResponder = { rpc ->
            true to if (rpc.method == "mark_read_many") """{"markReadMany":{"failed":[]}}""" else "{}"
        }

        // The host has not said it takes the batch: single marks.
        assertEquals(CoreActionResult.Accepted, live.markThreadsRead(ids.take(3), 1L))
        assertEquals(3, marks("mark_read").size)
        assertEquals(0, marks("mark_read_many").size)

        bridge.emitInboundFrame("env-hub-1", "pen-env-hub-1-1", """{"type":"host_status","markReadMany":true}""")
        runCurrent()
        bridge.sentRpcs.clear()
        assertEquals(CoreActionResult.Accepted, live.markThreadsRead(ids, 1L))
        assertEquals(listOf(500, 100), marks("mark_read_many").map { entries(it.paramsJson).length() })
        assertEquals("t-1", entries(marks("mark_read_many").first().paramsJson).getJSONObject(0).getString("threadId"))
        assertEquals(0, marks("mark_read").size)

        // One thread is gone: only that one is reported.
        bridge.rpcResponder = { true to """{"markReadMany":{"failed":[{"threadId":"t-2","code":"not_found","reason":"thread_not_found"}]}}""" }
        val partial = live.markThreadsRead(ids.take(3), 1L) as CoreActionResult.Rejected
        assertEquals(setOf("env-hub-1::t-2"), partial.failedThreadIds)

        // An answer without the per-thread result marks nothing.
        bridge.rpcResponder = { true to "{}" }
        val unknown = live.markThreadsRead(ids.take(3), 1L) as CoreActionResult.Rejected
        assertNull(unknown.failedThreadIds)

        // An older machine refuses the batch (the native client passes the code on, never the reason): single marks now,
        // and no further batch there.
        bridge.sentRpcs.clear()
        bridge.rpcErrorCode = "failed_precondition"
        bridge.rpcResponder = { rpc -> (rpc.method == "mark_read") to "{}" }
        assertEquals(CoreActionResult.Accepted, live.markThreadsRead(ids.take(3), 1L))
        assertEquals(CoreActionResult.Accepted, live.markThreadsRead(ids.take(3), 1L))
        assertEquals(1, marks("mark_read_many").size)
        assertEquals(6, marks("mark_read").size)
    }

    @Test
    fun liveThreadsListFleetHubLibraryMemoryBotLibraryAndRemoteMachinesWorkEndToEnd() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "memory_list_files" -> true to JSONObject().put(
                    "memoryFiles",
                    JSONArray().put(
                        JSONObject()
                            .put("path", "MEMORY.md")
                            .put("bytes", 128L)
                            .put("hasConflict", false)
                            .put("title", "Core Memory")
                            .put("summary", "Pinned facts"),
                    ),
                ).toString()
                "memory_read_file" -> true to JSONObject().put(
                    "memoryFile",
                    JSONObject()
                        .put("path", "MEMORY.md")
                        .put("content", "# Memory\nHello")
                        .put("bytes", 14L),
                ).toString()
                "list_bot_notes" -> true to JSONObject().put(
                    "notes",
                    JSONObject()
                        .put("revision", "rev-1")
                        .put("truncated", false)
                        .put(
                            "notes",
                            JSONArray().put(
                                JSONObject()
                                    .put("index", 0)
                                    .put("text", "Remember Android TF4-C")
                                    .put("date", "2026-12-20"),
                            ),
                        ),
                ).toString()
                "artifact_list" -> true to JSONObject().put(
                    "artifactList",
                    JSONObject().put(
                        "artifacts",
                        JSONArray().put(
                            JSONObject()
                                .put("artifactId", "art-1")
                                .put("title", "reports/summary.md")
                                .put("kind", "markdown")
                                .put("latestVersion", 2)
                                .put("updatedAtMs", 1_750_000_000_000L),
                        ),
                    ),
                ).toString()
                "artifact_read_text" -> true to JSONObject().put(
                    "artifactText",
                    JSONObject()
                        .put("artifact", JSONObject().put("artifactId", "art-1").put("title", "reports/summary.md").put("kind", "markdown"))
                        .put("version", JSONObject().put("artifactId", "art-1").put("version", 2))
                        .put("text", "# Summary"),
                ).toString()
                "search_threads" -> true to JSONObject().put(
                    "searchThreads",
                    JSONObject()
                        .put(
                            "matches",
                            JSONArray().put(
                                JSONObject()
                                    .put("threadId", "thr-settled")
                                    .put("title", "Settled task")
                                    .put("source", "assistant")
                                    .put("snippet", "wrapped match"),
                            ),
                        )
                        .put("total", 1)
                        .put("hasMore", false),
                ).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val secretStore = InMemorySecretStore().apply {
            putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray().put(
                    JSONObject()
                        .put("environmentId", "env-hub-1")
                        .put("label", "Mac Studio")
                        .put("nodeId", "node-hub-1")
                        .put("remoteNoisePubB64", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                        .put("deviceId", "dev-1")
                        .put("relays", JSONArray().put("wss://relay.example"))
                        .put("direct", JSONArray()),
                ).toString(),
            )
        }
        val live = attachLiveClient(bridge, dispatcher, secretStore = secretStore)
        runCurrent()

        // Emit card_changed with settled/snoozed/branch/worktree metadata + fleet_summary + memory_status + host_status
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "sub-cards")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-settled")
                        .put("title", "Settled task")
                        .put("projectId", "proj-goat")
                        .put("status", "idle")
                        .put("settledAt", "2026-12-20T01:00:00Z")
                        .put("snoozedUntil", "2026-12-21T01:00:00Z")
                        .put("wokeAt", "2026-12-20T02:00:00Z")
                        .put("unread", true)
                        .put(
                            "workspace",
                            JSONObject()
                                .put("root", "/Users/jun/Developer/goat")
                                .put("branch", "goat2_tf4_c")
                                .put("worktreePath", "/tmp/wt"),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", "node-remote-linux").put("name", "Linux Box"))
                            .put("state", "online")
                            .put("running", 2),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "memory_status")
                .put("subId", "sub-mem")
                .put(
                    "status",
                    JSONObject()
                        .put("fileCount", 5)
                        .put("conflictCount", 1)
                        .put("syncEnabled", true),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "host_status")
                .put("subId", "sub-status")
                .put("artifacts", true)
                .toString(),
        )
        runCurrent()

        // 1. ThreadsListClient
        val threadsList = live as ThreadsListClient
        val meta = threadsList.threadsListMetadata.value["env-hub-1::thr-settled"]
        assertNotNull("Card metadata must be projected for ThreadsListClient", meta)
        assertTrue(meta!!.isSettled)
        assertNotNull(meta.snoozedUntilEpochMs)
        assertNotNull(meta.wokeAtEpochMs)
        assertEquals("goat2_tf4_c", meta.branchName)
        assertEquals("/tmp/wt", meta.worktreePath)
        assertTrue(meta.hasUnseenCompletion)

        val searchPage = threadsList.loadThreadsIndexPage(ThreadsIndexPageRequest(searchQuery = "wrapped"))
        assertTrue(searchPage is CoreValueResult.Success && searchPage.value.messageMatches.size == 1)

        assertEquals(CoreActionResult.Accepted, threadsList.markThreadsRead(listOf("env-hub-1::thr-settled"), 1_750_000_000_000L))
        assertTrue(bridge.sentRpcs.any { it.method == "mark_read" })

        val counts = threadsList.loadShellSummaryCounts()
        assertTrue(counts is CoreValueResult.Success && counts.value.containsKey("env-hub-1"))

        // 2. FleetHubClient
        val fleetHub = live as FleetHubClient
        assertEquals("env-hub-1", fleetHub.fleetHubId.value)
        assertEquals(CoreActionResult.Accepted, fleetHub.setFleetHub("env-hub-1"))

        // 3. GoatLibraryClient
        val library = live as GoatLibraryClient
        assertEquals(1, library.libraryProjects.value.size)
        assertEquals("goat", library.libraryProjects.value.first().projectName)
        assertEquals(1, library.libraryProjects.value.first().threadCount)
        val caps = library.libraryPhoneCapabilities.value["env-hub-1"]
        assertNotNull(caps)
        assertEquals(true, caps!!.supportsHostMemory)
        assertTrue(caps.supportsBotNotes)
        assertTrue(caps.supportsBotLibrary)

        // 4. GoatMemoryClient
        val memory = live as GoatMemoryClient
        val memStatus = memory.memoryStatus("env-hub-1")
        assertEquals(5, memStatus?.fileCount)
        assertEquals(1, memStatus?.conflictCount)
        assertEquals(true, memStatus?.syncEnabled)
        val memFiles = memory.memoryListFiles("env-hub-1")
        assertEquals(1, memFiles.size)
        assertEquals("Core Memory", memFiles.first().title)
        val memDoc = memory.memoryReadFile("env-hub-1", "MEMORY.md")
        assertEquals("# Memory\nHello", memDoc.content)
        val botNotes = memory.listBotNotes("env-hub-1")
        assertEquals(1, botNotes.notes.size)
        assertEquals("Remember Android TF4-C", botNotes.notes.first().text)
        val notesRpc = bridge.sentRpcs.last { it.method == "list_bot_notes" }
        assertEquals("goat", JSONObject(notesRpc.paramsJson).getString("botId"))

        // 5. GoatBotLibraryClient
        val botLib = live as GoatBotLibraryClient
        val listing = botLib.listBotLibraryFiles("env-hub-1")
        assertEquals(1, listing.files.size)
        assertEquals("reports/summary.md", listing.files.first().relativePath)
        val content = botLib.readBotLibraryFile("env-hub-1", "reports/summary.md")
        assertEquals("text/markdown", content.mimeType)
        assertEquals("# Summary", content.bytes.toString(Charsets.UTF_8))

        // 6. GoatRemoteMachinesSource
        val remote = live as GoatRemoteMachinesSource
        assertEquals("Linux Box", remote.remoteMachines.value["node-remote-linux"])
    }

    // ---- Pillar 2: Runtime Subscriptions & Connection Hygiene ----

    @Test
    fun runtimeSubscribesWithIncludeRemoteSettingsFleetSummaryAndResumesCursor() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        val cardsSub = bridge.sentSubscriptions.firstOrNull { it.topic == "subscribe_cards" }
        assertNotNull("subscribe_cards must be sent on connect", cardsSub)
        assertTrue(
            "subscribe_cards MUST pass includeRemote: true",
            JSONObject(cardsSub!!.paramsJson ?: "{}").optBoolean("includeRemote", false),
        )
        assertTrue(
            "onHostConnected must send subscribe_settings",
            bridge.sentSubscriptions.any { it.topic == "subscribe_settings" },
        )
        assertTrue(
            "onHostConnected must send subscribe_fleet_summary",
            bridge.sentSubscriptions.any { it.topic == "subscribe_fleet_summary" },
        )

        // Deliver cards_caught_up with cursor, then disconnect + reconnect -> cursor must be reused
        val cursorJson = JSONObject()
            .put("epoch", "ep-1")
            .put("cardSeq", 42L)
            .put(
                "remotes",
                JSONArray().put(
                    JSONObject().put("nodeId", "peer-1").put("epoch", "ep-p1").put("cardSeq", 7L),
                ),
            )
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-ws:cards:env-hub-1")
                .put("cursor", cursorJson)
                .toString(),
        )
        // Machine-scoped reset drops ONLY peer-1 from remotes cursor
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "cards_reset")
                .put("subId", "sub-ws:cards:env-hub-1")
                .put("reason", "epoch_changed")
                .put("epoch", "ep-p2")
                .put("machine", JSONObject().put("nodeId", "peer-1").put("name", "Peer 1"))
                .toString(),
        )

        // Observe thread + receive thread_caught_up cursor. Beta .24 subscribes once the first page is there.
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "read_page") {
                true to """{"hasMore":false,"lines":[{"seq":15,"type":"item.completed","item":{"id":"m-15","type":"assistant_message","text":"Msg 15"}}]}"""
            } else {
                true to "{}"
            }
        }
        live.observeThread("env-hub-1::thr-1")
        runCurrent()
        assertEquals(1, bridge.sentSubscriptions.count { it.topic == "subscribe_thread" })
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "thread_caught_up")
                .put("subId", "sub-thread")
                .put("threadId", "thr-1")
                .put("cursor", JSONObject().put("epoch", "t-ep-1").put("seq", 15L))
                .toString(),
        )

        // Simulate disconnect + reconnect on new socket
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-1",
                socketId = "pen-env-hub-1-1",
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        runCurrent()
        bridge.sentSubscriptions.clear()

        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-1",
                socketId = "pen-env-hub-1-2",
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        runCurrent()

        val resumedCards = bridge.sentSubscriptions.firstOrNull { it.topic == "subscribe_cards" }
        assertNotNull(resumedCards?.cursor)
        val parsedCardsCursor = JSONObject(resumedCards!!.cursor!!)
        assertEquals("ep-1", parsedCardsCursor.getString("epoch"))
        assertEquals(42L, parsedCardsCursor.getLong("cardSeq"))
        assertEquals(0, parsedCardsCursor.optJSONArray("remotes")?.length() ?: 0)

        val resumedThread = bridge.sentSubscriptions.firstOrNull { it.topic == "subscribe_thread" }
        assertNotNull("Resumed thread subscription must pass saved ThreadCursor", resumedThread?.cursor)
        val parsedThreadCursor = JSONObject(resumedThread!!.cursor!!)
        assertEquals("t-ep-1", parsedThreadCursor.getString("epoch"))
        assertEquals(15L, parsedThreadCursor.getLong("seq"))
    }

    @Test
    fun directOnlyPairingNeverInjectsFallbackPublicRelays() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val secretStore = InMemorySecretStore().apply {
            putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray().put(
                    JSONObject()
                        .put("environmentId", "env-direct")
                        .put("label", "LAN Mac")
                        .put("nodeId", "node-direct-1")
                        .put("remoteNoisePubB64", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                        .put("deviceId", "dev-direct")
                        .put("relays", JSONArray())
                        .put("direct", JSONArray().put("100.64.10.5:7777")),
                ).toString(),
            )
        }
        LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        assertEquals(1, bridge.openedManagedSockets.size)
        val openReq = bridge.openedManagedSockets.first().second
        assertEquals(listOf("100.64.10.5:7777"), openReq.direct)
        assertEquals("Direct-only pairing must NOT inject relays", emptyList<String>(), openReq.relays)
        assertEquals("Direct-only pairing must NOT inject fallbackRelays", emptyList<String>(), openReq.fallbackRelays)
    }

    @Test
    fun foregroundZombieSocketProbeTearsDownSilentSocketAndRedials() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var now = 1_750_000_000_000L
        val secretStore = InMemorySecretStore().apply {
            putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray().put(
                    JSONObject()
                        .put("environmentId", "env-hub-1")
                        .put("label", "Mac Studio")
                        .put("nodeId", "node-hub-1")
                        .put("remoteNoisePubB64", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                        .put("deviceId", "dev-1")
                        .put("relays", JSONArray().put("wss://relay.example"))
                        .put("direct", JSONArray()),
                ).toString(),
            )
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = dispatcher,
            clockMs = { now },
        )
        runCurrent()
        val firstSocketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-1",
                socketId = firstSocketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()

        // Background then foreground with NO reply from zombie socket
        live.didEnterBackground()
        now += 60_000L
        bridge.openedManagedSockets.clear()
        live.didBecomeActive()
        runCurrent()

        // Advance past zombie probe timeout -> dead socket must be closed & redialed
        advanceTimeBy(6_000L)
        runCurrent()

        assertTrue(
            "Silent zombie socket must be closed after foreground probe timeout",
            bridge.closedSocketIds.any { it.first == firstSocketId },
        )
        assertTrue(
            "After closing zombie socket, runtime must redial host",
            bridge.openedManagedSockets.any { it.first == "env-hub-1" },
        )
    }

    // ---- Pillar 3: Inbox Paths ----

    @Test
    fun inboxQueuePopulatesResponseCapabilityQuestionsKindsSecretFlowAndRemoteMachineTarget() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to JSONObject().put("ok", true).toString() }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        val inboxItems = JSONArray()
            // 1. Remote approval (must carry responseCapability=LIVE and route with `machine`)
            .put(
                JSONObject()
                    .put("id", "dec-appr-1")
                    .put("source", "pending_request")
                    .put("kind", "approval")
                    .put("status", "open")
                    .put("title", "Run tests")
                    .put("context", "cargo test")
                    .put("machine", JSONObject().put("nodeId", "peer-mini").put("name", "Mac mini"))
                    .put(
                        "pending",
                        JSONObject()
                            .put("threadId", "thr-remote-1")
                            .put("requestId", "req-appr-1")
                            .put("questions", JSONArray())
                            .put("approval", JSONObject().put("kind", "command").put("prompt", "Allow cargo test?")),
                    ),
            )
            // 2. Question (must populate non-empty `questions`)
            .put(
                JSONObject()
                    .put("id", "dec-q-1")
                    .put("source", "pending_request")
                    .put("kind", "question")
                    .put("status", "open")
                    .put("title", "Pick deployment")
                    .put("context", "Target env")
                    .put(
                        "pending",
                        JSONObject()
                            .put("threadId", "thr-q-1")
                            .put("requestId", "req-q-1")
                            .put(
                                "questions",
                                JSONArray().put(
                                    JSONObject()
                                        .put("id", "q-env")
                                        .put("question", "Which cluster?")
                                        .put("multiSelect", false)
                                        .put("allowCustomAnswer", true)
                                        .put("required", true)
                                        .put(
                                            "options",
                                            JSONArray()
                                                .put(JSONObject().put("label", "Staging").put("value", "staging"))
                                                .put(JSONObject().put("label", "Prod").put("value", "prod")),
                                        ),
                                ),
                            ),
                    ),
            )
            // 3. Handoff (must NOT be misclassified as APPROVAL)
            .put(
                JSONObject()
                    .put("id", "dec-ho-1")
                    .put("source", "pending_request")
                    .put("kind", "handoff")
                    .put("status", "open")
                    .put("title", "Sign in on browser")
                    .put("context", "Complete OAuth")
                    .put("dock", JSONObject().put("threadId", "thr-ho-1").put("requestId", "req-ho-1")),
            )
            // 4. Secret (must NOT be misclassified as APPROVAL)
            .put(
                JSONObject()
                    .put("id", "dec-sec-1")
                    .put("source", "pending_request")
                    .put("kind", "secret")
                    .put("status", "open")
                    .put("title", "API Key")
                    .put("context", "Needed for deploy")
                    .put("dock", JSONObject().put("threadId", "thr-sec-1").put("requestId", "req-sec-1")),
            )
            // 5. Signin (must NOT be misclassified as APPROVAL)
            .put(
                JSONObject()
                    .put("id", "dec-signin-1")
                    .put("source", "pending_request")
                    .put("kind", "signin")
                    .put("status", "open")
                    .put("title", "Sign in to GitHub")
                    .put("context", "Re-authenticate")
                    .put("dock", JSONObject().put("threadId", "thr-si-1").put("requestId", "req-si-1")),
            )
            // 6. Resend (must NOT be misclassified as APPROVAL)
            .put(
                JSONObject()
                    .put("id", "dec-resend-1")
                    .put("source", "pending_request")
                    .put("kind", "resend")
                    .put("status", "open")
                    .put("title", "Resend last turn?")
                    .put("context", "Run settled unknown")
                    .put("dock", JSONObject().put("threadId", "thr-rs-1").put("requestId", "req-rs-1")),
            )

        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "inbox")
                .put("subId", "sub-inbox")
                .put("items", inboxItems)
                .toString(),
        )
        runCurrent()

        // Verify Projections classification never misclassifies handoff/secret/signin/resend as APPROVAL
        val rawById = live.workspace.value.inboxItems.associateBy { it.id }
        assertEquals(InboxItemKind.APPROVAL, rawById["dec-appr-1"]?.kind)
        assertEquals(InboxItemKind.QUESTION, rawById["dec-q-1"]?.kind)
        assertTrue("handoff must not be APPROVAL", rawById["dec-ho-1"]?.kind != InboxItemKind.APPROVAL)
        assertTrue("secret must not be APPROVAL", rawById["dec-sec-1"]?.kind != InboxItemKind.APPROVAL)
        assertTrue("signin must not be APPROVAL", rawById["dec-signin-1"]?.kind != InboxItemKind.APPROVAL)
        assertTrue("resend must not be APPROVAL", rawById["dec-resend-1"]?.kind != InboxItemKind.APPROVAL)

        // Verify InboxQueueSnapshot items
        val inboxClient = live as InboxQueueClient
        val queueById = inboxClient.inboxQueue.value.items.associateBy { it.id }

        val appr = requireNotNull(queueById["dec-appr-1"])
        assertEquals(InboxQueueKind.APPROVAL, appr.kind)
        assertEquals(InboxResponseCapability.LIVE, appr.responseCapability)
        assertEquals("peer-mini", appr.machineId)

        // Approve through InboxQueueViewModel in focus mode -> MUST succeed (previously failed due to null responseCapability!)
        val vm = InboxQueueViewModel(inboxClient, backgroundScope, InboxUndoClock {})
        assertTrue("Focus approve must succeed with LIVE capability", vm.approve(appr, "accept", grouped = false))
        runCurrent()
        val resolveRpc = bridge.sentRpcs.last { it.method == "resolve_request" }
        val resolveParams = JSONObject(resolveRpc.paramsJson)
        assertEquals("thr-remote-1", resolveParams.getString("threadId"))
        assertEquals("req-appr-1", resolveParams.getString("requestId"))
        assertEquals("accept", resolveParams.getString("outcome"))
        assertEquals(
            "Remote inbox approval MUST carry machine wire target",
            "peer-mini",
            resolveParams.optJSONObject("machine")?.optString("nodeId"),
        )

        val qItem = requireNotNull(queueById["dec-q-1"])
        assertEquals(InboxQueueKind.QUESTION, qItem.kind)
        assertEquals(InboxResponseCapability.LIVE, qItem.responseCapability)
        assertEquals(1, qItem.questions.size)
        assertEquals("q-env", qItem.questions.first().id)
        assertEquals("Which cluster?", qItem.questions.first().text)
        assertEquals(2, qItem.questions.first().options.size)

        assertEquals(InboxQueueKind.HANDOFF, queueById["dec-ho-1"]?.kind)
        assertEquals(InboxQueueKind.SECRET, queueById["dec-sec-1"]?.kind)
        assertEquals(InboxSecretKind.SECRET, queueById["dec-sec-1"]?.secretKind)
        assertEquals(true, queueById["dec-sec-1"]?.secretCanAnswer)
        assertTrue(queueById["dec-signin-1"]?.kind != InboxQueueKind.APPROVAL)
        assertEquals(InboxQueueKind.DECISION, queueById["dec-resend-1"]?.kind)

        // openInboxSecret MUST NOT send `handoff_take_over`!
        bridge.sentRpcs.clear()
        val secretRef = requireNotNull(queueById["dec-sec-1"]?.requestRef())
        assertEquals(CoreActionResult.Accepted, inboxClient.openInboxSecret(secretRef))
        assertFalse(
            "openInboxSecret MUST NOT dispatch handoff_take_over",
            bridge.sentRpcs.any { it.method == "handoff_take_over" },
        )

        // answerInboxSecret reads the request from its thread, then dispatches real answer_secret_request
        val asked = """{"seq":1,"type":"request.opened","requestId":"${secretRef.requestId}","kind":"secret","summary":"Key","secret":{"kind":"secret","label":"Key"}}"""
        bridge.rpcResponder = { call -> true to if (call.method == "read_page") """{"threadId":"${secretRef.threadId}","hasMore":false,"lines":[$asked]}""" else """{"ok":true}""" }
        assertEquals(CoreActionResult.Accepted, inboxClient.answerInboxSecret(secretRef, InboxSecretReply.Save("sk-secret-123")))
        val secretRpc = bridge.sentRpcs.lastOrNull { it.method == "answer_secret_request" }
        assertNotNull(secretRpc)
        assertEquals("save", JSONObject(secretRpc!!.paramsJson).getJSONObject("answer").getString("type"))
    }

    // ---- Pillar 4: Systemic CommandValue Unwrap Sweep & Thread Paging ----

    @Test
    fun threadHistoryPagingPreservesOlderPagesUsesMinSeqCursorAndTracksHasMoreHistory() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var pageCalls = 0
        bridge.rpcResponder = { rpc ->
            // Beta .24 fills in 70 older lines by itself. When that fails, scrolling up must still load them.
            if (rpc.method == "read_page" && JSONObject(rpc.paramsJson).getInt("limit") == 70) {
                false to "busy"
            } else if (rpc.method == "read_page") {
                pageCalls += 1
                val params = JSONObject(rpc.paramsJson)
                val before = params.getLong("before")
                if (before > 100L) {
                    // Initial newest page: seq 10..12, hasMore = true
                    true to JSONObject()
                        .put("type", "page")
                        .put("threadId", "thr-hist")
                        .put("hasMore", true)
                        .put(
                            "lines",
                            JSONArray()
                                .put(
                                    JSONObject().put("seq", 10L).put("type", "item.completed")
                                        .put("item", JSONObject().put("id", "m-10").put("type", "assistant_message").put("text", "Msg 10")),
                                )
                                .put(
                                    JSONObject().put("seq", 12L).put("type", "item.completed")
                                        .put("item", JSONObject().put("id", "m-12").put("type", "assistant_message").put("text", "Msg 12")),
                                ),
                        )
                        .toString()
                } else {
                    // Older page before 10: seq 4..5, hasMore = false
                    true to JSONObject()
                        .put("type", "page")
                        .put("threadId", "thr-hist")
                        .put("hasMore", false)
                        .put(
                            "lines",
                            JSONArray()
                                .put(
                                    JSONObject().put("seq", 4L).put("type", "item.completed")
                                        .put("item", JSONObject().put("id", "m-4").put("type", "assistant_message").put("text", "Msg 4")),
                                ),
                        )
                        .toString()
                }
            } else {
                true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        val flow = live.observeThread("env-hub-1::thr-hist")
        runCurrent()

        assertEquals(true, flow.value?.hasMoreHistory)
        assertEquals(listOf("m-12", "m-10"), flow.value?.items?.map { it.id })

        // Load older history: MUST pass before = 10 (minSeq of initial page, NOT 12!)
        assertEquals(CoreActionResult.Accepted, live.loadOlderThreadHistory("env-hub-1::thr-hist"))
        val olderRpc = bridge.sentRpcs.last { it.method == "read_page" }
        assertEquals(10L, JSONObject(olderRpc.paramsJson).getLong("before"))
        assertEquals(false, flow.value?.hasMoreHistory)
        assertEquals(listOf("m-12", "m-10", "m-4"), flow.value?.items?.map { it.id })

        // Resync / refresh page must NOT wipe already-loaded older page `m-4`!
        bridge.emitChange(
            NativeClientChange(
                revision = 10L,
                kind = NativeChangeKind.RESYNC_REQUESTED,
                environmentId = "env-hub-1",
                threadId = "thr-hist",
            ),
        )
        runCurrent()
        assertTrue(
            "Refresh read_page must NOT wipe older loaded pages",
            flow.value?.items?.any { it.id == "m-4" } == true,
        )
    }

    @Test
    fun loadMoreThreadsDispatchesRealProjectPagePagination() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_page")
                .put("subId", "sub-cards")
                .put(
                    "pages",
                    JSONArray().put(
                        JSONObject()
                            .put("projectId", "proj-goat")
                            .put("before", "cursor-page-2")
                            .put("totalCount", 35)
                            .put("remaining", 25),
                    ),
                )
                .toString(),
        )
        runCurrent()
        assertTrue(live.workspace.value.threadPagination.hasMore)

        bridge.sentSubscriptions.clear()
        assertEquals(CoreActionResult.Accepted, live.loadMoreThreads())

        val pageSub = bridge.sentSubscriptions.firstOrNull { it.topic == "subscribe_cards" }
        assertNotNull("loadMoreThreads must dispatch a real subscribe_cards page request", pageSub)
        val subParams = JSONObject(pageSub!!.paramsJson ?: "{}")
        val projPage = subParams.optJSONObject("projectPage")
        assertNotNull("loadMoreThreads must send projectPage", projPage)
        assertEquals("next", projPage!!.getString("kind"))
        assertEquals("cursor-page-2", projPage.getString("before"))
    }

    @Test
    fun devParsersAndAllLiveServicesUnwrapExactCommandValueShapes() = runTest {
        // 1. DevParsers: HostFrame::VcsDiff + HostFrame::VcsDiffFileContents + CommandValue.workspaceListing + workspaceFile
        val diffJson = JSONObject()
            .put("type", "vcs_diff")
            .put(
                "diff",
                JSONObject()
                    .put("scope", "uncommitted")
                    .put("state", "ready")
                    .put(
                        "files",
                        JSONArray().put(
                            JSONObject()
                                .put("path", "src/App.kt")
                                .put("previousPath", "src/OldApp.kt")
                                .put("changeType", "rename-changed")
                                .put("additions", 4)
                                .put("deletions", 2)
                                .put("binary", false),
                        ),
                    )
                    .put("totals", JSONObject().put("count", 1).put("additions", 4).put("deletions", 2)),
            )
            .toString()
        val parsedDiff = LiveGoatCoreClientDevParsers.parseDiffSnapshot(diffJson, DiffScope.WORKING_TREE)
        assertEquals(1, parsedDiff.files.size)
        assertEquals("src/App.kt", parsedDiff.files.first().path)
        assertEquals("src/OldApp.kt", parsedDiff.files.first().oldPath)
        assertEquals(DiffFileStatus.RENAMED, parsedDiff.files.first().status)
        assertEquals(4, parsedDiff.totalAdditions)
        assertEquals(2, parsedDiff.totalDeletions)

        val fileContentsJson = JSONObject()
            .put("type", "vcs_diff_file_contents")
            .put(
                "contents",
                JSONObject()
                    .put("oldContents", "line 1\nold line\nline 3")
                    .put("newContents", "line 1\nnew line\nline 3\nline 4"),
            )
            .toString()
        val parsedDetail = LiveGoatCoreClientDevParsers.parseDiffFileDetail(fileContentsJson, "src/App.kt")
        assertTrue("parseDiffFileDetail must produce real diff hunks, not emptyList()", parsedDetail.hunks.isNotEmpty())
        val allLines = parsedDetail.hunks.flatMap { it.lines }
        assertTrue(allLines.any { it.kind == DiffLineKind.DELETION && it.content == "old line" })
        assertTrue(allLines.any { it.kind == DiffLineKind.ADDITION && it.content == "new line" })
        assertTrue(allLines.any { it.kind == DiffLineKind.ADDITION && it.content == "line 4" })
        assertEquals(2, parsedDetail.summary.additions)
        assertEquals(1, parsedDetail.summary.deletions)

        val listingJson = JSONObject()
            .put(
                "workspaceListing",
                JSONObject()
                    .put(
                        "entries",
                        JSONArray().put(
                            JSONObject().put("path", "src/Main.kt").put("kind", "file").put("ignored", false),
                        ),
                    )
                    .put("truncated", false),
            )
            .toString()
        val filesSnap = LiveGoatCoreClientDevParsers.parseFilesSnapshot(listingJson)
        assertEquals(1, filesSnap.visibleEntries.size)
        assertEquals("src/Main.kt", filesSnap.visibleEntries.first().path)
        assertEquals("Main.kt", filesSnap.visibleEntries.first().name)

        val workspaceFileJson = JSONObject()
            .put(
                "workspaceFile",
                JSONObject()
                    .put("relativePath", "src/Main.kt")
                    .put("contents", "fun main() {}\nprintln(1)")
                    .put("byteLength", 24L)
                    .put("truncated", false),
            )
            .toString()
        val preview = LiveGoatCoreClientDevParsers.parseFilePreview(workspaceFileJson, "src/Main.kt", 1, 50)
        assertEquals(2, preview.slice?.lines?.size)
        assertEquals("fun main() {}", preview.slice?.lines?.first()?.text)
        assertEquals(24L, preview.meta.totalBytes)

        // 2. Live services with wrapped CommandValue payloads
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "git_status" -> true to JSONObject().put(
                    "gitStatus",
                    JSONObject()
                        .put("isRepo", true)
                        .put("refName", "goat2")
                        .put("hasPrimaryRemote", true)
                        .put("hasUpstream", true)
                        .put("aheadCount", 3)
                        .put("behindCount", 1)
                        .put("hasWorkingTreeChanges", true)
                        .put(
                            "workingTree",
                            JSONObject().put(
                                "files",
                                JSONArray().put(JSONObject().put("path", "a.kt").put("insertions", 5).put("deletions", 2)),
                            ),
                        ),
                ).toString()
                "list_refs" -> true to JSONObject().put(
                    "listRefs",
                    JSONObject()
                        .put("isRepo", true)
                        .put("hasPrimaryRemote", true)
                        .put("nextCursor", 20)
                        .put("totalCount", 40)
                        .put("refs", JSONArray().put(JSONObject().put("name", "goat2").put("current", true).put("isDefault", true))),
                ).toString()
                "artifact_list" -> true to JSONObject().put(
                    "artifactList",
                    JSONObject().put(
                        "artifacts",
                        JSONArray().put(JSONObject().put("artifactId", "art-9").put("title", "Plan").put("kind", "markdown")),
                    ),
                ).toString()
                "artifact_get" -> true to JSONObject().put(
                    "artifactDetail",
                    JSONObject()
                        .put("artifact", JSONObject().put("artifactId", "art-9").put("title", "Plan").put("kind", "markdown"))
                        .put("versions", JSONArray().put(JSONObject().put("artifactId", "art-9").put("version", 1))),
                ).toString()
                "artifact_read_text" -> true to JSONObject().put(
                    "artifactText",
                    JSONObject()
                        .put("artifact", JSONObject().put("artifactId", "art-9").put("title", "Plan"))
                        .put("version", JSONObject().put("artifactId", "art-9").put("version", 1))
                        .put("text", "Hello artifact"),
                ).toString()
                "pull_request_list" -> true to JSONObject().put(
                    "pullRequestList",
                    JSONObject()
                        .put("scopeId", "s1")
                        .put("host", "github.com")
                        .put("repository", "goat-si/goat")
                        .put("truncated", false)
                        .put(
                            "items",
                            JSONArray().put(
                                JSONObject()
                                    .put("repository", "goat-si/goat")
                                    .put("number", 777)
                                    .put("title", "TF4-C PR")
                                    .put("state", "open"),
                            ),
                        ),
                ).toString()
                "pull_request_diff" -> true to JSONObject().put(
                    "pullRequestDiff",
                    JSONObject().put("patch", "@@ -1 +1 @@\n-a\n+b").put("truncated", false),
                ).toString()
                "memory_read_file" -> true to JSONObject().put(
                    "memoryFile",
                    JSONObject().put("path", "notes.md").put("content", "Backup body").put("bytes", 11L),
                ).toString()
                "memory_remove_file" -> true to JSONObject().put("memoryRemove", JSONObject().put("removed", true)).toString()
                "notes.list" -> true to JSONObject()
                    .put(
                        "notes",
                        JSONArray().put(JSONObject().put("path", "todo.md").put("title", "todo").put("status", "idea").put("revision", "v1").put("updatedAt", "2026-12-21T00:00:00Z")),
                    )
                    .put("folders", JSONArray())
                    .put("truncated", false)
                    .toString()
                "notes.read" -> true to JSONObject()
                    .put("path", "todo.md")
                    .put("body", "Ship TF4-C")
                    .put("size", 10)
                    .put("revision", "v1")
                    .put("updatedAt", "2026-12-21T00:00:00Z")
                    .toString()
                "notes.write" -> true to JSONObject()
                    .put("path", "todo.md")
                    .put("revision", "v2")
                    .put("body", "Ship TF4-C")
                    .toString()
                "assets.createUrl" -> true to JSONObject()
                    .put("relativeUrl", "/api/assets/tok-1")
                    .toString()
                "notes.workTargetProjects" -> true to JSONObject()
                    .put(
                        "projects",
                        JSONArray().put(JSONObject().put("title", "goat").put("path", "/repo/goat")),
                    )
                    .toString()
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "scheduledTasks",
                    JSONArray().put(JSONObject().put("id", "st-1").put("title", "Daily").put("prompt", "Check").put("enabled", true)),
                ).toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        // Git
        val gs = live.loadGitStatus("env-hub-1", "thr-1") as CoreValueResult.Success
        assertEquals("goat2", gs.value.refName)
        assertEquals(3, gs.value.aheadCount)
        assertEquals(1, gs.value.workingTreeFiles.size)

        val refs = live.listGitBranches("env-hub-1", "thr-1", refKind = GitRefKind.LOCAL) as CoreValueResult.Success
        assertEquals(1, refs.value.refs.size)
        assertEquals("goat2", refs.value.refs.first().name)
        assertEquals(20, refs.value.nextCursor)

        // RichContent / Artifacts
        val artList = live.listArtifacts("env-hub-1") as HostCallResult.Success
        assertEquals(1, artList.value.records.size)
        assertEquals("art-9", artList.value.records.first().artifactId)
        val artDetail = live.getArtifact("env-hub-1", "art-9") as HostCallResult.Success
        assertEquals(1, artDetail.value.versions.size)
        val artText = live.readArtifactText("env-hub-1", "art-9", 1) as HostCallResult.Success
        assertEquals("Hello artifact", artText.value.text)

        // PullRequests
        val prList = live.listPullRequests("env-hub-1", PullRequestListInput(PullRequestListState.OPEN)) as CoreValueResult.Success
        assertEquals(1, prList.value.entries.size)
        assertEquals(777, prList.value.entries.first().number)
        val prRef = PullRequestRef("env-hub-1", "proj-goat", "goat-si/goat", 777)
        val prDiff = live.loadPullRequestDiff(PullRequestDiffInput(prRef)) as CoreValueResult.Success
        assertTrue(prDiff.value.patch.contains("+b"))

        // SettingsSuite memoryFile unwrap + scheduledTasks unwrap
        val removed = live.settingsSuite.removeMemoryWithUndo("env-hub-1", "notes.md") as M4CResult.Success
        assertEquals("Backup body", removed.value.second.content)
        val settingsSnap = live.settingsSuite.loadSnapshot() as M4CResult.Success
        assertEquals(1, settingsSnap.value.scheduledTasks.size)

        // Notes
        val notesFeed = live.loadNotesFeed("env-hub-1") as CoreValueResult.Success
        assertEquals(1, notesFeed.value.notes.size)
        assertEquals("todo.md", notesFeed.value.notes.first().path)
        val noteDoc = live.readNote("env-hub-1", "todo.md") as CoreValueResult.Success
        assertEquals("Ship TF4-C", noteDoc.value.body)
        assertEquals("v1", noteDoc.value.revision)
        val mint = live.mintNoteFileUrl("env-hub-1", "todo.md", null) as CoreValueResult.Success
        assertEquals("/api/assets/tok-1", mint.value.url)
        val remoteProjs = live.loadNoteWorkTargetProjects("env-hub-1", "peer-mini") as CoreValueResult.Success
        assertEquals(1, remoteProjs.value.size)
        assertEquals("/repo/goat", remoteProjs.value.first().path)
    }

    @Test
    fun cGateR1RegressionFixesCoverAllEightWireContracts() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var now = 1_750_000_000_000L
        bridge.rpcResponder = { req ->
            val p = JSONObject(req.paramsJson)
            when (req.method) {
                "pull_request_get" -> true to JSONObject()
                    .put(
                        "pullRequestDetail",
                        JSONObject()
                            .put(
                                "summary",
                                JSONObject()
                                    .put("id", "pr-888")
                                    .put("repository", "goat-si/goat")
                                    .put("number", 888)
                                    .put("title", "Nested summary PR")
                                    .put("url", "https://github.com/goat-si/goat/pull/888")
                                    .put("headBranch", "feat/nested-summary")
                                    .put("baseBranch", "goat2")
                                    .put("state", "open")
                                    .put("additions", 42)
                                    .put("deletions", 7),
                            )
                            .put("body", "Detailed PR body")
                            .put("headSha", "abc1234"),
                    )
                    .toString()
                "assets.createUrl" -> true to JSONObject()
                    .put("relativeUrl", "/api/assets/real-wire-tok")
                    .put("expiresAt", 1_750_000_900_000L)
                    .toString()
                "fleet_update_check" -> true to JSONObject()
                    .put(
                        "fleetUpdateCheck",
                        JSONObject().put(
                            "appAndServers",
                            JSONArray().put(
                                JSONObject()
                                    .put("id", "env-hub-1")
                                    .put("isLocal", true)
                                    .put("updateAvailable", true)
                                    .put("availableVersion", "2.9.0"),
                            ),
                        ),
                    )
                    .toString()
                "read_page" -> true to JSONObject()
                    .put("lines", JSONArray().put(JSONObject().put("seq", 5).put("type", "item.completed").put("item", JSONObject().put("id", "rm-1").put("type", "message").put("role", "assistant").put("text", "Remote page"))))
                    .put("hasMore", false)
                    .toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachLiveClient(bridge, dispatcher, clockMs = { now })
        runCurrent()

        // 1. PullRequestDetail nested `summary` shape across all 3 parsers
        val prHead = live.loadPullRequestHead("env-hub-1", "proj-goat", "goat-si/goat", 888) as CoreValueResult.Success
        assertEquals("feat/nested-summary", prHead.value.headBranch)
        assertEquals("https://github.com/goat-si/goat/pull/888", prHead.value.url)
        val prRef = PullRequestRef("env-hub-1", "proj-goat", "goat-si/goat", 888)
        val prDetail = live.loadPullRequestDetail(prRef) as CoreValueResult.Success
        assertEquals("Nested summary PR", prDetail.value.title)
        assertEquals("feat/nested-summary", prDetail.value.headBranch)
        assertEquals("goat2", prDetail.value.baseBranch)
        assertEquals("Detailed PR body", prDetail.value.body)
        assertEquals("abc1234", prDetail.value.headSha)
        assertEquals(42, prDetail.value.additions)
        val devPrDetail = LiveGoatCoreClientDevParsers.parsePrDetail(
            bridge.rpcResponder!!.invoke(
                FakeNativeClientBridge.SentRpc("env-hub-1", "pull_request_get", "{}", null, "req-pr-dev"),
            ).second,
            "fallback",
        )
        assertEquals("Nested summary PR", devPrDetail.summary.title)
        assertEquals("https://github.com/goat-si/goat/pull/888", devPrDetail.url)

        // 2. CommandValue.assetUrl wire `relativeUrl` + `expiresAt`
        val mint = live.mintNoteFileUrl("env-hub-1", "todo.md", null) as CoreValueResult.Success
        assertEquals("/api/assets/real-wire-tok", mint.value.url)
        assertEquals(1_750_000_900_000L, mint.value.expiresAtEpochMs)

        // 3. loadNextCardPage continues list cursor with `kind: "list"` (never `kind: "next"`)
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", "env-hub-1")
                .put("capabilities", JSONArray().put("fleet_thread_pages/1"))
                .toString(),
        )
        runCurrent()
        bridge.sentSubscriptions.clear()
        assertEquals(CoreActionResult.Accepted, live.loadMoreThreads())
        val firstListSub = bridge.sentSubscriptions.last { it.topic == "subscribe_cards" }
        assertEquals("list", JSONObject(firstListSub.paramsJson!!).getJSONObject("projectPage").getString("kind"))
        val listSubId = "sub-${firstListSub.scopeId}"
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_page")
                .put("subId", listSubId)
                .put(
                    "pages",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("parentThreadId", "parent-skip")
                                .put("before", "subagent-cursor")
                                .put("remaining", 4)
                                .put("totalCount", 8),
                        )
                        .put(
                            JSONObject()
                                .put("projectId", JSONObject.NULL)
                                .put("before", "list-cursor-page-2")
                                .put("remaining", 10)
                                .put("totalCount", 60),
                        ),
                )
                .toString(),
        )
        runCurrent()
        bridge.sentSubscriptions.clear()
        assertEquals(CoreActionResult.Accepted, live.loadMoreThreads())
        val secondListSub = bridge.sentSubscriptions.last { it.topic == "subscribe_cards" }
        val secondPageObj = JSONObject(secondListSub.paramsJson!!).getJSONObject("projectPage")
        assertEquals("list", secondPageObj.getString("kind"))
        assertEquals("list-cursor-page-2", secondPageObj.getString("before"))

        // 4. Foreground probe uses matching self-owned subId on subscribe_host_status + unsubscribe (zero Rust mux leak)
        bridge.sentSubscriptions.clear()
        bridge.sentRawTextFrames.clear()
        live.didEnterBackground()
        now += 60_000L
        live.didBecomeActive()
        runCurrent()
        assertTrue("Foreground probe must not leak Rust multiplexer subscriptions", bridge.sentSubscriptions.isEmpty())
        val probeSubFrame = bridge.sentRawTextFrames
            .map { JSONObject(it.second) }
            .firstOrNull { it.optString("type") == "subscribe_host_status" }
        assertNotNull("Foreground probe must send subscribe_host_status raw frame", probeSubFrame)
        val probeSubId = probeSubFrame!!.getString("subId")
        // Host responds with inbound frame -> healthy socket unsubscribes exact same probeSubId
        now += 100L
        bridge.emitInboundFrame("env-hub-1", "pen-env-hub-1-1", """{"type":"host_status","artifacts":true}""")
        advanceTimeBy(6_000L)
        runCurrent()
        val unsubFrame = bridge.sentRawTextFrames
            .map { JSONObject(it.second) }
            .firstOrNull { it.optString("type") == "unsubscribe" && it.optString("subId") == probeSubId }
        assertNotNull("Healthy probe must unsubscribe exact same subId", unsubFrame)

        // 5. Inbox signin vs handoff validation rules
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("id", "dec-signin-1")
                                .put("kind", "signin")
                                .put("title", "Sign in to GitHub")
                                .put("recommended", JSONObject.NULL)
                                .put("pending", JSONObject().put("threadId", "t-auth").put("requestId", "req-signin-1")),
                        )
                        .put(
                            JSONObject()
                                .put("id", "dec-handoff-1")
                                .put("kind", "handoff")
                                .put("title", "Finish browser step")
                                .put("pending", JSONObject().put("threadId", "t-ho").put("requestId", "req-ho-1")),
                        ),
                )
                .toString(),
        )
        runCurrent()
        val signinItem = live.inboxQueue.value.items.first { it.id == "dec-signin-1" }
        val handoffItem = live.inboxQueue.value.items.first { it.id == "dec-handoff-1" }
        assertNull("JSON null recommended must stay null, not \"null\"", signinItem.decisionRecommended)
        assertTrue(InboxHandoffAction.DECLINED in signinItem.handoffActions)
        assertFalse(InboxHandoffAction.DECLINED in handoffItem.handoffActions)
        bridge.sentRpcs.clear()
        val signinRef = InboxRequestRef("dec-signin-1", machineId = "env-hub-1", environmentId = "env-hub-1", threadId = "t-auth", requestId = "req-signin-1")
        assertEquals(CoreActionResult.Accepted, live.respondInboxHandoff(signinRef, InboxHandoffAction.OPENED))
        assertTrue("OPENED on signin must NOT send handoff_take_over", bridge.sentRpcs.none { it.method == "handoff_take_over" })
        runCurrent()
        assertTrue(live.inboxQueue.value.items.first { it.id == "dec-signin-1" }.handoffOpened)
        val handoffRef = InboxRequestRef("dec-handoff-1", machineId = "env-hub-1", environmentId = "env-hub-1", threadId = "t-ho", requestId = "req-ho-1")
        assertEquals(CoreActionResult.Accepted, live.respondInboxHandoff(handoffRef, InboxHandoffAction.DECLINED))
        val hoResolve = bridge.sentRpcs.last { it.method == "resolve_request" }
        assertEquals("cancel", JSONObject(hoResolve.paramsJson).getString("outcome"))

        // 6. markThreadsRead sends real ThreadCard.appliedSeq (42) for unopened threads
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "t-unopened")
                        .put("title", "Unopened thread")
                        .put("appliedSeq", 42)
                        .put("unread", true)
                        .put("settledOverride", "active"),
                )
                .toString(),
        )
        runCurrent()
        bridge.sentRpcs.clear()
        assertEquals(CoreActionResult.Accepted, live.markThreadsRead(listOf("env-hub-1::t-unopened"), 1_750_000_000_000L))
        val markReadRpc = bridge.sentRpcs.last { it.method == "mark_read" }
        assertEquals(42L, JSONObject(markReadRpc.paramsJson).getLong("seq"))

        // 7. LiveSettingsSuiteService.checkEnvironmentUpdate parses fleetUpdateCheck.appAndServers
        val upd = live.settingsSuite.checkEnvironmentUpdate("env-hub-1") as M4CResult.Success
        assertEquals("2.9.0", upd.value)

        // 8. Remote machine routing on card_removed, thread_event, thread_reset, and read_page
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", "peer-mini").put("name", "Mac Mini"))
                            .put("isLocal", false)
                            .put("state", "online"),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "t-remote")
                        .put("title", "Remote thread")
                        .put("machine", JSONObject().put("nodeId", "peer-mini").put("name", "Mac Mini")),
                )
                .toString(),
        )
        runCurrent()
        assertTrue(live.workspace.value.threads.any { it.id == "peer-mini::t-remote" })
        bridge.sentRpcs.clear()
        val remoteFlow = live.observeThread("peer-mini::t-remote")
        runCurrent()
        val remoteReadPage = bridge.sentRpcs.firstOrNull { it.method == "read_page" }
        assertNotNull("Remote observeThread must route read_page via connected hub", remoteReadPage)
        assertEquals("env-hub-1", remoteReadPage!!.environmentId)
        assertEquals("peer-mini", JSONObject(remoteReadPage.paramsJson).getJSONObject("machine").getString("nodeId"))
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "t-remote")
                .put("machine", JSONObject().put("nodeId", "peer-mini").put("name", "Mac Mini"))
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 9)
                        .put("type", "item.completed")
                        .put("item", JSONObject().put("id", "rm-ev-9").put("type", "assistant_message").put("text", "Hello from peer")),
                )
                .toString(),
        )
        runCurrent()
        assertTrue(remoteFlow.value!!.items.any { it.id == "rm-ev-9" })
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_removed")
                .put("threadId", "t-remote")
                .put("machine", JSONObject().put("nodeId", "peer-mini").put("name", "Mac Mini"))
                .toString(),
        )
        runCurrent()
        assertFalse(live.workspace.value.threads.any { it.id == "peer-mini::t-remote" })
    }
}
