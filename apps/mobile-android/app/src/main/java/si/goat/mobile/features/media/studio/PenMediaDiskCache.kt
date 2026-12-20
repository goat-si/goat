package si.goat.mobile.features.media.studio

import android.os.Build
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.loadClassOrNull
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.toLongOrNull
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.writeProperty

/** Rust `PenMediaDiskCache` (`LANE-RS-4`) default limits (`crates/goat2-client-ffi/src/pen_http_media_ffi/records.rs`). */
internal const val MEDIA_DISK_CACHE_MAX_IMAGES: Int = 100
internal const val MEDIA_DISK_CACHE_MAX_IMAGE_BYTES: Long = 48L * 1024L * 1024L
internal const val MEDIA_DISK_CACHE_MAX_VIDEOS: Int = 12
internal const val MEDIA_DISK_CACHE_MAX_VIDEO_BYTES: Long = 96L * 1024L * 1024L
internal const val MEDIA_DISK_CACHE_DEFAULT_TTL_MS: Long = 7L * 24L * 60L * 60L * 1000L

internal const val DEFAULT_DISK_CACHE_MAX_BYTES: Long = MEDIA_DISK_CACHE_MAX_IMAGE_BYTES
internal const val DEFAULT_DISK_CACHE_MAX_ENTRIES: Int = MEDIA_DISK_CACHE_MAX_IMAGES
private const val DEFAULT_MEDIA_DISK_ENV_ID: String = "_default"
private const val MAX_MEDIA_ENV_ID_LEN: Int = 256
private const val MAX_MEDIA_PATH_LEN: Int = 4096

internal enum class PenMediaCacheKind { IMAGE, VIDEO }

internal data class PenMediaDiskCacheConfig(
    val mediaCacheDir: String,
    val maxImages: Int = MEDIA_DISK_CACHE_MAX_IMAGES,
    val maxImageBytes: Long = MEDIA_DISK_CACHE_MAX_IMAGE_BYTES,
    val maxVideos: Int = MEDIA_DISK_CACHE_MAX_VIDEOS,
    val maxVideoBytes: Long = MEDIA_DISK_CACHE_MAX_VIDEO_BYTES,
    val ttlMs: Long = MEDIA_DISK_CACHE_DEFAULT_TTL_MS,
)

internal data class PenMediaDiskCacheReservation(
    val cacheKey: String,
    val partPath: String,
    val finalPath: String,
)

internal data class PenMediaDiskCacheEntry(
    val cacheKey: String,
    val environmentId: String,
    val path: String,
    val kind: PenMediaCacheKind,
    val filePath: String,
    val contentType: String,
    val sizeBytes: Long,
    val createdAtMs: Long,
    val lastAccessedAtMs: Long,
    val expiresAtMs: Long,
)

internal data class PenMediaDiskCacheStats(
    val imageCount: Int = 0,
    val imageBytes: Long = 0L,
    val videoCount: Int = 0,
    val videoBytes: Long = 0L,
    val evictedEntries: Int = 0,
)

/** Seam delegating persistent media disk caching (`.part` publish, LRU, 7d TTL, env purge) to Rust `PenMediaDiskCache`. */
internal interface PenMediaDiskCacheBackend {
    fun config(): PenMediaDiskCacheConfig
    fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind): String
    fun preparePartPath(environmentId: String, path: String, kind: PenMediaCacheKind): PenMediaDiskCacheReservation
    fun publishPart(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Long,
    ): PenMediaDiskCacheEntry
    fun lookup(environmentId: String, path: String, kind: PenMediaCacheKind, nowMs: Long): PenMediaDiskCacheEntry?
    fun abortPart(partPath: String): Boolean
    fun purgeEnvironment(environmentId: String): Int
    fun prune(nowMs: Long): PenMediaDiskCacheStats
    fun stats(nowMs: Long): PenMediaDiskCacheStats
    fun clear(): Int

    companion object {
        // BETA7_DIRECT_UNIFFI_BIND: bind directly to `expo.modules.goatpenrs.core.PenMediaDiskCache(cfg)` (zero reflection).
        @Volatile
        var directBindingFactory: ((PenMediaDiskCacheConfig) -> PenMediaDiskCacheBackend?)? = null
    }
}

/** UniFFI compatibility bridge for `expo.modules.goatpenrs.core.PenMediaDiskCache` (RS-4). */
internal class UniFFIPenMediaDiskCacheBackend private constructor(
    private val handle: Any,
    private val kindEnumClassName: String,
) : PenMediaDiskCacheBackend, AutoCloseable {

    override fun close() {
        runCatching { (handle as? AutoCloseable)?.close() }
    }

    override fun config(): PenMediaDiskCacheConfig {
        val raw = invokeInstance(handle, "config") ?: error("PenMediaDiskCache.config returned null")
        return PenMediaDiskCacheConfig(
            mediaCacheDir = readString(raw, "mediaCacheDir"),
            maxImages = readInt(raw, "maxImages", MEDIA_DISK_CACHE_MAX_IMAGES),
            maxImageBytes = readLong(raw, "maxImageBytes", MEDIA_DISK_CACHE_MAX_IMAGE_BYTES),
            maxVideos = readInt(raw, "maxVideos", MEDIA_DISK_CACHE_MAX_VIDEOS),
            maxVideoBytes = readLong(raw, "maxVideoBytes", MEDIA_DISK_CACHE_MAX_VIDEO_BYTES),
            ttlMs = readLong(raw, "ttlMs", MEDIA_DISK_CACHE_DEFAULT_TTL_MS),
        )
    }

    override fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind): String =
        invokeInstance(handle, "cacheKey", environmentId, path, ffiKind(kind))?.toString()
            ?: error("PenMediaDiskCache.cacheKey returned null")

    override fun preparePartPath(environmentId: String, path: String, kind: PenMediaCacheKind): PenMediaDiskCacheReservation {
        val raw = invokeInstance(handle, "preparePartPath", environmentId, path, ffiKind(kind))
            ?: error("PenMediaDiskCache.preparePartPath returned null")
        return PenMediaDiskCacheReservation(readString(raw, "cacheKey"), readString(raw, "partPath"), readString(raw, "finalPath"))
    }

    override fun publishPart(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Long,
    ): PenMediaDiskCacheEntry = mapEntry(
        invokeInstance(handle, "publishPart", environmentId, path, ffiKind(kind), partPath, contentType, nowMs)
            ?: error("PenMediaDiskCache.publishPart returned null"),
    )

    override fun lookup(environmentId: String, path: String, kind: PenMediaCacheKind, nowMs: Long): PenMediaDiskCacheEntry? =
        invokeInstance(handle, "lookup", environmentId, path, ffiKind(kind), nowMs)?.let(::mapEntry)

    override fun abortPart(partPath: String): Boolean = invokeInstance(handle, "abortPart", partPath) as? Boolean ?: false

    override fun purgeEnvironment(environmentId: String): Int =
        toLongOrNull(invokeInstance(handle, "purgeEnvironment", environmentId))?.toInt() ?: 0

    override fun prune(nowMs: Long): PenMediaDiskCacheStats =
        mapStats(invokeInstance(handle, "prune", nowMs) ?: error("PenMediaDiskCache.prune returned null"))

    override fun stats(nowMs: Long): PenMediaDiskCacheStats =
        mapStats(invokeInstance(handle, "stats", nowMs) ?: error("PenMediaDiskCache.stats returned null"))

    override fun clear(): Int = toLongOrNull(invokeInstance(handle, "clear"))?.toInt() ?: 0

    private fun ffiKind(kind: PenMediaCacheKind): Any = enumConstant(kindEnumClassName, kind.name)

    private fun mapEntry(raw: Any): PenMediaDiskCacheEntry {
        val kind = if (readProperty(raw, "kind")?.toString().equals("VIDEO", ignoreCase = true)) {
            PenMediaCacheKind.VIDEO
        } else {
            PenMediaCacheKind.IMAGE
        }
        return PenMediaDiskCacheEntry(
            cacheKey = readString(raw, "cacheKey"),
            environmentId = readString(raw, "environmentId"),
            path = readString(raw, "path"),
            kind = kind,
            filePath = readString(raw, "filePath"),
            contentType = readString(raw, "contentType"),
            sizeBytes = readLong(raw, "sizeBytes"),
            createdAtMs = readLong(raw, "createdAtMs"),
            lastAccessedAtMs = readLong(raw, "lastAccessedAtMs"),
            expiresAtMs = readLong(raw, "expiresAtMs"),
        )
    }

    private fun mapStats(raw: Any): PenMediaDiskCacheStats = PenMediaDiskCacheStats(
        imageCount = readInt(raw, "imageCount"),
        imageBytes = readLong(raw, "imageBytes"),
        videoCount = readInt(raw, "videoCount"),
        videoBytes = readLong(raw, "videoBytes"),
        evictedEntries = readInt(raw, "evictedEntries"),
    )

    companion object {
        private const val PKG = UniFFINativeClientBridge.PKG
        private const val TOP_LEVEL_CLASS = "$PKG.Goat_client_coreKt"
        private const val CACHE_CLASS = "$PKG.PenMediaDiskCache"
        private const val CONFIG_CLASS = "$PKG.PenMediaDiskCacheConfig"
        private const val KIND_CLASS = "$PKG.PenMediaCacheKind"

        fun open(config: PenMediaDiskCacheConfig): UniFFIPenMediaDiskCacheBackend? {
            if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) return null
            val cacheClass = loadClassOrNull(CACHE_CLASS) ?: return null
            val topLevel = loadClassOrNull(TOP_LEVEL_CLASS)
            return runCatching {
                val ffiConfig = buildFfiConfig(topLevel, config) ?: return@runCatching null
                UniFFIPenMediaDiskCacheBackend(constructRecord(cacheClass, ffiConfig), KIND_CLASS)
            }.getOrNull()
        }

        internal fun fromHandleForTest(
            handle: Any,
            kindEnumClassName: String = KIND_CLASS,
        ): UniFFIPenMediaDiskCacheBackend = UniFFIPenMediaDiskCacheBackend(handle, kindEnumClassName)

        private fun buildFfiConfig(topLevel: Class<*>?, config: PenMediaDiskCacheConfig): Any? {
            val defaultCfg = topLevel?.let {
                runCatching { invokeStatic(it, "defaultPenMediaDiskCacheConfig", config.mediaCacheDir) }.getOrNull()
            }
            if (defaultCfg != null) {
                val mutated = writeProperty(defaultCfg, "maxImages", config.maxImages) &&
                    writeProperty(defaultCfg, "maxImageBytes", config.maxImageBytes) &&
                    writeProperty(defaultCfg, "maxVideos", config.maxVideos) &&
                    writeProperty(defaultCfg, "maxVideoBytes", config.maxVideoBytes) &&
                    writeProperty(defaultCfg, "ttlMs", config.ttlMs)
                if (mutated) return defaultCfg
            }
            val cfgClass = loadClassOrNull(CONFIG_CLASS) ?: return null
            return constructRecord(
                cfgClass, config.mediaCacheDir, config.maxImages, config.maxImageBytes,
                config.maxVideos, config.maxVideoBytes, config.ttlMs,
            )
        }
    }
}

/** Minimal Robolectric-only harness backend (host JVM cannot load Android ELF `libgoat2_client_ffi.so`). */
private class RobolectricOnlyMediaDiskBackend(
    private val cfg: PenMediaDiskCacheConfig,
) : PenMediaDiskCacheBackend {
    private val lock = Any()
    private val dir = File(cfg.mediaCacheDir).apply { mkdirs() }
    private val index = LinkedHashMap<String, PenMediaDiskCacheEntry>()
    private val fileSeq = AtomicLong(0L)

    override fun config(): PenMediaDiskCacheConfig = cfg
    override fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind): String =
        "${kind.name.lowercase()}:$environmentId:$path"

    override fun preparePartPath(environmentId: String, path: String, kind: PenMediaCacheKind): PenMediaDiskCacheReservation {
        dir.mkdirs()
        val seq = fileSeq.incrementAndGet()
        return PenMediaDiskCacheReservation(
            cacheKey(environmentId, path, kind),
            File(dir, "rob-$seq-${UUID.randomUUID()}.part").absolutePath,
            File(dir, "rob-$seq.bin").absolutePath,
        )
    }

    override fun publishPart(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Long,
    ): PenMediaDiskCacheEntry = synchronized(lock) {
        val part = File(partPath)
        val size = part.length()
        val maxCap = if (kind == PenMediaCacheKind.VIDEO) cfg.maxVideoBytes else cfg.maxImageBytes
        require(part.isFile && size > 0L && size <= maxCap) { "invalid part" }
        val key = cacheKey(environmentId, path, kind)
        index.remove(key)?.let { File(it.filePath).delete() }
        val target = File(dir, "rob-${fileSeq.incrementAndGet()}.bin")
        if (target.exists()) target.delete()
        check(part.renameTo(target)) { "rename failed" }
        val entry = PenMediaDiskCacheEntry(
            key, environmentId, path, kind, target.absolutePath, contentType.ifBlank { "application/octet-stream" },
            size, nowMs, nowMs, nowMs + cfg.ttlMs,
        )
        index[key] = entry
        entry
    }

    override fun lookup(environmentId: String, path: String, kind: PenMediaCacheKind, nowMs: Long): PenMediaDiskCacheEntry? =
        synchronized(lock) {
            val key = cacheKey(environmentId, path, kind)
            val entry = index[key] ?: return@synchronized null
            if (entry.expiresAtMs <= nowMs || !File(entry.filePath).isFile) {
                index.remove(key)
                return@synchronized null
            }
            entry
        }

    override fun abortPart(partPath: String): Boolean = File(partPath).delete()

    override fun purgeEnvironment(environmentId: String): Int = synchronized(lock) {
        val keys = index.values.filter { it.environmentId == environmentId }.map { it.cacheKey }
        keys.forEach { k -> index.remove(k)?.let { File(it.filePath).delete() } }
        keys.size
    }

    override fun prune(nowMs: Long): PenMediaDiskCacheStats = stats(nowMs)

    override fun stats(nowMs: Long): PenMediaDiskCacheStats = synchronized(lock) {
        val live = index.values.filter { it.expiresAtMs > nowMs && File(it.filePath).isFile }
        val imgs = live.filter { it.kind == PenMediaCacheKind.IMAGE }
        val vids = live.filter { it.kind == PenMediaCacheKind.VIDEO }
        PenMediaDiskCacheStats(imgs.size, imgs.sumOf { it.sizeBytes }, vids.size, vids.sumOf { it.sizeBytes })
    }

    override fun clear(): Int = synchronized(lock) {
        val count = index.size
        index.values.forEach { File(it.filePath).delete() }
        index.clear()
        count
    }
}

internal fun openPenMediaDiskCacheBackend(config: PenMediaDiskCacheConfig): PenMediaDiskCacheBackend? {
    PenMediaDiskCacheBackend.directBindingFactory?.invoke(config)?.let { return it }
    UniFFIPenMediaDiskCacheBackend.open(config)?.let { return it }
    return if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) RobolectricOnlyMediaDiskBackend(config) else null
}

/** Parses `(environmentId, sanitizedPath)` from every production unified cache key format. */
internal fun parseMediaDiskScope(key: String): Pair<String, String> {
    val cleanKey = key.filterNot { it.isISOControl() }.take(MAX_MEDIA_PATH_LEN).ifBlank { "default" }
    val knownPrefixes = arrayOf("avatar-bytes:", "bot-avatar-disk:", "studio-raw:", "studio:", "avatar:", "att:", "md:")
    val directPrefix = knownPrefixes.firstOrNull { cleanKey.startsWith(it) }
    val (matchedPrefix, rest) = if (directPrefix != null) {
        directPrefix to cleanKey.removePrefix(directPrefix)
    } else {
        val afterScope = cleanKey.substringAfter(':', missingDelimiterValue = "")
        val scopedPrefix = knownPrefixes.firstOrNull { afterScope.startsWith(it) }
        if (scopedPrefix != null) scopedPrefix to afterScope.removePrefix(scopedPrefix) else "" to ""
    }
    val rawEnv = when (matchedPrefix) {
        "avatar-bytes:" -> rest.substringAfter(':', "").substringBefore('|', "")
        "bot-avatar-disk:", "studio-raw:", "studio:", "avatar:", "att:", "md:" -> rest.substringBefore(':')
        else -> ""
    }
    val envId = rawEnv.trim().filterNot { it.isISOControl() }.take(MAX_MEDIA_ENV_ID_LEN).ifBlank { DEFAULT_MEDIA_DISK_ENV_ID }
    return envId to cleanKey
}

internal data class DiskCacheEntry(val file: File, val mimeType: String, val name: String)

/** Thin adapter delegating disk persistence, `.part` atomic publish, LRU/TTL, and env purge to Rust `PenMediaDiskCache`. */
internal class MediaDiskLruCache(
    private val directory: File,
    maxDiskBytes: Long = DEFAULT_DISK_CACHE_MAX_BYTES,
    maxEntries: Int = DEFAULT_DISK_CACHE_MAX_ENTRIES,
    private val backend: PenMediaDiskCacheBackend? = openPenMediaDiskCacheBackend(
        PenMediaDiskCacheConfig(
            mediaCacheDir = directory.absolutePath,
            maxImages = maxEntries.coerceIn(1, 10_000),
            maxImageBytes = maxDiskBytes.coerceAtLeast(1L),
        ),
    ),
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) : AutoCloseable {
    private val dirtyLock = Any()
    private val dirtyEnvironments = HashSet<String>()

    internal val hasActiveBackend: Boolean get() = backend != null

    override fun close() {
        runCatching { (backend as? AutoCloseable)?.close() }
    }

    fun prepareStagingFile(key: String, kind: PenMediaCacheKind = PenMediaCacheKind.IMAGE): File {
        backend?.let { b ->
            val (envId, path) = parseMediaDiskScope(key)
            runCatching { b.preparePartPath(envId, path, kind) }.getOrNull()?.let { return File(it.partPath) }
        }
        if (!directory.exists()) directory.mkdirs()
        return File(directory, "unbacked-${UUID.randomUUID()}.part")
    }

    fun abortStagingFile(stagingFile: File): Boolean {
        val b = backend ?: return runCatching { stagingFile.delete() }.getOrDefault(false)
        return runCatching { b.abortPart(stagingFile.absolutePath) }.getOrElse {
            runCatching { stagingFile.delete() }.getOrDefault(false)
        }
    }

    fun commitStagingFile(
        key: String,
        stagingFile: File,
        mimeType: String = "",
        name: String = "",
        kind: PenMediaCacheKind = PenMediaCacheKind.IMAGE,
    ): File? {
        val b = backend
        if (b == null || !stagingFile.isFile || stagingFile.length() <= 0L) {
            abortStagingFile(stagingFile)
            return null
        }
        val (envId, path) = parseMediaDiskScope(key)
        return runCatching {
            val entry = b.publishPart(envId, path, kind, stagingFile.absolutePath, mimeType.ifBlank { "application/octet-stream" }, clockMs())
            synchronized(dirtyLock) { dirtyEnvironments.add(envId) }
            File(entry.filePath)
        }.getOrElse {
            abortStagingFile(stagingFile)
            null
        }
    }

    fun putBytes(
        key: String,
        bytes: ByteArray,
        mimeType: String = "",
        name: String = "",
        kind: PenMediaCacheKind = PenMediaCacheKind.IMAGE,
    ): File? {
        if (bytes.isEmpty() || backend == null) return null
        val stage = prepareStagingFile(key, kind)
        return try {
            stage.writeBytes(bytes)
            commitStagingFile(key, stage, mimeType = mimeType, name = name, kind = kind)
        } catch (_: Throwable) {
            abortStagingFile(stage)
            null
        }
    }

    fun get(key: String, kind: PenMediaCacheKind = PenMediaCacheKind.IMAGE): DiskCacheEntry? {
        val b = backend ?: return null
        val (envId, path) = parseMediaDiskScope(key)
        val entry = runCatching { b.lookup(envId, path, kind, clockMs()) }.getOrNull() ?: return null
        val file = File(entry.filePath)
        if (!file.isFile || file.length() <= 0L) return null
        synchronized(dirtyLock) { dirtyEnvironments.add(envId) }
        return DiskCacheEntry(file = file, mimeType = entry.contentType, name = "")
    }

    fun remove(key: String) {
        val (envId, _) = parseMediaDiskScope(key)
        if (envId == DEFAULT_MEDIA_DISK_ENV_ID) return
        if (synchronized(dirtyLock) { dirtyEnvironments.remove(envId) }) purgeEnvironment(envId)
    }

    fun purgeEnvironment(environmentId: String): Int {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return 0
        synchronized(dirtyLock) { dirtyEnvironments.remove(cleanEnv) }
        return runCatching { backend?.purgeEnvironment(cleanEnv) }.getOrDefault(0) ?: 0
    }

    fun prune(nowMs: Long = clockMs()): PenMediaDiskCacheStats? = runCatching { backend?.prune(nowMs) }.getOrNull()
    fun stats(nowMs: Long = clockMs()): PenMediaDiskCacheStats? = runCatching { backend?.stats(nowMs) }.getOrNull()

    fun evictAll() {
        synchronized(dirtyLock) { dirtyEnvironments.clear() }
        runCatching { backend?.clear() }
    }

    fun totalBytes(): Long = stats()?.let { it.imageBytes + it.videoBytes } ?: 0L
}
