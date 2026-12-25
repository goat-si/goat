package si.goat.mobile.features.richcontent.media

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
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
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AttachmentFileViewerTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Before
    @After
    fun clearRobolectricFileProviderCache() {
        runCatching {
            val field = FileProvider::class.java.getDeclaredField("sCache").apply { isAccessible = true }
            (field.get(null) as? MutableMap<*, *>)?.clear()
        }
    }

    @Test
    fun writeShareCacheFile_writesBytesIntoA12ShareCacheAndPrunesStaleFolders() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val cacheRoot = File(context.cacheDir, "rich-content-shares").apply { deleteRecursively() }
        val nowMs = 1_700_000_000_000L

        val stale = File(cacheRoot, "stale-folder").apply {
            mkdirs()
            File(this, "old.txt").writeText("old")
            setLastModified(nowMs - RichContentSharing.SHARE_KEEP_MS - 10_000L)
        }
        val fresh = File(cacheRoot, "fresh-folder").apply {
            mkdirs()
            File(this, "recent.txt").writeText("recent")
            setLastModified(nowMs - 1_000L)
        }

        val payload = "viewer payload".toByteArray()
        val written = AttachmentFileViewer.writeShareCacheFile(
            context = context,
            fileName = "Quarterly Report (final).pdf",
            bytes = payload,
            nowMs = nowMs,
        )

        assertTrue(written.isFile)
        assertArrayEquals(payload, written.readBytes())
        assertEquals(cacheRoot, written.parentFile?.parentFile)
        assertFalse("Stale share folder should be pruned", stale.exists())
        assertTrue("Fresh share folder should remain readable", fresh.exists())

        cacheRoot.deleteRecursively()
    }

    @Test
    fun aLoadedFileKeepsTheNameOfItsMessage() {
        val served = HostCallResult.Success(HostMediaPayload("att_3d64", "application/pdf", byteArrayOf(1)))
        val shown = (served.named("3. 팀 서약서.pdf") as HostCallResult.Success).value
        assertEquals("3. 팀 서약서.pdf" to "application/pdf", shown.name to shown.mimeType)
        assertEquals("att_3d64", (served.named(" ") as HostCallResult.Success).value.name)
    }

    /** Android keeps one provider per class name: with two of one class, another app cannot read a shared file. */
    @Test
    fun everyFileProviderHasItsOwnClass() {
        val manifest = javax.xml.parsers.DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(File("src/main/AndroidManifest.xml"))
        val providers = manifest.getElementsByTagName("provider")
        val names = (0 until providers.length).map { providers.item(it).attributes.getNamedItem("android:name").nodeValue }
        assertTrue(names.size >= 2)
        assertEquals(names.distinct(), names)
    }

    /** Word and Hancom Office take their own types only, so a generic type found no app for a docx. */
    @Test
    fun aGenericTypeIsReadFromTheFileName() {
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("docx", "application/x-test-docx")
        val generic = "application/octet-stream"
        assertEquals("application/x-test-docx", AttachmentFileViewer.viewerMimeType("3. 팀 서약서.DOCX", generic))
        assertEquals("application/x-hwp", AttachmentFileViewer.viewerMimeType("a.docx", "application/x-hwp"))
        assertEquals(generic, AttachmentFileViewer.viewerMimeType("LICENSE", null))
    }

    @Test
    fun openBytesInFileViewer_launchesActionViewWithFileProviderUriAndReadGrant() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        registerContentViewHandler(activity, "application/pdf")

        assertTrue(AttachmentFileViewer.canOpenInFileViewer(activity, "application/pdf"))
        assertFalse(AttachmentFileViewer.canOpenInFileViewer(activity, "application/x-unknown-goat"))

        val bytes = "%PDF-1.4\n".toByteArray()
        val result = AttachmentFileViewer.openBytesInFileViewer(
            context = activity,
            fileName = "spec.pdf",
            mimeType = "application/pdf; charset=binary",
            bytes = bytes,
        )

        assertEquals(ExternalViewerOpenResult.Opened, result)
        val launched = shadowOf(activity).nextStartedActivity
        assertNotNull(launched)
        assertEquals(Intent.ACTION_VIEW, launched.action)
        assertEquals("application/pdf", launched.type)
        assertEquals("content", launched.data?.scheme)
        assertEquals(RichContentSharing.authority(activity), launched.data?.authority)
        assertTrue((launched.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0)
    }

    @Test
    fun openBytesInFileViewer_returnsNoHandlerWithoutLaunchingWhenNoAppInstalled() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()

        val result = AttachmentFileViewer.openBytesInFileViewer(
            context = activity,
            fileName = "blob.custom",
            mimeType = "application/x-no-handler",
            bytes = byteArrayOf(1, 2, 3),
        )

        assertTrue(result is ExternalViewerOpenResult.NoHandler)
        assertEquals(
            AttachmentFileViewer.noAppMessage(activity.resources),
            (result as ExternalViewerOpenResult.NoHandler).message,
        )
        assertEquals(null, shadowOf(activity).nextStartedActivity)
    }

    @Test
    fun nativeViewerErrorMessage_matchesRnCopy() {
        val resources = ApplicationProvider.getApplicationContext<android.content.Context>().resources
        assertEquals(
            "No app on this device can show this format. Save or share it to open it elsewhere.",
            AttachmentFileViewer.nativeViewerErrorMessage(android.content.ActivityNotFoundException("none"), resources),
        )
        assertEquals(
            "No app on this device can show this format. Save or share it to open it elsewhere.",
            AttachmentFileViewer.nativeViewerErrorMessage(IllegalStateException("File cannot be previewed"), resources),
        )
        assertEquals(
            "The file could not be opened. Check the connection and try again.",
            AttachmentFileViewer.nativeViewerErrorMessage(RuntimeException("socket timeout"), resources),
        )
    }

    @Test
    fun shouldAutoOpenExternalViewer_andSubtitle_matchRnRules() {
        val resources = ApplicationProvider.getApplicationContext<android.content.Context>().resources
        assertTrue(shouldAutoOpenExternalViewer(AttachmentPreviewKind.VIDEO, "clip.mp4", "video/mp4"))
        assertTrue(shouldAutoOpenExternalViewer(AttachmentPreviewKind.UNSUPPORTED, "blob.bin", "application/octet-stream"))
        assertTrue(shouldAutoOpenExternalViewer(AttachmentPreviewKind.SQLITE, "app.db", "application/vnd.sqlite3"))
        assertTrue(shouldAutoOpenExternalViewer(AttachmentPreviewKind.ARCHIVE, "pkg.tar.gz", "application/gzip"))
        assertFalse(shouldAutoOpenExternalViewer(AttachmentPreviewKind.ARCHIVE, "bundle.zip", "application/zip"))
        assertFalse(shouldAutoOpenExternalViewer(AttachmentPreviewKind.AUDIO, "voice.mp3", "audio/mpeg"))
        assertFalse(shouldAutoOpenExternalViewer(AttachmentPreviewKind.TEXT, "a.txt", "text/plain"))
        assertFalse(shouldAutoOpenExternalViewer(AttachmentPreviewKind.IMAGE, "a.png", "image/png"))
        assertFalse(shouldAutoOpenExternalViewer(AttachmentPreviewKind.PDF, "a.pdf", "application/pdf"))

        assertEquals("Attachment", buildAttachmentSubtitle(isDraft = false, sizeBytes = 0L, resources = resources))
        assertEquals("Attachment · 2 KB", buildAttachmentSubtitle(isDraft = false, sizeBytes = 2048L, resources = resources))
        assertEquals("Draft attachment", buildAttachmentSubtitle(isDraft = true, sizeBytes = 0L, resources = resources))
        assertEquals("Draft attachment · 1 KB", buildAttachmentSubtitle(isDraft = true, sizeBytes = 500L, resources = resources))
    }

    private fun registerContentViewHandler(activity: Activity, mimeType: String) {
        val shadowPm = shadowOf(activity.packageManager)
        val component = ComponentName("com.example.viewer", "com.example.viewer.DocViewer")
        shadowPm.addActivityIfNotPresent(component)
        shadowPm.addIntentFilterForActivity(
            component,
            IntentFilter(Intent.ACTION_VIEW).apply {
                addCategory(Intent.CATEGORY_DEFAULT)
                addDataScheme("content")
                addDataType(mimeType)
            },
        )
        shadowPm.addResolveInfoForIntent(
            Intent(Intent.ACTION_VIEW).setType(mimeType),
            ResolveInfo().apply {
                activityInfo = ActivityInfo().apply {
                    packageName = component.packageName
                    name = component.className
                }
            },
        )
    }
}
