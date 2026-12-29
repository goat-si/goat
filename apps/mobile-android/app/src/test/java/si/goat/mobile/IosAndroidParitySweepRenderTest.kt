package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.files.PullRequestDiffFile
import si.goat.mobile.features.prs.files.PullRequestFileRow
import si.goat.mobile.features.prs.review.ReviewFile
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffCard
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffState
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerEffortStage

/**
 * Headless Light + Dark Compose render suite for the iOS <-> Android parity sweep.
 * Set `GOAT_PARITY_RENDER_DIR` to emit BEFORE / AFTER PNG evidence.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
class IosAndroidParitySweepRenderTest {

    @Test
    fun renderParitySurfacesLightAndDark() {
        val model = ComposerModelOption(
            id = "gpt-5.4",
            label = "GPT-5.4",
            provider = "Codex",
            providerInstanceId = "codex",
            providerDriver = "codex",
            efforts = listOf("Low", "Medium", "High", "Max"),
            defaultEffort = "High",
            modes = listOf("Standard", "Fast", "Ultrafast", "Persistent"),
        )
        val selection = ComposerSelection(
            modelId = "gpt-5.4",
            modelLabel = "GPT-5.4",
            providerInstanceId = "codex",
            effort = "High",
            mode = "Fast",
            runtimeMode = "Auto-accept edits",
            optionSelections = mapOf("fastMode" to ComposerOptionValue.Flag(true)),
        )
        val picker = ModelPickerState.open(selection)

        val diffState = FileChangeInlineDiffState.Loaded(
            patch = "@@ -1,3 +1,3 @@\n-old line\n+new line",
            displayPath = "apps/mobile-android/ModelPickerControls.kt",
            totalLines = 445,
            truncated = true,
            renderedLines = listOf(
                "@@ -238,4 +238,6 @@",
                " SpeedCornerButton(model = model)",
                "-Icon(Bolt)",
                "+ActiveSpeedCircle(Bolt)",
            ),
        )

        val prFile = PullRequestDiffFile(
            id = "f1",
            path = "apps/mobile-android/ModelPickerState.kt",
            additions = 24,
            deletions = 6,
            additionLines = listOf("+val revealLegacy = manageHidden || showLegacy || searching"),
            deletionLines = listOf("-val revealLegacy = manageHidden || showLegacy"),
            reviewFile = ReviewFile(id = "f1", path = "apps/mobile-android/ModelPickerState.kt", rows = emptyList()),
        )

        renderLightAndDark("android-parity-sweep") {
            PickerEffortStage(
                model = model,
                picker = picker.forDisplay(model),
                onOpenModels = {},
                onEffort = {},
                onMode = {},
                onRuntimeMode = {},
                onTogglePersistent = {},
            )
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FileChangeInlineDiffCard(
                    state = diffState,
                    onCopy = {},
                    onRetry = {},
                    onOpenFullDiff = {},
                )
                PullRequestFileRow(
                    file = prFile,
                    viewed = false,
                    directory = "apps/mobile-android",
                    enabled = true,
                    onClick = {},
                    onToggleViewed = {},
                )
            }
        }
    }

    private fun renderLightAndDark(name: String, content: @Composable () -> Unit) {
        for (dark in listOf(false, true)) {
            RuntimeEnvironment.setQualifiers("+ko-rKR")
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                controller.get().setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Column(
                            Modifier.fillMaxSize().background(GoatTheme.colors.screen),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) { content() }
                    }
                }
                repeat(6) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }
                val root = (controller.get().findViewById<View>(android.R.id.content) as ViewGroup).getChildAt(0)
                assertTrue("Nothing was drawn", root.width > 0 && root.height > 0)
                val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(bitmap))
                System.getenv("GOAT_PARITY_RENDER_DIR")?.let { dir ->
                    File(dir).mkdirs()
                    File(dir, "headless-$name-${if (dark) "dark" else "light"}.png").outputStream().use {
                        bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                    }
                }
            } finally {
                controller.pause().stop().destroy()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            }
        }
    }
}
