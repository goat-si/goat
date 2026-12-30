package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.prs.list.PullRequestListActions
import si.goat.mobile.features.threads.list.ThreadsEmptyActionKind
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.toThreadsCatalogEmptyInput

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class SweepErrorCopyTest {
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
