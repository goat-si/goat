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
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelDetails
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerTraitChoice
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.detail.ModelPickerListRow
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerEffortStage
import si.goat.mobile.features.threads.detail.ThreadPendingApprovalCard
import si.goat.mobile.features.threads.resolveApprovalPresentation

/** Android Beta .24 lane A5 with real fonts, Light and Dark. AND_B24_RENDER_DIR=<folder> writes each state as a PNG. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h891dp-xhdpi")
class Beta24ModelApprovalsRenderTest {
    private val opus = ComposerModelOption(
        "opus", "Claude Opus 5.6", "Claude", listOf("Low", "Medium", "High", "Extra High", "Max"), listOf("Standard", "Fast", "Code"), "claude",
        isDefault = true, defaultEffort = "High",
        details = ComposerModelDetails(listOf(
            ComposerModelTrait("ultracode", "Ultracode"),
            ComposerModelTrait("contextWindow", "Context Window", listOf(ComposerTraitChoice("200k", "200k"), ComposerTraitChoice("1m", "1M")), ComposerOptionValue.Text("200k")),
        )),
    )
    private val draft = ComposerSelection("opus", opus.label, "High", "Standard", "claude", optionSelections = mapOf("ultracode" to ComposerOptionValue.Flag(true)))
    private val rows = listOf(
        opus,
        opus.copy(id = "gpt", label = "GPT-5.4", provider = "OpenCode", subtitle = "OpenRouter", isDefault = false),
        opus.copy(id = "gpt2", label = "GPT-5.4", provider = "OpenCode", subtitle = "Azure", isDefault = false, isLegacy = true),
        opus.copy(id = "grok", label = "Grok 5", provider = "Grok", isDefault = false, isUnavailable = true, details = ComposerModelDetails(block = ComposerModelBlock.SIGNED_OUT)),
        opus.copy(id = "pi", label = "Pi 2", provider = "Pi", subtitle = "Inflection", isDefault = false, isUnavailable = true, details = ComposerModelDetails(block = ComposerModelBlock.NOT_INSTALLED)),
    )

    @Test
    fun optionsOfAModel() = inEveryLook("options") {
        PickerEffortStage(model = opus, picker = ModelPickerState.open(draft), onOpenModels = {}, onEffort = {}, onMode = {}, onRuntimeMode = {}, onTogglePersistent = {}, onTrait = { _, _ -> })
    }

    @Test
    fun modelRows() = inEveryLook("rows") {
        for (option in rows) ModelPickerListRow(
            option = option, marking = ModelPickerState.rowMarking(option, draft), showProviderIcon = true, isFavorite = false, isHidden = false, manageHidden = false,
            onClick = {}, onToggleHidden = {}, onToggleFavorite = {},
        )
    }

    @Test
    fun computerUseCard() = inEveryLook("computer-use") {
        val request = PendingApproval(
            "cua_1", ProviderRequestKind.PERMISSION, computerUseApp = "Safari",
            detail = "Requested computer use for apps: Safari.\nApprove: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.",
        )
        ThreadPendingApprovalCard(request, resolveApprovalPresentation(request), canOperateThread = true, responding = false, closed = false, onRespond = {})
    }

    private fun inEveryLook(name: String, content: @Composable () -> Unit) {
        for (language in listOf("en-rUS", "ko-rKR")) for (dark in listOf(false, true)) {
            RuntimeEnvironment.setQualifiers("+$language")
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                controller.get().setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { content() }
                    }
                }
                repeat(6) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }
                val root = (controller.get().findViewById<View>(android.R.id.content) as ViewGroup).getChildAt(0)
                assertTrue("Nothing was drawn", root.width > 0 && root.height > 0)
                val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(bitmap))
                System.getenv("AND_B24_RENDER_DIR")?.let { dir ->
                    File(dir).mkdirs()
                    File(dir, "a5-$name-${language.take(2)}-${if (dark) "dark" else "light"}.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
                }
            } finally {
                controller.pause().stop().destroy()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            }
        }
    }
}
