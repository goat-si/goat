package si.goat.mobile.features.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.media.studio.MediaByteLruCache
import si.goat.mobile.features.media.studio.bucketDecodeWidthPx
import si.goat.mobile.features.media.studio.calculateInSampleSize
import si.goat.mobile.features.media.studio.computeMediaBitmapCacheMaxBytes
import si.goat.mobile.features.media.studio.mediaBitmapCacheKey
import si.goat.mobile.features.media.studio.shouldTriggerMediaPagination

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class MediaBitmapCacheTest {

    private data class SizedPayload(val id: String, val byteCount: Int)

    @Test
    fun inSampleSizeBoundsDecodeToTileWidthAndExtremeHeights() {
        // Smaller than target width stays full resolution.
        assertEquals(1, calculateInSampleSize(sourceWidth = 240, sourceHeight = 320, targetWidthPx = 370))
        // 960x1280 for 370px tile -> 2 (480x640); 4 would drop width below 370.
        assertEquals(2, calculateInSampleSize(sourceWidth = 960, sourceHeight = 1280, targetWidthPx = 370))
        // 1600x900 for 370px tile -> 4 (400x225).
        assertEquals(4, calculateInSampleSize(sourceWidth = 1600, sourceHeight = 900, targetWidthPx = 370))
        // 4096x4096 for 370px tile -> 8 (512x512).
        assertEquals(8, calculateInSampleSize(sourceWidth = 4096, sourceHeight = 4096, targetWidthPx = 370))
        // Extreme vertical strip 400x8000 still gets bounded by target height cap.
        assertEquals(4, calculateInSampleSize(sourceWidth = 400, sourceHeight = 8000, targetWidthPx = 370))
        // Invalid dimensions fall back safely to 1.
        assertEquals(1, calculateInSampleSize(sourceWidth = 0, sourceHeight = 0, targetWidthPx = 370))
        assertEquals(1, calculateInSampleSize(sourceWidth = 1000, sourceHeight = 1000, targetWidthPx = 0))
    }

    @Test
    fun cacheBudgetClampsBetween8MiBAnd32MiB() {
        assertEquals(8 * 1024 * 1024, computeMediaBitmapCacheMaxBytes(runtimeMaxMemoryBytes = 32L * 1024 * 1024))
        assertEquals(16 * 1024 * 1024, computeMediaBitmapCacheMaxBytes(runtimeMaxMemoryBytes = 128L * 1024 * 1024))
        assertEquals(32 * 1024 * 1024, computeMediaBitmapCacheMaxBytes(runtimeMaxMemoryBytes = 1024L * 1024 * 1024))
    }

    @Test
    fun cacheEvictsLeastRecentlyUsedEntriesByByteSize() {
        val cache = MediaByteLruCache<SizedPayload>(maxBytes = 100) { it.byteCount }

        assertTrue(cache.put("a", SizedPayload("a", 40)))
        assertTrue(cache.put("b", SizedPayload("b", 40)))
        assertEquals(80, cache.sizeBytes())

        // Touch "a" so "b" becomes least-recently-used.
        assertEquals("a", cache.get("a")?.id)

        // Adding 40 bytes pushes total to 120 > 100, evicting "b" while retaining "a" and "c".
        assertTrue(cache.put("c", SizedPayload("c", 40)))
        assertEquals(80, cache.sizeBytes())
        assertNull(cache.get("b"))
        assertEquals("a", cache.get("a")?.id)
        assertEquals("c", cache.get("c")?.id)
    }

    @Test
    fun oversizedSingleEntryIsRejectedWithoutWipingExistingEntries() {
        val cache = MediaByteLruCache<SizedPayload>(maxBytes = 100) { it.byteCount }
        assertTrue(cache.put("small", SizedPayload("small", 50)))

        assertFalse(cache.put("huge", SizedPayload("huge", 150)))
        assertNull(cache.get("huge"))
        assertEquals("small", cache.get("small")?.id)
        assertEquals(50, cache.sizeBytes())

        cache.evictAll()
        assertEquals(0, cache.sizeBytes())
        assertEquals(0, cache.entryCount())
    }

    @Test
    fun cacheKeyBucketsWidthAndPaginationTriggersNearEnd() {
        assertEquals(384, bucketDecodeWidthPx(371))
        assertEquals(64, bucketDecodeWidthPx(12))
        assertEquals("/api/media-gen/thumb/m1@384", mediaBitmapCacheKey("/api/media-gen/thumb/m1", 371))

        assertFalse(shouldTriggerMediaPagination(lastVisibleIndex = 10, totalItemsCount = 60, hasNextCursor = true))
        assertTrue(shouldTriggerMediaPagination(lastVisibleIndex = 54, totalItemsCount = 60, hasNextCursor = true))
        assertFalse(shouldTriggerMediaPagination(lastVisibleIndex = 59, totalItemsCount = 60, hasNextCursor = false))
        assertFalse(shouldTriggerMediaPagination(lastVisibleIndex = 0, totalItemsCount = 0, hasNextCursor = true))
    }
}
