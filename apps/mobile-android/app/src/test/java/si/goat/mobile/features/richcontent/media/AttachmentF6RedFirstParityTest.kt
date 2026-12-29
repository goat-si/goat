package si.goat.mobile.features.richcontent.media

import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.testsupport.IsolatedComposeHost
import si.goat.mobile.testsupport.withIsolatedComposeHost
import java.io.ByteArrayOutputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Red-first parity tests for F6 (audit row N6-206) against [AttachmentFileScreen] and
 * [MessageAttachmentList]. Each test failed on the pre-fix implementation and passes with F6.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AttachmentF6RedFirstParityTest {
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
    fun binaryAttachment_autoLaunchesActionViewWithFileProviderReadGrant() {
        val bytes = byteArrayOf(0x00, 0x01, 0x02, 0x7F)
        val host = fakeAttachmentHost(
            HostMediaPayload(name = "dump.bin", mimeType = "application/octet-stream", bytes = bytes),
        )
        withIsolatedComposeHost { composeHost ->
            registerViewHandler(composeHost.activity, "application/octet-stream")
            composeHost.renderWithNavigator {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(
                        ref = GoatThreadRef("env-1", "thr-1"),
                        attachmentId = "att-bin",
                    ),
                    host = host,
                )
            }

            val launched = shadowOf(composeHost.activity).nextStartedActivity
            assertNotNull("Non-previewable binary attachment must auto-launch ACTION_VIEW", launched)
            assertEquals(Intent.ACTION_VIEW, launched.action)
            assertEquals("application/octet-stream", launched.type)
            assertTrue(
                "ACTION_VIEW must include FLAG_GRANT_READ_URI_PERMISSION",
                (launched.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0,
            )
            assertEquals("content", launched.data?.scheme)
            assertTrue(
                "URI must come from the A12 richcontent FileProvider",
                launched.data?.authority?.endsWith(".richcontent.files") == true,
            )
        }
    }

    @Test
    fun textAttachment_showsOpenInFileViewerWhenHandlerExists() {
        val payload = HostMediaPayload(
            name = "notes.txt",
            mimeType = "text/plain",
            bytes = "hello world".toByteArray(),
        )
        withIsolatedComposeHost { composeHost ->
            registerViewHandler(composeHost.activity, "text/plain")
            composeHost.renderWithNavigator {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-txt"),
                    host = fakeAttachmentHost(payload),
                )
            }
            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            val texts = composeHost.texts()
            assertTrue(
                "Expected 'Open in file viewer' in File actions menu when a handler exists; saw $texts",
                texts.any { it == "Open in file viewer" },
            )
        }
    }

    @Test
    fun textAttachment_hidesOpenInFileViewerWhenNoHandlerExists() {
        val payload = HostMediaPayload(
            name = "notes.txt",
            mimeType = "text/plain",
            bytes = "hello world".toByteArray(),
        )
        withIsolatedComposeHost { composeHost ->
            composeHost.renderWithNavigator {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-txt"),
                    host = fakeAttachmentHost(payload),
                )
            }
            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            val texts = composeHost.texts()
            assertFalse(
                "'Open in file viewer' must be hidden when no app handles the MIME type",
                texts.any { it == "Open in file viewer" },
            )
        }
    }

    @Test
    fun zipAttachment_rendersArchiveBrowserWithEntriesAndSizes() {
        val zipBytes = buildSampleZip(
            "src/Main.kt" to "fun main() = Unit\n".toByteArray(),
            "README.md" to "# Hello".toByteArray(),
        )
        val host = fakeAttachmentHost(
            HostMediaPayload(name = "bundle.zip", mimeType = "application/zip", bytes = zipBytes),
        )
        withIsolatedComposeHost { composeHost ->
            composeHost.renderWithNavigator {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-zip"),
                    host = host,
                )
            }

            val texts = composeHost.texts()
            assertTrue("ZIP browser should list README.md; saw $texts", texts.any { it.contains("README.md") })
            assertTrue("ZIP browser should list Main.kt; saw $texts", texts.any { it.contains("Main.kt") })
            assertTrue("ZIP browser should show file count; saw $texts", texts.any { it.contains("2 files") })
            assertFalse(
                "ZIP browser must not fall through to unsupported state",
                texts.any { it == "No preview for this file" },
            )
        }
    }

    @Test
    fun audioAttachment_rendersAudioPlayerControlsInsteadOfUnsupported() {
        val host = fakeAttachmentHost(
            HostMediaPayload(name = "voice.mp3", mimeType = "audio/mpeg", bytes = ByteArray(128)),
        )
        withIsolatedComposeHost { composeHost ->
            composeHost.renderWithNavigator {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-aud"),
                    host = host,
                )
            }

            val texts = composeHost.texts()
            assertTrue("Audio preview should expose 'Back 15 seconds'; saw $texts", texts.any { it == "Back 15 seconds" })
            assertTrue("Audio preview should expose 'Forward 15 seconds'; saw $texts", texts.any { it == "Forward 15 seconds" })
            assertFalse(
                "Audio preview must not show unsupported state",
                texts.any { it == "No preview for this file" },
            )
        }
    }

    @Test
    fun messageAttachmentList_rendersInlineAudioCardAndInlineVideoCard() {
        val host = fakeAttachmentHost(
            HostMediaPayload(name = "memo.m4a", mimeType = "audio/mp4", bytes = ByteArray(64)),
        )
        val attachments = listOf(
            MessageAttachmentRef(
                attachmentId = "att-audio",
                name = "memo.m4a",
                mimeType = "audio/mp4",
                sizeBytes = 2048L,
            ),
            MessageAttachmentRef(
                attachmentId = "att-video",
                name = "demo.mp4",
                mimeType = "video/mp4",
                sizeBytes = 8192L,
            ),
        )
        withIsolatedComposeHost { composeHost ->
            composeHost.renderWithNavigator {
                ProvideRichContent(
                    RichContentScope(
                        host = host,
                        environmentId = "env-1",
                        threadId = "thr-1",
                        machineLabel = "Mac",
                    ),
                ) {
                    MessageAttachmentList(attachments = attachments)
                }
            }

            val texts = composeHost.texts()
            assertTrue(
                "Audio attachment should render inline 'Play audio' control; saw $texts",
                texts.any { it == "Play audio" },
            )
            assertTrue(
                "Audio inline card should show 'Audio · 2 KB' subtitle; saw $texts",
                texts.any { it == "Audio · 2 KB" },
            )
            assertTrue(
                "Video attachment should render inline 'Play demo.mp4' poster control; saw $texts",
                texts.any { it == "Play demo.mp4" },
            )
        }
    }

    // ---- Test helpers ----

    private fun IsolatedComposeHost.renderWithNavigator(content: @Composable () -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        setContent {
            GoatNativeTheme {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalAttachmentDispatchers provides AttachmentDispatchers(Dispatchers.Unconfined, Dispatchers.Unconfined),
                    content = content,
                )
            }
        }
    }

    private fun fakeAttachmentHost(payload: HostMediaPayload): GoatRichContentHost =
        object : GoatRichContentHost {
            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> = HostCallResult.Success(payload)
        }

    private fun registerViewHandler(activity: ComponentActivity, mimeType: String) {
        val shadowPm = shadowOf(activity.packageManager)
        val component = ComponentName("com.example.viewer", "com.example.viewer.ViewerActivity")
        val info = ResolveInfo().apply {
            activityInfo = ActivityInfo().apply {
                packageName = component.packageName
                name = component.className
            }
        }
        val filter = IntentFilter(Intent.ACTION_VIEW).apply {
            addCategory(Intent.CATEGORY_DEFAULT)
            addDataScheme("content")
            addDataType(mimeType)
        }
        shadowPm.addResolveInfoForIntent(Intent(Intent.ACTION_VIEW).setType(mimeType), info)
        shadowPm.addActivityIfNotPresent(component)
        shadowPm.addIntentFilterForActivity(component, filter)
    }

    private fun buildSampleZip(vararg entries: Pair<String, ByteArray>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            for ((path, data) in entries) {
                zos.putNextEntry(ZipEntry(path))
                zos.write(data)
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }
}
