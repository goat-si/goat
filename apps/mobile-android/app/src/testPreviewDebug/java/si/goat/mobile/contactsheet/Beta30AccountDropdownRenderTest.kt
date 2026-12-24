package si.goat.mobile.contactsheet

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.AccountMenuRows
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage

/**
 * Pictures of the model picker with two accounts of one provider. A popup window is not drawn without a screen, so the rows of
 * the account menu have a picture of their own.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta30AccountDropdownRenderTest {
    // A clock of its own: a popup does not get frames from Robolectric's shared one.
    private val clock = BroadcastFrameClock()
    private val ui = ComposeWindowDriver(clock)

    private fun option(id: String, label: String, account: String, driver: String, name: String, email: String, accent: String? = null, shared: Boolean = true) =
        ComposerModelOption(
            id = id, label = label, provider = name, efforts = listOf("Low", "Medium", "High"), modes = listOf("Standard", "Fast"),
            providerInstanceId = account, providerDriver = driver, providerAccentColor = accent, providerMaskedEmail = email, providerHasSiblings = shared,
        )

    private val models = listOf(
        option("pro", "Gemini 3.5 Pro", "antigravity", "antigravity", "Antigravity", "j•••@gmail.com"),
        option("flash", "Gemini 3.5 Flash", "antigravity", "antigravity", "Antigravity", "j•••@gmail.com"),
        option("pro", "Gemini 3.5 Pro", "work", "antigravity", "work", "w•••@goat.si", "#D9480F"),
        option("ultra", "Gemini 3.5 Ultra", "work", "antigravity", "work", "w•••@goat.si", "#D9480F"),
        option("opus", "Claude Opus 5.6", "claudeAgent", "claudeAgent", "Claude", "s•••@goat.si", shared = false),
        option("sol", "GPT-6 Sol", "codex", "codex", "Codex", "c•••@goat.si", shared = false),
    )

    private fun walk(dark: Boolean, rowsOnly: Boolean = false) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        var state by mutableStateOf(
            ModelPickerState.open(ComposerSelection(modelId = "pro", modelLabel = "Gemini 3.5 Pro", effort = "High", mode = "Standard", providerInstanceId = "work")).openModelList(),
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        controller.start().resume().visible()
        val view = ComposeView(controller.get()).apply { setParentCompositionContext(recomposer) }
        view.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
                    if (rowsOnly) {
                        Surface(Modifier.padding(24.dp).width(280.dp), RoundedCornerShape(14.dp), GoatTheme.colors.card, border = BorderStroke(1.dp, GoatTheme.colors.border)) {
                            Column { AccountMenuRows(listOf(models[0], models[2]), models[2], onPick = {}) }
                        }
                    } else {
                        PickerModelStage(
                            models = models, picker = state, onSelectTab = { state = state.selectTab(it) }, onSelectAccount = { state = state.selectAccount(it) },
                            onQueryChange = {}, onBack = {}, onChoose = {}, onEffort = {}, onMode = {}, onRuntimeMode = {}, onTogglePersistent = {},
                            onToggleShowLegacy = {}, onToggleManageHidden = {}, onToggleHidden = {}, onToggleFavorite = {},
                        )
                    }
                }
            }
        }
        controller.get().setContentView(view)
        ui.settle()
        val theme = if (dark) "dark" else "light"
        if (rowsOnly) {
            save("menu-$theme")
        } else {
            save("picker-$theme")
            ui.clickContaining("w•••@goat.si")
            ui.clickContaining("j•••@gmail.com")
            ui.assertShows("Gemini 3.5 Flash")
            ui.assertAbsent("Gemini 3.5 Ultra")
            save("picker-$theme-switched")
        }
        scope.cancel()
        controller.pause().stop().destroy()
    }

    private fun save(name: String) {
        val folder = File("build/reports/b30-account-dropdown").apply { mkdirs() }
        File(folder, "$name.png").outputStream().use { ui.render(822, 1200).compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test
    fun light() = walk(dark = false)

    @Test
    fun dark() = walk(dark = true)

    @Test
    fun lightMenu() = walk(dark = false, rowsOnly = true)

    @Test
    fun darkMenu() = walk(dark = true, rowsOnly = true)
}
