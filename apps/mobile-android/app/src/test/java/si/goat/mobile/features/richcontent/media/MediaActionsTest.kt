package si.goat.mobile.features.richcontent.media

import android.app.Application
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Bitmap
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.io.ByteArrayOutputStream
import java.io.File
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MediaActionsTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Before
    @After
    fun clearRobolectricFileProviderPathCache() {
        // Robolectric allocates a fresh temp cacheDir per @Test while androidx FileProvider keeps
        // a process-static sCache keyed by authority. Clear it between tests so each test's
        // cacheDir resolves cleanly without leaking stale roots across tests in the same JVM.
        runCatching {
            val field = androidx.core.content.FileProvider::class.java.getDeclaredField("sCache")
            field.isAccessible = true
            (field.get(null) as? MutableMap<*, *>)?.clear()
        }
    }

    private fun makePngBytes(width: Int = 16, height: Int = 16): ByteArray {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        bitmap.recycle()
        return out.toByteArray()
    }

    @Test
    fun resolveMediaReference_classifiesUrlsFilesAndDataUrisLikeRn() {
        assertEquals(
            MediaReference.Url("https://example.com/images/hero.png"),
            resolveMediaReference("https://example.com/images/hero.png"),
        )
        assertEquals(
            MediaReference.Url("//cdn.example.com/a.webp"),
            resolveMediaReference("//cdn.example.com/a.webp"),
        )
        assertNull(resolveMediaReference("data:image/png;base64,iVBORw0KGgo="))
        assertNull(resolveMediaReference("javascript:alert(1)"))
        assertNull(resolveMediaReference("   "))

        assertEquals(
            MediaReference.File(
                path = "/workspace/repo/docs/diagram.png",
                relativePath = "docs/diagram.png",
            ),
            resolveMediaReference(
                source = "/workspace/repo/docs/diagram.png",
                workspaceRoot = "/workspace/repo",
            ),
        )
        assertEquals(
            MediaReference.File(path = "/tmp/shot.png", relativePath = null),
            resolveMediaReference("file:///tmp/shot.png"),
        )
        assertEquals(
            MediaReference.File(path = "C:\\Users\\jun\\shot.png", relativePath = null),
            resolveMediaReference("C:\\Users\\jun\\shot.png"),
        )
    }

    @Test
    fun formatFilePathForClipboard_convertsSlashesOnlyForWindowsHostPaths() {
        assertEquals("/repo/docs/a.png", formatFilePathForClipboard("/repo/docs/a.png"))
        assertEquals(
            "docs\\a.png",
            formatFilePathForClipboard("docs/a.png", hostPath = "C:\\repo\\docs\\a.png"),
        )
        assertEquals(
            "C:\\repo\\docs\\a.png",
            formatFilePathForClipboard("C:/repo/docs/a.png"),
        )
    }

    @Test
    fun buildMediaActions_matchesRnOrderCopyAndHidesImpossibleItems() {
        val resources = ApplicationProvider.getApplicationContext<Application>().resources
        // File reference with relative path + raster image
        val fileActions = buildMediaActions(
            MediaActionAvailability(
                reference = MediaReference.File("/repo/docs/chart.png", relativePath = "docs/chart.png"),
                mimeType = "image/png",
                canOpenInFileViewer = true,
                canShare = true,
            ),
            resources = resources,
        )
        assertEquals(
            listOf(
                MediaActionId.COPY_FULL_PATH to "Copy full path",
                MediaActionId.COPY_RELATIVE_PATH to "Copy relative path",
                MediaActionId.OPEN_FILE to "Open in file viewer",
                MediaActionId.COPY_IMAGE to "Copy image",
                MediaActionId.SAVE to "Save or share",
            ),
            fileActions.map { it.id to it.title },
        )

        // URL reference + SVG image: Copy URL shown, Copy image HIDDEN (SVG not copyable as raster)
        val svgUrlActions = buildMediaActions(
            MediaActionAvailability(
                reference = MediaReference.Url("https://example.com/icon.svg"),
                mimeType = "image/svg+xml",
                canOpenInFileViewer = true,
                canShare = true,
            ),
            resources = resources,
        )
        assertEquals(
            listOf(
                MediaActionId.COPY_URL to "Copy URL",
                MediaActionId.OPEN_FILE to "Open in file viewer",
                MediaActionId.SAVE to "Save or share",
            ),
            svgUrlActions.map { it.id to it.title },
        )

        // Busy state updates copy and disables async actions
        val busyActions = buildMediaActions(
            MediaActionAvailability(
                reference = MediaReference.Url("https://example.com/a.png"),
                mimeType = "image/png",
                canOpenInFileViewer = true,
                canShare = true,
                isCopyingImage = true,
            ),
            resources = resources,
        )
        val copyImage = busyActions.first { it.id == MediaActionId.COPY_IMAGE }
        assertEquals("Copying image…", copyImage.title)
        assertFalse(copyImage.enabled)
        assertFalse(busyActions.first { it.id == MediaActionId.SAVE }.enabled)
        assertTrue(busyActions.first { it.id == MediaActionId.COPY_URL }.enabled)
    }

    @Test
    fun copyImageToClipboard_writesFileProviderContentUriToClipboardManager() = runTest {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val dispatcher = StandardTestDispatcher(testScheduler)
        val png = makePngBytes()

        val copied = MediaFileActions.copyImageToClipboard(
            context = app,
            fileName = "Architecture diagram",
            mimeType = "image/png",
            bytes = png,
            io = dispatcher,
        )
        assertTrue("Expected raster image copy to succeed", copied)

        val clipboard = app.getSystemService(ClipboardManager::class.java)
        val clip = clipboard?.primaryClip
        assertNotNull("Expected primaryClip to be populated", clip)
        assertEquals(1, clip!!.itemCount)
        val uri = clip.getItemAt(0).uri
        assertNotNull("Expected content:// URI in clipboard item", uri)
        assertEquals("content", uri!!.scheme)
        assertEquals(RichContentSharing.authority(app), uri.authority)
        assertTrue("Expected ensured .png extension in URI path: $uri", uri.path!!.endsWith(".png"))

        val shareDir = File(app.cacheDir, MediaFileActions.SHARE_CACHE_FOLDER)
        assertTrue("Expected file under rich-content-shares cache dir", shareDir.exists())

        // SVG must be refused by copyImageToClipboard.
        assertFalse(
            MediaFileActions.copyImageToClipboard(
                context = app,
                fileName = "icon.svg",
                mimeType = "image/svg+xml",
                bytes = "<svg/>".toByteArray(),
                io = dispatcher,
            ),
        )
    }

    @Test
    fun openInFileViewer_launchesActionViewWithGrantReadUriPermission() = runTest {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val dispatcher = StandardTestDispatcher(testScheduler)
        val png = makePngBytes()

        val uri = MediaFileActions.writeContentUri(
            context = app,
            fileName = "Screenshot",
            mimeType = "image/png",
            bytes = png,
            io = dispatcher,
        )
        assertNotNull("Expected FileProvider content URI to be created", uri)

        val opened = MediaFileActions.openInFileViewer(
            context = app,
            fileName = "Screenshot",
            mimeType = "image/png",
            bytes = png,
            io = dispatcher,
        )
        assertTrue("Expected openInFileViewer to start ACTION_VIEW intent (uri=$uri)", opened)

        val started = shadowOf(app).nextStartedActivity
        assertNotNull("Expected an activity intent to be launched", started)
        assertEquals(Intent.ACTION_VIEW, started.action)
        assertEquals("image/png", started.type)
        assertNotNull(started.data)
        assertEquals("content", started.data!!.scheme)
        assertEquals(RichContentSharing.authority(app), started.data!!.authority)
        assertTrue(
            "ACTION_VIEW must include FLAG_GRANT_READ_URI_PERMISSION",
            (started.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0,
        )
    }

    @Test
    fun executeMediaAction_copiesPathAndUrlAndSurfacesLoadFailureCopy() = runTest {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val dispatcher = StandardTestDispatcher(testScheduler)

        val pathErr = executeMediaAction(
            actionId = MediaActionId.COPY_FULL_PATH,
            context = app,
            reference = MediaReference.File("/repo/assets/plot.png", relativePath = "assets/plot.png"),
            resolveMedia = { DecodedMedia.Failed(null) },
            io = dispatcher,
        )
        assertNull(pathErr)
        val clipboard = app.getSystemService(ClipboardManager::class.java)!!
        assertEquals("/repo/assets/plot.png", clipboard.primaryClip!!.getItemAt(0).text.toString())

        val relErr = executeMediaAction(
            actionId = MediaActionId.COPY_RELATIVE_PATH,
            context = app,
            reference = MediaReference.File("C:/repo/assets/plot.png", relativePath = "assets/plot.png"),
            resolveMedia = { DecodedMedia.Failed(null) },
            io = dispatcher,
        )
        assertNull(relErr)
        assertEquals("assets\\plot.png", clipboard.primaryClip!!.getItemAt(0).text.toString())

        val urlErr = executeMediaAction(
            actionId = MediaActionId.COPY_URL,
            context = app,
            reference = MediaReference.Url("https://example.com/a.png"),
            resolveMedia = { DecodedMedia.Failed(null) },
            io = dispatcher,
        )
        assertNull(urlErr)
        assertEquals("https://example.com/a.png", clipboard.primaryClip!!.getItemAt(0).text.toString())

        val failedCopy = executeMediaAction(
            actionId = MediaActionId.COPY_IMAGE,
            context = app,
            reference = null,
            resolveMedia = { DecodedMedia.Failed("Disconnected") },
            io = dispatcher,
        )
        assertEquals(MediaActionError("Could not copy image", "Disconnected"), failedCopy)
    }

    @Test
    fun mediaActionsMenuButton_rendersAccessibleTriggerAndHidesWhenEmpty() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val actions = buildMediaActions(
                MediaActionAvailability(
                    reference = MediaReference.Url("https://example.com/diagram.png"),
                    mimeType = "image/png",
                    canOpenInFileViewer = true,
                    canShare = true,
                ),
                resources = activity.resources,
            )
            activity.setContent {
                GoatNativeTheme(darkTheme = true) {
                    MediaActionsMenuButton(
                        title = "https://example.com/diagram.png",
                        actions = actions,
                        onSelect = {},
                    )
                }
            }

            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertTrue(
                "Gallery header must expose 'Media actions' button",
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Media actions")
                },
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun mediaImageGalleryDialog_exposesHeaderActionsAndSourceCaption() {
        val bitmap = Bitmap.createBitmap(32, 24, Bitmap.Config.ARGB_8888)
        val png = makePngBytes(32, 24)
        val decoded = DecodedMedia.Raster(
            bitmap = bitmap,
            imageBitmap = bitmap.asImageBitmap(),
            bytes = png,
            name = "diagram.png",
            mimeType = "image/png",
        )
        val entry = GalleryEntry(
            id = "md:/repo/diagram.png",
            title = "Diagram",
            contentDescription = "Diagram",
            mimeType = "image/png",
            fallbackName = "diagram.png",
            reference = MediaReference.File("/repo/diagram.png"),
            load = { HostCallResult.Success(HostMediaPayload("diagram.png", "image/png", png)) },
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = true) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        MediaImageGalleryDialog(
                            entries = listOf(entry),
                            initialIndex = 0,
                            seedDecoded = mapOf(entry.id to decoded),
                            onDismiss = {},
                        )
                    }
                }
            }
            val looper = shadowOf(Looper.getMainLooper())
            repeat(6) { looper.idleFor(Duration.ofMillis(16)) }
            looper.idle()
            // Dialog opens in its own window; check every Compose root across ShadowWindowManager/dialogs.
            val dialogRoots = org.robolectric.shadows.ShadowDialog.getShownDialogs()
                .mapNotNull { it.window?.decorView }
                .flatMap { collectSemanticsNodes(it) }
            assertTrue(
                "Expected 'Media actions' button inside MediaImageGalleryDialog header",
                dialogRoots.any { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Media actions")
                },
            )
            assertTrue(
                "Expected source path caption inside MediaImageGalleryDialog header",
                dialogRoots.any { node ->
                    node.config.getOrNull(SemanticsProperties.Text)
                        .orEmpty()
                        .any { it.text == "/repo/diagram.png" }
                },
            )
        } finally {
            bitmap.recycle()
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(4) { looper.idleFor(Duration.ofMillis(16)) }
        looper.idle()
        return findComposeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }
}
