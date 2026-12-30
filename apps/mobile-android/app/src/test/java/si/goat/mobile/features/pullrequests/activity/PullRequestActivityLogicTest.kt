package si.goat.mobile.features.pullrequests.activity

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import si.goat.mobile.features.prs.activity.collapsedTimelineCommentMarkdown

class PullRequestActivityLogicTest {
    @Test
    fun collapsedTimelineCommentAvoidsSplittingSurrogatePair() {
        val prefix = "a".repeat(1199)
        val emoji = "\uD83D\uDE80" // 2 UTF-16 code units: indices 1199 and 1200
        val body = prefix + emoji + "tail"
        val collapsed = collapsedTimelineCommentMarkdown(body)
        assertEquals(1199, collapsed.length)
        assertFalse(Character.isHighSurrogate(collapsed.last()))
    }
}
