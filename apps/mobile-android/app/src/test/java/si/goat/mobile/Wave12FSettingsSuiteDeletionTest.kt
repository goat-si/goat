package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDeletionForm
import si.goat.mobile.features.settings.SettingsEnvironmentCache
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.pages.page

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12FSettingsSuiteDeletionTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() = Dispatchers.setMain(dispatcher)
    @After fun teardown() = Dispatchers.resetMain()

    private fun SettingsSuiteViewModel.prepare() {
        updateDeletionForm(SettingsDeletionForm(true, "avery@example.com", SettingsAccountDeletion.REQUIRED_PHRASE))
    }

    @Test fun hungPollDoesNotBlockWritesAndEventuallyTimesOut() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val delegate = PreviewSettingsSuiteService(initial)
        val never = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        var loads = 0
        var writes = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> =
                if (loads++ == 0) M4CResult.Success(initial) else never.await()
            override suspend fun deleteAccount(email: String, phrase: String) =
                M4CResult.Success(initial.copy(account = initial.account.copy(deletionInFlight = true)))
            override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
                writes++
                return M4CResult.Success(initial)
            }
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load(); runCurrent(); vm.prepare(); vm.submitDeletion(); runCurrent()
        advanceTimeBy(2_000); runCurrent()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false)); runCurrent()
        assertEquals(1, writes)
        assertTrue(vm.uiState.value.deletionForm.submitting)
        advanceUntilIdle()
        assertFalse(vm.uiState.value.deletionForm.submitting)
        assertEquals("Could not finish deleting your account. Please try again.", vm.uiState.value.actionErrorMessage)
    }

    @Test fun mutationInFlightRejectsDeletion() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val delegate = PreviewSettingsSuiteService(initial)
        val gate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        var deletes = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun apply(mutation: SettingsMutation) = gate.await()
            override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
                deletes++; return M4CResult.Success(initial)
            }
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load(); runCurrent(); vm.prepare()
        vm.apply(SettingsMutation.Act("signout")); runCurrent(); vm.submitDeletion(); runCurrent()
        assertEquals(0, deletes)
        assertFalse(vm.uiState.value.deletionForm.submitting)
        gate.complete(M4CResult.Success(initial.copy(account = initial.account.copy(signedIn = false))))
        advanceUntilIdle()
        assertEquals(0, deletes)
    }

    @Test fun queuedSnapshotChangeIsRevalidated() = runTest(dispatcher) {
        val initial = SettingsSuiteFixtures.snapshot()
        val delegate = PreviewSettingsSuiteService(initial)
        val changed = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        var loads = 0
        var deletes = 0
        val service = object : SettingsSuiteService by delegate {
            override suspend fun loadSnapshot() = if (loads++ == 0) M4CResult.Success(initial) else changed.await()
            override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
                deletes++; return M4CResult.Success(initial)
            }
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load(); runCurrent(); vm.prepare(); vm.load(); runCurrent()
        changed.complete(M4CResult.Success(initial.copy(account = initial.account.copy(signedIn = false))))
        vm.submitDeletion(); runCurrent()
        assertEquals(0, deletes)
        assertFalse(vm.uiState.value.deletionForm.submitting)
    }

    @Test fun storageLabelsAndDisabledStates() {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(caches = listOf(
            SettingsEnvironmentCache("one", "Studio", 2048), SettingsEnvironmentCache("two", "", 0),
        ))
        val page = SettingsPages.build(SettingsRoute.CLIENT_STORAGE, snapshot, SettingsPageUi())
        assertEquals(listOf("Environment caches", "Actions"), page.sections.map { it.title })
        val rows = page.sections[0].controls.map { it as SettingsControl.Action }
        assertEquals("Studio", rows[0].label)
        assertEquals("Clear 2.0 KB of cached data", rows[0].subtitle)
        assertEquals("Saved machine", rows[1].label)
        assertFalse(rows[1].enabled)
        val all = page.sections[1].controls.single() as SettingsControl.Action
        assertEquals("Clear 2.0 KB", all.label)
        assertTrue(all.enabled)
    }
}
