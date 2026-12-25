package si.goat.mobile

import si.goat.mobile.Beta17RemoteFixtures.Companion.HUB_ENV
import si.goat.mobile.Beta17RemoteFixtures.Companion.HUB_CWD
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_NODE
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_NAME
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_CWD
import si.goat.mobile.Beta17RemoteFixtures.Companion.REMOTE_THREAD_ID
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
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17RemoteAdditionalTest : Beta17RemoteFixtures() {
    @Test
    fun p1_4_projectOnlyCreateWorkspaceDirectoryRefusesCleanlyWithoutCallingCreateDirectory() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY ->
                    """{"workspaceDirectoryCreated":{"relativePath":"docs/specs"}}"""
                else -> "{}"
            }
        }
        val (live, _) = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()

        val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { envId, method, params, cid -> live.runtime.performCanonicalRpc(envId, method, params, cid) },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = LiveTerminalFrameState(clockMs = { 1_000L }),
            runtime = live.runtime,
        )

        // 1. Project-only Files scope (`threadId = null`, blank, or env-only) must fail locally with `not_available`
        //    and NEVER invoke `create_directory` (which fails with `protected_location` inside Git repos).
        val countBefore = bridge.sentRpcs.size
        val nullThreadRes = surfaces.createWorkspaceDirectory(
            threadId = null,
            relativePath = "docs/specs",
            environmentId = HUB_ENV,
            projectId = "proj-hub",
            explicitCwd = HUB_CWD,
        )
        assertTrue("Project-only createWorkspaceDirectory must fail cleanly", nullThreadRes is CoreValueResult.Failure)
        val failure = nullThreadRes as CoreValueResult.Failure
        assertEquals("not_available", failure.errorCode)
        assertTrue(failure.isUnavailable)

        val blankThreadRes = surfaces.createWorkspaceDirectory(
            threadId = "   ",
            relativePath = "docs/specs",
            environmentId = HUB_ENV,
            explicitCwd = HUB_CWD,
        )
        assertTrue("Blank threadId createWorkspaceDirectory must fail cleanly", blankThreadRes is CoreValueResult.Failure)
        assertEquals("Project-only createWorkspaceDirectory must send zero RPCs", countBefore, bridge.sentRpcs.size)
        assertTrue(
            "Must NEVER call create_directory",
            bridge.sentRpcs.none { it.method == LiveGoatCoreClientDevSurfaces.METHOD_CREATE_DIRECTORY },
        )

        // 2. Thread-scoped remote peer Files scope succeeds via `workspace_create_directory` with `machine` + `threadId`.
        val remoteThreadRes = surfaces.createWorkspaceDirectory(
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
            relativePath = "docs/specs",
        )
        assertEquals(CoreValueResult.Success("docs/specs"), remoteThreadRes)
        val mkdirRpc = bridge.sentRpcs.last { it.method == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY }
        assertEquals(HUB_ENV, mkdirRpc.environmentId)
        val mkdirParams = JSONObject(mkdirRpc.paramsJson)
        assertEquals(REMOTE_CWD, mkdirParams.getString("cwd"))
        assertEquals(REMOTE_THREAD_ID, mkdirParams.getString("threadId"))
        assertEquals("docs/specs", mkdirParams.getString("relativePath"))
        assertEquals(REMOTE_NODE, mkdirParams.getJSONObject("machine").getString("nodeId"))
    }

}
