package si.goat.mobile.features.settings.memory

import android.content.res.Configuration
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta25TestScreen
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", application = android.app.Application::class)
class MemoryRetentionChoiceTest {
    /** "Never delete" read "Never" on the button, which says the opposite. */
    @Test
    fun keepingNotesForeverIsWrittenOutInEveryLanguage() {
        for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh")) {
            val base = ApplicationProvider.getApplicationContext<android.content.Context>()
            val configuration = Configuration(base.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
            val context = base.createConfigurationContext(configuration)
            val screen = Beta25TestScreen {
                CompositionLocalProvider(LocalContext provides context, LocalConfiguration provides configuration) {
                    GoatNativeTheme { Box { Box(Modifier.width(379.dp)) { MemoryRetentionChoice(SettingsMemoryV2Retention.entries.first()) {} } } }
                }
            }
            try { assertTrue(tag, screen.isWhole(context.getString(R.string.b23_mem_retention_never))) } finally { screen.close() }
        }
    }
}
