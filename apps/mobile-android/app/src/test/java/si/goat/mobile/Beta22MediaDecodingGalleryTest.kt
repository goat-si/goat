package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Color
import android.media.ExifInterface
import android.os.Build
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.dp
import java.io.ByteArrayOutputStream
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.util.ReflectionHelpers
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.media.studio.MediaDecodeTarget
import si.goat.mobile.features.media.studio.PenMediaCacheKind
import si.goat.mobile.features.media.studio.PenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.PenMediaDiskCacheConfig
import si.goat.mobile.features.media.studio.PenMediaDiskCacheEntry
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.decodeAnimatedDrawable
import si.goat.mobile.features.media.studio.decodeBitmapForTarget
import si.goat.mobile.features.media.studio.isAnimatedImageHeader
import si.goat.mobile.features.media.studio.openPenMediaDiskCacheBackend
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.DecodedMedia
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.hasOriginalMedia
import si.goat.mobile.features.richcontent.media.loadAndDecodeCachedMedia

private const val SHOT_WIDTH = 1179
private const val SHOT_HEIGHT = 2556

/** Feed images are decoded at the size they are drawn, the viewer keeps full resolution (Audit-G6 IC-08, IC-09, IC-12). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w400dp-h800dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta22MediaDecodingGalleryTest {
    private lateinit var host: McpAppTestComposeHost

    @Before
    fun setUp() {
        UnifiedMediaCache.clearAll()
        host = McpAppTestComposeHost()
    }

    @After
    fun tearDown() {
        host.dispose()
        UnifiedMediaCache.clearAll()
    }

    // ---- IC-08: decode size ----

    @Test
    fun eightIphoneScreenshotsInTheFeedStayInTheMemoryCache() {
        show(iphoneScreenshot()) { RichMarkdownImage(MarkdownImageRef("/repo/shot-1.png", "", null)) }
        val one = UnifiedMediaCache.store.memorySizeBytes()
        UnifiedMediaCache.clearMemory()
        show(iphoneScreenshot()) {
            Column { (1..8).forEach { RichMarkdownImage(MarkdownImageRef("/repo/shot-$it.png", "", null)) } }
        }
        assertTrue("nothing was cached", one > 0)
        assertEquals("some of the 8 were evicted, one takes $one bytes", 8 * one, UnifiedMediaCache.store.memorySizeBytes())
    }

    @Test
    fun aDecodeTargetNeverEnlargesAndKeepsTheAspectRatio() {
        val fitted = MediaDecodeTarget(1200, 1440, cover = false)
        assertEquals(664 to 1440, fitted.decodedSize(SHOT_WIDTH, SHOT_HEIGHT))
        assertEquals(1200 to 554, fitted.decodedSize(SHOT_HEIGHT, SHOT_WIDTH))
        assertEquals(40 to 30, fitted.decodedSize(40, 30))
        val tile = MediaDecodeTarget(480, 288, cover = true)
        assertEquals("a cropped tile is filled", 480 to 1041, tile.decodedSize(SHOT_WIDTH, SHOT_HEIGHT))
        assertEquals("a long strip stays bounded", 82 to 4096, tile.decodedSize(400, 20_000))
    }

    /** A camera photo is stored sideways with an EXIF quarter turn. Its target describes the upright image. */
    @Test
    fun aRotatedPhotoIsDecodedUprightForItsBox() {
        val file = File.createTempFile("rotated", ".jpg", host.activity.cacheDir)
        val stored = Bitmap.createBitmap(1600, 1200, Bitmap.Config.ARGB_8888)
        file.outputStream().use { stored.compress(Bitmap.CompressFormat.JPEG, 90, it) }
        ExifInterface(file.absolutePath).apply {
            setAttribute(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_ROTATE_90.toString())
            saveAttributes()
        }
        val target = MediaDecodeTarget(600, 800, cover = false)
        for (decoded in listOf(decodeBitmapForTarget(file, target)!!, decodeBitmapForTarget(file.readBytes(), target)!!)) {
            assertEquals(600 to 800, decoded.bitmap.width to decoded.bitmap.height)
            assertTrue(decoded.reduced)
        }
    }

    /** Copy, share and "open in viewer" read `bytes`. A feed image without its file would hand over the small copy. */
    @Test
    fun aReducedImageWithoutItsFileIsNotSharedAsTheOriginal() {
        val bitmap = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888)
        val file = File.createTempFile("original", ".png", host.activity.cacheDir).apply { writeBytes(byteArrayOf(1)) }
        val reduced = DecodedMedia.Raster(bitmap, bitmap.asImageBitmap(), "a.png", "image/png", file, reduced = true)
        assertTrue(reduced.hasOriginalMedia())
        file.delete()
        assertFalse(reduced.hasOriginalMedia())
        assertFalse(reduced.copy(reduced = false, animated = true).hasOriginalMedia())
        assertFalse("a PNG made from the bitmap is not the JPEG that was sent", reduced.copy(reduced = false).hasOriginalMedia())
        assertFalse(DecodedMedia.Failed(null).hasOriginalMedia())
    }

    /** With a full disk there is no file to read later, so the viewer's result carries the downloaded bytes. */
    @Test
    fun withoutADiskCacheCopyAndShareStillGetTheDownloadedFile() {
        val gif = redThenBlueGif()
        val cacheDir = host.activity.cacheDir
        val disk = openPenMediaDiskCacheBackend(PenMediaDiskCacheConfig(File(cacheDir, "full-disk").absolutePath))!!
        PenMediaDiskCacheBackend.directBindingFactory = {
            object : PenMediaDiskCacheBackend by disk {
                override fun publishPart(
                    environmentId: String,
                    path: String,
                    kind: PenMediaCacheKind,
                    partPath: String,
                    contentType: String,
                    nowMs: Long,
                ): PenMediaDiskCacheEntry = error("disk full")
            }
        }
        try {
            UnifiedMediaCache.initCacheDir(File(cacheDir, "full-disk"))
            val loaded = runBlocking {
                loadAndDecodeCachedMedia("live:md:env-1:thr-1:/loop.gif", "loop.gif", "image/gif", Dispatchers.Unconfined) {
                    HostCallResult.Success(HostMediaPayload("loop.gif", "image/gif", gif))
                }
            }
            assertArrayEquals(gif, (loaded as DecodedMedia.Raster).bytes)
            assertEquals("a full-size image stays out of memory", 0, UnifiedMediaCache.store.memorySizeBytes())
        } finally {
            PenMediaDiskCacheBackend.directBindingFactory = null
            UnifiedMediaCache.initCacheDir(cacheDir)
        }
    }

    @Test
    fun onlyGifAndAnimatedWebpHeadersCountAsMoving() {
        fun webp(chunk: String, flags: Int) = "RIFF".toByteArray() + bytes(0, 0, 0, 0) + "WEBP$chunk".toByteArray() + bytes(10, 0, 0, 0, flags)
        assertTrue(isAnimatedImageHeader(redThenBlueGif()))
        assertTrue(isAnimatedImageHeader(webp("VP8X", 0x02)))
        assertFalse("still WebP with alpha", isAnimatedImageHeader(webp("VP8X", 0x10)))
        assertFalse(isAnimatedImageHeader(webp("VP8 ", 0x02)))
        assertFalse(isAnimatedImageHeader(iphoneScreenshot()))
        assertFalse(isAnimatedImageHeader(ByteArray(0)))
    }

    @Test
    fun aBrokenOrStillFileFallsBackToTheFirstFrame() {
        val file = File.createTempFile("still", ".gif", host.activity.cacheDir)
        for (content in listOf(iphoneScreenshot(), "GIF89a".toByteArray())) {
            file.writeBytes(content)
            assertNull(decodeAnimatedDrawable(file, null))
        }
        file.writeBytes(redThenBlueGif())
        assertNotNull(decodeAnimatedDrawable(file, null))
        ReflectionHelpers.setStaticField(Build.VERSION::class.java, "SDK_INT", 27)
        assertNull("Android 8.1 has no ImageDecoder", decodeAnimatedDrawable(file, null))
    }

    private fun show(image: ByteArray, wholeWindow: Boolean = false, content: @Composable () -> Unit) {
        val scope = RichContentScope(FixedImageHost(image), "env-1", "thr-1", "Mac")
        host.setContent {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(
                    LocalRichContentScope provides scope,
                    LocalMediaDecodeDispatcher provides Dispatchers.Unconfined,
                ) { Box(if (wholeWindow) Modifier.fillMaxSize() else Modifier.width(360.dp)) { content() } }
            }
        }
        host.pumpFrames()
    }

    private fun iphoneScreenshot(): ByteArray = png { eraseColor(Color.rgb(40, 90, 160)) }

    private fun png(paint: Bitmap.() -> Unit): ByteArray {
        val bitmap = Bitmap.createBitmap(SHOT_WIDTH, SHOT_HEIGHT, Bitmap.Config.ARGB_8888).apply(paint)
        return ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    /** Two 2x2 frames, red then blue, 100 ms each, repeating forever. */
    private fun redThenBlueGif(): ByteArray {
        fun frame(colorIndex: Int): ByteArray {
            // 3-bit codes: clear, two pixels, clear, two pixels, end. Clearing keeps the code size at 3 bits.
            val codes = listOf(4, colorIndex, colorIndex, 4, colorIndex, colorIndex, 5)
            val bits = codes.foldIndexed(0) { i, all, code -> all or (code shl (3 * i)) }
            return bytes(0x21, 0xF9, 4, 0, 10, 0, 0, 0) + bytes(0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0) +
                bytes(2, 3, bits, bits shr 8, bits shr 16, 0)
        }
        val palette = bytes(255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0)
        val loop = bytes(0x21, 0xFF, 11) + "NETSCAPE2.0".toByteArray() + bytes(3, 1, 0, 0, 0)
        return "GIF89a".toByteArray() + bytes(2, 0, 2, 0, 0x91, 0, 0) + palette + loop + frame(0) + frame(1) + bytes(0x3B)
    }

    private fun bytes(vararg values: Int) = ByteArray(values.size) { values[it].toByte() }

    /** Writes straight to the disk cache, as the app does over Pen. */
    private class FixedImageHost(private val image: ByteArray) : GoatRichContentHost, DirectDiskRichMediaHost {
        private val payload get() = HostCallResult.Success(HostMediaPayload("", "image/png", image))
        private fun writeTo(file: File): HostCallResult<Pair<String, String>> {
            file.writeBytes(image)
            return HostCallResult.Success("" to "image/png")
        }
        override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String) = payload
        override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String) = payload
        override suspend fun fetchThreadImageToFile(environmentId: String, threadId: String?, source: String, sinkFile: File) =
            writeTo(sinkFile)
        override suspend fun fetchThreadAttachmentToFile(
            environmentId: String,
            threadId: String?,
            attachmentId: String,
            sinkFile: File,
        ) = writeTo(sinkFile)
    }
}
