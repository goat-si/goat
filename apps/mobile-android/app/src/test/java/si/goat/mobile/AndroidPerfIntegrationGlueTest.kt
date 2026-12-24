package si.goat.mobile

import android.content.ComponentCallbacks2
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.core.rpc.LiveGoatCoreClientRpc
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.app.GoatJvmCacheMemoryTrimParticipant
import si.goat.mobile.app.MemoryPressureLevel
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
// The real application points the shared media cache at its own folder in the background, in the middle of a test.
@Config(sdk = [34], application = android.app.Application::class)
class AndroidPerfIntegrationGlueTest {

    private val tempDir = Files.createTempDirectory("goat-perf-glue-test").toFile()

    @Before
    fun setUp() {
        UnifiedMediaCache.initCacheDir(tempDir)
        UnifiedMediaCache.clearAll()
        SyntaxHighlighter.clearCacheForTests()
    }

    @After
    fun tearDown() {
        UnifiedMediaCache.clearAll()
        SyntaxHighlighter.clearCacheForTests()
        tempDir.deleteRecursively()
    }

    @Test
    fun jvmCacheTrimParticipantClearsMediaMemoryAndSyntaxCachesWhilePreservingDisk() {
        UnifiedMediaCache.putMemory(
            "glue-img-1",
            CachedDecodedMedia.Svg(xml = "<svg/>", byteCount = 64),
        )
        UnifiedMediaCache.putDiskBytes("glue-img-1", byteArrayOf(1, 2, 3, 4), mimeType = "image/svg+xml")
        SyntaxHighlighter.highlight("val answer = 42", "kotlin", isDark = true)

        assertNotNull(UnifiedMediaCache.getMemory("glue-img-1"))
        assertNotNull(UnifiedMediaCache.getDisk("glue-img-1"))
        assertTrue(SyntaxHighlighter.cachedEntryCountForTests() > 0)

        val participant = GoatJvmCacheMemoryTrimParticipant()
        participant.onUiHidden()
        assertNull("onUiHidden should clear L1 media memory", UnifiedMediaCache.getMemory("glue-img-1"))
        assertNotNull("onUiHidden must preserve L2 media disk", UnifiedMediaCache.getDisk("glue-img-1"))

        UnifiedMediaCache.putMemory(
            "glue-img-1",
            CachedDecodedMedia.Svg(xml = "<svg/>", byteCount = 64),
        )
        participant.onTrimMemory(
            ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE,
            MemoryPressureLevel.MODERATE,
        )
        assertNull("onTrimMemory should clear L1 media memory", UnifiedMediaCache.getMemory("glue-img-1"))
        assertNotNull("onTrimMemory must preserve L2 media disk", UnifiedMediaCache.getDisk("glue-img-1"))
        assertEquals(
            "onTrimMemory should clear SyntaxHighlighter LRU cache",
            0,
            SyntaxHighlighter.cachedEntryCountForTests(),
        )
    }

    @Test
    fun liveBotAvatarCacheClearMemoryEvictsRamAndPreservesDisk() = runTest {
        val url = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"
        val cache = LiveBotAvatarCache(diskNamespace = "glue-avatar-test")
        var fetches = 0
        val bytes = byteArrayOf(10, 20, 30, 40)

        val first = cache.getOrFetch("env-1", url) {
            fetches += 1
            bytes
        }
        assertEquals(1, fetches)
        assertNotNull(cache.get("env-1", url))
        assertEquals(bytes.toList(), first.toList())

        cache.clearMemory()
        assertNull("clearMemory must evict in-memory avatar bytes", cache.get("env-1", url))

        val second = cache.getOrFetch("env-1", url) {
            fetches += 1
            byteArrayOf(99)
        }
        assertEquals("L2 disk hit must avoid network refetch", 1, fetches)
        assertEquals(bytes.toList(), second.toList())
    }

    @Test
    fun rpcCancellationTimeoutAndDisconnectInvokeBridgeCancelRpcRequest() = runTest {
        val cancelledIds = CopyOnWriteArrayList<String>()
        val nextId = AtomicInteger(1)
        val delegate = FakeNativeClientBridge()
        val bridge = object : NativeClientBridge by delegate {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): NativeRpcOutboundFrame {
                val id = "rpc-${nextId.getAndIncrement()}"
                return NativeRpcOutboundFrame(
                    environmentId = environmentId,
                    socketId = socketId,
                    attachmentEpoch = attachmentEpoch,
                    payloadJson = "{}",
                    requestId = id,
                    subscriptionId = null,
                    clientRequestId = clientRequestId,
                )
            }

            override fun cancelRpcRequest(requestId: String): Boolean {
                cancelledIds.add(requestId)
                return true
            }
        }
        val socket = LiveGoatCoreClientRuntime.AttachedSocket(
            environmentId = "env-1",
            socketId = "sock-1",
            attachmentEpoch = 1L,
        )
        val rpc = LiveGoatCoreClientRpc(
            bridge = bridge,
            resolveAttachedSocket = { socket },
            clockMs = { 1000L },
        )

        // 1. Direct RPC timeout cancels Rust pending slot
        val timedOut = async {
            rpc.performCanonicalRpc(
                explicitEnvironmentId = "env-1",
                method = "send_input",
                params = JSONObject().put("text", "hi"),
                clientRequestId = "c1",
                timeoutMs = 100L,
            )
        }
        runCurrent()
        advanceTimeBy(150L)
        runCurrent()
        val res = timedOut.await()
        assertTrue(res is CoreValueResult.Failure)
        assertEquals(listOf("rpc-1"), cancelledIds.toList())

        // 2. Single-flight read RPC: cancelling the sole waiter cancels Rust pending slot
        val readJob = async {
            rpc.performCanonicalRpc(
                explicitEnvironmentId = "env-1",
                method = "read_page",
                params = JSONObject().put("threadId", "t-1"),
                clientRequestId = "c2",
                timeoutMs = 5_000L,
            )
        }
        runCurrent()
        readJob.cancel()
        runCurrent()
        assertEquals(listOf("rpc-1", "rpc-2"), cancelledIds.toList())

        // 3. Environment disconnect cancels all remaining pending slots
        val pendingDirect = async {
            rpc.performCanonicalRpc(
                explicitEnvironmentId = "env-1",
                method = "stop_thread",
                params = JSONObject().put("threadId", "t-2"),
                clientRequestId = "c3",
                timeoutMs = 5_000L,
            )
        }
        runCurrent()
        rpc.failPendingRpcsForEnvironment("env-1", "disconnected")
        runCurrent()
        assertTrue(pendingDirect.await() is CoreValueResult.Failure)
        assertEquals(listOf("rpc-1", "rpc-2", "rpc-3"), cancelledIds.toList())
    }
}
