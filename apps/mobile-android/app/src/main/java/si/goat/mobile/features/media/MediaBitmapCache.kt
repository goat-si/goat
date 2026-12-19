package si.goat.mobile.features.media

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap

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
        byteCount = bitmap.allocationByteCount.coerceAtLeast(1),
    )
}
