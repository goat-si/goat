package si.goat.mobile.features.pullrequests.detail

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.detail.PullRequestStackLogic

class PullRequestStackAndAgentLogicTest {
    private val prTerm = ChangeRequestTerminology.forProvider("github")

    @Test
    fun stackMergeChecksDraftsClosedAndHeads() {
        val stack = PullRequestStack(
            id = "s1",
            number = 10,
            url = "https://github.com/goat-si/goat/pull/10",
            base = "main",
            layers = listOf(
                PullRequestStack.Layer(10, "stack/1", PullRequestState.MERGED, "Base", headSha = "sha1"),
                PullRequestStack.Layer(11, "stack/2", PullRequestState.OPEN, "Middle", headSha = "sha2"),
                PullRequestStack.Layer(12, "stack/3", PullRequestState.OPEN, "Top", headSha = "sha3"),
            ),
        )
        val ok = PullRequestStackLogic.mergeScope(stack, 12, prTerm)
        assertEquals(3, ok.position)
        assertEquals(listOf(11, 12), ok.layers.map { it.number })
        assertNull(ok.reason)

        val draftStack = stack.copy(layers = stack.layers.map { if (it.number == 11) it.copy(isDraft = true) else it })
        assertEquals(
            "Mark every layer being merged ready for review.",
            PullRequestStackLogic.mergeScope(draftStack, 12, prTerm).reason,
        )

        val missingSha = stack.copy(layers = stack.layers.map { if (it.number == 12) it.copy(headSha = null) else it })
        assertEquals(
            "Refresh the stack to load its latest revisions before merging.",
            PullRequestStackLogic.mergeScope(missingSha, 12, prTerm).reason,
        )

        assertTrue(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = false, hasStack = false, isFresh = false))
        assertFalse(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = true, hasStack = true, isFresh = true))
        assertTrue(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = true, hasStack = false, isFresh = true))
    }
}
