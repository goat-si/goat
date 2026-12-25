package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.features.prs.list.PullRequestListActions
import si.goat.mobile.features.threads.list.ThreadsEmptyActionKind
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.toThreadsCatalogEmptyInput

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class SweepErrorCopyTest {
    private val languages = listOf("de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh")

    private fun context(tag: String): Context {
        val base = ApplicationProvider.getApplicationContext<Context>()
        return base.createConfigurationContext(android.content.res.Configuration(base.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) })
    }

    @Test
    fun errorsOfTheComputerAreReadInTheLanguageOfThePhone() {
        languages.forEach { tag ->
            val copy = CopyTranslator.from(context(tag).resources)
            listOf("No supported repository origin found.", "repository origin unavailable", "Host revoked this device. Pair again.", "No paired host is connected.").forEach {
                assertNotEquals("$tag: $it", it, copy.phrase(it))
            }
            assertEquals(tag, copy.phrase("No supported repository origin found."), copy.phrase("repository origin unavailable"))
        }
    }

    @Test
    fun theStateOfAPullRequestIsNotTheVerbToOpen() {
        languages.forEach { tag ->
            val context = context(tag)
            assertNotEquals(tag, context.getString(R.string.action_open), context.getString(R.string.pr_status_open))
        }
    }

    @Test
    fun onlyAFailedListOffersToTryAgain() {
        fun state(error: String?) = PullRequestListActions.resolveEmptyState(error, true, true, 1, true, false, false)
        assertTrue(state("No supported repository origin found.").canRetry)
        assertFalse(state(null).canRetry)
    }

    @Test
    fun aComputerThatForgotThisPhoneAsksForPairing() {
        listOf(true, false).forEach { offline ->
            val input = toThreadsCatalogEmptyInput(
                CoreConnectionState.AuthExpired("Mac", "Host revoked this device. Pair again."),
                isOffline = offline, isLoading = false, hasConnections = true, hasLoadedShellSnapshot = false,
            )
            assertEquals(ThreadsEmptyActionKind.PAIR, deriveThreadsEmptyState(input, 0).actionKind)
        }
    }
}
