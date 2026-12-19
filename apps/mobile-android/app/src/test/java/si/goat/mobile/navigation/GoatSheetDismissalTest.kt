package si.goat.mobile.navigation

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The sheet's dismissal watch (GoatDetentSheet). [resting] models "the sheet rests at hidden": at the hidden
 * offset, no animation running and no finger on it. A drag that takes the sheet from the opening or the veto's
 * spring-back cancels that animation; the watch must still turn the next rest at hidden into a dismissal (or ask),
 * including a drag released straight back at hidden.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class GoatSheetDismissalTest {
    private val resting = MutableStateFlow(true)

    /** An animation a drag took over: it ends with the drag's cancellation instead of settling. */
    private val takenByADrag: suspend () -> Unit = { throw CancellationException("taken over by a drag") }

    @Test
    fun aDragDuringTheOpeningReleasedBackAtHiddenDismisses() = runTest {
        var dismissed = 0
        val watch = launch {
            watchSheetDismissal(resting, open = takenByADrag, blocksDismiss = { false }, isDismissed = { dismissed > 0 }, dismiss = { dismissed += 1 })
        }
        runCurrent()
        resting.value = false // the opening ran, then a finger took the sheet
        runCurrent()
        resting.value = true // released straight back at hidden
        runCurrent()
        assertEquals(1, dismissed)
        watch.cancel()
    }

    @Test
    fun aDragDuringTheOpeningStillLetsALaterDragDismiss() = runTest {
        var dismissed = 0
        val watch = launch {
            watchSheetDismissal(resting, open = takenByADrag, blocksDismiss = { false }, isDismissed = { dismissed > 0 }, dismiss = { dismissed += 1 })
        }
        runCurrent()
        resting.value = false // taken by a drag, let go at the detent, then dragged down again
        runCurrent()
        assertEquals(0, dismissed)
        resting.value = true
        runCurrent()
        assertEquals(1, dismissed)
        watch.cancel()
    }

    @Test
    fun aDragDuringTheSpringBackReleasedBackAtHiddenAsksAgain() = runTest {
        var asked = 0
        var dismissed = 0
        val watch = launch {
            watchSheetDismissal(
                resting,
                open = {},
                springBack = takenByADrag,
                blocksDismiss = { asked += 1; true },
                isDismissed = { dismissed > 0 },
                dismiss = { dismissed += 1 },
            )
        }
        runCurrent()
        resting.value = false // opened
        runCurrent()
        resting.value = true // first drag to hidden: vetoed, the spring-back is taken by a finger
        runCurrent()
        resting.value = false // finger on the sheet
        runCurrent()
        resting.value = true // released straight back at hidden
        runCurrent()
        assertEquals(2, asked)
        assertEquals(0, dismissed)
        watch.cancel()
    }

    @Test
    fun theHiddenStartIsNotADismissal() = runTest {
        var dismissed = 0
        val watch = launch {
            watchSheetDismissal(resting, open = {}, blocksDismiss = { false }, isDismissed = { dismissed > 0 }, dismiss = { dismissed += 1 })
        }
        runCurrent()
        assertEquals(0, dismissed)
        watch.cancel()
    }
}
