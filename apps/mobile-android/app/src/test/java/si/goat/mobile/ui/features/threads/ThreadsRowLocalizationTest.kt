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

    @Test fun subagentVsSubthreadLabelsLocalizedInEnAndKo() {
        val en = localized("en")
        assertEquals("Subagent", en.getString(R.string.thread_child_kind_subagent))
        assertEquals("Subthread", en.getString(R.string.thread_child_kind_subthread))
        assertEquals("Side chat", en.getString(R.string.thread_child_kind_side_chat))
        assertEquals("Read-only", en.getString(R.string.thread_child_kind_read_only))
        assertEquals("Subagents (2)", en.getString(R.string.thread_agents_section_subagents, 2))
        assertEquals("Subthreads (3)", en.getString(R.string.thread_agents_section_subthreads, 3))

        val ko = localized("ko")
        assertEquals("서브에이전트", ko.getString(R.string.thread_child_kind_subagent))
        assertEquals("하위 스레드", ko.getString(R.string.thread_child_kind_subthread))
        assertEquals("사이드 챗", ko.getString(R.string.thread_child_kind_side_chat))
        assertEquals("읽기 전용", ko.getString(R.string.thread_child_kind_read_only))
        assertEquals("서브에이전트 (2)", ko.getString(R.string.thread_agents_section_subagents, 2))
        assertEquals("하위 스레드 (3)", ko.getString(R.string.thread_agents_section_subthreads, 3))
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
