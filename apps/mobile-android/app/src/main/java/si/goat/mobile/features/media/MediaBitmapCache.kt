package si.goat.mobile.features.media

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.os.Build
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.File
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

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
    private val sizeOfValue: (V) -> Int,
) {
    init {
        require(maxBytes > 0) { "maxBytes must be positive" }
    }

    private val lru = object : LruCache<String, V>(maxBytes) {
        override fun sizeOf(key: String, value: V): Int = sizeOfValue(value).coerceAtLeast(1)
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

internal const val DEFAULT_DISK_CACHE_MAX_BYTES: Long = 64L * 1024L * 1024L
internal const val DEFAULT_DISK_CACHE_MAX_ENTRIES: Int = 512

internal data class DiskCacheEntry(
    val file: File,
    val mimeType: String,
    val name: String,
)

/**
 * Bounded LRU disk cache backed by SHA-256 keyed files with atomic same-directory staging renames
 * so Pen HTTP sink downloads incur a single disk write (zero temp-file double I/O).
 */
internal class MediaDiskLruCache(
    private val directory: File,
    private val maxDiskBytes: Long = DEFAULT_DISK_CACHE_MAX_BYTES,
    private val maxEntries: Int = DEFAULT_DISK_CACHE_MAX_ENTRIES,
) {
    private val lock = Any()

    private fun ensureDir(): File {
        if (!directory.exists()) directory.mkdirs()
        return directory
    }

    private fun hashKey(key: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(key.toByteArray(Charsets.UTF_8))
        val chars = CharArray(digest.size * 2)
        val hex = "0123456789abcdef"
        for (i in digest.indices) {
            val v = digest[i].toInt() and 0xFF
            chars[i * 2] = hex[v ushr 4]
            chars[i * 2 + 1] = hex[v and 0x0F]
        }
        return String(chars)
    }

    private fun dataFile(hash: String): File = File(ensureDir(), "$hash.bin")
    private fun metaFile(hash: String): File = File(ensureDir(), "$hash.meta")

    fun prepareStagingFile(key: String): File {
        val dir = ensureDir()
        return File(dir, ".stage-${hashKey(key).take(12)}-${UUID.randomUUID()}.tmp")
    }

    fun commitStagingFile(
        key: String,
        stagingFile: File,
        mimeType: String = "",
        name: String = "",
    ): File? {
        if (!stagingFile.isFile) return null
        val size = stagingFile.length()
        if (size <= 0L || size > maxDiskBytes) {
            stagingFile.delete()
            return null
        }
        val hash = hashKey(key)
        synchronized(lock) {
            val target = dataFile(hash)
            if (target.exists()) target.delete()
            val moved = stagingFile.renameTo(target)
            val finalFile = if (moved) {
                target
            } else {
                // Fallback only if renameTo failed on same FS; still cleans up stagingFile.
                runCatching {
                    stagingFile.copyTo(target, overwrite = true)
                    stagingFile.delete()
                    target
                }.getOrElse {
                    stagingFile.delete()
                    return null
                }
            }
            val now = System.currentTimeMillis()
            finalFile.setLastModified(now)
            writeMetaLocked(hash, mimeType, name)
            evictLocked(protectedName = finalFile.name)
            return finalFile
        }
    }

    fun putBytes(
        key: String,
        bytes: ByteArray,
        mimeType: String = "",
        name: String = "",
    ): File? {
        if (bytes.isEmpty() || bytes.size.toLong() > maxDiskBytes) return null
        val stage = prepareStagingFile(key)
        return try {
            stage.writeBytes(bytes)
            commitStagingFile(key, stage, mimeType = mimeType, name = name)
        } catch (_: Throwable) {
            stage.delete()
            null
        }
    }

    fun get(key: String): DiskCacheEntry? {
        val hash = hashKey(key)
        synchronized(lock) {
            val file = dataFile(hash)
            if (!file.isFile || file.length() <= 0L) return null
            file.setLastModified(System.currentTimeMillis())
            val meta = readMetaLocked(hash)
            return DiskCacheEntry(file = file, mimeType = meta.first, name = meta.second)
        }
    }

    fun remove(key: String) {
        val hash = hashKey(key)
        synchronized(lock) {
            dataFile(hash).delete()
            metaFile(hash).delete()
        }
    }

    fun evictAll() {
        synchronized(lock) {
            directory.listFiles()?.forEach { it.delete() }
        }
    }

    fun totalBytes(): Long = synchronized(lock) {
        directory.listFiles()
            ?.filter { it.isFile && it.name.endsWith(".bin") }
            ?.sumOf { it.length() }
            ?: 0L
    }

    private fun writeMetaLocked(hash: String, mimeType: String, name: String) {
        val mf = metaFile(hash)
        if (mimeType.isBlank() && name.isBlank()) {
            if (mf.exists()) mf.delete()
            return
        }
        runCatching {
            mf.writeText("${mimeType.replace('\n', ' ')}\n${name.replace('\n', ' ')}", Charsets.UTF_8)
        }
    }

    private fun readMetaLocked(hash: String): Pair<String, String> {
        val mf = metaFile(hash)
        if (!mf.isFile) return "" to ""
        return runCatching {
            val lines = mf.readLines(Charsets.UTF_8)
            (lines.getOrNull(0).orEmpty().trim()) to (lines.getOrNull(1).orEmpty().trim())
        }.getOrDefault("" to "")
    }

    private fun evictLocked(protectedName: String) {
        val files = directory.listFiles()
            ?.filter { it.isFile && it.name.endsWith(".bin") }
            ?.sortedBy { it.lastModified() }
            ?: return
        var total = files.sumOf { it.length() }
        var count = files.size
        for (file in files) {
            if (total <= maxDiskBytes && count <= maxEntries) break
            if (file.name == protectedName) continue
            val len = file.length()
            val hash = file.name.removeSuffix(".bin")
            if (file.delete()) {
                metaFile(hash).delete()
                total -= len
                count--
            }
        }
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
 * Unified L1 (decoded memory LruCache) + L2 (bounded disk cache) + per-key in-flight deduplication
 * shared across RichContent attachments/markdown images, Media Studio tiles, and Bot avatars.
 */
internal class UnifiedMediaStore(
    maxMemoryBytes: Int = computeMediaBitmapCacheMaxBytes(),
    initialDiskDir: File = File(System.getProperty("java.io.tmpdir", "/tmp"), "goat-media-cache"),
    private val maxDiskBytes: Long = DEFAULT_DISK_CACHE_MAX_BYTES,
    private val maxDiskEntries: Int = DEFAULT_DISK_CACHE_MAX_ENTRIES,
) {
    private val memory = MediaByteLruCache<CachedDecodedMedia>(maxMemoryBytes) { it.byteCount }
    private val diskRef = AtomicReference(MediaDiskLruCache(initialDiskDir, maxDiskBytes, maxDiskEntries))
    private val diskDirRef = AtomicReference(initialDiskDir)
    private val inFlightLock = Any()
    private val inFlightMutexes = HashMap<String, Mutex>()

    fun configureDiskDirectory(baseCacheDir: File) {
        val targetDir = File(baseCacheDir, "goat-media-cache")
        val prev = diskDirRef.get()
        if (prev.absolutePath == targetDir.absolutePath) return
        if (diskDirRef.compareAndSet(prev, targetDir)) {
            diskRef.set(MediaDiskLruCache(targetDir, maxDiskBytes, maxDiskEntries))
        }
    }

    fun getMemory(key: String): CachedDecodedMedia? {
        val hit = memory.get(key) ?: return null
        if (hit is CachedDecodedMedia.Raster && hit.bitmap?.isRecycled == true) {
            memory.remove(key)
            return null
        }
        return hit
    }

    fun putMemory(key: String, entry: CachedDecodedMedia): Boolean = memory.put(key, entry)

    fun removeMemory(key: String) {
        memory.remove(key)
    }

    fun getDisk(key: String): DiskCacheEntry? = diskRef.get().get(key)

    fun putDiskBytes(key: String, bytes: ByteArray, mimeType: String = "", name: String = ""): File? =
        diskRef.get().putBytes(key, bytes, mimeType = mimeType, name = name)

    fun prepareDiskStagingFile(key: String): File = diskRef.get().prepareStagingFile(key)

    fun commitDiskStagingFile(
        key: String,
        stagingFile: File,
        mimeType: String = "",
        name: String = "",
    ): File? = diskRef.get().commitStagingFile(key, stagingFile, mimeType = mimeType, name = name)

    fun removeDisk(key: String) = diskRef.get().remove(key)

    suspend fun <T> withSingleFlight(key: String, block: suspend () -> T): T {
        val mutex = synchronized(inFlightLock) { inFlightMutexes.getOrPut(key) { Mutex() } }
        return try {
            mutex.withLock { block() }
        } finally {
            synchronized(inFlightLock) {
                if (!mutex.isLocked) inFlightMutexes.remove(key)
            }
        }
    }

    fun clearMemory() {
        memory.evictAll()
    }

    fun clearAll() {
        memory.evictAll()
        diskRef.get().evictAll()
    }

    fun memorySizeBytes(): Int = memory.sizeBytes()

    fun diskSizeBytes(): Long = diskRef.get().totalBytes()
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
    fun commitDiskStagingFile(key: String, stagingFile: File, mimeType: String = "", name: String = ""): File? =
        store.commitDiskStagingFile(key, stagingFile, mimeType = mimeType, name = name)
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
