package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.net.Uri
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.R
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.threads.attach.ALERT_TITLE_ATTACH_FILE
import si.goat.mobile.features.threads.attach.ALERT_TITLE_ATTACH_MEDIA
import si.goat.mobile.features.threads.attach.ComposerAttachDialogState
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.ComposerAttachmentAlertDialog
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuCard
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuConfig
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.ComposerCameraRefusal
import si.goat.mobile.features.threads.attach.ComposerPlusButton
import si.goat.mobile.features.threads.attach.ERROR_SERVER_UNSUPPORTED_FILES
import si.goat.mobile.features.threads.attach.attachmentFailureDialog
import si.goat.mobile.features.threads.attach.buildComposerAttachmentMenuItems
import si.goat.mobile.features.threads.attach.cameraRefusalDialog
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import java.io.File
import java.io.FileOutputStream

/**
 * Headless Robolectric renders (Light and Dark) for the ComposerAttach menu variants, error dialogs,
 * and composer bar with real photo + file attachments.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8ComposerAttachRenderTest {

    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/a8-evidence/composerattach")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @After
    fun closeWindows() {
        removeWindowsExcept(keep = null)
    }

    /**
     * One test method so Compose's Choreographer stays bound across every render scenario.
     */
    @Test
    fun renderComposerAttachMenusDialogsAndAttachmentStripLightAndDark() {
        outputDir.mkdirs()
        val tempPhoto = createSamplePhotoFile()
        try {
            val photoUri = Uri.fromFile(tempPhoto).toString()
            val files = mutableListOf<File>()
            for (dark in listOf(false, true)) {
                val suffix = if (dark) "dark" else "light"
                files += renderMenuVariant(
                    fileName = "menu-all-rows-$suffix.png",
                    dark = dark,
                    supportsFiles = true,
                    isDraft = false,
                    persistenceEnabled = true,
                    expectedLabels = listOf(
                        "Photo Library",
                        "Take Photo",
                        "Choose Files",
                        "Media Studio",
                        "Persistence mode",
                    ),
                )
                files += renderMenuVariant(
                    fileName = "menu-draft-no-media-studio-$suffix.png",
                    dark = dark,
                    supportsFiles = true,
                    isDraft = true,
                    persistenceEnabled = false,
                    expectedLabels = listOf("Photo Library", "Take Photo", "Choose Files", "Persistence mode"),
                )
                files += renderMenuVariant(
                    fileName = "menu-no-files-$suffix.png",
                    dark = dark,
                    supportsFiles = false,
                    isDraft = false,
                    persistenceEnabled = true,
                    expectedLabels = listOf("Photo Library", "Take Photo", "Media Studio", "Persistence mode"),
                )
                files += renderDialog(
                    fileName = "dialog-photo-limit-error-$suffix.png",
                    dark = dark,
                    dialog = attachmentFailureDialog(
                        title = ALERT_TITLE_ATTACH_MEDIA,
                        error = ComposerAttachText.Res(R.string.a8_composer_err_image_too_large, "hero-capture.jpg"),
                        rejectedCount = 1,
                    )!!,
                )
                files += renderDialog(
                    fileName = "dialog-camera-refusal-$suffix.png",
                    dark = dark,
                    dialog = cameraRefusalDialog(ComposerCameraRefusal.PERMISSION_DENIED),
                )
                files += renderDialog(
                    fileName = "dialog-file-unsupported-$suffix.png",
                    dark = dark,
                    dialog = ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_FILE,
                        message = ERROR_SERVER_UNSUPPORTED_FILES,
                    ),
                )
                files += renderComposerWithAttachments(
                    fileName = "composer-with-attachments-$suffix.png",
                    dark = dark,
                    photoUri = photoUri,
                )
            }
            assertTrue("all PNGs must be non-empty", files.all { it.isFile && it.length() > 0L })
        } finally {
            tempPhoto.delete()
        }
    }

    private fun renderMenuVariant(
        fileName: String,
        dark: Boolean,
        supportsFiles: Boolean,
        isDraft: Boolean,
        persistenceEnabled: Boolean,
        expectedLabels: List<String>,
    ): File = renderInActivity(dark = dark, fileName = fileName, afterCompose = {
        ui.click("Add attachment")
        expectedLabels.forEach { ui.assertShows(it) }
    }) {
        val hostCalls = remember(supportsFiles, persistenceEnabled) {
            PreviewComposerAttachHostCalls(
                supportsFiles = supportsFiles,
                supportsPersistence = true,
                initialEnabledByThread = mapOf("thread-m3b" to persistenceEnabled),
            )
        }
        val registry = remember {
            GoatDestinationRegistry().apply {
                register(GoatRouteName.MediaStudio) { Text("Media Studio") }
            }
        }
        val navigator = remember(registry) { GoatNavigator(GoatNavigationState(), registry) }
        var capability by remember { mutableStateOf<ComposerFileAttachmentCapability?>(null) }
        var persistence by remember { mutableStateOf<ThreadPersistenceState?>(null) }
        var expanded by remember { mutableStateOf(false) }

        LaunchedEffect(hostCalls) {
            capability = (hostCalls.getComposerFileAttachmentCapability("host-mac-lan") as? CoreValueResult.Success)?.value
            persistence = (hostCalls.getThreadPersistenceState("thread-m3b") as? CoreValueResult.Success)?.value
        }

        val items = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = capability?.supported == true,
                isDraft = isDraft,
                canOpenMediaStudio = navigator.canOpen(GoatRouteName.MediaStudio),
                persistence = persistence,
            ),
        )

        // Render the exact ComposerAttachmentMenuCard anchored below the composer's + button so
        // Robolectric draws every menu row into the activity window deterministically (Compose's
        // PopupLayout window does not draw reliably on headless Robolectric SDK 35).
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .background(GoatTheme.colors.screen)
                    .padding(top = 64.dp),
            ) {
                ThreadComposerBar(
                    state = ThreadUiState(
                        threadId = "thread-m3b",
                        hasSnapshot = true,
                        draftText = "",
                    ),
                    onDraftChange = {},
                    onSend = {},
                    onStop = {},
                    onOpenModelPicker = {},
                    onOpenAttachPicker = {},
                    onRemoveAttachment = {},
                    attachButton = {
                        ComposerPlusButton(
                            enabled = true,
                            onClick = { expanded = true },
                        )
                    },
                )
                if (expanded) {
                    Box(modifier = Modifier.padding(start = 12.dp, top = 4.dp)) {
                        ComposerAttachmentMenuCard(
                            items = items,
                            onSelectAction = { expanded = false },
                        )
                    }
                }
            }
        }
    }

    private fun renderDialog(
        fileName: String,
        dark: Boolean,
        dialog: ComposerAttachDialogState,
    ): File = renderInActivity(dark = dark, fileName = fileName, afterCompose = {
        val resources = ApplicationProvider.getApplicationContext<android.content.Context>().resources
        ui.assertShows(dialog.title.resolve(resources))
    }) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(GoatTheme.colors.screen),
        ) {
            ComposerAttachmentAlertDialog(
                dialog = dialog,
                onDismiss = {},
                onOpenSettings = {},
            )
        }
    }

    private fun renderComposerWithAttachments(
        fileName: String,
        dark: Boolean,
        photoUri: String,
    ): File = renderInActivity(dark = dark, fileName = fileName, afterCompose = {
        ui.assertShows("architecture-spec.pdf")
        ui.assertShows("server-trace.log")
    }) {
        val coreClient = PreviewGoatCoreClient()
        val hostCalls = PreviewComposerAttachHostCalls()
        val attachments = listOf(
            ComposerAttachment(
                id = "att-photo-1",
                name = "layout-check.png",
                kind = AttachmentKind.IMAGE,
                sizeLabel = "184 KB",
                uriString = photoUri,
                mimeType = "image/png",
                sizeBytes = 188_416L,
            ),
            ComposerAttachment(
                id = "att-file-1",
                name = "architecture-spec.pdf",
                kind = AttachmentKind.FILE,
                sizeLabel = "2.4 MB",
                uriString = "content://docs/spec",
                mimeType = "application/pdf",
                sizeBytes = 2_516_582L,
            ),
            ComposerAttachment(
                id = "att-file-2",
                name = "server-trace.log",
                kind = AttachmentKind.FILE,
                sizeLabel = "42 KB",
                uriString = "content://docs/trace",
                mimeType = "text/plain",
                sizeBytes = 43_008L,
            ),
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .background(GoatTheme.colors.screen),
                verticalArrangement = Arrangement.Bottom,
            ) {
                Spacer(Modifier.weight(1f))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 24.dp),
                    contentAlignment = Alignment.BottomCenter,
                ) {
                    ThreadComposerBar(
                        state = ThreadUiState(
                            threadId = "thread-m3b",
                            hasSnapshot = true,
                            draftText = "Check this screenshot and spec before merging.",
                            attachments = attachments,
                        ),
                        onDraftChange = {},
                        onSend = {},
                        onStop = {},
                        onOpenModelPicker = {},
                        onOpenAttachPicker = {},
                        onRemoveAttachment = {},
                        attachButton = {
                            ComposerAttachmentMenuButton(
                                threadId = "thread-m3b",
                                environmentId = "host-mac-lan",
                                coreClient = coreClient,
                                existingAttachmentCount = attachments.size,
                                disabled = false,
                                isDraft = false,
                                hostCalls = hostCalls,
                                onAttachmentsAdded = { 0 },
                            )
                        },
                        attachmentsStrip = {
                            ComposerAttachmentStrip(
                                attachments = attachments,
                                onRemove = {},
                                decodeDispatcher = Dispatchers.Main.immediate,
                            )
                        },
                    )
                }
            }
        }
    }

    private fun renderInActivity(
        dark: Boolean,
        fileName: String,
        afterCompose: () -> Unit,
        content: @Composable () -> Unit,
    ): File {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                content()
            }
        }
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()
        afterCompose()
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val out = File(outputDir, fileName)
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), out)
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        return out
    }

    private fun createSamplePhotoFile(): File {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val file = File.createTempFile("a8-composer-sample", ".png", context.cacheDir)
        val bitmap = Bitmap.createBitmap(240, 240, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.rgb(28, 34, 46))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        paint.color = Color.rgb(66, 133, 244)
        canvas.drawCircle(90f, 96f, 44f, paint)
        paint.color = Color.rgb(52, 211, 153)
        canvas.drawRect(36f, 156f, 204f, 206f, paint)
        FileOutputStream(file).use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        bitmap.recycle()
        return file
    }
}
