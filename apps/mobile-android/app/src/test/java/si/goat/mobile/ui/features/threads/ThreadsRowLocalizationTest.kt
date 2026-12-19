package si.goat.mobile.ui.features.threads

import android.content.res.Configuration
import androidx.test.core.app.ApplicationProvider
import android.content.Context
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.R

@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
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
            val stack = context.getString(R.string.thread_pr_stack, 3, state)
            val linked = context.getString(R.string.thread_pr_linked, 2, state)
            assertTrue("$locale: missing stack count", stack.contains("3"))
            assertTrue("$locale: missing linked count", linked.contains("2"))
            listOf(
                R.string.thread_row_queued_message, R.string.thread_row_woke,
                R.string.thread_row_dismiss_woke, R.string.thread_row_pinned,
                R.string.thread_row_approval, R.string.thread_row_input, R.string.thread_row_request,
                R.string.thread_row_working, R.string.thread_row_waiting, R.string.thread_row_failed,
                R.string.thread_row_limited, R.string.thread_pr_draft, R.string.thread_pr_merged,
                R.string.thread_pr_closed, R.string.thread_pr_pending,
            ).forEach { id -> assertTrue("$locale: empty label $id", context.getString(id).isNotBlank()) }
        }
    }

    private fun localized(languageTag: String): Context {
        val base = ApplicationProvider.getApplicationContext<Context>()
        val config = Configuration(base.resources.configuration)
        config.setLocale(Locale.forLanguageTag(languageTag))
        return base.createConfigurationContext(config)
    }
}
