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
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsSubScreenBody
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settingssuite.settingsSubScreenBody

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

    /** Pass-13 N14-104: an error left in the chat does not pop up as an alert when Home opens (RN alerts only Home actions). */
    @Test
    fun aStaleChatErrorDoesNotAlertWhenHomeOpens() = runTest(dispatcher) {
        val vm = failingBot()
        vm.load()
        advanceUntilIdle()
        val followed = vm.uiState.value.snapshot!!.followedThreads.first()
        vm.stopFollowingThread(followed.environmentId, followed.threadId) // fails while the chat shows, sheet closed
        advanceUntilIdle()
        assertEquals("Could not stop following this thread.", vm.uiState.value.actionErrorMessage)
        vm.openHomeSheet()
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

    @Test
    fun aRemovedProjectDoesNotComeBackWhenItReappears() = runTest(dispatcher) {
        val withProject = SettingsSuiteFixtures.snapshot().copy(projectGroups = listOf(SettingsProjectGroup("proj-goat", "goat")))
        val snapshots = ArrayDeque(listOf(withProject, withProject.copy(projectGroups = emptyList()), withProject))
        val service = object : SettingsSuiteService by PreviewSettingsSuiteService() {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(snapshots.removeFirst())
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.setScope(SettingsScope(selectedProjectKey = "proj-goat"))
        advanceUntilIdle()
        vm.load() // the project is gone
        advanceUntilIdle()
        assertNull(vm.uiState.value.scope.selectedProjectKey)
        vm.load() // it is back, but the choice was cleared
        advanceUntilIdle()
        assertNull(vm.uiState.value.effectiveScope.selectedProjectKey)
    }

    @Test
    fun removingTheSelectedProjectClearsTheScopeForLaterSnapshots() = runTest(dispatcher) {
        val withProject = SettingsSuiteFixtures.snapshot().copy(projectGroups = listOf(SettingsProjectGroup("proj-goat", "goat")))
        val service = object : SettingsSuiteService by PreviewSettingsSuiteService() {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(withProject)
            override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> =
                M4CResult.Success(withProject.copy(projectGroups = emptyList()))
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.setScope(SettingsScope(selectedEnvironmentIds = emptySet(), selectedProjectKey = "proj-goat"))
        vm.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RemoveProject("goat")))
        advanceUntilIdle()
        assertNull(vm.uiState.value.scope.selectedProjectKey)
        // The explicit empty machine selection stays as chosen (N10-203).
        assertEquals(emptySet<String>(), vm.uiState.value.scope.selectedEnvironmentIds)
        vm.load() // a later snapshot lists the project again
        advanceUntilIdle()
        assertNull(vm.uiState.value.effectiveScope.selectedProjectKey)
    }

    /**
     * Pass-10 N11-204: a Settings page opened directly (goat2://settings/appearance) while the service is not
     * attached shows the Settings list's error with Retry, never a bare header (RN SettingsRouteScreen.tsx:35-55).
     */
    @Test
    fun aPageOpenedDirectlyWithoutAServiceShowsTheErrorAndRetryRecovers() = runTest(dispatcher) {
        var attached = false
        val service = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> =
                if (attached) M4CResult.Success(SettingsSuiteFixtures.snapshot()) else UnconfiguredSettingsSuiteService().loadSnapshot()
        }
        val vm = SettingsSuiteViewModel(service)
        assertEquals(SettingsSubScreenBody.Loading, settingsSubScreenBody(vm.uiState.value))
        vm.load()
        advanceUntilIdle()
        val body = settingsSubScreenBody(vm.uiState.value)
        assertTrue(body is SettingsSubScreenBody.Failed && body.message.contains("not attached"))
        assertNull(vm.uiState.value.page(SettingsRoute.APPEARANCE))
        attached = true
        vm.load() // Retry
        advanceUntilIdle()
        assertEquals(SettingsSubScreenBody.Ready, settingsSubScreenBody(vm.uiState.value))
        assertEquals("Appearance", vm.uiState.value.page(SettingsRoute.APPEARANCE)?.title)
    }
}
