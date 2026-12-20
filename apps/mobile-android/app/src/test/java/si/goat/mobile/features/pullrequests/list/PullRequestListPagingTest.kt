package si.goat.mobile.features.pullrequests.list

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.list.PullRequestListPaging

class PullRequestListPagingTest {
    @Test
    fun theEndIsNearWithinHalfTheVisibleRows() {
        assertTrue(PullRequestListPaging.nearEnd(lastVisibleIndex = 2, visibleCount = 3, totalItems = 3))
        assertTrue(PullRequestListPaging.nearEnd(lastVisibleIndex = 14, visibleCount = 10, totalItems = 20))
        assertFalse(PullRequestListPaging.nearEnd(lastVisibleIndex = 13, visibleCount = 10, totalItems = 20))
        assertFalse(PullRequestListPaging.nearEnd(lastVisibleIndex = null, visibleCount = 0, totalItems = 20))
        assertFalse(PullRequestListPaging.nearEnd(lastVisibleIndex = 0, visibleCount = 0, totalItems = 0))
    }
}
