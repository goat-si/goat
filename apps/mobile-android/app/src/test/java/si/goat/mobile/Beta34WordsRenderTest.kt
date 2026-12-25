package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.CompositionLocalProvider
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyBody
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Threads without a computer, in Light and Dark. Written as pictures while AND_B31_RENDER_DIR names a folder. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta34WordsRenderTest {
    @Test
    fun threadsAsksForAComputer() {
        for ((tag, title) in listOf("en" to "Connect your computer", "ko" to "컴퓨터를 연결하세요")) for (look in listOf("notnight", "night")) {
            RuntimeEnvironment.setQualifiers("+$tag-$look")
            val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
            val screen = Beta25TestScreen {
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ThreadsCatalogEmptyBody(
                            ThreadsCatalogEmptyInput(), projectCount = 0, selectedMachineId = null, feedbackMessage = null, onDismissFeedback = {}, onRetry = {},
                        )
                    }
                }
            }
            try {
                assertTrue("$tag ${screen.texts()}", screen.has(title))
                screen.save("b34-threads-$tag-${if (look == "night") "dark" else "light"}")
            } finally {
                screen.close()
            }
        }
    }
}
