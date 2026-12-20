package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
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
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenMediaProxyClient
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.media.PreviewMediaHostCalls
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.FleetRoutedMediaHostCalls
import si.goat.mobile.features.media.studio.MEDIA_DISK_CACHE_DEFAULT_TTL_MS
import si.goat.mobile.features.media.studio.MEDIA_DISK_CACHE_MAX_IMAGES
import si.goat.mobile.features.media.studio.MEDIA_DISK_CACHE_MAX_IMAGE_BYTES
import si.goat.mobile.features.media.studio.MEDIA_DISK_CACHE_MAX_VIDEOS
import si.goat.mobile.features.media.studio.MEDIA_DISK_CACHE_MAX_VIDEO_BYTES
import si.goat.mobile.features.media.studio.MediaDiskLruCache
import si.goat.mobile.features.media.studio.PenMediaCacheKind
import si.goat.mobile.features.media.studio.PenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.PenMediaDiskCacheConfig
import si.goat.mobile.features.media.studio.PenMediaDiskCacheEntry
import si.goat.mobile.features.media.studio.PenMediaDiskCacheReservation
import si.goat.mobile.features.media.studio.PenMediaDiskCacheStats
import si.goat.mobile.features.media.studio.ResolvedVideoSource
import si.goat.mobile.features.media.studio.UniFFIPenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.UnifiedMediaStore
import si.goat.mobile.features.media.studio.VideoViewResourceHolder
import si.goat.mobile.features.media.studio.attachmentMediaCacheKey
import si.goat.mobile.features.media.studio.extractFleetRoutedFields
import si.goat.mobile.features.media.studio.parseMediaDiskScope
import si.goat.mobile.features.media.studio.resolveStreamingVideoSource
import java.io.File
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Focused verification suite for Wave-Wire-Android-3:
 * 1. RS-4: Rust `PenMediaDiskCache` delegation in `MediaBitmapCache.kt` (deleting local disk
 *    eviction/temp-file/meta-sidecar logic, delegating `.part` publish, TTL, LRU, and env purge).
 * 2. PAR-03: Rust `PenHttpMedia.registerMediaProxyRoute` / `unregisterMediaProxyRoute` Range 206
 *    streaming in `LivePenHttp.kt` and `MediaVideoPlayer.kt` (deleting full-blob video buffering).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class WaveWireAndroid3Test {

    private class FakeRustPenMediaDiskCacheBackend(
        private val dir: File,
        private val cfg: PenMediaDiskCacheConfig = PenMediaDiskCacheConfig(
            mediaCacheDir = dir.absolutePath,
            maxImages = MEDIA_DISK_CACHE_MAX_IMAGES,
            maxImageBytes = MEDIA_DISK_CACHE_MAX_IMAGE_BYTES,
            maxVideos = MEDIA_DISK_CACHE_MAX_VIDEOS,
            maxVideoBytes = MEDIA_DISK_CACHE_MAX_VIDEO_BYTES,
            ttlMs = MEDIA_DISK_CACHE_DEFAULT_TTL_MS,
        ),
    ) : PenMediaDiskCacheBackend {
        val entries = LinkedHashMap<String, PenMediaDiskCacheEntry>()
        val preparedParts = CopyOnWriteArrayList<String>()
        val publishedKeys = CopyOnWriteArrayList<String>()
        val abortedParts = CopyOnWriteArrayList<String>()
        val purgedEnvs = CopyOnWriteArrayList<String>()
        val prunedAt = CopyOnWriteArrayList<Long>()
        var failNextPublish = false
        private val seq = AtomicInteger(0)

        init {
            dir.mkdirs()
        }

        override fun config(): PenMediaDiskCacheConfig = cfg

        override fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind): String =
            "${kind.name.lowercase()}:$environmentId:$path"

        override fun preparePartPath(
            environmentId: String,
            path: String,
            kind: PenMediaCacheKind,
        ): PenMediaDiskCacheReservation {
            val key = cacheKey(environmentId, path, kind)
            val id = seq.incrementAndGet()
            val safe = key.hashCode().toUInt().toString(16)
            val part = File(dir, "$safe.$id.part").absolutePath
            val finalPath = File(dir, "$safe.bin").absolutePath
            preparedParts.add(part)
            return PenMediaDiskCacheReservation(cacheKey = key, partPath = part, finalPath = finalPath)
        }

        override fun publishPart(
            environmentId: String,
            path: String,
            kind: PenMediaCacheKind,
            partPath: String,
            contentType: String,
            nowMs: Long,
        ): PenMediaDiskCacheEntry {
            if (failNextPublish) {
                failNextPublish = false
                error("simulated rust publish_part failure")
            }
            val partFile = File(partPath)
            require(partFile.isFile && partFile.length() > 0L) { "part file missing or empty" }
            val key = cacheKey(environmentId, path, kind)
            val safe = key.hashCode().toUInt().toString(16)
            val finalFile = File(dir, "$safe.bin")
            if (finalFile.exists()) finalFile.delete()
            check(partFile.renameTo(finalFile)) { "rename failed" }
            val entry = PenMediaDiskCacheEntry(
                cacheKey = key,
                environmentId = environmentId,
                path = path,
                kind = kind,
                filePath = finalFile.absolutePath,
                contentType = contentType.ifBlank { "application/octet-stream" },
                sizeBytes = finalFile.length(),
                createdAtMs = nowMs,
                lastAccessedAtMs = nowMs,
                expiresAtMs = nowMs + cfg.ttlMs,
            )
            entries[key] = entry
            publishedKeys.add(key)
            return entry
        }

        override fun lookup(
            environmentId: String,
            path: String,
            kind: PenMediaCacheKind,
            nowMs: Long,
        ): PenMediaDiskCacheEntry? {
            val key = cacheKey(environmentId, path, kind)
            val existing = entries[key] ?: return null
            if (existing.expiresAtMs <= nowMs || !File(existing.filePath).isFile) {
                entries.remove(key)
                File(existing.filePath).delete()
                return null
            }
            val updated = existing.copy(lastAccessedAtMs = nowMs)
            entries[key] = updated
            return updated
        }

        override fun abortPart(partPath: String): Boolean {
            abortedParts.add(partPath)
            return File(partPath).delete()
        }

        override fun purgeEnvironment(environmentId: String): Int {
            purgedEnvs.add(environmentId)
            val matching = entries.values.filter { it.environmentId == environmentId }.map { it.cacheKey }
            matching.forEach { k ->
                entries.remove(k)?.let { File(it.filePath).delete() }
            }
            return matching.size
        }

        override fun prune(nowMs: Long): PenMediaDiskCacheStats {
            prunedAt.add(nowMs)
            val expired = entries.values.filter { it.expiresAtMs <= nowMs }.map { it.cacheKey }
            expired.forEach { k ->
                entries.remove(k)?.let { File(it.filePath).delete() }
            }
            return stats(nowMs).copy(evictedEntries = expired.size)
        }

        override fun stats(nowMs: Long): PenMediaDiskCacheStats {
            val live = entries.values.filter { it.expiresAtMs > nowMs }
            val imgs = live.filter { it.kind == PenMediaCacheKind.IMAGE }
            val vids = live.filter { it.kind == PenMediaCacheKind.VIDEO }
            return PenMediaDiskCacheStats(
                imageCount = imgs.size,
                imageBytes = imgs.sumOf { it.sizeBytes },
                videoCount = vids.size,
                videoBytes = vids.sumOf { it.sizeBytes },
                evictedEntries = 0,
            )
        }

        override fun clear(): Int {
            val count = entries.size
            entries.values.forEach { File(it.filePath).delete() }
            entries.clear()
            return count
        }
    }

    private fun testHost(envId: String = "env-1") = PersistedPairedHost(
        environmentId = envId,
        label = "Mac Studio",
        nodeId = "node-1",
        remoteNoisePubB64 = "remote-pub",
        deviceId = "dev-1",
        relays = listOf("wss://relay.example"),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    private fun testIdentity() = PenPhoneIdentityRecord(
        "phone-1",
        "phone-pub",
        "sign-pub",
        "phone-secret-key",
    )

    @Test
    fun rs4_unifiedMediaStoreDelegatesDiskLifecycleTtlAndEnvironmentPurgeToRustBackend() {
        val dir = Files.createTempDirectory("wave-wire-a3-disk").toFile()
        try {
            val clock = AtomicLong(1_000_000L)
            val backend = FakeRustPenMediaDiskCacheBackend(dir)
            val store = UnifiedMediaStore(
                initialDiskDir = dir,
                diskBackendFactory = { backend },
                clockMs = { clock.get() },
            )

            val env1Key = attachmentMediaCacheKey("env-alpha", "thr-1", "att-1")
            val env2Key = attachmentMediaCacheKey("env-beta", "thr-2", "att-2")
            assertEquals("env-alpha" to env1Key, parseMediaDiskScope(env1Key))

            // Atomic .part staging -> publish via Rust backend
            val staging = store.prepareDiskStagingFile(env1Key)
            assertTrue("Expected .part staging path from Rust backend", staging.name.endsWith(".part"))
            staging.writeBytes(byteArrayOf(1, 2, 3, 4, 5))
            val committed = store.commitDiskStagingFile(env1Key, staging, mimeType = "image/png", name = "photo.png")
            assertNotNull(committed)
            assertFalse("Part file must be atomically renamed on publish", staging.exists())
            assertEquals(1, backend.publishedKeys.size)

            // Lookup delegates to Rust backend and preserves contentType
            val hit = store.getDisk(env1Key)
            assertNotNull(hit)
            assertEquals("image/png", hit?.mimeType)
            assertEquals(5L, hit?.file?.length())

            // Second environment + L1 memory entries
            store.putDiskBytes(env2Key, byteArrayOf(9, 8, 7), mimeType = "image/webp")
            store.putMemory(env1Key, CachedDecodedMedia.Svg("<svg/>", byteCount = 32))
            store.putMemory(env2Key, CachedDecodedMedia.Svg("<svg/>", byteCount = 32))
            assertEquals(8L, store.diskSizeBytes())

            // Environment purge evicts BOTH L1 memory and Rust L2 disk for env-alpha only
            val purged = store.purgeEnvironment("env-alpha")
            assertEquals(1, purged)
            assertEquals(listOf("env-alpha"), backend.purgedEnvs.toList())
            assertNull("env-alpha L1 memory must be purged", store.getMemory(env1Key))
            assertNull("env-alpha L2 disk must be purged", store.getDisk(env1Key))
            assertNotNull("env-beta L1 memory must remain", store.getMemory(env2Key))
            assertNotNull("env-beta L2 disk must remain", store.getDisk(env2Key))

            // Failed publish aborts .part file cleanly via backend.abortPart
            backend.failNextPublish = true
            val failedPart = store.prepareDiskStagingFile(env2Key)
            failedPart.writeBytes(byteArrayOf(7, 7))
            assertNull(store.commitDiskStagingFile(env2Key, failedPart, mimeType = "image/png"))
            assertTrue("Failed publish must call abortPart", backend.abortedParts.contains(failedPart.absolutePath))
            assertFalse("Aborted .part file must be removed", failedPart.exists())

            // 7-day TTL expiry delegates through prune/stats
            clock.addAndGet(MEDIA_DISK_CACHE_DEFAULT_TTL_MS + 1L)
            val pruneStats = store.pruneDiskCache()
            assertNotNull(pruneStats)
            assertEquals(1, pruneStats?.evictedEntries)
            assertEquals(0, pruneStats?.imageCount)
            assertNull("Expired entry must miss after 7-day TTL", store.getDisk(env2Key))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun rs4_mediaDiskLruCacheDelegatesToInjectedBackendAndRejectsEmptyWrite() {
        val dir = Files.createTempDirectory("wave-wire-a3-lru").toFile()
        try {
            val backend = FakeRustPenMediaDiskCacheBackend(dir)
            val adapter = MediaDiskLruCache(dir, backend = backend, clockMs = { 5_000L })

            assertNull(adapter.putBytes("att:env-1:t1:empty", ByteArray(0)))
            assertTrue(backend.publishedKeys.isEmpty())

            val file = adapter.putBytes("att:env-1:t1:a1", byteArrayOf(42, 43), mimeType = "image/jpeg")
            assertNotNull(file)
            assertEquals(2L, adapter.totalBytes())
            assertEquals("image/jpeg", adapter.get("att:env-1:t1:a1")?.mimeType)

            adapter.evictAll()
            assertEquals(0L, adapter.totalBytes())
            assertNull(adapter.get("att:env-1:t1:a1"))
        } finally {
            dir.deleteRecursively()
        }
    }

    // Synthetic UniFFI-shaped classes verifying exact reflection calls in UniFFIPenMediaDiskCacheBackend.
    enum class FakeFfiPenMediaCacheKind { IMAGE, VIDEO }

    data class FakeFfiPenMediaDiskCacheConfig(
        var mediaCacheDir: String,
        var maxImages: UInt,
        var maxImageBytes: ULong,
        var maxVideos: UInt,
        var maxVideoBytes: ULong,
        var ttlMs: ULong,
    )

    data class FakeFfiPenMediaDiskCacheReservation(
        val cacheKey: String,
        val partPath: String,
        val finalPath: String,
    )

    data class FakeFfiPenMediaDiskCacheEntry(
        val cacheKey: String,
        val environmentId: String,
        val path: String,
        val kind: FakeFfiPenMediaCacheKind,
        val filePath: String,
        val contentType: String,
        val sizeBytes: ULong,
        val createdAtMs: Long,
        val lastAccessedAtMs: Long,
        val expiresAtMs: Long,
    )

    data class FakeFfiPenMediaDiskCacheStats(
        val imageCount: UInt,
        val imageBytes: ULong,
        val videoCount: UInt,
        val videoBytes: ULong,
        val evictedEntries: UInt,
    )

    class FakeFfiPenMediaDiskCache(private val cfg: FakeFfiPenMediaDiskCacheConfig) {
        fun config(): FakeFfiPenMediaDiskCacheConfig = cfg
        fun cacheKey(environmentId: String, path: String, kind: FakeFfiPenMediaCacheKind): String =
            "ffi-${kind.name.lowercase()}-$environmentId-$path"

        fun preparePartPath(
            environmentId: String,
            path: String,
            kind: FakeFfiPenMediaCacheKind,
        ): FakeFfiPenMediaDiskCacheReservation = FakeFfiPenMediaDiskCacheReservation(
            cacheKey = cacheKey(environmentId, path, kind),
            partPath = "${cfg.mediaCacheDir}/k.1.part",
            finalPath = "${cfg.mediaCacheDir}/k.bin",
        )

        fun publishPart(
            environmentId: String,
            path: String,
            kind: FakeFfiPenMediaCacheKind,
            partPath: String,
            contentType: String,
            nowMs: Long,
        ): FakeFfiPenMediaDiskCacheEntry = FakeFfiPenMediaDiskCacheEntry(
            cacheKey = cacheKey(environmentId, path, kind),
            environmentId = environmentId,
            path = path,
            kind = kind,
            filePath = "${cfg.mediaCacheDir}/k.bin",
            contentType = contentType,
            sizeBytes = 128UL,
            createdAtMs = nowMs,
            lastAccessedAtMs = nowMs,
            expiresAtMs = nowMs + cfg.ttlMs.toLong(),
        )

        fun lookup(
            environmentId: String,
            path: String,
            kind: FakeFfiPenMediaCacheKind,
            nowMs: Long,
        ): FakeFfiPenMediaDiskCacheEntry = publishPart(environmentId, path, kind, "", "image/png", nowMs)

        fun abortPart(partPath: String): Boolean = partPath.endsWith(".part")
        fun purgeEnvironment(environmentId: String): UInt = if (environmentId == "env-1") 3U else 0U
        fun prune(nowMs: Long): FakeFfiPenMediaDiskCacheStats =
            FakeFfiPenMediaDiskCacheStats(1U, 128UL, 0U, 0UL, 2U)

        fun stats(nowMs: Long): FakeFfiPenMediaDiskCacheStats =
            FakeFfiPenMediaDiskCacheStats(1U, 128UL, 0U, 0UL, 0U)

        fun clear(): UInt = 4U
    }

    @Test
    fun rs4_uniffiReflectionBackendMapsAllPenMediaDiskCacheExportsCorrectly() {
        val ffiCfg = FakeFfiPenMediaDiskCacheConfig(
            mediaCacheDir = "/data/cache/goat-pen-media-cache",
            maxImages = 100U,
            maxImageBytes = MEDIA_DISK_CACHE_MAX_IMAGE_BYTES.toULong(),
            maxVideos = 12U,
            maxVideoBytes = MEDIA_DISK_CACHE_MAX_VIDEO_BYTES.toULong(),
            ttlMs = MEDIA_DISK_CACHE_DEFAULT_TTL_MS.toULong(),
        )
        val rawHandle = FakeFfiPenMediaDiskCache(ffiCfg)
        val backend = UniFFIPenMediaDiskCacheBackend.fromHandleForTest(
            handle = rawHandle,
            kindEnumClassName = FakeFfiPenMediaCacheKind::class.java.name,
        )

        assertEquals(100, backend.config().maxImages)
        assertEquals(MEDIA_DISK_CACHE_MAX_IMAGE_BYTES, backend.config().maxImageBytes)
        assertEquals("ffi-image-env-1-/a.png", backend.cacheKey("env-1", "/a.png", PenMediaCacheKind.IMAGE))
        val res = backend.preparePartPath("env-1", "/a.png", PenMediaCacheKind.IMAGE)
        assertTrue(res.partPath.endsWith(".part"))
        val entry = backend.publishPart("env-1", "/a.png", PenMediaCacheKind.IMAGE, res.partPath, "image/png", 10_000L)
        assertEquals(128L, entry.sizeBytes)
        assertEquals(PenMediaCacheKind.IMAGE, entry.kind)
        assertEquals(128L, backend.lookup("env-1", "/a.png", PenMediaCacheKind.IMAGE, 10_500L)?.sizeBytes)
        assertTrue(backend.abortPart(res.partPath))
        assertEquals(3, backend.purgeEnvironment("env-1"))
        assertEquals(2, backend.prune(20_000L).evictedEntries)
        assertEquals(128L, backend.stats(20_000L).imageBytes)
        assertEquals(4, backend.clear())
    }

    @Test
    fun par03_livePenHttpRegistersValidatesTracksAndUnregistersMediaProxyRoutes() = runTest {
        val host = testHost("env-1")
        val registeredRequests = CopyOnWriteArrayList<JSONObject>()
        val unregisteredUrls = CopyOnWriteArrayList<String>()
        var nextRouteUrl = "http://127.0.0.1:41234/media/tok-abc"

        val penHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-1") host else null },
            identityFor = { testIdentity() },
            socketFor = { id -> if (id == "env-1") "sock-1" else null },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = { req ->
                registeredRequests.add(req)
                nextRouteUrl
            },
            unregisterProxyRoute = { url -> unregisteredUrls.add(url) },
        )

        // Valid relative path registers a loopback proxy route with exact Pen RouteFields JSON
        val routeUrl = penHttp.registerMediaProxyRoute("env-1", "/api/media-gen/file/video-1")
        assertEquals("http://127.0.0.1:41234/media/tok-abc", routeUrl)
        assertEquals(1, registeredRequests.size)
        val req = registeredRequests.first()
        assertEquals("node-1", req.getString("nodeId"))
        assertEquals("remote-pub", req.getString("noisePub"))
        assertEquals("phone-secret-key", req.getString("noiseKey"))
        assertEquals("/api/media-gen/file/video-1", req.getString("path"))

        // Idempotent unregister calls native unregister exactly once
        penHttp.unregisterMediaProxyRoute(routeUrl)
        penHttp.unregisterMediaProxyRoute(routeUrl)
        assertEquals(listOf(routeUrl), unregisteredUrls.toList())

        // Non-loopback URL returned by proxy is rejected AND unregistered immediately
        nextRouteUrl = "https://evil.example:443/media/tok-bad"
        val rejected = runCatching { penHttp.registerMediaProxyRoute("env-1", "/api/media-gen/file/video-2") }
        assertTrue("Non-loopback proxy URL must be rejected", rejected.isFailure)
        assertTrue(unregisteredUrls.contains("https://evil.example:443/media/tok-bad"))

        // Traversal path is rejected before calling proxy
        val traversal = runCatching { penHttp.registerMediaProxyRoute("env-1", "/api/media-gen/../secret") }
        assertTrue("Path traversal must be rejected", traversal.isFailure)

        // Fleet-encoded target appends ?machine=... and routes via hub transport env
        nextRouteUrl = "http://127.0.0.1:41235/media/tok-fleet"
        val fleetTarget = LiveMediaHostCalls.encodeFleetTarget("env-1", "peer-gpu-2")
        val fleetUrl = penHttp.registerMediaProxyRoute(fleetTarget, "/api/media-gen/file/v3")
        assertEquals("http://127.0.0.1:41235/media/tok-fleet", fleetUrl)
        assertEquals("/api/media-gen/file/v3?machine=peer-gpu-2", registeredRequests.last().getString("path"))

        // Environment purge unregisters all active routes for that environment
        val purgedCount = penHttp.purgeEnvironmentMediaProxyRoutes("env-1")
        assertEquals(1, purgedCount)
        assertTrue(unregisteredUrls.contains(fleetUrl))
    }

    @Test
    fun par03_livePenHttpCancelingInFlightProxyRegistrationUnregistersLateRoute() = runTest {
        val host = testHost("env-cancel")
        val gate = CompletableDeferred<String>()
        val unregisteredUrls = CopyOnWriteArrayList<String>()

        val penHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-cancel") host else null },
            identityFor = { testIdentity() },
            socketFor = { id -> if (id == "env-cancel") "sock-1" else null },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = { gate.await() },
            unregisterProxyRoute = { url -> unregisteredUrls.add(url) },
        )

        val failedRes = async {
            runCatching { penHttp.registerMediaProxyRoute("env-cancel", "/api/media-gen/file/clip-slow") }
        }
        runCurrent()
        // Concurrent environment purge while registration is in flight must fence the late result
        // AND fail with a normal error (not CancellationException) so MediaVideoPlayer enters ERROR + Retry.
        penHttp.purgeEnvironmentMediaProxyRoutes("env-cancel")
        gate.complete("http://127.0.0.1:41299/media/late-route")
        runCurrent()
        val outcome = failedRes.await()
        assertTrue("Purge-fenced registration must fail", outcome.isFailure)
        assertFalse(
            "Purge-fenced registration must not throw CancellationException (would wedge VideoView in LOADING)",
            outcome.exceptionOrNull() is kotlinx.coroutines.CancellationException,
        )
        assertEquals(listOf("http://127.0.0.1:41299/media/late-route"), unregisteredUrls.toList())
    }

    @Test
    fun par03_sharedDeduplicatedProxyUrlRefcountsAndStalePurgeDoesNotKillNewActiveStream() = runTest {
        val host = testHost("env-shared")
        val staleGate = CompletableDeferred<String>()
        val unregisteredUrls = CopyOnWriteArrayList<String>()
        var callNum = 0
        val sharedUrl = "http://127.0.0.1:41300/m/tok/r1/clip.mp4"

        val penHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-shared") host else null },
            identityFor = { testIdentity() },
            socketFor = { id -> if (id == "env-shared") "sock-1" else null },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = {
                callNum += 1
                if (callNum == 1) staleGate.await() else sharedUrl
            },
            unregisterProxyRoute = { url -> unregisteredUrls.add(url) },
        )

        // Call 1 starts, then env purge fences Call 1.
        val staleCall = async {
            runCatching { penHttp.registerMediaProxyRoute("env-shared", "/api/media-gen/file/clip") }
        }
        runCurrent()
        penHttp.purgeEnvironmentMediaProxyRoutes("env-shared")

        // Call 2 & Call 3 register the same path -> Rust returns the same deduplicated URL (refcount = 2).
        assertEquals(sharedUrl, penHttp.registerMediaProxyRoute("env-shared", "/api/media-gen/file/clip"))
        assertEquals(sharedUrl, penHttp.registerMediaProxyRoute("env-shared", "/api/media-gen/file/clip"))

        // Now stale Call 1 finishes with the same deduplicated URL; it MUST fail AND MUST NOT unregister active Call 2/3!
        staleGate.complete(sharedUrl)
        assertTrue(staleCall.await().isFailure)
        assertTrue("Stale fenced call must not kill newer active deduplicated route", unregisteredUrls.isEmpty())

        // Releasing Call 2 decrements refcount 2 -> 1 (must NOT call Rust unregister yet).
        penHttp.unregisterMediaProxyRoute(sharedUrl)
        assertTrue("First release of refcounted route must keep stream alive", unregisteredUrls.isEmpty())

        // Releasing Call 3 decrements refcount 1 -> 0 (NOW calls Rust unregister exactly once).
        penHttp.unregisterMediaProxyRoute(sharedUrl)
        penHttp.unregisterMediaProxyRoute(sharedUrl)
        assertEquals(listOf(sharedUrl), unregisteredUrls.toList())

        // Defense-in-depth: loopback validator rejects query/fragment/authority tricks.
        assertNull(LivePenHttp.validateLoopbackMediaProxyUrl("http://127.0.0.1:41300/m/tok?x=1"))
        assertNull(LivePenHttp.validateLoopbackMediaProxyUrl("http://127.0.0.1:41300/m/tok#frag"))
        assertNotNull(LivePenHttp.validateLoopbackMediaProxyUrl("http://127.0.0.1:41300/m/tok/r1/clip.mp4"))
    }

    @Test
    fun par03_fleetRoutedVideoUnwrapsWireTargetAndPreviewHostNeverHijacksGlobalLivePenHttp() = runTest {
        val hubHost = testHost("env-hub")
        val registeredRequests = CopyOnWriteArrayList<JSONObject>()
        val unregisteredUrls = CopyOnWriteArrayList<String>()
        val livePenHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-hub") hubHost else null },
            identityFor = { testIdentity() },
            socketFor = { id -> if (id == "env-hub") "sock-hub" else null },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = { req ->
                registeredRequests.add(req)
                "http://127.0.0.1:42100/m/tok/r1/fleet.mp4"
            },
            unregisterProxyRoute = { url -> unregisteredUrls.add(url) },
        )

        // FleetRoutedMediaHostCalls wrapping a LiveMediaHostCalls routes unencoded peer ID via wireTarget.
        val liveMediaCalls = LiveMediaHostCalls(livePenHttp)
        val wireTarget = LiveMediaHostCalls.encodeFleetTarget("env-hub", "peer-gpu-9")
        val fleetCalls = FleetRoutedMediaHostCalls(
            delegate = liveMediaCalls,
            peerEnvironmentId = "peer-gpu-9",
            wireTarget = wireTarget,
        )
        val fleetHolder = VideoViewResourceHolder()
        val fleetSource = resolveStreamingVideoSource(
            url = "/api/media-gen/file/fleet-clip",
            environmentId = "peer-gpu-9",
            hostCalls = fleetCalls,
            holder = fleetHolder,
        ).getOrThrow()
        assertTrue(fleetSource is ResolvedVideoSource.ProxyUri)
        assertEquals("/api/media-gen/file/fleet-clip?machine=peer-gpu-9", registeredRequests.single().getString("path"))
        fleetHolder.releaseAll()
        assertEquals(listOf("http://127.0.0.1:42100/m/tok/r1/fleet.mp4"), unregisteredUrls.toList())

        // PreviewMediaHostCalls must NOT hijack a global LivePenHttp instance for env-hub.
        val previewHolder = VideoViewResourceHolder()
        val previewRes = resolveStreamingVideoSource(
            url = "/api/media-gen/file/preview-clip",
            environmentId = "env-hub",
            hostCalls = PreviewMediaHostCalls(),
            holder = previewHolder,
        )
        assertTrue("Preview host calls must not hijack global LivePenHttp", previewRes.isFailure)
        assertEquals(1, registeredRequests.size)

        // R8 obfuscation resilience: private fields renamed to a/b/c still extract (peerEnv, wireTarget, delegate).
        class ObfuscatedFleetWrapper(
            private val a: si.goat.mobile.core.media.MediaHostCalls,
            private val b: String,
            private val c: String,
        )
        val obfuscated = ObfuscatedFleetWrapper(liveMediaCalls, "peer-gpu-9", wireTarget)
        val (extractedPeer, extractedWire, extractedDelegate) = extractFleetRoutedFields(obfuscated)
        assertEquals("peer-gpu-9", extractedPeer)
        assertEquals(wireTarget, extractedWire)
        assertEquals(liveMediaCalls, extractedDelegate)

        // Rebinding the same deduplicated URL on VideoViewResourceHolder releases the prior refcount.
        val rebindUnregistered = CopyOnWriteArrayList<String>()
        val rebindClient = object : PenMediaProxyClient {
            override suspend fun registerMediaProxyRoute(environmentId: String, path: String): String =
                "http://127.0.0.1:42111/m/tok/r1/same.mp4"
            override fun unregisterMediaProxyRoute(routeUrl: String) {
                rebindUnregistered.add(routeUrl)
            }
        }
        val rebindHolder = VideoViewResourceHolder()
        assertTrue(rebindHolder.bindProxyRoute(rebindClient, "http://127.0.0.1:42111/m/tok/r1/same.mp4"))
        assertTrue(rebindHolder.bindProxyRoute(rebindClient, "http://127.0.0.1:42111/m/tok/r1/same.mp4"))
        assertEquals(listOf("http://127.0.0.1:42111/m/tok/r1/same.mp4"), rebindUnregistered.toList())
        rebindHolder.releaseAll()
        assertEquals(2, rebindUnregistered.size)

        // URL rotation preserves existing holder refcount AND purgeEnvironment cleans both rotated URLs.
        var rotatedUrl = "http://127.0.0.1:42201/m/tok/r1/v.mp4"
        val rotationUnregistered = CopyOnWriteArrayList<String>()
        val rotatingHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.DEV,
            hostFor = { id -> if (id == "env-hub") hubHost else null },
            identityFor = { testIdentity() },
            socketFor = { id -> if (id == "env-hub") "sock-hub" else null },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = { rotatedUrl },
            unregisterProxyRoute = { rotationUnregistered.add(it) },
        )
        val firstUrl = rotatingHttp.registerMediaProxyRoute("env-hub", "/api/media-gen/file/rot")
        rotatedUrl = "http://127.0.0.1:42202/m/tok/r2/v.mp4"
        val secondUrl = rotatingHttp.registerMediaProxyRoute("env-hub", "/api/media-gen/file/rot")
        assertTrue("URL rotation must not prematurely kill first holder", rotationUnregistered.isEmpty())
        assertEquals(2, rotatingHttp.purgeEnvironmentMediaProxyRoutes("env-hub"))
        assertEquals(setOf(firstUrl, secondUrl), rotationUnregistered.toSet())
    }

    @Test
    fun rs4_parseMediaDiskScopeCoversAllProductionKeyFormatsAndFencesInFlightWritesAfterPurge() = runTest {
        // P1-3: every production cache key format maps to its real environmentId.
        assertEquals("env-1", parseMediaDiskScope("live:att:env-1:thr-1:att-1").first)
        assertEquals("env-1", parseMediaDiskScope("att:env-1:thr-1:att-1").first)
        assertEquals("env-2", parseMediaDiskScope("live:md:env-2:thr-2:/api/assets/x.png").first)
        assertEquals("env-3", parseMediaDiskScope("bot-avatar-disk:env-3:/api/bots/avatars/av_1.png").first)
        assertEquals("env-4", parseMediaDiskScope("123456:avatar:env-4:/api/bots/avatars/av_1.png@128").first)
        assertEquals("_default", parseMediaDiskScope("avatar::/api/bots/avatars/av_1.png").first)
        assertEquals("env-5", parseMediaDiskScope("avatar-bytes:ns1:env-5|/api/bots/avatars/av_1.png").first)
        assertEquals("env-6", parseMediaDiskScope("live:studio-raw:env-6:/api/media-gen/file/m1").first)
        assertEquals("env-7", parseMediaDiskScope("live:studio:env-7:/api/media-gen/thumb/m1@384").first)
        assertEquals("_default", parseMediaDiskScope("glue-img-1").first)

        // P1-4: in-flight staging & withSingleFlight writes are fenced if purgeEnvironment runs mid-flight.
        val dir = Files.createTempDirectory("wave-wire-a3-fence").toFile()
        try {
            val backend = FakeRustPenMediaDiskCacheBackend(dir)
            val store = UnifiedMediaStore(
                initialDiskDir = dir,
                diskBackendFactory = { backend },
                clockMs = { 50_000L },
            )
            val key = "live:att:env-fenced:thr-1:att-1"
            val gate = CompletableDeferred<Unit>()
            val flight = launch {
                store.withSingleFlight(key) {
                    val staging = store.prepareDiskStagingFile(key)
                    staging.writeBytes(byteArrayOf(1, 2, 3))
                    gate.await()
                    assertNull(
                        "Commit after concurrent purge must be fenced and aborted",
                        store.commitDiskStagingFile(key, staging, mimeType = "image/png"),
                    )
                    assertFalse(
                        "Memory put after concurrent purge must be fenced",
                        store.putMemory(key, CachedDecodedMedia.Svg("<svg/>", byteCount = 16)),
                    )
                }
            }
            runCurrent()
            store.purgeEnvironment("env-fenced")
            gate.complete(Unit)
            flight.join()

            assertNull(store.getDisk(key))
            assertNull(store.getMemory(key))
            assertEquals("Staged .part file must be aborted on fenced commit", 1, backend.abortedParts.size)

            // P1-4: redundant removeDisk calls for same env deduplicate Rust purgeEnvironment calls.
            store.putDiskBytes("avatar-bytes:ns:env-dedup|/api/bots/avatars/a.png", byteArrayOf(5, 6))
            store.removeDisk("avatar-bytes:ns:env-dedup|/api/bots/avatars/a.png")
            store.removeDisk("avatar-bytes:ns:env-dedup|/api/bots/avatars/b.png")
            assertEquals(1, backend.purgedEnvs.count { it == "env-dedup" })

            // R2 P1-2: MediaStudioScreen cross-key pattern (withSingleFlight(memKey) -> putDiskBytes(diskKey) on IO)
            // is fenced by concurrent purgeEnvironment(env) via ThreadLocal asContextElement.
            val studioMemKey = "live:studio:env-studio:/api/media-gen/thumb/m1@384"
            val studioDiskKey = "live:studio-raw:env-studio:/api/media-gen/thumb/m1"
            val studioGate = CompletableDeferred<Unit>()
            val studioFlight = launch {
                store.withSingleFlight(studioMemKey) {
                    studioGate.await()
                    val saved = withContext(Dispatchers.IO) {
                        store.putDiskBytes(studioDiskKey, byteArrayOf(9, 8, 7), mimeType = "image/png")
                    }
                    assertNull("Cross-key disk write after purge must be fenced", saved)
                }
            }
            runCurrent()
            store.purgeEnvironment("env-studio")
            studioGate.complete(Unit)
            studioFlight.join()
            assertNull("Purged studio environment must not be repopulated on disk", store.getDisk(studioDiskKey))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun par03_mediaVideoPlayerStreamsViaProxyRouteAndUnregistersOnDisposeAndRace() = runTest {
        val registeredPaths = CopyOnWriteArrayList<Pair<String, String>>()
        val unregisteredUrls = CopyOnWriteArrayList<String>()
        val proxyGate = CompletableDeferred<String>()
        var useGate = false

        val fakeProxy = object : PenMediaProxyClient {
            private val seq = AtomicInteger(0)
            override suspend fun registerMediaProxyRoute(environmentId: String, path: String): String {
                registeredPaths.add(environmentId to path)
                if (useGate) return proxyGate.await()
                return "http://127.0.0.1:${42000 + seq.incrementAndGet()}/stream/tok"
            }

            override fun unregisterMediaProxyRoute(routeUrl: String) {
                unregisteredUrls.add(routeUrl)
            }
        }

        val holder = VideoViewResourceHolder()
        val previewHostCalls = PreviewMediaHostCalls()

        // 1. Direct HTTPS URL bypasses proxy registration
        val direct = resolveStreamingVideoSource(
            url = "https://cdn.example.com/demo.mp4",
            environmentId = "env-1",
            hostCalls = previewHostCalls,
            holder = holder,
            mediaProxyClient = fakeProxy,
        ).getOrThrow()
        assertTrue(direct is ResolvedVideoSource.DirectUri)
        assertTrue(registeredPaths.isEmpty())

        // 2. Host-relative path & pen.invalid URL stream via Range 206 loopback proxy route
        val proxied1 = resolveStreamingVideoSource(
            url = "http://pen.invalid/api/media-gen/file/clip-1",
            environmentId = "env-1",
            hostCalls = previewHostCalls,
            holder = holder,
            mediaProxyClient = fakeProxy,
        ).getOrThrow()
        assertTrue(proxied1 is ResolvedVideoSource.ProxyUri)
        assertEquals("http://127.0.0.1:42001/stream/tok", (proxied1 as ResolvedVideoSource.ProxyUri).routeUrl)
        assertEquals(listOf("env-1" to "/api/media-gen/file/clip-1"), registeredPaths.toList())

        // 3. Switching to a second video unregisters the first proxy route cleanly
        val proxied2 = resolveStreamingVideoSource(
            url = "/api/media-gen/file/clip-2",
            environmentId = "env-1",
            hostCalls = previewHostCalls,
            holder = holder,
            mediaProxyClient = fakeProxy,
        ).getOrThrow()
        assertEquals("http://127.0.0.1:42002/stream/tok", (proxied2 as ResolvedVideoSource.ProxyUri).routeUrl)
        assertEquals(listOf("http://127.0.0.1:42001/stream/tok"), unregisteredUrls.toList())

        // 4. Disposing player unregisters the active proxy route (idempotent)
        holder.releaseAll()
        holder.releaseAll()
        assertEquals(
            listOf("http://127.0.0.1:42001/stream/tok", "http://127.0.0.1:42002/stream/tok"),
            unregisteredUrls.toList(),
        )

        // 5. Dispose racing with in-flight registration unregisters the late route immediately
        val racingHolder = VideoViewResourceHolder()
        useGate = true
        val deferredResult = async {
            resolveStreamingVideoSource(
                url = "/api/media-gen/file/clip-race",
                environmentId = "env-1",
                hostCalls = previewHostCalls,
                holder = racingHolder,
                mediaProxyClient = fakeProxy,
            )
        }
        runCurrent()
        racingHolder.releaseAll()
        proxyGate.complete("http://127.0.0.1:42999/stream/late")
        val raceResult = deferredResult.await()
        assertTrue("Disposed holder must reject late proxy route", raceResult.isFailure)
        assertTrue(
            "Late proxy route after dispose must be immediately unregistered",
            unregisteredUrls.contains("http://127.0.0.1:42999/stream/late"),
        )
    }

    @Test
    fun waveWireAndroid3_supersededLocalDiskEvictionAndFullBlobVideoBufferingDeleted() {
        val repoRoot = generateSequence(File(System.getProperty("user.dir") ?: ".")) { it.parentFile }
            .firstOrNull { File(it, "apps/mobile-android/app/src/main/java").isDirectory }
            ?: File(".")
        val bitmapCacheSrc = File(
            repoRoot,
            "apps/mobile-android/app/src/main/java/si/goat/mobile/features/media/studio/MediaBitmapCache.kt",
        ).readText()
        assertFalse(
            "Local Kotlin disk eviction (evictLocked) must be deleted in favor of Rust PenMediaDiskCache",
            bitmapCacheSrc.contains("evictLocked("),
        )
        assertFalse(
            "Local Kotlin .meta sidecar persistence (writeMetaLocked) must be deleted",
            bitmapCacheSrc.contains("writeMetaLocked("),
        )
        assertFalse(
            "Local Kotlin SHA-256 disk hashing must be deleted in favor of Rust PenMediaDiskCache",
            bitmapCacheSrc.contains("MessageDigest.getInstance(\"SHA-256\")"),
        )
        assertTrue(
            "MediaBitmapCache must wire Rust PenMediaDiskCache",
            bitmapCacheSrc.contains("PenMediaDiskCache"),
        )

        val videoPlayerSrc = File(
            repoRoot,
            "apps/mobile-android/app/src/main/java/si/goat/mobile/features/media/studio/MediaVideoPlayer.kt",
        ).readText()
        assertFalse(
            "MediaVideoPlayer must delete full-blob cacheHostVideoStream buffering",
            videoPlayerSrc.contains("cacheHostVideoStream("),
        )
        assertFalse(
            "MediaVideoPlayer must delete full-blob hostCalls.openMediaStream buffering",
            videoPlayerSrc.contains("openMediaStream("),
        )
        assertFalse(
            "MediaVideoPlayer must delete CachedFile full-blob video source",
            videoPlayerSrc.contains("CachedFile"),
        )
        assertTrue(
            "MediaVideoPlayer must stream via registerMediaProxyRoute / unregisterMediaProxyRoute",
            videoPlayerSrc.contains("registerMediaProxyRoute") && videoPlayerSrc.contains("unregisterMediaProxyRoute"),
        )
    }
}
