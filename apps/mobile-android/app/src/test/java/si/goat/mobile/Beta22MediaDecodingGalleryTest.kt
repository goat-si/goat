package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.media.ExifInterface
import android.os.Build
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.Window
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import org.robolectric.util.ReflectionHelpers
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.applySystemBarAppearance
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.media.studio.MediaDecodeTarget
import si.goat.mobile.features.media.studio.MediaMaskCanvasOverlay
import si.goat.mobile.features.media.studio.MediaViewerOverlay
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
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.hasOriginalMedia
import si.goat.mobile.features.richcontent.media.loadAndDecodeCachedMedia
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

private const val SHOT_WIDTH = 1179
private const val SHOT_HEIGHT = 2556
private const val STATUS_BAR = 72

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
    fun aScreenshotOnATileOfAFourImageMessageUsesUnderTwoMebibytes() {
        val images = (1..4).map { MessageAttachmentRef("att-$it", "photo-$it.png", "image/png", 0L) }
        show(iphoneScreenshot()) { MessageAttachmentList(images) }
        assertEquals("four grid tiles of 480 x 1041", 4 * 480 * 1041 * 4, UnifiedMediaCache.store.memorySizeBytes())
        UnifiedMediaCache.purgeEnvironment("env-1")
        assertEquals("purging the machine drops its feed images", 0, UnifiedMediaCache.store.memorySizeBytes())
    }

    /** 1 px stripes survive only when the viewer draws the file's own pixels. */
    @Test
    @Config(sdk = [34], qualifiers = "w1179dp-h2556dp-mdpi")
    fun theViewerOpenedFromAFeedImageShowsFullResolution() {
        show(stripes()) { RichMarkdownImage(MarkdownImageRef("/repo/stripes.png", "stripes", null)) }
        click("stripes")
        val decor = dialogWindow().decorView
        val drawn = draw(decor)
        val row = decor.height / 2
        val levels = (decor.width / 2 - 20..decor.width / 2 + 20).map { Color.red(drawn.getPixel(it, row)) }
        assertTrue("stripes are blurred: $levels", levels.any { it > 230 } && levels.any { it < 25 })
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

    // ---- IC-09: tool screenshots ----

    @Test
    fun aCallerCanAskForWholeImages() {
        val images = listOf("one.png", "two.png").map { MessageAttachmentRef(it, it, "image/png", 0L) }
        show(iphoneScreenshot()) { MessageAttachmentList(images, fitUncropped = true) }
        for (image in images) assertEquals(SHOT_WIDTH.toFloat() / SHOT_HEIGHT, aspectRatioOf("Open ${image.name}"), 0.01f)
    }

    @Test
    fun aToolScreenshotIsDrawnWithItsWholeHeight() {
        show(iphoneScreenshot()) {
            MessageAttachmentList(listOf(MessageAttachmentRef("tool-1", "tool-image-0.png", "image/png", 0L)))
        }
        assertEquals(SHOT_WIDTH.toFloat() / SHOT_HEIGHT, aspectRatioOf("Open tool-image-0.png"), 0.01f)
    }

    @Test
    fun aScreenCellCaptureAndASentImageKeepTheCroppedTile() {
        for (name in listOf("screen-0.png", "photo.png")) {
            show(iphoneScreenshot()) { MessageAttachmentList(listOf(MessageAttachmentRef("id-$name", name, "image/png", 0L))) }
            assertEquals(name, 0.6f, aspectRatioOf("Open $name"), 0.01f)
        }
    }

    // ---- IC-12: moving images ----

    @Test
    fun aGifPlaysInTheFeedAndInTheViewer() {
        show(redThenBlueGif()) { MessageAttachmentList(listOf(MessageAttachmentRef("gif", "loop.gif", "image/gif", 0L))) }
        val both = setOf(Color.RED, Color.BLUE)
        // The tile is 320 x 320 dp at the top left of the screen.
        assertEquals("feed", both, coloursWhilePlaying({ host.activity.window.decorView }, x = 480, y = 480))
        click("Open loop.gif")
        assertEquals("viewer", both, coloursWhilePlaying({ dialogNodes(); dialogWindow().decorView }))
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

    // ---- Status bar icons over dark surfaces ----

    @Test
    fun theViewerUsesLightStatusBarIconsInTheLightTheme() {
        host.activity.applySystemBarAppearance(darkTheme = false)
        show(iphoneScreenshot()) { RichMarkdownImage(MarkdownImageRef("/repo/shot.png", "shot", null)) }
        assertTrue("before the viewer opens", darkStatusBarIcons(host.activity.window))
        click("shot")
        assertFalse("viewer window", darkStatusBarIcons(dialogWindow()))
        assertFalse("window below the viewer", darkStatusBarIcons(host.activity.window))
        dialogNodes().first { "Close" in it.label() }.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
        host.pumpFrames()
        assertTrue("after the viewer closes", darkStatusBarIcons(host.activity.window))
    }

    @Test
    fun theMaskEditorUsesLightStatusBarIconsInTheLightTheme() {
        host.activity.applySystemBarAppearance(darkTheme = false)
        var open by mutableStateOf(true)
        show(iphoneScreenshot(), wholeWindow = true) {
            if (open) MaskEditor()
        }
        assertFalse("mask editor open", darkStatusBarIcons(host.activity.window))
        open = false
        host.pumpFrames()
        assertTrue("mask editor closed", darkStatusBarIcons(host.activity.window))
    }

    @Test
    fun theMediaStudioViewerUsesLightStatusBarIconsInTheLightTheme() {
        host.activity.applySystemBarAppearance(darkTheme = false)
        var open by mutableStateOf(true)
        show(iphoneScreenshot(), wholeWindow = true) {
            if (open) StudioViewer()
        }
        assertFalse("viewer open", darkStatusBarIcons(host.activity.window))
        open = false
        host.pumpFrames()
        assertTrue("viewer closed", darkStatusBarIcons(host.activity.window))
    }

    /** Media Studio is a pushed page. The navigation host paints the strip behind the status bar in the light screen color. */
    @Test
    fun theStudioViewerAndTheMaskEditorAreDarkBehindTheStatusBar() {
        val overlays = listOf<Pair<String, @Composable () -> Unit>>("viewer" to { StudioViewer() }, "mask editor" to { MaskEditor() })
        for ((name, overlay) in overlays) {
            val registry = GoatDestinationRegistry().apply { register(GoatRouteName.MediaStudio) { overlay() } }
            val navigator = GoatNavigator(GoatNavigationState(), registry)
            show(iphoneScreenshot(), wholeWindow = true) { GoatNavigationHost(navigator) {} }
            navigator.navigate(GoatRoute.MediaStudio("env-1"))
            host.pumpFrames(40)
            showStatusBar()
            val drawn = draw(host.activity.window.decorView)
            for (y in listOf(2, STATUS_BAR - 2, STATUS_BAR + 2)) {
                assertTrue("$name at y=$y", Color.luminance(drawn.getPixel(300, y)) < 0.05f)
            }
        }
    }

    /** On a tablet Media Studio is the right column, and the clock stays over the light rail and list on the left. */
    @Test
    fun besideALightColumnTheStatusBarKeepsTheIconsOfTheTheme() {
        for (overlay in listOf<@Composable () -> Unit>({ StudioViewer() }, { MaskEditor() })) {
            host.activity.applySystemBarAppearance(darkTheme = false)
            show(iphoneScreenshot(), wholeWindow = true) {
                Row {
                    Box(Modifier.width(120.dp))
                    Box(Modifier.weight(1f).windowInsetsPadding(WindowInsets.statusBars)) { overlay() }
                }
            }
            showStatusBar()
            assertTrue("the icons stay dark", darkStatusBarIcons(host.activity.window))
            val drawn = draw(host.activity.window.decorView)
            assertTrue("the strip above the overlay stays light", Color.alpha(drawn.getPixel(600, 2)) == 0 || Color.luminance(drawn.getPixel(600, 2)) > 0.5f)
        }
    }

    /** Below a horizontal fold the overlay does not touch the status bar, so the half above it is left alone. */
    @Test
    fun anOverlayInTheLowerHalfLeavesTheUpperHalfAndItsIconsAlone() {
        host.activity.applySystemBarAppearance(darkTheme = false)
        show(iphoneScreenshot(), wholeWindow = true) {
            Column {
                Box(Modifier.height(300.dp))
                Box(Modifier.weight(1f)) { StudioViewer() }
            }
        }
        showStatusBar()
        assertTrue(darkStatusBarIcons(host.activity.window))
        val above = draw(host.activity.window.decorView).getPixel(600, 600)
        assertTrue("painted above the fold", Color.alpha(above) == 0 || Color.luminance(above) > 0.5f)
    }

    // ---- Helpers ----

    @Composable
    private fun StudioViewer() = MediaViewerOverlay(
        environmentId = "env-1", items = listOf(imageItem()), initialId = "m1", capabilities = null,
        hostCalls = object : MediaHostCalls {}, findItem = { null }, loadMediaBitmap = { null },
        onClose = {}, onToggleSaved = {}, onDelete = {}, onEdit = {}, onReuse = {},
    )

    @Composable
    private fun MaskEditor() =
        MediaMaskCanvasOverlay("/repo/a.png", loadBitmap = { null }, onCancel = {}, onExportMask = { true })

    private fun imageItem() = MediaLibraryItem(
        id = "m1", kind = MediaKind.IMAGE, operation = MediaOperation.GENERATE_IMAGE, prompt = "", provider = "p", model = "m",
        createdAtMs = 0L, fileName = "a.png", mimeType = "image/png", inputPath = "/a.png",
    )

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

    private fun SemanticsNode.label(): String = config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().joinToString()

    private fun click(label: String) {
        host.collectSemanticsNodes().first { it.label() == label }.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
        dialogNodes()
    }

    private fun aspectRatioOf(label: String): Float =
        host.collectSemanticsNodes().first { it.label() == label }.size.let { it.width.toFloat() / it.height }

    private fun dialogWindow(): Window = ShadowDialog.getShownDialogs().last { it.isShowing }.window!!

    @OptIn(ExperimentalComposeUiApi::class)
    private fun dialogNodes(): List<SemanticsNode> {
        repeat(6) {
            host.pumpFrames()
            shadowOf(Looper.getMainLooper()).idle()
        }
        return composeRoots(dialogWindow().decorView).flatMap {
            it.measureAndLayoutForTest()
            it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun showStatusBar() {
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, STATUS_BAR, 0, 0))
            .setVisible(WindowInsetsCompat.Type.statusBars(), true)
            .build()
        composeRoots(host.activity.window.decorView).forEach { ViewCompat.dispatchApplyWindowInsets(it as View, insets) }
        host.pumpFrames()
    }

    private fun darkStatusBarIcons(window: Window): Boolean =
        WindowCompat.getInsetsController(window, window.decorView).isAppearanceLightStatusBars

    private fun iphoneScreenshot(): ByteArray = png { eraseColor(Color.rgb(40, 90, 160)) }

    private fun stripes(): ByteArray = png {
        val row = IntArray(SHOT_WIDTH) { if (it % 2 == 0) Color.WHITE else Color.BLACK }
        for (y in 0 until SHOT_HEIGHT) setPixels(row, 0, SHOT_WIDTH, 0, y, SHOT_WIDTH, 1)
    }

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

    /** The colours seen at the centre of [view] while it plays for up to five seconds. */
    private fun coloursWhilePlaying(view: () -> View, x: Int? = null, y: Int? = null): Set<Int> {
        val seen = linkedSetOf<Int>()
        val deadline = System.nanoTime() + 5_000_000_000L
        while (System.nanoTime() < deadline && !seen.containsAll(listOf(Color.RED, Color.BLUE))) {
            host.pumpFrames(2)
            val target = view()
            val drawn = draw(target)
            seen += drawn.getPixel(x ?: (drawn.width / 2), y ?: (drawn.height / 2))
            drawn.recycle()
            // discipline-allow: test-fixed-sleep the decoder picks frames by real time, and this only paces a bounded poll
            Thread.sleep(40)
        }
        return seen
    }

    private fun draw(view: View): Bitmap =
        Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888).also { view.draw(Canvas(it)) }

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
