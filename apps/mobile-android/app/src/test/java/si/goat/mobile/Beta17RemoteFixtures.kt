package si.goat.mobile

import si.goat.mobile.testsupport.LinkedSecretStore as InMemorySecretStore
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfacesFilesAndPrs
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.PrMergeMethod
import si.goat.mobile.features.devtools.PrState

/**
 * Red-first regression suite for Android Beta .17 silent wire bugs (`AUDIT_B18_SILENT_WIRE_BUGS_DONE`):
 * - [P0-6] `fork_thread` (`LiveNewTaskAndHistoryCalls.forkThreadFromMessage`) remote peer routing + `machine`
 * - [P0-6] `workspace_read_file` (`LiveLibraryAndMemoryClients.readBotLibraryFile`) remote peer routing +
 *          matched `(cwd, threadId)` confinement + fail-closed when threadless
 * - [P0-6] DevSurfaces PR RPCs (`pull_request_list`/`get`/`run_action`/`watch_thread_pull_request`)
 *          resolved `envId`/`cwd` + remote peer `machine` + mandatory `threadId` & absolute remote `cwd`
 * - [P1-4] Project-only Files scope `createWorkspaceDirectory` never falls back to `create_directory`
 *          (which the Rust host rejects with `protected_location` inside Git repositories).
 */
@OptIn(ExperimentalCoroutinesApi::class)
abstract class Beta17RemoteFixtures {
    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }


    internal fun attachHubWithRemotePeer(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        seedHubProject: Boolean = true,
        seedRemoteCard: Boolean = true,
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = "Mac Studio",
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.com"),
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
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == HUB_ENV }?.second?.socketId
            ?: "pen-$HUB_ENV-1"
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
                .put(
                    "scopes",
                    JSONArray()
                        .put("orchestration:operate")
                        .put("orchestration:read")
                        .put("filesystem:read")
                        .put("filesystem:write"),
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
        if (seedHubProject) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "projects")
                    .put(
                        "projects",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "proj-hub")
                                .put("title", "Hub Repo")
                                .put("workspaceRoot", HUB_CWD),
                        ),
                    )
                    .toString(),
            )
        }
        if (seedRemoteCard) {
            // Card-only remote peer (real production frame flow: no synthetic remote `projects` frame).
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "card_changed")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", REMOTE_THREAD_ID)
                            .put("title", "Remote Linux Task")
                            .put("projectId", "proj-linux")
                            .put("projectTitle", "Linux Repo")
                            .put("effectiveCwd", REMOTE_CWD)
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                            .put("state", "idle"),
                    )
                    .toString(),
            )
        }
        return client to socketId
    }

    // -------------------------------------------------------------------------
    // [P0-6a] fork_thread (`LiveNewTaskAndHistoryCalls.forkThreadFromMessage`)
    // -------------------------------------------------------------------------

    companion object {
        internal const val HUB_ENV = "env-hub-1"
        internal const val HUB_CWD = "/srv/hub-repo"
        internal const val REMOTE_NODE = "node-remote-linux"
        internal const val REMOTE_NAME = "Linux Box"
        internal const val REMOTE_CWD = "/srv/linux-repo"
        internal const val REMOTE_THREAD_ID = "thr-remote-42"
    }
}
