package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.adaptive.palette.AuthoredTimestamp
import si.goat.mobile.features.adaptive.palette.ThreadOpenStats
import si.goat.mobile.features.adaptive.palette.ThreadOpenTracker
import si.goat.mobile.features.adaptive.palette.ThreadSearchPullRequest
import si.goat.mobile.features.adaptive.palette.ThreadSearchShell
import si.goat.mobile.features.adaptive.palette.claimThreadOpen
import si.goat.mobile.features.adaptive.palette.nextShownOrder
import si.goat.mobile.features.adaptive.palette.threadSearchMatchKey
import si.goat.mobile.features.adaptive.palette.threadSearchSubject

/** Match keys, subjects, the shown order and repeated opens of the thread search. */
class PaletteThreadSearchTest {

    private companion object {
        const val ENV_A = "env-a"
        const val ENV_B = "env-b"
        const val OCT_1_2026 = 1_790_812_800_000L
        const val OCT_5_2026 = 1_791_158_400_000L
        const val OCT_20_2026 = 1_792_454_400_000L
    }

    @Test
    fun threadSearchMatchKeyEncodesWithoutDelimiterCollisions() {
        val first = threadSearchMatchKey("env\u0000thread", "id")
        val second = threadSearchMatchKey("env", "thread\u0000id")
        assertNotEquals(first, second)
        assertEquals("[\"env-a\",\"thread-a\"]", threadSearchMatchKey(ENV_A, "thread-a"))
    }

    @Test
    fun threadSearchSubjectRanksRecentThreadsByLocalOpenAndInvalidatesCache() {
        val tracker = ThreadOpenTracker()
        val thread = ThreadSearchShell(
            environmentId = ENV_A,
            id = "thread-local",
            title = "Local",
            branch = null,
            createdAtMs = OCT_1_2026,
            updatedAtMs = OCT_1_2026,
            latestUserMessageAtMs = null,
            opens = ThreadOpenStats(openedAt = 1_000L, score = 1.0, picks = emptyList()),
        )
        tracker.claimThreadOpen(ENV_A, "thread-local", 5_000L)
        val first = threadSearchSubject(thread, null, tracker = tracker)
        assertEquals(5_000L, first.opens?.openedAt)
        // Repeated call with unchanged state returns cached instance.
        assertSame(first, threadSearchSubject(thread, null, tracker = tracker))

        // Also when the server has no record of opens, as an older server would not.
        tracker.claimThreadOpen(ENV_A, "thread-unrecorded", 6_000L)
        assertEquals(
            ThreadOpenStats(openedAt = 6_000L, score = 1.0, picks = emptyList()),
            threadSearchSubject(
                thread.copy(id = "thread-unrecorded", opens = null),
                null,
                tracker = tracker,
            ).opens,
        )

        // A subject built before the open does not hide a newer local open.
        tracker.claimThreadOpen(ENV_A, "thread-local", 7_000L)
        assertEquals(7_000L, threadSearchSubject(thread, null, tracker = tracker).opens?.openedAt)
        assertEquals("Project", threadSearchSubject(thread, "Project", tracker = tracker).projectTitle)
    }

    @Test
    fun threadSearchSubjectCountsRecencyFromUserAuthoredElseCreatedElseOlderServer() {
        val tracker = ThreadOpenTracker()
        val thread = ThreadSearchShell(
            environmentId = ENV_A,
            id = "thread-agent",
            title = "Launched by an agent",
            branch = null,
            createdAtMs = OCT_1_2026,
            updatedAtMs = OCT_20_2026,
            latestUserMessageAtMs = OCT_20_2026,
            latestUserAuthoredMessageAt = AuthoredTimestamp.Omitted,
            opens = null,
        )
        assertEquals(
            OCT_1_2026,
            threadSearchSubject(
                thread.copy(latestUserAuthoredMessageAt = AuthoredTimestamp.None),
                null,
                tracker = tracker,
            ).activityAt,
        )
        assertEquals(
            OCT_5_2026,
            threadSearchSubject(
                thread.copy(latestUserAuthoredMessageAt = AuthoredTimestamp.At(OCT_5_2026)),
                null,
                tracker = tracker,
            ).activityAt,
        )
        // An older server omits the field.
        assertEquals(OCT_20_2026, threadSearchSubject(thread, null, tracker = tracker).activityAt)
    }

    @Test
    fun threadSearchSubjectAdaptsThreadSummary() {
        val tracker = ThreadOpenTracker()
        tracker.claimThreadOpen(ENV_A, "t-1", 9_000L)
        val summary = ThreadSummary(
            id = "t-1",
            title = "Adaptive palette",
            projectName = "goat2",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "2m",
            pullRequestNumber = 420,
            environmentId = ENV_A,
            updatedEpochMs = OCT_20_2026,
        )
        val subject = threadSearchSubject(summary, environmentLabel = "Mac Studio", tracker = tracker)
        assertEquals("t-1", subject.id)
        assertEquals("Adaptive palette", subject.title)
        assertEquals("goat2", subject.projectTitle)
        assertEquals("Mac Studio", subject.environmentLabel)
        assertEquals(listOf(ThreadSearchPullRequest(number = 420)), subject.pullRequests)
        assertEquals(OCT_20_2026, subject.activityAt)
        assertEquals(9_000L, subject.opens?.openedAt)
    }

    @Test
    fun nextShownOrderKeepsShownRowsInPlaceAndLeavesRoomForSlowerEnvironment() {
        val fast = List(12) { index -> "a$index" }
        val first = nextShownOrder(null, "rust", fast, 10)
        assertEquals(fast.take(10), first.keys.take(first.shown))

        val slow = listOf("b0", "b1", "b2", "b3")
        val second = nextShownOrder(first, "rust", slow + fast, 10)
        assertEquals(fast.take(10) + listOf("b0", "b1", "b2"), second.keys.take(second.shown))

        // Nothing new: nothing moves and returns exact previous reference.
        assertSame(second, nextShownOrder(second, "rust", slow + fast, 10))

        // A third environment gets no more room past limit + LATE_ROOM.
        val third = nextShownOrder(second, "rust", listOf("c0") + slow + fast, 10)
        assertEquals(13, third.shown)
        assertEquals(second.keys.take(13), third.keys.take(13))

        // A new query starts from its own ranking.
        assertEquals(listOf("b0"), nextShownOrder(second, "rusty", listOf("b0"), 10).keys)

        // Unbounded limit (Int.MAX_VALUE) does not overflow.
        val unbounded = nextShownOrder(null, "rust", fast, Int.MAX_VALUE)
        assertEquals(12, unbounded.shown)
        val unboundedNext = nextShownOrder(unbounded, "rust", slow + fast, Int.MAX_VALUE)
        assertEquals(16, unboundedNext.shown)
    }

    @Test
    fun claimThreadOpenDeduplicatesWithinTenMinutesPerEnvironment() {
        val tracker = ThreadOpenTracker()
        val minute = 60_000L
        assertTrue(tracker.claimThreadOpen(ENV_A, "thread-open", 0L))
        assertFalse(tracker.claimThreadOpen(ENV_A, "thread-open", 9L * minute))
        assertTrue(tracker.claimThreadOpen(ENV_B, "thread-open", 9L * minute))
        assertTrue(tracker.claimThreadOpen(ENV_A, "thread-open", 10L * minute))
    }
}
