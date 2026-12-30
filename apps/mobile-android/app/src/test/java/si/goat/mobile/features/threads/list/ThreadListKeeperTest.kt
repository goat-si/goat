package si.goat.mobile.features.threads.list

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

/** What stays on screen when the shared core fails. */
class ThreadListKeeperTest {
    private var fails = false
    private val good = emptyThreadListV2PartitionResult().copy(settledTotalCount = 7)
    private val keeper = ThreadListKeeper { if (fails) throw ThreadListFailedException() else good }
    private val input = ThreadListV2Input(threads = emptyList(), priorityHolds = mapOf("m:a" to false))

    @Test
    fun theLastGoodListStaysWhileTheCoreFails() {
        keeper.list(input)
        fails = true
        assertSame(good, keeper.list(input))
    }

    @Test
    fun aListOfAnotherMachineIsNoAnswerAndTheHeldRowsStayHeld() {
        keeper.list(input)
        fails = true
        val shown = keeper.list(input.copy(selectedMachineId = "other"))
        assertEquals(0, shown.settledTotalCount)
        assertEquals(input.priorityHolds, shown.priorityRootKeys)
    }

    @Test(expected = IllegalStateException::class)
    fun aBuildWithoutTheLibraryIsNotTakenForAFailureOfTheCore() {
        ThreadListKeeper { error("no library") }.list(input)
    }
}
