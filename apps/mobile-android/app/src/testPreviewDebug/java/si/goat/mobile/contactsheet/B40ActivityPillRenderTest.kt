package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.net.Uri
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.io.FileOutputStream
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
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.composer.ThreadDraftAttachmentStrip
import si.goat.mobile.features.threads.detail.ThreadBackgroundTask
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadComputerUse
import si.goat.mobile.features.threads.detail.ThreadLiveActivity
import si.goat.mobile.features.threads.detail.ThreadLiveActivityControls
import si.goat.mobile.features.threads.detail.ThreadLiveActivitySections
import si.goat.mobile.features.threads.detail.ThreadRunningWork
import si.goat.mobile.features.threads.detail.ThreadStatusLine
import si.goat.mobile.features.threads.detail.ThreadStatusLineState
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Headless Light and Dark renders, in Korean as on the owner's phone: the thread's one status pill (computer use with its
 * Emergency stop, an open tab and a background task) above a composer with a staged photo, and the sheet behind the pill.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class B40ActivityPillRenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/b40-evidence/activitypill")

    @After
    fun closeWindows() {
        removeWindowsExceptShared(ui, keep = null)
    }

    private val activity = ThreadLiveActivity(
        computerUse = ThreadComputerUse.Active(apps = listOf("Safari")),
        browserTabs = listOf(Wave11FBrowserTab("tab-1", machine = "Studio")),
    )
    private val line = ThreadStatusLineState(
        goal = null, isWorking = true,
        work = ThreadRunningWork(background = listOf(ThreadBackgroundTask("job-1", "pnpm test", isSubagent = false))),
    )

    @Test
    fun renderThePillAboveAComposerWithAPhotoAndTheSheetLightAndDark() {
        outputDir.mkdirs()
        val photo = samplePhoto()
        try {
            val files = mutableListOf<File>()
            for (dark in listOf(false, true)) {
                val suffix = if (dark) "dark" else "light"
                files += render("pill-above-composer-$suffix.png", dark, afterCompose = { ui.assertShows("긴급 중지") }) {
                    Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(bottom = 24.dp), verticalArrangement = Arrangement.Bottom) {
                        Spacer(Modifier.weight(1f))
                        ThreadStatusLine(line, isStopping = false, canStop = true, onOpen = {}, onStop = {}, activity = activity)
                        val attachments = listOf(
                            ComposerAttachment("p1", "screen.png", AttachmentKind.IMAGE, "184 KB", uriString = Uri.fromFile(photo).toString(), mimeType = "image/png"),
                        )
                        ThreadComposerBar(
                            state = ThreadUiState(threadId = "thread-b40", hasSnapshot = true, isStreaming = true, draftText = "이거 왜 pill 하나로 안묶이는거고", attachments = attachments),
                            onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onOpenAttachPicker = {}, onRemoveAttachment = {},
                            attachmentsStrip = { ThreadDraftAttachmentStrip(attachments, onRemove = {}) },
                        )
                    }
                }
                files += render("pill-sheet-$suffix.png", dark, afterCompose = { ui.assertShows("허용된 앱: Safari") }) {
                    Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                        ThreadLiveActivitySections(
                            ThreadLiveActivityControls(activity, onEmergencyStop = {}, onForceStop = {}, onOpenTab = {}, onCloseTab = {}, onOpenDevices = {}),
                            canOperate = true, onLeave = {},
                        )
                    }
                }
            }
            assertTrue("all PNGs must be non-empty", files.all { it.isFile && it.length() > 0L })
        } finally {
            photo.delete()
        }
    }

    private fun render(fileName: String, dark: Boolean, afterCompose: () -> Unit, content: @Composable () -> Unit): File {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) { content() }
            }
        }
        ui.settle()
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.settle()
        afterCompose()
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val out = File(outputDir, fileName)
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), out)
        controller.pause().stop().destroy()
        removeWindowsExceptShared(ui, keep = null)
        return out
    }

    private fun samplePhoto(): File {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val file = File.createTempFile("b40-photo", ".png", context.cacheDir)
        val bitmap = Bitmap.createBitmap(240, 240, Bitmap.Config.ARGB_8888)
        Canvas(bitmap).apply {
            drawColor(Color.rgb(236, 238, 242))
            val paint = Paint(Paint.ANTI_ALIAS_FLAG)
            paint.color = Color.rgb(60, 64, 72)
            drawRect(30f, 40f, 210f, 70f, paint)
            drawRect(30f, 100f, 170f, 120f, paint)
            drawRect(30f, 150f, 190f, 170f, paint)
        }
        FileOutputStream(file).use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        bitmap.recycle()
        return file
    }
}
