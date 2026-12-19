package si.goat.mobile

import android.content.Context
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.ArchivedThreadSwipeAction
import si.goat.mobile.features.settingssuite.MemoryInterruptedUndoNotice
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsArchiveLogic
import si.goat.mobile.features.settingssuite.SettingsArchivedThread
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settingssuite.SharedPreferencesMemoryUndoNoticeStore
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settingssuite.archivedThreadSwipeAction

/**
 * Wave 12F3 parity tests for N8-207:
 * Archived threads confirmed Delete + swipe actions, and SharedPreferences-backed memory undo survival.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class Wave12F3ArchiveLanguageTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
        val context = ApplicationProvider.getApplicationContext<Context>()
        context.getSharedPreferences(SharedPreferencesMemoryUndoNoticeStore.PREFS_NAME, Context.MODE_PRIVATE)
            .edit().clear().commit()
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class RecordingSettingsService(
        private val delegate: SettingsSuiteService = PreviewSettingsSuiteService(),
    ) : SettingsSuiteService by delegate {
        val applied = mutableListOf<SettingsMutation>()
        val deletedArchived = mutableListOf<Pair<String, String>>()

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
            applied += mutation
            return delegate.apply(mutation)
        }

        override suspend fun deleteArchivedThread(
            environmentId: String,
            threadId: String,
        ): M4CResult<SettingsSuiteSnapshot> {
            deletedArchived += environmentId to threadId
            return delegate.deleteArchivedThread(environmentId, threadId)
        }
    }

    // --- N8-207 tests ---

    @Test
    fun n8207DeleteAsksConfirmationThenCallsHostCallAndRemovesRow() = runTest(dispatcher) {
        val threadA = SettingsArchivedThread(
            id = "t-alpha",
            title = "Fix build cache",
            machine = "Studio Mac",
            archivedAtMillis = 2_000L,
            environmentId = "env-studio",
            projectTitle = "goat",
        )
        val threadB = SettingsArchivedThread(
            id = "t-beta",
            title = "Keep me",
            machine = "Studio Mac",
            archivedAtMillis = 1_000L,
            environmentId = "env-studio",
            projectTitle = "goat",
        )
        val snapshot = SettingsSuiteFixtures.snapshot().copy(archived = listOf(threadA, threadB))
        val service = RecordingSettingsService(PreviewSettingsSuiteService(snapshot))
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()

        val confirmation = SettingsArchiveLogic.deleteConfirmation(threadA)
        assertEquals("Delete thread?", confirmation.title)
        assertEquals("Delete", confirmation.confirmLabel)
        assertTrue(confirmation.destructive)
        assertEquals(
            "\u201cFix build cache\u201d may be deleted permanently: the paired host has not said whether it keeps deleted threads for 7 days.",
            confirmation.message,
        )
        assertEquals(
            "\u201cFix build cache\u201d moves to Recently deleted. You can restore it for 7 days from Settings \u203a Memory & Storage \u203a Archived threads on your computer.",
            SettingsArchiveLogic.deleteConfirmation(threadA, softDeleteReceipts = true).message,
        )
        assertEquals(
            "\u201cFix build cache\u201d and its conversation history are deleted permanently.",
            SettingsArchiveLogic.deleteConfirmation(threadA, softDeleteReceipts = false).message,
        )
        assertEquals("Delete Fix build cache", SettingsArchiveLogic.deleteAccessibility(threadA.title))

        vm.request(confirmation)
        assertEquals(confirmation, vm.uiState.value.pendingConfirmation)
        assertTrue("Host delete must not run before confirmation", service.deletedArchived.isEmpty())

        vm.confirm(confirmation)
        advanceUntilIdle()

        assertNull(vm.uiState.value.pendingConfirmation)
        assertEquals(listOf("env-studio" to "t-alpha"), service.deletedArchived)
        assertTrue("Delete must use deleteArchivedThread, not apply", service.applied.isEmpty())
        val after = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(listOf("t-beta"), after.archived.map { it.id })
    }

    @Test
    fun n8207SwipeMappingRespectsOperabilityAndRemoteThreads() {
        assertEquals(
            ArchivedThreadSwipeAction.UNARCHIVE,
            archivedThreadSwipeAction(SwipeToDismissBoxValue.StartToEnd, canOperate = true, isRemoteMachine = false),
        )
        assertEquals(
            ArchivedThreadSwipeAction.DELETE,
            archivedThreadSwipeAction(SwipeToDismissBoxValue.EndToStart, canOperate = true, isRemoteMachine = false),
        )
        assertNull(
            archivedThreadSwipeAction(SwipeToDismissBoxValue.Settled, canOperate = true, isRemoteMachine = false),
        )
        assertNull(
            archivedThreadSwipeAction(SwipeToDismissBoxValue.EndToStart, canOperate = false, isRemoteMachine = false),
        )
        assertNull(
            archivedThreadSwipeAction(SwipeToDismissBoxValue.StartToEnd, canOperate = true, isRemoteMachine = true),
        )
    }

    @Test
    fun n8207UnconfiguredDeleteFailsClosedAsNotAttached() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        val result = unconfigured.deleteArchivedThread("env-studio", "t-1")
        assertTrue(result is M4CResult.Failure)
        val error = (result as M4CResult.Failure).error
        assertTrue("Expected CoreBindingNotAttached, got $error", error is M4CServiceError.CoreBindingNotAttached)
        assertTrue(error.message.contains("deleteArchivedThread"))

        // Default interface implementation also fails closed.
        val defaultOnly = object : SettingsSuiteService {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> =
                M4CResult.Success(SettingsSuiteFixtures.snapshot())
            override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> =
                M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("apply"))
            override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> =
                M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("deleteAccount"))
        }
        val defaultResult = defaultOnly.deleteArchivedThread("env-studio", "t-1")
        assertTrue(defaultResult is M4CResult.Failure && defaultResult.error is M4CServiceError.CoreBindingNotAttached)
    }

    @Test
    fun n8207SharedPreferencesMemoryUndoStoreRoundTripsSurvivesRestartAndIgnoresCorruptJson() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(SharedPreferencesMemoryUndoNoticeStore.PREFS_NAME, Context.MODE_PRIVATE)
        val notice = MemoryInterruptedUndoNotice(
            name = "USER.md",
            deviceId = "pen-studio-1",
            machine = "Studio Mac",
        )

        val writer = SharedPreferencesMemoryUndoNoticeStore(prefs)
        assertNull(writer.read())
        writer.save(notice)

        // Fresh store instance on the same SharedPreferences simulates a process restart.
        val afterRestart = SharedPreferencesMemoryUndoNoticeStore(prefs)
        assertEquals(notice, afterRestart.read())

        afterRestart.clear()
        assertNull(SharedPreferencesMemoryUndoNoticeStore(prefs).read())

        // Corrupt JSON, wrong types, or missing fields must be ignored cleanly (return null, never throw).
        for (corrupt in listOf(
            "{not-json",
            "[]",
            "{}",
            """{"name":123,"deviceId":"pen-1","machine":"Studio"}""",
            """{"name":"USER.md","deviceId":null,"machine":"Studio"}""",
            """{"name":"USER.md","machine":"Studio"}""",
            """{"v":99,"name":"USER.md","deviceId":"pen-1","machine":"Studio"}""",
        )) {
            prefs.edit().putString(SharedPreferencesMemoryUndoNoticeStore.KEY_MEMORY_UNDO_QUEUE, corrupt).commit()
            assertNull("Corrupt payload should return null: $corrupt", SharedPreferencesMemoryUndoNoticeStore(prefs).read())
        }
    }

    @Test
    fun n8207QueuedOfflineMemoryUndoSurvivesViewModelRestartViaHolderAndSharedPreferences() = runTest(dispatcher) {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val offlineSnapshot = SettingsSuiteFixtures.snapshot().let { base ->
            base.copy(environments = base.environments.map { it.copy(connected = false) })
        }

        val firstVm = SettingsSuiteViewModel(
            service = PreviewSettingsSuiteService(offlineSnapshot),
            memoryUndoStore = SharedPreferencesMemoryUndoNoticeStore(context),
        )
        firstVm.load()
        advanceUntilIdle()

        val forget = SettingsConfirmation.ForgetMemory("mem-1")
        firstVm.request(forget)
        firstVm.confirm(forget)
        advanceUntilIdle()
        firstVm.undoMemoryRemove()
        advanceUntilIdle()
        assertTrue("Offline undo should be queued", firstVm.uiState.value.memoryUndo?.queued == true)

        // Holder wired with appContext creates a ViewModel backed by SharedPreferencesMemoryUndoNoticeStore,
        // so loading after a simulated restart surfaces the persisted interrupted undo notice.
        val holder = SettingsSuiteViewModelHolder()
        val restartedVm = holder.forClient(PreviewGoatCoreClient(), appContext = context)
        restartedVm.load()
        advanceUntilIdle()

        val interrupted = restartedVm.uiState.value.interruptedMemoryUndo
        assertNotNull("Interrupted undo notice must survive restart through holder", interrupted)
        assertEquals("USER.md", interrupted!!.name)
        assertEquals("pen-studio", interrupted.deviceId)
        assertEquals("Studio Mac", interrupted.machine)
    }
}
