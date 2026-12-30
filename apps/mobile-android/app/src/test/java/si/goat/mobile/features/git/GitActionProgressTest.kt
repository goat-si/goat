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
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test
import si.goat.mobile.navigation.GoatThreadRef

/** A successful Git action leaves the screen after a while, and a failed one stays. */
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
