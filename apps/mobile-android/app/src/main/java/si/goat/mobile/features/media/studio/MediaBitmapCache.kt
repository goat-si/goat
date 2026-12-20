package si.goat.mobile.features.media.studio

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.os.Build
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asContextElement
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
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

internal const val MIN_MEDIA_BITMAP_CACHE_BYTES: Int = 8 * 1024 * 1024
internal const val MAX_MEDIA_BITMAP_CACHE_BYTES: Int = 32 * 1024 * 1024
internal const val DEFAULT_MEDIA_PAGINATION_THRESHOLD: Int = 6
private const val DECODE_WIDTH_BUCKET_PX: Int = 64
private const val MAX_DECODE_WIDTH_PX: Int = 2048

internal data class CachedMediaBitmap(
    val image: ImageBitmap,
    val byteCount: Int,
)

/**
 * Byte-bounded LRU cache backed by Android's [LruCache]. Rejects single entries larger than
 * [maxBytes] so an oversized image cannot evict the rest of the cache.
 */
internal class MediaByteLruCache<V : Any>(
    val maxBytes: Int,
    private val onEntryRemoved: ((String) -> Unit)? = null,
    private val sizeOfValue: (V) -> Int,
) {
    init {
        require(maxBytes > 0) { "maxBytes must be positive" }
    }

    private val lru = object : LruCache<String, V>(maxBytes) {
        override fun sizeOf(key: String, value: V): Int = sizeOfValue(value).coerceAtLeast(1)
        override fun entryRemoved(evicted: Boolean, key: String, oldValue: V, newValue: V?) {
            if (newValue == null) onEntryRemoved?.invoke(key)
        }
    }

    fun get(key: String): V? = lru.get(key)

    fun put(key: String, value: V): Boolean {
        val bytes = sizeOfValue(value).coerceAtLeast(1)
        if (bytes > maxBytes) {
            lru.remove(key)
            return false
        }
        lru.put(key, value)
        return true
    }

    fun remove(key: String): V? = lru.remove(key)

    fun evictAll() {
        lru.evictAll()
    }

    fun sizeBytes(): Int = lru.size()

    fun entryCount(): Int = lru.snapshot().size
}

/** Reserves 1/8 of JVM heap clamped to [8 MiB, 32 MiB] for decoded Media Studio bitmaps. */
internal fun defaultMediaDecodeDispatcher(
    fingerprint: String = Build.FINGERPRINT,
): CoroutineDispatcher =
    if (fingerprint.equals("robolectric", ignoreCase = true)) {
        Dispatchers.Main.immediate
    } else {
        Dispatchers.Default
    }

internal fun defaultMediaIoDispatcher(
    fingerprint: String = Build.FINGERPRINT,
): CoroutineDispatcher =
    if (fingerprint.equals("robolectric", ignoreCase = true)) {
        Dispatchers.Main.immediate
    } else {
        Dispatchers.IO
    }

internal fun computeMediaBitmapCacheMaxBytes(
    runtimeMaxMemoryBytes: Long = Runtime.getRuntime().maxMemory(),
): Int {
    val budget = (runtimeMaxMemoryBytes / 8L).coerceIn(
        MIN_MEDIA_BITMAP_CACHE_BYTES.toLong(),
        MAX_MEDIA_BITMAP_CACHE_BYTES.toLong(),
    )
    return budget.toInt()
}

/**
 * Computes a power-of-2 [BitmapFactory.Options.inSampleSize] that keeps decoded width covering
 * [targetWidthPx] while capping extreme aspect heights at [targetHeightPx].
 */
internal fun calculateInSampleSize(
    sourceWidth: Int,
    sourceHeight: Int,
    targetWidthPx: Int,
    targetHeightPx: Int = targetWidthPx * 4,
): Int {
    if (sourceWidth <= 0 || sourceHeight <= 0 || targetWidthPx <= 0 || targetHeightPx <= 0) return 1
    var sampleSize = 1
    while (
        (sourceWidth / (sampleSize * 2)) >= targetWidthPx ||
        (sourceHeight / (sampleSize * 2)) >= targetHeightPx
    ) {
        sampleSize *= 2
    }
    return sampleSize
}

internal fun bucketDecodeWidthPx(targetWidthPx: Int): Int {
    val clamped = targetWidthPx.coerceIn(DECODE_WIDTH_BUCKET_PX, MAX_DECODE_WIDTH_PX)
    return ((clamped + DECODE_WIDTH_BUCKET_PX - 1) / DECODE_WIDTH_BUCKET_PX) * DECODE_WIDTH_BUCKET_PX
}

internal fun mediaBitmapCacheKey(path: String, targetWidthPx: Int): String =
    "$path@${bucketDecodeWidthPx(targetWidthPx)}"

internal fun shouldTriggerMediaPagination(
    lastVisibleIndex: Int,
    totalItemsCount: Int,
    hasNextCursor: Boolean,
    threshold: Int = DEFAULT_MEDIA_PAGINATION_THRESHOLD,
): Boolean {
    if (!hasNextCursor || totalItemsCount <= 0 || lastVisibleIndex < 0) return false
    return lastVisibleIndex >= totalItemsCount - 1 - threshold.coerceAtLeast(0)
}

internal fun safeBitmapByteCount(bitmap: Bitmap): Int =
    runCatching { bitmap.allocationByteCount }
        .getOrDefault(bitmap.width.coerceAtLeast(1) * bitmap.height.coerceAtLeast(1) * 4)
        .coerceAtLeast(1)

/** Two-pass bounded bitmap decode (`inJustDecodeBounds` + `inSampleSize`). */
internal fun decodeBoundedMediaBitmap(
    bytes: ByteArray,
    targetWidthPx: Int,
    targetHeightPx: Int = targetWidthPx * 4,
): CachedMediaBitmap? {
    if (bytes.isEmpty()) return null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    val sampleSize = calculateInSampleSize(
        sourceWidth = bounds.outWidth,
        sourceHeight = bounds.outHeight,
        targetWidthPx = targetWidthPx,
        targetHeightPx = targetHeightPx,
    )
    val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
    val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, decodeOpts) ?: return null
    return CachedMediaBitmap(
        image = bitmap.asImageBitmap(),
        byteCount = safeBitmapByteCount(bitmap),
    )
}

/** Two-pass bounded bitmap decode directly from disk (avoids intermediate ByteArray heap copy). */
internal fun decodeBoundedMediaBitmapFromFile(
    file: File,
    targetWidthPx: Int,
    targetHeightPx: Int = targetWidthPx * 4,
): CachedMediaBitmap? {
    if (!file.isFile || file.length() <= 0L) return null
    val path = file.absolutePath
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val sampleSize = calculateInSampleSize(
        sourceWidth = bounds.outWidth,
        sourceHeight = bounds.outHeight,
        targetWidthPx = targetWidthPx,
        targetHeightPx = targetHeightPx,
    )
    val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
    val bitmap = BitmapFactory.decodeFile(path, decodeOpts) ?: return null
    return CachedMediaBitmap(
        image = bitmap.asImageBitmap(),
        byteCount = safeBitmapByteCount(bitmap),
    )
}

/** Two-pass bounded Bitmap decode with EXIF orientation directly from disk (zero full-file ByteArray). */
internal fun decodeBoundedAndroidBitmapFromFile(
    file: File,
    maxDimensionPx: Int = MAX_DECODE_WIDTH_PX,
): Bitmap? {
    if (!file.isFile || file.length() <= 0L) return null
    val path = file.absolutePath
    return runCatching {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        val maxSide = maxOf(bounds.outWidth, bounds.outHeight)
        var sampleSize = 1
        while (maxSide / (sampleSize * 2) >= maxDimensionPx) sampleSize *= 2
        val decodeOpts = BitmapFactory.Options().apply {
            inSampleSize = sampleSize
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        val decoded = BitmapFactory.decodeFile(path, decodeOpts) ?: return@runCatching null
        applyFileExifOrientation(decoded, path)
    }.getOrNull()
}

private fun applyFileExifOrientation(bitmap: Bitmap, path: String): Bitmap {
    val orientation = runCatching {
        ExifInterface(path).getAttributeInt(
            ExifInterface.TAG_ORIENTATION,
            ExifInterface.ORIENTATION_NORMAL,
        )
    }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
    val matrix = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.setScale(-1f, 1f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.setRotate(180f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> {
            matrix.setRotate(180f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_TRANSPOSE -> {
            matrix.setRotate(90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.setRotate(90f)
        ExifInterface.ORIENTATION_TRANSVERSE -> {
            matrix.setRotate(-90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.setRotate(-90f)
        else -> return bitmap
    }
    return runCatching {
        val rotated = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
        if (rotated !== bitmap) bitmap.recycle()
        rotated
    }.getOrDefault(bitmap)
}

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

internal enum class PenMediaCacheKind {
    IMAGE,
    VIDEO,
}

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

    fun lookup(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        nowMs: Long,
    ): PenMediaDiskCacheEntry?

    fun abortPart(partPath: String): Boolean
    fun purgeEnvironment(environmentId: String): Int
    fun prune(nowMs: Long): PenMediaDiskCacheStats
    fun stats(nowMs: Long): PenMediaDiskCacheStats
    fun clear(): Int
}

/** Production UniFFI adapter backed directly by `expo.modules.goatpenrs.core.PenMediaDiskCache`. */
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

    override fun preparePartPath(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
    ): PenMediaDiskCacheReservation {
        val raw = invokeInstance(handle, "preparePartPath", environmentId, path, ffiKind(kind))
            ?: error("PenMediaDiskCache.preparePartPath returned null")
        return PenMediaDiskCacheReservation(
            cacheKey = readString(raw, "cacheKey"),
            partPath = readString(raw, "partPath"),
            finalPath = readString(raw, "finalPath"),
        )
    }

    override fun publishPart(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Long,
    ): PenMediaDiskCacheEntry {
        val raw = invokeInstance(
            handle,
            "publishPart",
            environmentId,
            path,
            ffiKind(kind),
            partPath,
            contentType,
            nowMs,
        ) ?: error("PenMediaDiskCache.publishPart returned null")
        return mapEntry(raw)
    }

    override fun lookup(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        nowMs: Long,
    ): PenMediaDiskCacheEntry? {
        val raw = invokeInstance(handle, "lookup", environmentId, path, ffiKind(kind), nowMs) ?: return null
        return mapEntry(raw)
    }

    override fun abortPart(partPath: String): Boolean =
        invokeInstance(handle, "abortPart", partPath) as? Boolean ?: false

    override fun purgeEnvironment(environmentId: String): Int =
        toLongOrNull(invokeInstance(handle, "purgeEnvironment", environmentId))?.toInt() ?: 0

    override fun prune(nowMs: Long): PenMediaDiskCacheStats =
        mapStats(invokeInstance(handle, "prune", nowMs) ?: error("PenMediaDiskCache.prune returned null"))

    override fun stats(nowMs: Long): PenMediaDiskCacheStats =
        mapStats(invokeInstance(handle, "stats", nowMs) ?: error("PenMediaDiskCache.stats returned null"))

    override fun clear(): Int =
        toLongOrNull(invokeInstance(handle, "clear"))?.toInt() ?: 0

    private fun ffiKind(kind: PenMediaCacheKind): Any = enumConstant(kindEnumClassName, kind.name)

    private fun mapEntry(raw: Any): PenMediaDiskCacheEntry {
        val rawKind = readProperty(raw, "kind")?.toString().orEmpty()
        val kind = if (rawKind.equals("VIDEO", ignoreCase = true)) PenMediaCacheKind.VIDEO else PenMediaCacheKind.IMAGE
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
                val ffiConfig = buildFfiConfig(topLevel, config)
                val handle = constructRecord(cacheClass, ffiConfig)
                UniFFIPenMediaDiskCacheBackend(handle, KIND_CLASS)
            }.getOrNull()
        }

        internal fun fromHandleForTest(
            handle: Any,
            kindEnumClassName: String = KIND_CLASS,
        ): UniFFIPenMediaDiskCacheBackend = UniFFIPenMediaDiskCacheBackend(handle, kindEnumClassName)

        private fun buildFfiConfig(topLevel: Class<*>?, config: PenMediaDiskCacheConfig): Any {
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
            val cfgClass = Class.forName(CONFIG_CLASS)
            return constructRecord(
                cfgClass,
                config.mediaCacheDir,
                config.maxImages,
                config.maxImageBytes,
                config.maxVideos,
                config.maxVideoBytes,
                config.ttlMs,
            )
        }
    }
}

/**
 * Minimal Robolectric-only harness backend (host JVM cannot load Android ELF `libgoat2_client_ffi.so`).
 * Never used in production Android builds; contains zero LRU/eviction/TTL re-implementation.
 */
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

    override fun preparePartPath(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
    ): PenMediaDiskCacheReservation {
        dir.mkdirs()
        val key = cacheKey(environmentId, path, kind)
        val seq = fileSeq.incrementAndGet()
        return PenMediaDiskCacheReservation(
            cacheKey = key,
            partPath = File(dir, "rob-$seq-${UUID.randomUUID()}.part").absolutePath,
            finalPath = File(dir, "rob-$seq.bin").absolutePath,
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
            cacheKey = key,
            environmentId = environmentId,
            path = path,
            kind = kind,
            filePath = target.absolutePath,
            contentType = contentType.ifBlank { "application/octet-stream" },
            sizeBytes = size,
            createdAtMs = nowMs,
            lastAccessedAtMs = nowMs,
            expiresAtMs = nowMs + cfg.ttlMs,
        )
        index[key] = entry
        entry
    }

    override fun lookup(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        nowMs: Long,
    ): PenMediaDiskCacheEntry? = synchronized(lock) {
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
        PenMediaDiskCacheStats(
            imageCount = imgs.size,
            imageBytes = imgs.sumOf { it.sizeBytes },
            videoCount = vids.size,
            videoBytes = vids.sumOf { it.sizeBytes },
        )
    }

    override fun clear(): Int = synchronized(lock) {
        val count = index.size
        index.values.forEach { File(it.filePath).delete() }
        index.clear()
        count
    }
}

private fun openPenMediaDiskCacheBackend(config: PenMediaDiskCacheConfig): PenMediaDiskCacheBackend? {
    UniFFIPenMediaDiskCacheBackend.open(config)?.let { return it }
    return if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) {
        RobolectricOnlyMediaDiskBackend(config)
    } else {
        null
    }
}

/**
 * Parses `(environmentId, sanitizedPath)` from every production unified cache key format
 * (including optional `<scopeTag>:` prefixes such as `live:att:<env>:...`, `live:md:<env>:...`,
 * `live:studio:<env>:...`, `live:studio-raw:<env>:...`, `bot-avatar-disk:<env>:...`,
 * `<hash>:avatar:<env>:...`, and `avatar-bytes:<ns>:<env>|...`).
 */
internal fun parseMediaDiskScope(key: String): Pair<String, String> {
    val cleanKey = key.filterNot { it.isISOControl() }.take(MAX_MEDIA_PATH_LEN).ifBlank { "default" }
    val knownPrefixes = arrayOf(
        "avatar-bytes:",
        "bot-avatar-disk:",
        "studio-raw:",
        "studio:",
        "avatar:",
        "att:",
        "md:",
    )
    val directPrefix = knownPrefixes.firstOrNull { cleanKey.startsWith(it) }
    val (matchedPrefix, rest) = if (directPrefix != null) {
        directPrefix to cleanKey.removePrefix(directPrefix)
    } else {
        val afterScope = cleanKey.substringAfter(':', missingDelimiterValue = "")
        val scopedPrefix = knownPrefixes.firstOrNull { afterScope.startsWith(it) }
        if (scopedPrefix != null) {
            scopedPrefix to afterScope.removePrefix(scopedPrefix)
        } else {
            "" to ""
        }
    }
    val rawEnv = when (matchedPrefix) {
        "avatar-bytes:" -> rest.substringAfter(':', "").substringBefore('|', "")
        "bot-avatar-disk:", "studio-raw:", "studio:", "avatar:", "att:", "md:" -> rest.substringBefore(':')
        else -> ""
    }
    val envId = rawEnv.trim().filterNot { it.isISOControl() }.take(MAX_MEDIA_ENV_ID_LEN)
        .ifBlank { DEFAULT_MEDIA_DISK_ENV_ID }
    return envId to cleanKey
}

internal data class DiskCacheEntry(
    val file: File,
    val mimeType: String,
    val name: String,
)

/**
 * Thin adapter delegating all disk persistence, `.part` atomic publish, LRU/size quotas, 7-day TTL,
 * and environment purge to Rust `PenMediaDiskCache` (`LANE-RS-4`).
 *
 * Note: Rust `PenMediaDiskCache` exposes environment-scoped `purge_environment` rather than
 * single-key delete, so [remove] deduplicates environment purges via [dirtyEnvironments].
 */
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

    internal val hasActiveBackend: Boolean
        get() = backend != null

    override fun close() {
        runCatching { (backend as? AutoCloseable)?.close() }
    }

    fun prepareStagingFile(key: String, kind: PenMediaCacheKind = PenMediaCacheKind.IMAGE): File {
        val b = backend
        if (b != null) {
            val (envId, path) = parseMediaDiskScope(key)
            runCatching { b.preparePartPath(envId, path, kind) }.getOrNull()?.let { res ->
                return File(res.partPath)
            }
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
            val entry = b.publishPart(
                environmentId = envId,
                path = path,
                kind = kind,
                partPath = stagingFile.absolutePath,
                contentType = mimeType.ifBlank { "application/octet-stream" },
                nowMs = clockMs(),
            )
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
        val shouldPurge = synchronized(dirtyLock) { dirtyEnvironments.remove(envId) }
        if (shouldPurge) {
            purgeEnvironment(envId)
        }
    }

    fun purgeEnvironment(environmentId: String): Int {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return 0
        synchronized(dirtyLock) { dirtyEnvironments.remove(cleanEnv) }
        val b = backend ?: return 0
        return runCatching { b.purgeEnvironment(cleanEnv) }.getOrDefault(0)
    }

    fun prune(nowMs: Long = clockMs()): PenMediaDiskCacheStats? {
        val b = backend ?: return null
        return runCatching { b.prune(nowMs) }.getOrNull()
    }

    fun stats(nowMs: Long = clockMs()): PenMediaDiskCacheStats? {
        val b = backend ?: return null
        return runCatching { b.stats(nowMs) }.getOrNull()
    }

    fun evictAll() {
        synchronized(dirtyLock) { dirtyEnvironments.clear() }
        runCatching { backend?.clear() }
    }

    fun totalBytes(): Long {
        val s = stats() ?: return 0L
        return s.imageBytes + s.videoBytes
    }
}

/** Decoded media entry held in unified L1 memory cache (never retains raw ByteArray). */
internal sealed interface CachedDecodedMedia {
    val byteCount: Int

    data class Raster(
        val bitmap: Bitmap?,
        val imageBitmap: ImageBitmap,
        override val byteCount: Int,
        val name: String = "",
        val mimeType: String = "image/png",
        val diskFile: File? = null,
    ) : CachedDecodedMedia

    data class Svg(
        val xml: String,
        override val byteCount: Int,
        val name: String = "",
        val mimeType: String = "image/svg+xml",
        val diskFile: File? = null,
    ) : CachedDecodedMedia
}

/**
 * Unified L1 (decoded memory LruCache) + L2 (Rust `PenMediaDiskCache`) + per-key single-flight
 * shared across RichContent attachments/markdown images, Media Studio tiles, and Bot avatars.
 */
internal class UnifiedMediaStore(
    maxMemoryBytes: Int = computeMediaBitmapCacheMaxBytes(),
    initialDiskDir: File = File(System.getProperty("java.io.tmpdir", "/tmp"), "goat-pen-media-cache"),
    private val maxDiskBytes: Long = DEFAULT_DISK_CACHE_MAX_BYTES,
    private val maxDiskEntries: Int = DEFAULT_DISK_CACHE_MAX_ENTRIES,
    private val diskBackendFactory: ((PenMediaDiskCacheConfig) -> PenMediaDiskCacheBackend?) = ::openPenMediaDiskCacheBackend,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val memoryEnvLock = Any()
    private val memoryKeysByEnv = HashMap<String, MutableSet<String>>()
    private val envPurgeGeneration = HashMap<String, Long>()
    private val activeFlightGenByKey = HashMap<String, Pair<String, Long>>()
    private val stagingGenByPath = HashMap<String, Pair<String, Long>>()
    private val activeFlightScopeLocal = ThreadLocal<Pair<String, Long>?>()
    private val memory = MediaByteLruCache<CachedDecodedMedia>(
        maxBytes = maxMemoryBytes,
        onEntryRemoved = { removedKey ->
            val (envId, _) = parseMediaDiskScope(removedKey)
            synchronized(memoryEnvLock) {
                memoryKeysByEnv[envId]?.remove(removedKey)
                if (memoryKeysByEnv[envId]?.isEmpty() == true) memoryKeysByEnv.remove(envId)
            }
        },
        sizeOfValue = { it.byteCount },
    )
    private val diskLock = Any()
    private var diskDir: File = initialDiskDir
    private var diskAdapter: MediaDiskLruCache? = null
    private val inFlightLock = Any()
    private val inFlightMutexes = HashMap<String, Mutex>()

    private fun createDiskAdapter(dir: File): MediaDiskLruCache {
        val config = PenMediaDiskCacheConfig(
            mediaCacheDir = dir.absolutePath,
            maxImages = maxDiskEntries.coerceIn(1, 10_000),
            maxImageBytes = maxDiskBytes.coerceAtLeast(1L),
        )
        return MediaDiskLruCache(
            directory = dir,
            maxDiskBytes = maxDiskBytes,
            maxEntries = maxDiskEntries,
            backend = diskBackendFactory(config),
            clockMs = clockMs,
        )
    }

    private fun currentDisk(): MediaDiskLruCache = synchronized(diskLock) {
        diskAdapter ?: createDiskAdapter(diskDir).also { diskAdapter = it }
    }

    fun configureDiskDirectory(baseCacheDir: File) {
        val targetDir = File(baseCacheDir, "goat-pen-media-cache")
        val oldAdapter: MediaDiskLruCache? = synchronized(diskLock) {
            val current = diskAdapter
            if (diskDir.absolutePath == targetDir.absolutePath && current?.hasActiveBackend == true) {
                return
            }
            diskDir = targetDir
            diskAdapter = createDiskAdapter(targetDir)
            current
        }
        oldAdapter?.close()
    }

    private fun currentEnvGeneration(envId: String): Long =
        synchronized(memoryEnvLock) { envPurgeGeneration[envId] ?: 0L }

    private fun isWriteFencedByPurge(
        key: String,
        targetEnvId: String,
        stagingPath: String? = null,
    ): Boolean {
        val scopedFlight = activeFlightScopeLocal.get()
        return synchronized(memoryEnvLock) {
            if (scopedFlight != null &&
                scopedFlight.first == targetEnvId &&
                (envPurgeGeneration[targetEnvId] ?: 0L) != scopedFlight.second
            ) {
                return@synchronized true
            }
            val flight = activeFlightGenByKey[key]
            if (flight != null && (envPurgeGeneration[flight.first] ?: 0L) != flight.second) {
                return@synchronized true
            }
            if (stagingPath != null) {
                val staged = stagingGenByPath.remove(stagingPath)
                if (staged != null && (envPurgeGeneration[staged.first] ?: 0L) != staged.second) {
                    return@synchronized true
                }
            }
            false
        }
    }

    fun getMemory(key: String): CachedDecodedMedia? {
        val hit = memory.get(key) ?: return null
        if (hit is CachedDecodedMedia.Raster && hit.bitmap?.isRecycled == true) {
            removeMemory(key)
            return null
        }
        return hit
    }

    fun putMemory(key: String, entry: CachedDecodedMedia): Boolean {
        val (envId, _) = parseMediaDiskScope(key)
        val preGen = currentEnvGeneration(envId)
        if (isWriteFencedByPurge(key, envId)) return false
        val stored = memory.put(key, entry)
        if (!stored) return false
        val racedWithPurge = synchronized(memoryEnvLock) {
            if ((envPurgeGeneration[envId] ?: 0L) != preGen) {
                true
            } else {
                memoryKeysByEnv.getOrPut(envId) { HashSet() }.add(key)
                false
            }
        }
        if (racedWithPurge) {
            memory.remove(key)
            return false
        }
        return true
    }

    fun removeMemory(key: String) {
        memory.remove(key)
        val (envId, _) = parseMediaDiskScope(key)
        synchronized(memoryEnvLock) {
            memoryKeysByEnv[envId]?.remove(key)
            if (memoryKeysByEnv[envId]?.isEmpty() == true) memoryKeysByEnv.remove(envId)
        }
    }

    fun getDisk(key: String): DiskCacheEntry? = currentDisk().get(key)

    fun putDiskBytes(key: String, bytes: ByteArray, mimeType: String = "", name: String = ""): File? {
        val (envId, _) = parseMediaDiskScope(key)
        val preGen = currentEnvGeneration(envId)
        if (isWriteFencedByPurge(key, envId)) return null
        val saved = currentDisk().putBytes(key, bytes, mimeType = mimeType, name = name) ?: return null
        if (currentEnvGeneration(envId) != preGen) {
            currentDisk().purgeEnvironment(envId)
            return null
        }
        return saved
    }

    fun prepareDiskStagingFile(key: String): File {
        val file = currentDisk().prepareStagingFile(key)
        val (envId, _) = parseMediaDiskScope(key)
        synchronized(memoryEnvLock) {
            stagingGenByPath[file.absolutePath] = envId to (envPurgeGeneration[envId] ?: 0L)
        }
        return file
    }

    fun abortDiskStagingFile(stagingFile: File): Boolean {
        synchronized(memoryEnvLock) { stagingGenByPath.remove(stagingFile.absolutePath) }
        return currentDisk().abortStagingFile(stagingFile)
    }

    fun commitDiskStagingFile(
        key: String,
        stagingFile: File,
        mimeType: String = "",
        name: String = "",
    ): File? {
        val (envId, _) = parseMediaDiskScope(key)
        val preGen = currentEnvGeneration(envId)
        if (isWriteFencedByPurge(key, envId, stagingFile.absolutePath)) {
            abortDiskStagingFile(stagingFile)
            return null
        }
        val committed = currentDisk().commitStagingFile(key, stagingFile, mimeType = mimeType, name = name)
            ?: return null
        if (currentEnvGeneration(envId) != preGen) {
            currentDisk().purgeEnvironment(envId)
            return null
        }
        return committed
    }

    fun removeDisk(key: String) = currentDisk().remove(key)

    fun purgeEnvironment(environmentId: String): Int {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return 0
        val keysToEvict = synchronized(memoryEnvLock) {
            envPurgeGeneration[cleanEnv] = (envPurgeGeneration[cleanEnv] ?: 0L) + 1L
            memoryKeysByEnv.remove(cleanEnv)?.toList().orEmpty()
        }
        keysToEvict.forEach { memory.remove(it) }
        return currentDisk().purgeEnvironment(cleanEnv)
    }

    fun pruneDiskCache(nowMs: Long = clockMs()): PenMediaDiskCacheStats? = currentDisk().prune(nowMs)

    fun diskCacheStats(nowMs: Long = clockMs()): PenMediaDiskCacheStats? = currentDisk().stats(nowMs)

    suspend fun <T> withSingleFlight(key: String, block: suspend () -> T): T {
        val mutex = synchronized(inFlightLock) { inFlightMutexes.getOrPut(key) { Mutex() } }
        return try {
            mutex.withLock {
                val (envId, _) = parseMediaDiskScope(key)
                val startGen = synchronized(memoryEnvLock) {
                    val g = envPurgeGeneration[envId] ?: 0L
                    activeFlightGenByKey[key] = envId to g
                    g
                }
                try {
                    withContext(activeFlightScopeLocal.asContextElement(envId to startGen)) {
                        block()
                    }
                } finally {
                    synchronized(memoryEnvLock) { activeFlightGenByKey.remove(key) }
                }
            }
        } finally {
            synchronized(inFlightLock) {
                if (!mutex.isLocked) inFlightMutexes.remove(key)
            }
        }
    }

    fun clearMemory() {
        memory.evictAll()
        synchronized(memoryEnvLock) {
            memoryKeysByEnv.clear()
        }
    }

    fun clearAll() {
        clearMemory()
        synchronized(memoryEnvLock) { stagingGenByPath.clear() }
        currentDisk().evictAll()
    }

    fun memorySizeBytes(): Int = memory.sizeBytes()

    fun diskSizeBytes(): Long = currentDisk().totalBytes()
}

/** Process-wide unified media cache singleton. */
internal object UnifiedMediaCache {
    val store: UnifiedMediaStore = UnifiedMediaStore()

    fun initCacheDir(baseCacheDir: File) = store.configureDiskDirectory(baseCacheDir)
    fun getMemory(key: String): CachedDecodedMedia? = store.getMemory(key)
    fun putMemory(key: String, entry: CachedDecodedMedia): Boolean = store.putMemory(key, entry)
    fun getDisk(key: String): DiskCacheEntry? = store.getDisk(key)
    fun putDiskBytes(key: String, bytes: ByteArray, mimeType: String = "", name: String = ""): File? =
        store.putDiskBytes(key, bytes, mimeType = mimeType, name = name)
    fun prepareDiskStagingFile(key: String): File = store.prepareDiskStagingFile(key)
    fun abortDiskStagingFile(stagingFile: File): Boolean = store.abortDiskStagingFile(stagingFile)
    fun commitDiskStagingFile(key: String, stagingFile: File, mimeType: String = "", name: String = ""): File? =
        store.commitDiskStagingFile(key, stagingFile, mimeType = mimeType, name = name)
    fun purgeEnvironment(environmentId: String): Int = store.purgeEnvironment(environmentId)
    fun pruneDiskCache(nowMs: Long = System.currentTimeMillis()): PenMediaDiskCacheStats? = store.pruneDiskCache(nowMs)
    fun diskCacheStats(nowMs: Long = System.currentTimeMillis()): PenMediaDiskCacheStats? = store.diskCacheStats(nowMs)
    suspend fun <T> withSingleFlight(key: String, block: suspend () -> T): T = store.withSingleFlight(key, block)
    fun clearMemory() = store.clearMemory()
    fun clearAll() = store.clearAll()
}

internal fun attachmentMediaCacheKey(environmentId: String, threadId: String?, attachmentId: String): String =
    "att:${environmentId.trim()}:${threadId.orEmpty().trim()}:${attachmentId.trim()}"

internal fun markdownImageCacheKey(environmentId: String, threadId: String?, source: String): String =
    "md:${environmentId.trim()}:${threadId.orEmpty().trim()}:${source.trim()}"

internal fun botAvatarBitmapCacheKey(environmentId: String?, url: String, targetPx: Int = 0): String {
    val suffix = if (targetPx > 0) "@${bucketDecodeWidthPx(targetPx)}" else ""
    return "avatar:${environmentId.orEmpty().trim()}:${url.trim()}$suffix"
}

internal fun mediaStudioTileCacheKey(environmentId: String, path: String, targetWidthPx: Int): String =
    "studio:${environmentId.trim()}:${mediaBitmapCacheKey(path, targetWidthPx)}"

internal fun mediaStudioDiskKey(environmentId: String, path: String): String =
    "studio-raw:${environmentId.trim()}:${path.trim()}"
