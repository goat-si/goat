package si.goat.mobile.ui.features.threads

import android.content.res.Configuration
import androidx.test.core.app.ApplicationProvider
import android.content.Context
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.R

@RunWith(RobolectricTestRunner::class)
class ThreadsRowLocalizationTest {
    @Test fun englishStatusWordsMatchReactNative() {
        val context = localized("en")
        val expected = mapOf(
            R.string.thread_row_approval to "Approval", R.string.thread_row_input to "Input",
            R.string.thread_row_request to "Request", R.string.thread_row_working to "Working",
            R.string.thread_row_waiting to "Waiting", R.string.thread_row_failed to "Failed",
            R.string.thread_row_limited to "Limited",
        )
        expected.forEach { (id, text) -> assertEquals(text, context.getString(id)) }
    }

    @Test fun pullRequestAccessibilityFormatsInEverySupportedLocale() {
        listOf("en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh").forEach { locale ->
            val context = localized(locale)
            val state = context.getString(R.string.thread_pr_open)
            val label = context.getString(R.string.thread_pr_single, 42, state)
            val action = context.getString(R.string.thread_pr_open_action, label)
            assertFalse("$locale: missing PR number", !action.contains("42"))
            assertFalse("$locale: unresolved format placeholder", action.contains("%"))
        }
    }

    private fun localized(languageTag: String): Context {
        val base = ApplicationProvider.getApplicationContext<Context>()
        val config = Configuration(base.resources.configuration)
        config.setLocale(Locale.forLanguageTag(languageTag))
        return base.createConfigurationContext(config)
    }
}
