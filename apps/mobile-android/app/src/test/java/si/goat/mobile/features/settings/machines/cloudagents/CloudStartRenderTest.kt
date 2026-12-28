package si.goat.mobile.features.settings.machines.cloudagents

import android.content.ComponentName
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assume.assumeTrue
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

/** Opt-in evidence for a pull request, as in CloudAgentsTest: the start page in Light and Dark. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class CloudStartRenderTest {
    private fun model(computer: CloudStartComputer, handoff: CloudStartPlace? = null) = CloudStartModel(
        send = computer.send, held = CloudAgentsHeldSteps(), sessionRules = CloudStartGolden.sessionRules, rules = CloudStartGolden.rules, nowMs = { 0 },
        scope = CoroutineScope(Dispatchers.Unconfined), makeId = { "id" }, handoff = handoff, onStarted = {},
        projects = { listOf(CloudStartProject("p-1", "App", "github.com/acme/app")) },
    ).apply {
        load()
        type("Fix the login test")
    }

    /** Opus 5.6 at Extra High for a repository that the account reaches. */
    private fun chosen(computer: CloudStartComputer) = model(computer).apply {
        change(CloudStartChange.Account(CloudAccountRef("claudeCloud", "claude-1")))
        workIn(CloudStartPlace("github.com/acme/app"))
        change(CloudStartChange.Model("claude-opus-5-6"))
        change(CloudStartChange.Effort("xhigh"))
    }

    private fun gone() = CloudStartComputer().let { computer ->
        chosen(computer).also {
            computer.accounts = "modelLost"
            it.start()
        }
    }

    private fun handoff() = model(CloudStartComputer(), CloudStartPlace("github.com/acme/app", "fix/login")).apply {
        change(CloudStartChange.Account(CloudAccountRef("codexCloud", "codex-1")))
        change(CloudStartChange.Model("gpt-6.1-terra"))
    }

    private fun noEffort() = model(CloudStartComputer()).apply {
        change(CloudStartChange.Account(CloudAccountRef("antigravityCloud", "antigravity")))
        change(CloudStartChange.Model("gemini-4-neon"))
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w402dp-h874dp-xhdpi")
    fun writesHeadlessRenders() {
        render(listOf("chosen" to chosen(CloudStartComputer()), "model-gone" to gone(), "handoff" to handoff(), "no-effort" to noEffort()))
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w402dp-h874dp-xhdpi")
    fun writesLargeTextRenders() {
        RuntimeEnvironment.setFontScale(1.8f)
        render(listOf("large-text" to chosen(CloudStartComputer())))
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "ko-w402dp-h874dp-xhdpi")
    fun writesKoreanRenders() {
        render(listOf("model-gone-ko" to gone()))
    }

    private fun render(pages: List<Pair<String, CloudStartModel>>) {
        val directory = System.getenv("CLOUD_AGENTS_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        assumeTrue("set CLOUD_AGENTS_RENDER_DIR to write headless renders", directory != null)
        directory!!.mkdirs()
        Dispatchers.resetMain()
        for ((name, model) in pages) {
            for ((isDark, suffix) in listOf(false to "light", true to "dark")) {
                // The app's own activity shows its start screen once the core is ready, so the page gets a plain one.
                val app = RuntimeEnvironment.getApplication()
                shadowOf(app.packageManager).addActivityIfNotPresent(ComponentName(app, ComponentActivity::class.java))
                val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = isDark) {
                        Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen) { CloudStartScreen(model, onNavigateBack = {}) }
                    }
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
                val view = activity.window.decorView
                val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
                view.draw(Canvas(bitmap))
                File(directory, "android-cloud-start-$name-$suffix.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
                controller.pause().stop().destroy()
            }
        }
    }
}
