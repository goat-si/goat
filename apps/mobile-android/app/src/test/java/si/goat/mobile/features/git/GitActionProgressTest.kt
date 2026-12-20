package si.goat.mobile.features.git

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test
import si.goat.mobile.navigation.GoatThreadRef

/** Pins RN `useGitActionProgress` (state/use-vcs-action-state.ts:104-147) and `showGitActionResult` (:48-61). */
@OptIn(ExperimentalCoroutinesApi::class)
class GitActionProgressTest {
    private val dispatcher = StandardTestDispatcher()
    private val ref = GoatThreadRef("env-1", "thread-1")
    private val other = GoatThreadRef("env-1", "thread-2")

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
        GitActionStateStore.clearAllForTest()
    }

    @After
    fun tearDown() {
        GitActionStateStore.clearAllForTest()
        Dispatchers.resetMain()
    }

    @Test
    fun runningShowsTheLabelAndElapsedSecondsFromTwoSeconds() {
        val running = GitActionStateStore.Snapshot(
            operationLabels = mapOf(ref to GitText.Raw("Pushing\u2026")),
            operationStartedAtMs = mapOf(ref to 10_000L),
        )
        assertEquals(
            GitActionProgress(GitActionProgressPhase.RUNNING, GitText.Raw("Pushing\u2026"), null),
            gitActionProgressFor(running, ref, nowMs = 11_900L),
        )
        assertEquals("Running for 2s", gitActionProgressFor(running, ref, nowMs = 12_000L).description?.resolveEnglish())
        assertEquals(GitActionProgressPhase.IDLE, gitActionProgressFor(running, other, nowMs = 12_000L).phase)
    }

    @Test
    fun resultsMapToSuccessOrErrorWithThePullRequestUrl() {
        val done = GitActionStateStore.Snapshot(
            notifications = mapOf(
                ref to GitActionNotification(false, "Pushed", "feat/a", prUrl = "https://github.com/o/r/pull/7"),
                other to GitActionNotification(true, "Git action failed", "rejected"),
            ),
        )
        val success = gitActionProgressFor(done, ref, nowMs = 0L)
        assertEquals(GitActionProgressPhase.SUCCESS, success.phase)
        assertEquals("https://github.com/o/r/pull/7", success.prUrl)
        assertEquals("Open PR", gitActionProgressOpenLabel(success.prUrl)?.resolveEnglish())
        assertEquals("Open MR", gitActionProgressOpenLabel("https://gitlab.com/o/r/-/merge_requests/3")?.resolveEnglish())
        assertNull(gitActionProgressOpenLabel(null))
        val error = gitActionProgressFor(done, other, nowMs = 0L)
        assertEquals(
            GitActionProgress(GitActionProgressPhase.ERROR, GitText.Raw("Git action failed"), GitText.Raw("rejected")),
            error,
        )
    }

    @Test
    fun successDismissesAfterFiveSecondsAndErrorsStay() = runTest(dispatcher) {
        GitActionStateStore.showResult(ref, GitActionNotification(false, "Pushed"))
        GitActionStateStore.showError(other, "rejected")
        advanceTimeBy(4_999L)
        runCurrent()
        assertNotNull(GitActionStateStore.notificationFor(ref))
        advanceTimeBy(2L)
        runCurrent()
        assertNull(GitActionStateStore.notificationFor(ref))
        assertNotNull(GitActionStateStore.notificationFor(other))
    }
}
