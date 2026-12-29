package si.goat.mobile

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.StatusWordBadge
import si.goat.mobile.features.threads.list.resolveThreadStatusWord
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceHomeBackRouter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabPanes

/** A thread that works shows a spinner in the list. Covered, it cost half a processor core and drew 60 frames a second for nobody. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class GoatSpinnerRestTest {
    @androidx.compose.runtime.Composable
    private fun WorkingRow() = StatusWordBadge(resolveThreadStatusWord(ThreadListStatus.WORKING)!!, "3s", GoatTheme.colors)

    @Test
    fun theWorkingSpinnerRestsUnderAnotherTab() {
        var tab by mutableStateOf(WorkspaceTab.THREADS)
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                WorkspaceTabPanes(tab, setOf(WorkspaceTab.THREADS, WorkspaceTab.LIBRARY), WorkspaceHomeBackRouter()) {
                    if (it == WorkspaceTab.THREADS) WorkingRow() else Box(Modifier.size(1.dp))
                }
            }
        }
        try {
            screen.settle()
            assertTrue("it turns on its own tab", screen.isAnimating)
            tab = WorkspaceTab.LIBRARY
            screen.settle()
            assertFalse("nothing asks for a frame", screen.isAnimating)
            tab = WorkspaceTab.THREADS
            screen.settle()
            assertTrue("it turns again", screen.isAnimating)
        } finally {
            screen.close()
        }
    }

    @Test
    fun theWorkingSpinnerRestsUnderAnOpenPage() {
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Settings) { Box(Modifier.size(1.dp)) } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val screen = Beta22TestScreen { GoatNativeTheme { GoatNavigationHost(navigator) { WorkingRow() } } }
        try {
            screen.settle()
            assertTrue(screen.isAnimating)
            assertTrue(navigator.navigate(GoatRoute.Settings))
            repeat(12) { screen.settle() } // The page slides in first.
            assertFalse("nothing asks for a frame", screen.isAnimating)
            navigator.goBack()
            repeat(12) { screen.settle() }
            assertTrue("it turns again", screen.isAnimating)
        } finally {
            screen.close()
        }
    }

    @Test
    fun aRestingSpinnerKeepsItsPlace() {
        var tab by mutableStateOf(WorkspaceTab.THREADS)
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                WorkspaceTabPanes(tab, setOf(WorkspaceTab.THREADS, WorkspaceTab.LIBRARY), WorkspaceHomeBackRouter()) {
                    if (it == WorkspaceTab.THREADS) WorkingRow() else Box(Modifier.size(1.dp))
                }
            }
        }
        try {
            screen.settle()
            val before = screen.spinnerSize()
            tab = WorkspaceTab.LIBRARY
            screen.settle()
            tab = WorkspaceTab.THREADS
            screen.settle()
            assertEquals(before, screen.spinnerSize())
        } finally {
            screen.close()
        }
    }
}
