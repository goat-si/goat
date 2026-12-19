package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsAccountDeletion
import si.goat.mobile.features.settingssuite.SettingsAccountState
import si.goat.mobile.features.settingssuite.SettingsActionEffect
import si.goat.mobile.features.settingssuite.SettingsAppearancePrefs
import si.goat.mobile.features.settingssuite.SettingsChecklist
import si.goat.mobile.features.settingssuite.SettingsChecklistStep
import si.goat.mobile.features.settingssuite.SettingsColorScheme
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsDeletionForm
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsFollowUpBehavior
import si.goat.mobile.features.settingssuite.SettingsHub
import si.goat.mobile.features.settingssuite.SettingsHubInputs
import si.goat.mobile.features.settingssuite.SettingsHubSection
import si.goat.mobile.features.settingssuite.SettingsHubSectionRows
import si.goat.mobile.features.settingssuite.SettingsLocale
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsPageUi
import si.goat.mobile.features.settingssuite.SettingsPages
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.SettingsProjectGrouping
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsScopeFilter
import si.goat.mobile.features.settingssuite.SettingsSearch
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.SettingsSurface
import si.goat.mobile.features.settingssuite.SettingsThemePalette
import si.goat.mobile.features.settingssuite.SettingsToolCallVisibility
import si.goat.mobile.features.settingssuite.StorageBytes

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12FSettingsSuiteFlowsTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun s6UnloadedDeletionDoesNotCallService() = runTest(dispatcher) {
        val service = RecordingSuiteService()
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals(0, service.deleteCalls)
        assertEquals("Could not reach your paired computer.", viewModel.uiState.value.actionErrorMessage)
        assertNull(viewModel.uiState.value.statusBannerMessage)
    }

    @Test
    fun s6BlockedDeletionIsSilent() = runTest(dispatcher) {
        val service = RecordingSuiteService()
        val viewModel = loadedModel(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals(0, service.deleteCalls)
        assertNull(viewModel.uiState.value.actionErrorMessage)
        assertNull(viewModel.uiState.value.statusBannerMessage)
    }

    @Test
    fun s6DeletionFailureKeepsForm() = runTest(dispatcher) {
        val service = RecordingSuiteService(deleteResult = M4CResult.Failure(M4CServiceError.RpcFailure("down")))
        val viewModel = readyDeletion(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals(1, service.deleteCalls)
        assertEquals("Could not finish deleting your account. Please try again.", viewModel.uiState.value.actionErrorMessage)
        assertTrue(viewModel.uiState.value.deletionForm.acknowledged)
        assertNull(viewModel.uiState.value.statusBannerMessage)
    }

    @Test
    fun s6OfflineDeletionUsesReachableCopy() = runTest(dispatcher) {
        val service = RecordingSuiteService(deleteResult = M4CResult.Failure(M4CServiceError.Offline("offline")))
        val viewModel = readyDeletion(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals("Could not reach your paired computer.", viewModel.uiState.value.actionErrorMessage)
    }

    @Test
    fun s6PendingDeletionDoesNotBanner() = runTest(dispatcher) {
        val pending = SettingsSuiteFixtures.snapshot().let { snapshot ->
            snapshot.copy(account = snapshot.account.copy(deletionPending = true, deleted = false, signedIn = true))
        }
        val service = RecordingSuiteService(deleteResult = M4CResult.Success(pending))
        val viewModel = readyDeletion(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals("Could not finish deleting your account. Please try again.", viewModel.uiState.value.actionErrorMessage)
        assertNull(viewModel.uiState.value.statusBannerMessage)
        val loaded = viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded
        assertTrue(loaded.snapshot.account.deletionPending)
    }

    @Test
    fun s6StillSignedInDeletionFails() = runTest(dispatcher) {
        val still = SettingsSuiteFixtures.snapshot()
        val service = RecordingSuiteService(deleteResult = M4CResult.Success(still))
        val viewModel = readyDeletion(service)
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals("Could not finish deleting your account. Please try again.", viewModel.uiState.value.actionErrorMessage)
        assertNull(viewModel.uiState.value.statusBannerMessage)
        assertTrue((viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.account.signedIn)
    }

    @Test
    fun s6DeletedAccountResetsFormAndReturns() = runTest(dispatcher) {
        val deleted = SettingsSuiteFixtures.snapshot().let { snapshot ->
            snapshot.copy(account = snapshot.account.copy(signedIn = false, meshBound = false, deleted = true, deletionPending = false))
        }
        val service = RecordingSuiteService(deleteResult = M4CResult.Success(deleted))
        val viewModel = readyDeletion(service)
        val before = viewModel.uiState.value.deletionCompletions
        viewModel.submitDeletion()
        advanceUntilIdle()
        assertEquals("Account deleted.", viewModel.uiState.value.statusBannerMessage)
        assertNull(viewModel.uiState.value.actionErrorMessage)
        assertEquals(SettingsDeletionForm(), viewModel.uiState.value.deletionForm)
        // The delete page pops back to Account when this count changes (navigator test covers the pop).
        assertEquals(before + 1, viewModel.uiState.value.deletionCompletions)
        assertFalse((viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.account.signedIn)
    }

    @Test
    fun s7ConfirmationsMatchRnAndRevokeOnSameValue() = runTest(dispatcher) {
        val signOut = SettingsConfirmation.SignOut("Avery Chen", "Mac Studio (Office)")
        assertEquals("Sign out", signOut.title)
        assertEquals("Sign out", signOut.confirmLabel)
        assertEquals("Cancel", signOut.cancelLabel)
        assertTrue(signOut.destructive)
        assertEquals(
            "Sign out of Avery Chen on Mac Studio (Office)? Local projects and thread history stay on that computer, while cloud relay and account sync disconnect.",
            signOut.message,
        )
        val unbind = SettingsConfirmation.UnbindMesh("Mac Studio (Office)")
        assertEquals("Unbind mesh from account", unbind.title)
        assertEquals("Unbind mesh", unbind.confirmLabel)
        assertEquals(
            "Detach this mesh from your GOAT Cloud account and sign out Mac Studio (Office)? Local files stay on each computer, but other machines will stop syncing with this account.",
            unbind.message,
        )
        val revokeCopy = SettingsConfirmation.RevokeDevice("phone-1", "Avery Phone")
        assertEquals("Revoke Avery Phone", revokeCopy.title)
        assertEquals("Revoke", revokeCopy.confirmLabel)
        assertEquals(
            "Immediately revoke Avery Phone's keys and disconnect its active sessions? You can pair it again later if needed.",
            revokeCopy.message,
        )
        val clearOne = SettingsConfirmation.ClearEnvironmentCache("env-studio", "Mac Studio (Office)")
        assertEquals("Clear cache for Mac Studio (Office)?", clearOne.title)
        assertEquals("Clear Cache", clearOne.confirmLabel)
        assertEquals(
            "This removes offline threads, server metadata, and cached branches for this environment. The saved connection and credentials stay intact.",
            clearOne.message,
        )
        val clearAll = SettingsConfirmation.ClearAllCaches
        assertEquals("Clear all client caches?", clearAll.title)
        assertEquals("Clear All Caches", clearAll.confirmLabel)
        assertEquals(
            "This removes offline data for every environment. Connections, credentials, account data, and app preferences stay intact.",
            clearAll.message,
        )
        val forget = SettingsConfirmation.ForgetMemory("mem-1")
        assertEquals("Forget this memory?", forget.title)
        assertEquals("Confirm forget", forget.confirmLabel)
        assertEquals("Forget this memory and its derived content?", forget.message)

        val viewModel = loadedModel(PreviewSettingsSuiteService())
        val device = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.devices.first()
        val pending = SettingsConfirmation.RevokeDevice(device.id, device.name)
        viewModel.request(pending)
        advanceUntilIdle()
        assertEquals(pending, viewModel.uiState.value.pendingConfirmation)
        assertFalse(deviceRevoked(viewModel, device.id))
        viewModel.confirm(SettingsConfirmation.RevokeDevice("other", "Other"))
        advanceUntilIdle()
        assertEquals(pending, viewModel.uiState.value.pendingConfirmation)
        assertFalse(deviceRevoked(viewModel, device.id))
        viewModel.cancelConfirmation()
        assertNull(viewModel.uiState.value.pendingConfirmation)
        viewModel.request(pending)
        viewModel.confirm(SettingsConfirmation.RevokeDevice(device.id, device.name))
        advanceUntilIdle()
        assertNull(viewModel.uiState.value.pendingConfirmation)
        assertTrue(deviceRevoked(viewModel, device.id))
    }

    @Test
    fun s8StorageClearAndFormat() = runTest(dispatcher) {
        assertEquals("0 B", StorageBytes.format(0))
        assertEquals("512 B", StorageBytes.format(512))
        assertEquals("2.0 KB", StorageBytes.format(2048))
        assertEquals("5.0 MB", StorageBytes.format(5_242_880))
        val viewModel = loadedModel(PreviewSettingsSuiteService())
        val before = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        val target = before.caches.first()
        val clearOne = SettingsConfirmation.ClearEnvironmentCache(target.id, target.label)
        viewModel.request(clearOne)
        viewModel.confirm(clearOne)
        advanceUntilIdle()
        val cleared = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(0L, cleared.caches.first { it.id == target.id }.bytes)
        assertTrue(cleared.caches.first { it.id != target.id }.bytes > 0L)
        assertEquals(before.account, cleared.account)
        assertEquals(before.appearance, cleared.appearance)
        assertEquals(before.machines, cleared.machines)
        assertEquals(before.providers, cleared.providers)
        viewModel.request(SettingsConfirmation.ClearAllCaches)
        viewModel.confirm(SettingsConfirmation.ClearAllCaches)
        advanceUntilIdle()
        val all = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(all.caches.all { it.bytes == 0L })
        assertEquals(before.account, all.account)
        assertEquals(before.appearance, all.appearance)
        assertEquals(before.machines, all.machines)
        assertEquals(before.providers, all.providers)
    }

    @Test
    fun s9LocalesAndPaletteContrast() {
        assertEquals(
            listOf("system", "en", "es", "zh", "pt-BR", "fr", "de", "ja", "ko", "ru"),
            SettingsLocale.entries.map { it.code },
        )
        assertEquals(
            listOf("en", "es", "zh", "pt-BR", "fr", "de", "ja", "ko", "ru"),
            SettingsLocale.SHIPPING.map { it.code },
        )
        assertEquals("中文（简体）", SettingsLocale.ZH.nativeName)
        assertEquals(
            listOf("goat-code", "goat-chat", "grove", "ocean", "ember", "iris"),
            SettingsThemePalette.entries.map { it.id },
        )
        SettingsThemePalette.entries.forEach { palette ->
            assertTrue(palette.light.inkOnCanvas() >= 4.5)
            assertTrue(palette.dark.inkOnCanvas() >= 4.5)
            assertEquals(0x15171BL, palette.light.foreground)
            assertEquals(0xF1F2F5L, palette.dark.foreground)
        }
    }

    @Test
    fun s10Defaults() {
        val snapshot = SettingsSuiteSnapshot(account = SettingsSuiteFixtures.account())
        assertEquals(SettingsProjectGrouping.REPOSITORY, snapshot.grouping)
        assertEquals(SettingsFollowUpBehavior.STEER, snapshot.followUp)
        assertEquals(SettingsToolCallVisibility.SHOW_ALL, snapshot.threadBehavior.toolCalls)
        assertEquals(SettingsColorScheme.SYSTEM, snapshot.appearance.colorScheme)
        assertEquals(SettingsThemePalette.GOAT, snapshot.appearance.palette)
        assertEquals(16, snapshot.appearance.textSizePt)
        assertEquals(SettingsAppearancePrefs(), snapshot.appearance)
    }

    @Test
    fun s11OverlappingMutationsAreSerialized() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val service = DeferredApplyService(initial)
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.load()
        advanceUntilIdle()
        viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_SHOW_GOAT_BOT, true))
        advanceUntilIdle()
        assertEquals(1, service.applies.size)
        assertTrue(viewModel.uiState.value.isMutating)
        val first = initial.copy(threadBehavior = initial.threadBehavior.copy(useLastProject = false))
        service.applies.removeFirst().complete(M4CResult.Success(first))
        advanceUntilIdle()
        assertTrue(viewModel.uiState.value.isMutating)
        service.applies.removeFirst().complete(M4CResult.Success(
            first.copy(threadBehavior = first.threadBehavior.copy(showGoatBotThreads = true)),
        ))
        advanceUntilIdle()
        assertFalse(viewModel.uiState.value.isMutating)
        assertFalse(threadOf(viewModel).useLastProject)
        assertTrue(threadOf(viewModel).showGoatBotThreads)
    }

    @Test
    fun deletionPollingCompletesAndRejectsDuplicate() = runTest(dispatcher) {
        val delegate = PreviewSettingsSuiteService(deletionPollsUntilDeleted = 2)
        var calls = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
                calls++
                return delegate.deleteAccount(email, phrase)
            }
        }
        val vm = loadedModel(service)
        vm.updateDeletionForm(SettingsDeletionForm(true, "avery@example.com", SettingsAccountDeletion.REQUIRED_PHRASE))
        vm.submitDeletion()
        runCurrent()
        assertTrue(vm.uiState.value.deletionForm.submitting)
        vm.submitDeletion()
        assertEquals(1, calls)
        advanceTimeBy(4_000)
        runCurrent()
        assertEquals("Account deleted.", vm.uiState.value.statusBannerMessage)
        assertFalse(vm.uiState.value.deletionForm.submitting)
    }

    @Test
    fun deletionPollingTimesOut() = runTest(dispatcher) {
        val service = PreviewSettingsSuiteService(deletionPollsUntilDeleted = 100)
        val vm = loadedModel(service)
        vm.updateDeletionForm(SettingsDeletionForm(true, "avery@example.com", SettingsAccountDeletion.REQUIRED_PHRASE))
        vm.submitDeletion()
        advanceUntilIdle()
        assertEquals("Could not finish deleting your account. Please try again.", vm.uiState.value.actionErrorMessage)
        assertFalse(vm.uiState.value.deletionForm.submitting)
    }

    @Test
    fun computerUseSignalUsesLiveHostStatus() {
        val snapshot = SettingsSuiteFixtures.snapshot()
        val host = SettingsChecklist.computerUseSignal(snapshot)!!
        assertEquals("macos", host.platform)
        assertFalse(SettingsChecklist.computerUseCompleted(host))
        assertTrue(SettingsChecklist.computerUseCompleted(host.copy(computerUseToolsAvailable = true)))
        assertTrue(SettingsChecklist.computerUseCompleted(host.copy(computerUseRunning = true)))
        assertFalse(SettingsChecklist.computerUseCompleted(host.copy(computerUseToolsAvailable = false, computerUseRunning = true)))
    }

    @Test
    fun staleLoadCannotOverwriteMutation() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val stale = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val delegate = PreviewSettingsSuiteService(initial)
        var loads = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
                loads++
                return if (loads == 1) delegate.loadSnapshot() else stale.await()
            }
        }
        val vm = loadedModel(service)
        vm.load()
        runCurrent()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        runCurrent()
        stale.complete(M4CResult.Success(initial))
        advanceUntilIdle()
        assertFalse(threadOf(vm).useLastProject)
    }

    @Test
    fun failedQueuedWriteIsVisibleAndLaterWriteSucceeds() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val service = DeferredApplyService(initial)
        val vm = loadedModel(service)
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_SHOW_GOAT_BOT, true))
        runCurrent()
        service.applies.removeFirst().complete(M4CResult.Failure(M4CServiceError.ValidationFailed("failed write")))
        runCurrent()
        assertEquals("failed write", vm.uiState.value.actionErrorMessage)
        service.applies.removeFirst().complete(M4CResult.Success(initial.copy(
            threadBehavior = initial.threadBehavior.copy(showGoatBotThreads = true),
        )))
        advanceUntilIdle()
        assertTrue(threadOf(vm).showGoatBotThreads)
        assertEquals("failed write", vm.uiState.value.actionErrorMessage)
    }

    @Test
    fun staleLoadCannotUndoDeletion() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val stale = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val delegate = PreviewSettingsSuiteService(initial)
        var loads = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
                loads++
                return if (loads == 1) delegate.loadSnapshot() else stale.await()
            }
        }
        val vm = loadedModel(service)
        vm.updateDeletionForm(SettingsDeletionForm(true, "avery@example.com", SettingsAccountDeletion.REQUIRED_PHRASE))
        vm.load()
        runCurrent()
        vm.submitDeletion()
        runCurrent()
        stale.complete(M4CResult.Success(initial))
        advanceUntilIdle()
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.account.deleted)
    }

    @Test
    fun s12UnconfiguredLoadFailsClosed() = runTest(dispatcher) {
        val viewModel = SettingsSuiteViewModel()
        viewModel.load()
        advanceUntilIdle()
        val failed = viewModel.uiState.value.loadState as SettingsSuiteLoadState.Failed
        assertTrue(failed.message.contains("not attached"))
    }

    @Test
    fun s13PagesBuildAndThreadTogglePersists() = runTest(dispatcher) {
        val snapshot = SettingsSuiteFixtures.snapshot()
        SettingsRoute.entries.filter { it != SettingsRoute.ACCOUNT_DELETE }.forEach { route ->
            val page = SettingsPages.build(route, snapshot, SettingsPageUi())
            assertTrue(page.title.isNotBlank())
            assertEquals(route, page.route)
        }
        val page = SettingsPages.build(SettingsRoute.THREAD_BEHAVIOR, snapshot, SettingsPageUi())
        val toggle = page.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Toggle>().first {
            it.id == SettingsControlIds.THREAD_USE_LAST_PROJECT
        }
        assertTrue(toggle.checked)
        assertEquals(SettingsControlIds.THREAD_USE_LAST_PROJECT, "thread.useLastProject")
        val viewModel = loadedModel(PreviewSettingsSuiteService(snapshot))
        viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        advanceUntilIdle()
        val updated = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertFalse(updated.threadBehavior.useLastProject)
        val rebuilt = SettingsPages.build(SettingsRoute.THREAD_BEHAVIOR, updated, SettingsPageUi())
        val rebuiltToggle = rebuilt.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Toggle>().first {
            it.id == SettingsControlIds.THREAD_USE_LAST_PROJECT
        }
        assertFalse(rebuiltToggle.checked)
        val about = SettingsPages.build(SettingsRoute.ABOUT, snapshot, SettingsPageUi())
        val diagnostics = about.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().first {
            it.id == SettingsControlIds.ABOUT_DIAGNOSTICS
        }
        assertEquals(SettingsActionEffect.External("about.diagnostics"), diagnostics.effect)
    }

    private fun labels(sections: List<SettingsHubSectionRows>, section: SettingsHubSection): List<String> =
        sections.first { it.section == section }.rows.map { it.label }

    private fun row(sections: List<SettingsHubSectionRows>, id: String) =
        sections.flatMap { it.rows }.first { it.id == id }

    private fun env(
        id: String,
        label: String,
        kind: SettingsEnvironmentKind,
        connected: Boolean = true,
        supportsHome: Boolean = false,
        memoryReachable: Boolean = false,
        penTarget: String? = null,
    ) = SettingsEnvironment(
        id = id,
        label = label,
        kind = kind,
        supportsHome = supportsHome,
        memoryReachable = memoryReachable,
        connected = connected,
        penTarget = penTarget,
    )

    private fun signedIn() = SettingsAccountState(
        signedIn = true,
        displayName = "Avery Chen",
        email = "avery@example.com",
        accountId = "acct_avery",
        providerLabel = "Google",
        plan = si.goat.mobile.features.settingssuite.SettingsAccountPlan.PRO,
        meshBound = true,
        machineName = "Mac Studio (Office)",
        deletionPending = false,
        activeRunsCount = 0,
    )

    private fun TestScope.loadedModel(service: SettingsSuiteService): SettingsSuiteViewModel {
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.load()
        advanceUntilIdle()
        return viewModel
    }

    private fun TestScope.readyDeletion(service: RecordingSuiteService): SettingsSuiteViewModel {
        val viewModel = loadedModel(service)
        viewModel.updateDeletionForm(
            SettingsDeletionForm(
                acknowledged = true,
                email = "avery@example.com",
                phrase = SettingsAccountDeletion.REQUIRED_PHRASE,
            ),
        )
        return viewModel
    }

    private fun deviceRevoked(viewModel: SettingsSuiteViewModel, id: String): Boolean {
        val snapshot = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        return snapshot.devices.first { it.id == id }.revoked
    }

    private fun threadOf(viewModel: SettingsSuiteViewModel) =
        (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.threadBehavior

    private class RecordingSuiteService(
        initial: SettingsSuiteSnapshot = SettingsSuiteFixtures.snapshot(),
        private val deleteResult: M4CResult<SettingsSuiteSnapshot>? = null,
    ) : SettingsSuiteService {
        var deleteCalls: Int = 0
        private var current = initial

        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(current)

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> =
            M4CResult.Success(current)

        override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
            deleteCalls += 1
            return deleteResult ?: M4CResult.Success(current)
        }
    }

    private class DeferredApplyService(
        private val initial: SettingsSuiteSnapshot,
    ) : SettingsSuiteService {
        val applies = ArrayDeque<CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>>()

        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(initial)

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
            val gate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
            applies.addLast(gate)
            return gate.await()
        }

        override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> =
            M4CResult.Success(initial)
    }
}
