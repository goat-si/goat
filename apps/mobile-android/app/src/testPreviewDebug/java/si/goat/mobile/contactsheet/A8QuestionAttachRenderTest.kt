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
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import java.io.File
import java.io.FileOutputStream
import java.time.Duration

/**
 * Headless Robolectric renders (Light and Dark) for inline agent question cards with
 * `QuestionAttachments` (photo + file strip, `+` picker button, capability gate, and
 * `allowCustomAnswer = false` gate).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8QuestionAttachRenderTest {

    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/a8-evidence/composerattach")

    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun tearDown() {
        removeWindowsExcept(keep = null)
        ShadowChoreographer.reset()
    }

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun renderQuestionCardsWithAttachmentsAndGatesLightAndDark() {
        outputDir.mkdirs()
        val tempPhoto = createSamplePhotoFile()
        try {
            val photoUri = Uri.fromFile(tempPhoto).toString()
            val files = mutableListOf<File>()
            for (dark in listOf(false, true)) {
                val suffix = if (dark) "dark" else "light"
                files += renderQuestionCardWithAttachments(
                    fileName = "question-card-with-attachments-$suffix.png",
                    dark = dark,
                    photoUri = photoUri,
                )
                files += renderQuestionCardGates(
                    fileName = "question-card-gates-$suffix.png",
                    dark = dark,
                )
            }
            assertTrue("all question PNGs must be non-empty", files.all { it.isFile && it.length() > 0L })
        } finally {
            tempPhoto.delete()
        }
    }

    private fun renderQuestionCardWithAttachments(
        fileName: String,
        dark: Boolean,
        photoUri: String,
    ): File = renderInActivity(dark = dark, fileName = fileName, afterCompose = {
        ui.assertShows("Default lock-screen notification visibility?")
        ui.assertShows("Add attachment")
        ui.assertShows("diagnostics.log")
        ui.assertShows("Submit answers")
    }) {
        val hostCalls = remember {
            PreviewComposerAttachHostCalls(
                supportsFiles = true,
                supportsQuestionAttachments = true,
            )
        }
        val navigator = remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()) }
        val attachments = listOf(
            ComposerAttachment(
                id = "qatt-photo-1",
                name = "lockscreen-preview.png",
                kind = AttachmentKind.IMAGE,
                sizeLabel = "184 KB",
                uriString = photoUri,
                mimeType = "image/png",
                sizeBytes = 188_416L,
            ),
            ComposerAttachment(
                id = "qatt-file-1",
                name = "diagnostics.log",
                kind = AttachmentKind.FILE,
                sizeLabel = "48 KB",
                uriString = "content://docs/diagnostics.log",
                mimeType = "text/plain",
                sizeBytes = 49_152L,
            ),
        )
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .background(GoatTheme.colors.screen)
                    .padding(horizontal = 16.dp, vertical = 48.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                PendingQuestionFixture(
                    question = UserInputQuestion("q-privacy", "", "Default lock-screen notification visibility?", listOf(UserInputOption("Safe generic (Recommended)"), UserInputOption("Thread title only"))),
                    hostCalls = hostCalls,
                    attachments = attachments,
                )
            }
        }
    }

    private fun renderQuestionCardGates(
        fileName: String,
        dark: Boolean,
    ): File = renderInActivity(dark = dark, fileName = fileName, afterCompose = {
        ui.assertShows("Host without questionAttachments capability")
        ui.assertShows("Select one preset only (no custom answer)")
        assertTrue(
            "Add attachment must stay hidden when capability is false or allowCustomAnswer is false",
            !ui.describeClickables().contains("Add attachment"),
        )
    }) {
        val noQuestionAttachHost = remember {
            PreviewComposerAttachHostCalls(
                supportsFiles = true,
                supportsQuestionAttachments = false,
            )
        }
        val capableHost = remember {
            PreviewComposerAttachHostCalls(
                supportsFiles = true,
                supportsQuestionAttachments = true,
            )
        }
        val navigator = remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()) }
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .background(GoatTheme.colors.screen)
                    .padding(horizontal = 16.dp, vertical = 48.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                PendingQuestionFixture(
                    question = UserInputQuestion("q-nocap", "", "Host without questionAttachments capability", listOf(UserInputOption("Proceed"), UserInputOption("Hold"))),
                    hostCalls = noQuestionAttachHost,
                )
                PendingQuestionFixture(
                    question = UserInputQuestion("q-preset", "", "Select one preset only (no custom answer)", listOf(UserInputOption("Alpha"), UserInputOption("Beta")), allowCustomAnswer = false),
                    hostCalls = capableHost,
                )
            }
        }
    }

    @Composable
    private fun PendingQuestionFixture(
        question: UserInputQuestion,
        hostCalls: si.goat.mobile.features.threads.ComposerAttachHostCalls,
        attachments: List<ComposerAttachment> = emptyList(),
    ) {
        val scope = rememberCoroutineScope()
        val controller = remember(question, hostCalls) {
            val base = PreviewGoatCoreClient()
            val snapshot = base.observeThread("thread-m3b").value!!.copy(
                pendingApprovals = emptyList(),
                pendingUserInputs = listOf(PendingUserInput("request-${question.id}", listOf(question))),
            )
            val flow = MutableStateFlow<ThreadDetailSnapshot?>(snapshot)
            val client = object : GoatCoreClient by base { override fun observeThread(threadId: String) = flow }
            ThreadFeedController("thread-m3b", client, scope).also {
                it.addQuestionAttachments("request-${question.id}", question.id, attachments)
            }
        }
        val feed by controller.uiState.collectAsState()
        ThreadPendingRequestSlot(feed, controller, "host-mac-lan", hostCalls, onStop = {})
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
        val file = File.createTempFile("a8-question-sample", ".png", context.cacheDir)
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
