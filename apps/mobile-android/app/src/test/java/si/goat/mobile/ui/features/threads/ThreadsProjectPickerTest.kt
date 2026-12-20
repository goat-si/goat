package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.list.ThreadsSearchBack
import si.goat.mobile.features.threads.list.showThreadFilterReset
import si.goat.mobile.features.threads.list.threadsSearchBack
import si.goat.mobile.features.threads.list.usesProjectSheet

class ThreadsProjectPickerTest {
    @Test
    fun sheetIsUsedOnlyWhenProjectCountExceedsEight() {
        assertFalse(usesProjectSheet(0))
        assertFalse(usesProjectSheet(8))
        assertTrue(usesProjectSheet(9))
    }

    @Test
    fun resetIsOnlyVisibleForMachineOrProjectSelection() {
        assertFalse(showThreadFilterReset(null, null, terminalsSelected = false))
        assertTrue(showThreadFilterReset("machine", null, terminalsSelected = true))
        assertTrue(showThreadFilterReset(null, "project", terminalsSelected = false))
        assertFalse(showThreadFilterReset(null, "project", terminalsSelected = true))
    }

    @Test
    fun searchBackDismissesKeyboardBeforeCancelling() {
        assertEquals(ThreadsSearchBack.DISMISS_KEYBOARD, threadsSearchBack(true, true))
        assertEquals(ThreadsSearchBack.CANCEL_SEARCH, threadsSearchBack(true, false))
        assertEquals(ThreadsSearchBack.IGNORE, threadsSearchBack(false, true))
    }
}
