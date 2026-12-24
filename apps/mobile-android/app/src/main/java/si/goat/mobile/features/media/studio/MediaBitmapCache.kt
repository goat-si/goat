package si.goat.mobile.features.media.studio

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.graphics.drawable.Animatable
import android.graphics.drawable.Drawable
import android.media.ExifInterface
import android.os.Build
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.ByteArrayInputStream
import java.io.File
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asContextElement
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

internal const val MIN_MEDIA_BITMAP_CACHE_BYTES: Int = 8 * 1024 * 1024
internal const val MAX_MEDIA_BITMAP_CACHE_BYTES: Int = 32 * 1024 * 1024
internal const val DEFAULT_MEDIA_PAGINATION_THRESHOLD: Int = 6
private const val DECODE_WIDTH_BUCKET_PX: Int = 64
private const val MAX_DECODE_WIDTH_PX: Int = 2048

/** Widest box a feed image is decoded for. */
internal const val MAX_FEED_DECODE_WIDTH_PX: Int = 1200

/** Longest side of a cropped feed image. A long page needs more than [MAX_DECODE_WIDTH_PX] to fill its tile sharply. */
private const val MAX_CROPPED_DECODE_SIDE_PX: Int = 4096

internal data class CachedMediaBitmap(
    val image: ImageBitmap,
    val byteCount: Int,
)

/** Byte-bounded LRU cache rejecting oversized entries so one image cannot wipe the cache. */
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
    fun evictAll() = lru.evictAll()
    fun sizeBytes(): Int = lru.size()
    fun entryCount(): Int = lru.snapshot().size
}

internal fun defaultMediaDecodeDispatcher(fingerprint: String = Build.FINGERPRINT): CoroutineDispatcher =
    if (fingerprint.equals("robolectric", ignoreCase = true)) Dispatchers.Main.immediate else Dispatchers.Default

internal fun defaultMediaIoDispatcher(fingerprint: String = Build.FINGERPRINT): CoroutineDispatcher =
    if (fingerprint.equals("robolectric", ignoreCase = true)) Dispatchers.Main.immediate else Dispatchers.IO

/** Reserves 1/8 of JVM heap clamped to [8 MiB, 32 MiB] for decoded Media Studio bitmaps. */
internal fun computeMediaBitmapCacheMaxBytes(
    runtimeMaxMemoryBytes: Long = Runtime.getRuntime().maxMemory(),
): Int = (runtimeMaxMemoryBytes / 8L)
    .coerceIn(MIN_MEDIA_BITMAP_CACHE_BYTES.toLong(), MAX_MEDIA_BITMAP_CACHE_BYTES.toLong())
    .toInt()

/** Computes a power-of-2 `inSampleSize` covering [targetWidthPx] while capping height at [targetHeightPx]. */
internal fun calculateInSampleSize(
    sourceWidth: Int,
    sourceHeight: Int,
    targetWidthPx: Int,
    targetHeightPx: Int = targetWidthPx * 4,
): Int {
    if (sourceWidth <= 0 || sourceHeight <= 0 || targetWidthPx <= 0 || targetHeightPx <= 0) return 1
    var sampleSize = 1
    while ((sourceWidth / (sampleSize * 2)) >= targetWidthPx || (sourceHeight / (sampleSize * 2)) >= targetHeightPx) {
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
): Boolean = hasNextCursor && totalItemsCount > 0 && lastVisibleIndex >= 0 &&
    lastVisibleIndex >= totalItemsCount - 1 - threshold.coerceAtLeast(0)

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
    val sampleSize = calculateInSampleSize(bounds.outWidth, bounds.outHeight, targetWidthPx, targetHeightPx)
    val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sampleSize })
        ?: return null
    return CachedMediaBitmap(image = bitmap.asImageBitmap(), byteCount = safeBitmapByteCount(bitmap))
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
    val sampleSize = calculateInSampleSize(bounds.outWidth, bounds.outHeight, targetWidthPx, targetHeightPx)
    val bitmap = BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = sampleSize })
        ?: return null
    return CachedMediaBitmap(image = bitmap.asImageBitmap(), byteCount = safeBitmapByteCount(bitmap))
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
        val orientation = runCatching {
            ExifInterface(path).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
        }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
        applyMediaExifOrientation(decoded, orientation)
    }.getOrNull()
}

internal fun applyMediaExifOrientation(bitmap: Bitmap, orientation: Int): Bitmap {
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

/**
 * The box, in pixels, an image is drawn in. A 1179x2556 screenshot takes 11.5 MiB at full size, so only two of them fit
 * in the memory cache. Decoded for its box it takes 2 to 8 MiB on most phones.
 *
 * [cover] is true when the image fills the box and is cropped, false when all of it is shown.
 */
internal data class MediaDecodeTarget(val widthPx: Int, val heightPx: Int, val cover: Boolean) {
    /** Appended to the memory cache key, so the same image can be cached for several boxes. */
    val cacheKeySuffix: String get() = "#${widthPx}x$heightPx${if (cover) "c" else "f"}"

    /** Never larger than the source, and bounded on its longest side. */
    fun decodedSize(sourceWidth: Int, sourceHeight: Int): Pair<Int, Int> {
        val byWidth = widthPx.toFloat() / sourceWidth
        val byHeight = heightPx.toFloat() / sourceHeight
        val scale = minOf(
            1f,
            if (cover) maxOf(byWidth, byHeight) else minOf(byWidth, byHeight),
            (if (cover) MAX_CROPPED_DECODE_SIDE_PX else MAX_DECODE_WIDTH_PX).toFloat() / maxOf(sourceWidth, sourceHeight),
        )
        return (sourceWidth * scale).roundToInt().coerceAtLeast(1) to (sourceHeight * scale).roundToInt().coerceAtLeast(1)
    }
}

/** [reduced] is true when the file has more pixels than [bitmap]. */
internal class DisplaySizedBitmap(val bitmap: Bitmap, val reduced: Boolean)

/** Decodes [file] for [target], with its EXIF orientation applied. */
internal fun decodeBitmapForTarget(file: File, target: MediaDecodeTarget): DisplaySizedBitmap? =
    if (!file.isFile || file.length() <= 0L) null
    else decodeForTarget(target, { ExifInterface(file.absolutePath) }) { BitmapFactory.decodeFile(file.absolutePath, it) }

/** Decodes [bytes] for [target], with their EXIF orientation applied. */
internal fun decodeBitmapForTarget(bytes: ByteArray, target: MediaDecodeTarget): DisplaySizedBitmap? =
    if (bytes.isEmpty()) null
    else decodeForTarget(target, { ExifInterface(ByteArrayInputStream(bytes)) }) {
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, it)
    }

private fun decodeForTarget(
    target: MediaDecodeTarget,
    openExif: () -> ExifInterface,
    decode: (BitmapFactory.Options) -> Bitmap?,
): DisplaySizedBitmap? = runCatching {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    decode(bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val orientation = runCatching {
        openExif().getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
    }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
    // The target describes the upright image. A quarter turn swaps the sides of the stored pixels.
    val quarterTurn = orientation in ExifInterface.ORIENTATION_TRANSPOSE..ExifInterface.ORIENTATION_ROTATE_270
    val (width, height) = if (quarterTurn) {
        target.decodedSize(bounds.outHeight, bounds.outWidth).let { (w, h) -> h to w }
    } else {
        target.decodedSize(bounds.outWidth, bounds.outHeight)
    }
    var sampleSize = 1
    while (bounds.outWidth / (sampleSize * 2) >= width && bounds.outHeight / (sampleSize * 2) >= height) sampleSize *= 2
    val sampled = decode(
        BitmapFactory.Options().apply {
            inSampleSize = sampleSize
            inPreferredConfig = Bitmap.Config.ARGB_8888
        },
    ) ?: return null
    val scaled = if (sampled.width > width || sampled.height > height) {
        Bitmap.createScaledBitmap(sampled, width, height, true).also { if (it !== sampled) sampled.recycle() }
    } else {
        sampled
    }
    DisplaySizedBitmap(
        bitmap = applyMediaExifOrientation(scaled, orientation),
        reduced = width < bounds.outWidth || height < bounds.outHeight,
    )
}.getOrNull()

/** True for a GIF, or a WebP whose header sets the animation flag. A GIF with one frame also counts. */
internal fun isAnimatedImageHeader(head: ByteArray): Boolean {
    fun textAt(offset: Int, text: String) =
        head.size >= offset + text.length && text.indices.all { head[offset + it] == text[it].code.toByte() }
    if (textAt(0, "GIF8")) return true
    return textAt(0, "RIFF") && textAt(8, "WEBPVP8X") && head.size > 20 && (head[20].toInt() and 0x02) != 0
}

/**
 * The moving image in [file], or null when it has one frame, cannot be read, or Android is older than 9 (API 28),
 * where the caller keeps showing the first frame.
 */
internal fun decodeAnimatedDrawable(file: File, target: MediaDecodeTarget?): Drawable? {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P || !file.isFile) return null
    val box = target ?: MediaDecodeTarget(MAX_DECODE_WIDTH_PX, MAX_DECODE_WIDTH_PX, cover = false)
    return runCatching {
        ImageDecoder.decodeDrawable(ImageDecoder.createSource(file)) { decoder, info, _ ->
            val (width, height) = box.decodedSize(info.size.width, info.size.height)
            decoder.setTargetSize(width, height)
        }
    }.getOrNull()?.takeIf { it is Animatable }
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
        /** The file has more pixels than [bitmap]. */
        val reduced: Boolean = false,
        /** The file is a GIF or an animated WebP, and [bitmap] is its first frame. */
        val animated: Boolean = false,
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

    private fun createDiskAdapter(dir: File): MediaDiskLruCache = MediaDiskLruCache(
        directory = dir,
        maxDiskBytes = maxDiskBytes,
        maxEntries = maxDiskEntries,
        backend = diskBackendFactory(
            PenMediaDiskCacheConfig(
                mediaCacheDir = dir.absolutePath,
                maxImages = maxDiskEntries.coerceIn(1, 10_000),
                maxImageBytes = maxDiskBytes.coerceAtLeast(1L),
            ),
        ),
        clockMs = clockMs,
    )

    private fun currentDisk(): MediaDiskLruCache = synchronized(diskLock) {
        diskAdapter ?: createDiskAdapter(diskDir).also { diskAdapter = it }
    }

    fun configureDiskDirectory(baseCacheDir: File) {
        val targetDir = File(baseCacheDir, "goat-pen-media-cache")
        val oldAdapter: MediaDiskLruCache? = synchronized(diskLock) {
            val current = diskAdapter
            if (diskDir.absolutePath == targetDir.absolutePath && current?.hasActiveBackend == true) return
            diskDir = targetDir
            diskAdapter = createDiskAdapter(targetDir)
            current
        }
        oldAdapter?.close()
    }

    private fun currentEnvGeneration(envId: String): Long =
        synchronized(memoryEnvLock) { envPurgeGeneration[envId] ?: 0L }

    private fun isWriteFencedByPurge(key: String, targetEnvId: String, stagingPath: String? = null): Boolean {
        val scopedFlight = activeFlightScopeLocal.get()
        return synchronized(memoryEnvLock) {
            if (scopedFlight != null && scopedFlight.first == targetEnvId &&
                (envPurgeGeneration[targetEnvId] ?: 0L) != scopedFlight.second
            ) return@synchronized true
            val flight = activeFlightGenByKey[key]
            if (flight != null && (envPurgeGeneration[flight.first] ?: 0L) != flight.second) return@synchronized true
            if (stagingPath != null) {
                val staged = stagingGenByPath.remove(stagingPath)
                if (staged != null && (envPurgeGeneration[staged.first] ?: 0L) != staged.second) return@synchronized true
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
        if (isWriteFencedByPurge(key, envId) || !memory.put(key, entry)) return false
        val racedWithPurge = synchronized(memoryEnvLock) {
            if ((envPurgeGeneration[envId] ?: 0L) != preGen) true
            else {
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
        synchronized(memoryEnvLock) { stagingGenByPath[file.absolutePath] = envId to (envPurgeGeneration[envId] ?: 0L) }
        return file
    }

    fun abortDiskStagingFile(stagingFile: File): Boolean {
        synchronized(memoryEnvLock) { stagingGenByPath.remove(stagingFile.absolutePath) }
        return currentDisk().abortStagingFile(stagingFile)
    }

    fun commitDiskStagingFile(key: String, stagingFile: File, mimeType: String = "", name: String = ""): File? {
        val (envId, _) = parseMediaDiskScope(key)
        val preGen = currentEnvGeneration(envId)
        if (isWriteFencedByPurge(key, envId, stagingFile.absolutePath)) {
            abortDiskStagingFile(stagingFile)
            return null
        }
        val committed = currentDisk().commitStagingFile(key, stagingFile, mimeType = mimeType, name = name) ?: return null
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
                    withContext(activeFlightScopeLocal.asContextElement(envId to startGen)) { block() }
                } finally {
                    synchronized(memoryEnvLock) { activeFlightGenByKey.remove(key) }
                }
            }
        } finally {
            synchronized(inFlightLock) { if (!mutex.isLocked) inFlightMutexes.remove(key) }
        }
    }

    fun clearMemory() {
        memory.evictAll()
        synchronized(memoryEnvLock) { memoryKeysByEnv.clear() }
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

internal fun botAvatarBitmapCacheKey(environmentId: String?, url: String, targetPx: Int = 0): String =
    "avatar:${environmentId.orEmpty().trim()}:${url.trim()}${if (targetPx > 0) "@${bucketDecodeWidthPx(targetPx)}" else ""}"

internal fun mediaStudioTileCacheKey(environmentId: String, path: String, targetWidthPx: Int): String =
    "studio:${environmentId.trim()}:${mediaBitmapCacheKey(path, targetWidthPx)}"

internal fun mediaStudioDiskKey(environmentId: String, path: String): String =
    "studio-raw:${environmentId.trim()}:${path.trim()}"
