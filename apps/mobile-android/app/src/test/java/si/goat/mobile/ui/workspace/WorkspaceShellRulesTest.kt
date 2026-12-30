package si.goat.mobile.ui.workspace

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.navigation.GoatNavigationState

/** Links that arrive are handed over once and in order. */
class WorkspaceShellRulesTest {
    @Test
    fun deliveredLinksAreHandedOverOnceInOrder() {
        val state = GoatNavigationState()
        state.deliverLink("goat2://inbox")
        state.deliverLink("goat2://threads")
        assertEquals(2, state.pendingLinkCount)
        assertEquals(listOf("goat2://inbox", "goat2://threads"), state.takePendingLinks())
        assertEquals(emptyList<String>(), state.takePendingLinks())
    }
}
