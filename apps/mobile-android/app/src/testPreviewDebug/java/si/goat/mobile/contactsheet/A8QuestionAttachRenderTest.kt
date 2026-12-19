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
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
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
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.InlineAskPayload
import si.goat.mobile.core.PreviewComposerAttachHostCalls
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.InlineAskCard
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme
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
        ui.assertShows("Submit")
    }) {
        val hostCalls = remember {
            PreviewComposerAttachHostCalls(
                supportsFiles = true,
                supportsQuestionAttachments = true,
            )
        }
        val navigator = remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()) }
        val ask = InlineAskPayload(
            askId = "ask-privacy-1",
            questionId = "q-privacy",
            question = "Default lock-screen notification visibility?",
            options = listOf("Safe generic (Recommended)", "Thread title only"),
            allowCustomAnswer = true,
        )
        val item = ThreadFeedItem(
            id = "msg-4",
            kind = ThreadMessageKind.ASK,
            authorLabel = "Question",
            body = "Confirm lock-screen privacy default for preview builds.",
            timestampLabel = "2m",
            ask = ask,
        )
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
                InlineAskCard(
                    item = item,
                    ask = ask,
                    draftAnswer = "Use safe generic plus attached screenshot",
                    onDraftChange = {},
                    onSubmit = {},
                    environmentId = "host-mac-lan",
                    hostCalls = hostCalls,
                    attachments = attachments,
                    otherQuestionsAttachmentCount = 2,
                    onAttachmentsAdded = { 0 },
                    onRemoveAttachment = {},
                    decodeDispatcher = Dispatchers.Main.immediate,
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
        val noCapabilityAsk = InlineAskPayload(
            askId = "ask-nocap",
            questionId = "q-nocap",
            question = "Host without questionAttachments capability",
            options = listOf("Proceed", "Hold"),
            allowCustomAnswer = true,
        )
        val noCustomAsk = InlineAskPayload(
            askId = "ask-preset",
            questionId = "q-preset",
            question = "Select one preset only (no custom answer)",
            options = listOf("Alpha", "Beta"),
            allowCustomAnswer = false,
        )
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .background(GoatTheme.colors.screen)
                    .padding(horizontal = 16.dp, vertical = 48.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                InlineAskCard(
                    item = ThreadFeedItem(
                        id = "msg-nocap",
                        kind = ThreadMessageKind.ASK,
                        authorLabel = "Question",
                        body = "",
                        timestampLabel = "1m",
                        ask = noCapabilityAsk,
                    ),
                    ask = noCapabilityAsk,
                    draftAnswer = "",
                    onDraftChange = {},
                    onSubmit = {},
                    environmentId = "host-legacy",
                    hostCalls = noQuestionAttachHost,
                    decodeDispatcher = Dispatchers.Main.immediate,
                )
                InlineAskCard(
                    item = ThreadFeedItem(
                        id = "msg-preset",
                        kind = ThreadMessageKind.ASK,
                        authorLabel = "Question",
                        body = "",
                        timestampLabel = "now",
                        ask = noCustomAsk,
                    ),
                    ask = noCustomAsk,
                    draftAnswer = "",
                    onDraftChange = {},
                    onSubmit = {},
                    environmentId = "host-mac-lan",
                    hostCalls = capableHost,
                    decodeDispatcher = Dispatchers.Main.immediate,
                )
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
