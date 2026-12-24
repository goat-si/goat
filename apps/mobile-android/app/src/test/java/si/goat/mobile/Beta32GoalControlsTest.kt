package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.detail.ThreadGoal
import si.goat.mobile.features.threads.detail.ThreadOperationsPending
import si.goat.mobile.features.threads.detail.ThreadRunningWork
import si.goat.mobile.features.threads.detail.ThreadWorkSheetContent

/** AND-B32-L1: a goal of several screens does not push its own buttons out of the Progress sheet. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w360dp-h720dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta32GoalControlsTest {
    private val goal = ThreadGoal(
        "Ship the beta and check every screen of it. ".repeat(120).trim(), "active",
        tokensUsed = 12_000, tokenBudget = 50_000, timeUsedSeconds = 3_900, checks = 2,
    )

    private fun string(id: Int) = RuntimeEnvironment.getApplication().getString(id)

    private fun sheet(goal: ThreadGoal, isWorking: Boolean, fontScale: Float = 1f, dark: Boolean = false, onControl: (GoalControlAction) -> Unit = {}) = Beta25TestScreen {
        GoatNativeTheme(darkTheme = dark) {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale)) {
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(top = 24.dp)) {
                    ThreadWorkSheetContent(
                        goal = goal, isWorking = isWorking, work = ThreadRunningWork.of("env-1", emptyList(), emptyList()), pending = ThreadOperationsPending(),
                        canOperate = true, canControlGoal = true, onClose = {}, onControlGoal = onControl, onStopAgent = {}, onStopTask = { _, _ -> },
                        onOpenAgent = { null }, onOpenBackground = null,
                    )
                }
            }
        }
    }

    @Test
    fun theButtonsAndTheNumbersComeBeforeALongGoal() {
        val running = Triple(goal, true, listOf(R.string.b26_goal_pause to GoalControlAction.PAUSE, R.string.b26_goal_clear to GoalControlAction.CLEAR))
        val paused = Triple(goal.copy(status = "paused"), false, listOf(R.string.b26_goal_resume to GoalControlAction.RESUME, R.string.b26_goal_clear to GoalControlAction.CLEAR))
        for ((goal, isWorking, controls) in listOf(running, paused)) for (language in listOf("en", "ko", "de")) for (fontScale in listOf(1f, 2f)) {
            RuntimeEnvironment.setQualifiers("+$language")
            val sent = mutableListOf<GoalControlAction>()
            val screen = sheet(goal, isWorking, fontScale, onControl = { sent += it })
            try {
                val about = "${goal.status}, $language, font $fontScale"
                val objective = screen.boundsOf(goal.objective)
                for ((label, action) in controls) {
                    val (width, height) = screen.sizeOf(string(label))
                    val button = screen.boundsOf(string(label))
                    assertTrue("$about: $label is $width x $height", width >= 48f && height >= 48f)
                    assertTrue("$about: $button is seen above $objective", button.height > 0f && button.bottom <= objective.top)
                    screen.click(string(label))
                    assertEquals(about, action, sent.last())
                }
                val tokens = screen.boundsOf(string(R.string.b26_sheet_tokens))
                assertTrue("$about: $tokens is above $objective", tokens.height > 0f && tokens.bottom <= objective.top)
                assertTrue("$about: the goal begins on the first screen", objective.top <= 720f - 48f)
            } finally {
                screen.close()
            }
        }
    }

    @Test
    fun rendersTheSheetInLightAndDark() {
        assumeTrue("set AND_B31_RENDER_DIR to write the renders", !System.getenv("AND_B31_RENDER_DIR").isNullOrBlank())
        RuntimeEnvironment.setQualifiers("+ko")
        for (dark in listOf(false, true)) {
            val screen = sheet(goal, isWorking = true, dark = dark)
            try { screen.save("goal-" + if (dark) "dark" else "light") } finally { screen.close() }
        }
    }
}
