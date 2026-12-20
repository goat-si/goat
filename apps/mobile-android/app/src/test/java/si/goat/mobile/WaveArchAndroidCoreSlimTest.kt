package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveArchAndroidCoreSlimTest {

    private fun resolveMobileMainSourceRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate mobile main source root from cwd=${File(".").absolutePath}")
    }

    private fun ownedCoreSlimSourceFiles(): List<File> {
        val root = resolveMobileMainSourceRoot()
        val coreDirs = listOf(
            File(root, "core/rpc"),
            File(root, "core/transport"),
            File(root, "core/ffi"),
        )
        val coreFiles = coreDirs.flatMap { dir ->
            dir.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        }
        val devSurfacesFiles = File(root, "features/devtools")
            .listFiles { file ->
                file.isFile && file.name.startsWith("LiveGoatCoreClientDevSurfaces") && file.extension == "kt"
            }
            ?.toList()
            .orEmpty()
        return (coreFiles + devSurfacesFiles).sortedBy { it.path }
    }

    @Test
    fun allOwnedCoreAndDevSurfaceFilesAreStrictlyUnder800Lines() {
        val files = ownedCoreSlimSourceFiles()
        assertTrue("Expected owned Kotlin files under core/{rpc,transport,ffi} and devtools", files.size >= 20)
        val violations = files.mapNotNull { file ->
            val lines = file.readLines().size
            if (lines >= 800) "${file.name} ($lines lines)" else null
        }
        assertTrue(
            "Every file in core/{rpc,transport,ffi}/** and features/devtools/LiveGoatCoreClientDevSurfaces*.kt must be strictly < 800 lines, found: $violations",
            violations.isEmpty(),
        )
    }

    @Test
    fun decomposedNonFfiFilesIntroduceZeroJavaReflectionOrDynamicProxies() {
        val root = resolveMobileMainSourceRoot()
        val devSurfacesFiles = File(root, "features/devtools")
            .listFiles { file ->
                file.isFile && file.name.startsWith("LiveGoatCoreClientDevSurfaces") && file.extension == "kt"
            }
            ?.toList()
            .orEmpty()
        val liveClientFiles = File(root, "core/rpc")
            .listFiles { file ->
                file.isFile && file.extension == "kt" &&
                    (file.name.startsWith("LiveGoatCoreClient") || file.name.startsWith("CutoverGated") || file.name.startsWith("Unbound"))
            }
            ?.toList()
            .orEmpty()
        val forbidden = listOf("java.lang.reflect.Proxy", "Proxy.newProxyInstance", "Class.forName")
        val hits = mutableListOf<String>()
        for (file in (devSurfacesFiles + liveClientFiles)) {
            val text = file.readText()
            for (needle in forbidden) {
                if (needle in text) hits += "${file.name} contains $needle"
            }
        }
        assertTrue("Decomposed RPC/DevSurfaces files must remain R8-safe with zero dynamic proxies: $hits", hits.isEmpty())
    }

    @Test
    fun build7BurstSafeguards_prefilterCoalesceAndWaveStaggerIntact() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val ws = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen Relay"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
            ),
        )
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = ws,
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { tid ->
                ThreadDetailSnapshot(tid, tid, "Mac Studio", "Claude", false, emptyList())
            },
            isConnected = { true },
            clockMs = { 1_766_300_000_000L },
            coalesceScope = backgroundScope,
            cardsPublishDebounceMs = 48L,
            coalesceYieldOnly = false,
        )

        // Unhandled frame type must be pre-filtered without parsing JSON.
        val ignored = frames.handleInboundFrame("env-1", "sock-1", """{"type":"ping_keepalive","ts":1}""")
        assertEquals("ping_keepalive", ignored)
        assertEquals(0L, frames.inboundJsonParseCount.get())

        // Burst of 24 card_changed frames coalesces into a single debounced workspace publish.
        repeat(24) { idx ->
            frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "card_changed")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", "thr-$idx")
                            .put("title", "Thread $idx")
                            .put("updatedAt", "2026-12-20T12:00:00Z"),
                    )
                    .toString(),
            )
        }
        advanceTimeBy(20L)
        runCurrent()
        assertEquals("Debounce window (48ms) must not publish early at 20ms", 0L, frames.publishCardsCount.get())
        advanceTimeBy(40L)
        runCurrent()
        assertEquals(24, ws.value.threads.size)
        assertEquals(1L, frames.publishCardsCount.get())

        // Build 7 20-host startup wave stagger: first 4 hosts immediate, >=4 staggered >0ms.
        assertEquals(0L, LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(0))
        assertEquals(0L, LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(3))
        assertTrue(LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(4) > 0L)
        assertTrue(LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(20) >= LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(8))
    }

    @Test
    fun p008SingleWriterStreamGuardAndNonAssistantSuppressionIntactAfterSplit() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val ws = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen Relay"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
            ),
        )
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val deltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = ws,
            pairingFlow = MutableStateFlow(si.goat.mobile.core.auth.PairingState.Ready),
            threadFlows = threadFlows,
            streamingDeltaFlows = deltaFlows,
            hostLookup = { null },
            allHostsProvider = { emptyList() },
            ioDispatcher = dispatcher,
            clockMs = { 1_766_300_000_000L },
        )

        // Non-assistant streamKind must never leak into assistant delta flow.
        runtime.frames.handleInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "text_append")
                .put("threadId", "thr-1")
                .put("itemId", "cmd-1")
                .put("streamKind", "command_output")
                .put("text", "secret shell output")
                .toString(),
        )
        assertTrue(runtime.frames.isNonAssistantStreamItem("env-1", "thr-1", "cmd-1"))
        assertEquals("", deltaFlows["env-1::thr-1"]?.value.orEmpty())

        // Raw assistant text_append owns the stream buffer; duplicate VISIBLE_THREAD_DELTA must not double tokens.
        runtime.frames.handleInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "text_append")
                .put("threadId", "thr-1")
                .put("itemId", "asst-1")
                .put("streamKind", "assistant_text")
                .put("text", "Hello")
                .toString(),
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-1",
                threadId = "thr-1",
                itemId = "asst-1",
                text = "Hello",
                isFinal = false,
                streamKind = "assistant_text",
            ),
        )
        runtime.scheduleDrain()
        runCurrent()
        assertEquals("Hello", deltaFlows["env-1::thr-1"]?.value)
    }

    @Test
    fun devSurfacesSplitPreservesDiffReissueWorkspaceNormalizeAndTerminalChunking() = runTest {
        val rpcLog = CopyOnWriteArrayList<Pair<String, JSONObject>>()
        var fileContentAttempts = 0
        val terminalState = LiveTerminalFrameState(clockMs = { 1_000L })
        val devSurfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { _, method, params, _ ->
                rpcLog.add(method to params)
                when (method) {
                    LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF -> CoreValueResult.Success(
                        JSONObject()
                            .put("from", "aaaa")
                            .put("to", "bbbb")
                            .put(
                                "files",
                                JSONArray().put(
                                    JSONObject().put("path", "src/Main.kt").put("changeType", "change"),
                                ),
                            )
                            .toString(),
                    )
                    LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS -> {
                        fileContentAttempts += 1
                        if (fileContentAttempts == 1) {
                            CoreValueResult.Failure("ask vcs_diff first", errorCode = "bad_frame")
                        } else {
                            CoreValueResult.Success(
                                JSONObject()
                                    .put("oldText", "val a = 1")
                                    .put("newText", "val a = 2")
                                    .toString(),
                            )
                        }
                    }
                    LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES -> CoreValueResult.Success(
                        JSONObject().put("entries", JSONArray()).toString(),
                    )
                    else -> CoreValueResult.Success("{}")
                }
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = terminalState,
        )

        val diffFile = devSurfaces.loadDiffFile("env-1::thr-1", DiffScope.WORKING_TREE, "src/Main.kt")
        assertTrue("Expected retry reissue to succeed, got $diffFile", diffFile is CoreValueResult.Success)
        assertEquals(2, fileContentAttempts)

        val filesRes = devSurfaces.loadFilesSnapshot("env-1::thr-1", ".")
        assertTrue(filesRes is CoreValueResult.Success)
        val listParams = rpcLog.last { it.first == LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES }.second
        assertEquals("", listParams.getString("directoryPath"))

        val emoji = "\uD83D\uDE80"
        val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16("a".repeat(9) + emoji + "z", maxUtf16Units = 10)
        assertEquals(2, chunks.size)
        assertEquals(9, chunks[0].length)
        assertEquals(emoji + "z", chunks[1])
    }

    @Test
    fun liveGoatCoreClientDelegatesRichContentAndPreferencesCleanlyAfterSplit() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_300_000_000L },
        )
        assertFalse(java.lang.reflect.Proxy.isProxyClass(client.javaClass))
        assertEquals(CoreActionResult.Accepted, client.clearVolatileCache())
        assertNotNull(client.observeEnvironmentLink("env-1"))
        assertNotNull(client.observeAwaitingUser("env-1", "thr-1"))
        assertTrue(client.heldThreadRefs().isEmpty())
        assertEquals("env-1::thr-9", client.threadKey("env-1", "thr-9"))
    }
}
