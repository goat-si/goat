package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.goatbotfull.GoatBotFullFixtures
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot
import si.goat.mobile.features.goatbotfull.GoatBotFullViewModel
import si.goat.mobile.features.goatbotfull.GoatBotTaskPeek
import si.goat.mobile.features.goatbotfull.PreviewGoatBotFullService
import si.goat.mobile.features.goatbotfull.homeSheetAlert
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel

/** The three fix-forward P2s from the Wave 12F3 review. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F4FixForwardTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun failingBot(): GoatBotFullViewModel {
        val delegate = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(0L), clock = { 0L })
        val service = object : GoatBotFullService by delegate {
            override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
                M4CResult.Failure(M4CServiceError.Offline("Lost connection to the computer."))
            override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> =
                M4CResult.Failure(M4CServiceError.Offline("Lost connection to the computer."))
        }
        return GoatBotFullViewModel(service = service, clock = { 0L })
    }

    @Test
    fun aFailedStopFollowingAlertsOverTheHomeSheet() = runTest(dispatcher) {
        val vm = failingBot()
        vm.load()
        advanceUntilIdle()
        vm.openHomeSheet()
        val followed = vm.uiState.value.snapshot!!.followedThreads.first()
        vm.stopFollowingThread(followed.environmentId, followed.threadId)
        advanceUntilIdle()
        // RN MobileBotFollowedThread.tsx:48: Alert.alert("Could not stop following this thread.").
        assertEquals("Could not stop following this thread.", vm.uiState.value.homeSheetAlert())
        vm.dismissActionError()
        assertNull(vm.uiState.value.homeSheetAlert())
    }

    @Test
    fun aFailedPeekLoadIsAFailureNotAnEmptyConversation() = runTest(dispatcher) {
        val vm = failingBot()
        vm.load()
        advanceUntilIdle()
        val task = vm.uiState.value.snapshot!!.workTasks.first()
        vm.openTaskPeek(task.taskId)
        advanceUntilIdle()
        // RN MobileBotPeek.tsx:352: "Couldn't load this thread's messages." when the fetch failed and nothing is shown.
        assertTrue(vm.uiState.value.peekFailed)
        vm.closeTaskPeek()
        assertFalse(vm.uiState.value.peekFailed)
    }
}
