package si.goat.mobile.ui.features.library

import org.junit.Assert.assertEquals
import org.junit.Test

class LibrarySelectionRulesTest {
    @Test
    fun localChoiceYieldsToNewerSharedSelection() {
        val selection = LibraryMachineSelection(lastBrowsableId = "a")
        selection.choose("b", sharedRevision = 1, browsable = true)
        assertEquals("b", selection.resolve("a", 1, listOf("a", "b")))
        assertEquals("a", selection.resolve("a", 2, listOf("a", "b")))
    }

    @Test
    fun remoteChoiceDoesNotOverwriteLastBrowsableMachine() {
        val selection = LibraryMachineSelection(lastBrowsableId = "a")
        selection.choose("remote", sharedRevision = 1, browsable = false)
        assertEquals("remote", selection.resolve(null, 1, listOf("a"), setOf("remote")))
        assertEquals("a", selection.lastBrowsableId)
        assertEquals("a", selection.resolve(null, 2, listOf("a"), setOf("remote")))
    }
}
