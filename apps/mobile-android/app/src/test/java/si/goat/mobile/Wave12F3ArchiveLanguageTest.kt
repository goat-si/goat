package si.goat.mobile

import android.app.LocaleManager
import android.content.Context
import android.os.Build
import android.os.LocaleList
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import si.goat.mobile.features.settingssuite.AndroidSettingsAppLocaleStore
import si.goat.mobile.features.settingssuite.ArchivedThreadSwipeAction
import si.goat.mobile.features.settingssuite.MemoryInterruptedUndoNotice
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsAppLocaleStore
import si.goat.mobile.features.settingssuite.SettingsArchiveLogic
import si.goat.mobile.features.settingssuite.SettingsArchivedThread
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsLocale
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settingssuite.SharedPreferencesMemoryUndoNoticeStore
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settingssuite.archivedThreadSwipeAction
import si.goat.mobile.features.settingssuite.resolveSettingsLocale

/**
 * Wave 12F3 parity tests for:
 * - N8-207: Archived threads confirmed Delete + swipe actions, and SharedPreferences-backed memory undo survival.
 * - N8-205: Per-app locale store (LocaleManager API 33+, SharedPreferences < 33) wired into Settings Language.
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
        context.getSharedPreferences(AndroidSettingsAppLocaleStore.PREFS_NAME, Context.MODE_PRIVATE)
            .edit().clear().commit()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.getSystemService(LocaleManager::class.java)?.applicationLocales = LocaleList.getEmptyLocaleList()
        }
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

    private class FakeLocaleStore(initial: SettingsLocale = SettingsLocale.SYSTEM) : SettingsAppLocaleStore {
        private val state = MutableStateFlow(initial)
        val calls = mutableListOf<SettingsLocale>()
        var errorToReturn: String? = null
        override val locale: StateFlow<SettingsLocale> = state
        override fun setLocale(locale: SettingsLocale): String? {
            calls += locale
            if (errorToReturn == null) state.value = locale
            return errorToReturn
        }
    }

    // --- N8-207 tests ---

    @Test
    fun n8207DeleteAsksConfirmationThenCallsHostCallAndRemovesRow() = runTest(dispatcher) {
        val threadA = SettingsArchivedThread(
            id = "t-alpha",
            title = "Fix build cache",
            machine = "Mac Studio (Office)",
            archivedAtMillis = 2_000L,
            environmentId = "env-studio",
            projectTitle = "goat",
        )
        val threadB = SettingsArchivedThread(
            id = "t-beta",
            title = "Keep me",
            machine = "Mac Studio (Office)",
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
            machine = "Mac Studio (Office)",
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
        assertEquals("Mac Studio (Office)", interrupted.machine)
    }

    // --- N8-205 tests ---

    @Test
    fun n8205PickingLocaleCallsStoreNeverServiceApplyAndShowsOnLanguagePage() = runTest(dispatcher) {
        val store = FakeLocaleStore(SettingsLocale.KO)
        val service = RecordingSettingsService(
            PreviewSettingsSuiteService(SettingsSuiteFixtures.snapshot().copy(locale = SettingsLocale.EN)),
        )
        val vm = SettingsSuiteViewModel(service, appLocaleStore = store)
        vm.load()
        advanceUntilIdle()

        val initialChoice = vm.uiState.value.page(SettingsRoute.LANGUAGE)!!
            .sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Choice>()
            .single { it.id == SettingsControlIds.LANGUAGE_LOCALE }
        assertEquals(SettingsLocale.entries.indexOf(SettingsLocale.KO), initialChoice.selectedIndex)

        val hubLanguageRowBefore = vm.uiState.value.hubSections.flatMap { it.rows }.single { it.id == "SettingsLanguage" }
        assertEquals(SettingsLocale.KO.nativeName, hubLanguageRowBefore.value)

        // Pick Japanese -> store receives JA, service.apply is NEVER called.
        val jaIndex = SettingsLocale.entries.indexOf(SettingsLocale.JA)
        vm.apply(SettingsMutation.Choose(SettingsControlIds.LANGUAGE_LOCALE, jaIndex))
        advanceUntilIdle()

        assertEquals(listOf(SettingsLocale.JA), store.calls)
        assertTrue("Language writes must never reach service.apply", service.applied.isEmpty())
        val afterJaChoice = vm.uiState.value.page(SettingsRoute.LANGUAGE)!!
            .sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Choice>()
            .single { it.id == SettingsControlIds.LANGUAGE_LOCALE }
        assertEquals(jaIndex, afterJaChoice.selectedIndex)

        // Pick System default -> store receives SYSTEM and clears.
        val systemIndex = SettingsLocale.entries.indexOf(SettingsLocale.SYSTEM)
        vm.apply(SettingsMutation.Choose(SettingsControlIds.LANGUAGE_LOCALE, systemIndex))
        advanceUntilIdle()

        assertEquals(listOf(SettingsLocale.JA, SettingsLocale.SYSTEM), store.calls)
        assertTrue(service.applied.isEmpty())
        val afterSystemChoice = vm.uiState.value.page(SettingsRoute.LANGUAGE)!!
            .sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Choice>()
            .single { it.id == SettingsControlIds.LANGUAGE_LOCALE }
        assertEquals(systemIndex, afterSystemChoice.selectedIndex)

        // Store errors surface in actionErrorMessage without falling through to service.apply.
        store.errorToReturn = "Language service is unavailable on this device."
        vm.apply(SettingsMutation.Choose(SettingsControlIds.LANGUAGE_LOCALE, jaIndex))
        advanceUntilIdle()
        assertEquals("Language service is unavailable on this device.", vm.uiState.value.actionErrorMessage)
        assertTrue(service.applied.isEmpty())
    }

    @Test
    fun n8205AndroidLocaleStoreUsesLocaleManagerOnApi33AndClearsOnSystemDefault() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val localeManager = context.getSystemService(LocaleManager::class.java)!!
        val store = AndroidSettingsAppLocaleStore(context, sdkInt = Build.VERSION_CODES.TIRAMISU)

        assertEquals(SettingsLocale.SYSTEM, store.locale.value)
        assertNull(store.setLocale(SettingsLocale.PT_BR))
        assertEquals(SettingsLocale.PT_BR, store.locale.value)
        assertFalse(localeManager.applicationLocales.isEmpty)
        assertEquals("pt-BR", localeManager.applicationLocales[0].toLanguageTag())

        // Fresh store instance reads back the platform per-app locale.
        val reloaded = AndroidSettingsAppLocaleStore(context, sdkInt = Build.VERSION_CODES.TIRAMISU)
        assertEquals(SettingsLocale.PT_BR, reloaded.locale.value)

        // System default clears LocaleManager.applicationLocales.
        assertNull(reloaded.setLocale(SettingsLocale.SYSTEM))
        assertEquals(SettingsLocale.SYSTEM, reloaded.locale.value)
        assertTrue(localeManager.applicationLocales.isEmpty)
    }

    @Test
    fun n8205AndroidLocaleStorePersistsInSharedPreferencesBelowApi33WithoutTouchingLocaleManager() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val localeManager = context.getSystemService(LocaleManager::class.java)!!
        val store = AndroidSettingsAppLocaleStore(context, sdkInt = Build.VERSION_CODES.S)

        assertEquals(SettingsLocale.SYSTEM, store.locale.value)
        assertNull(store.setLocale(SettingsLocale.DE))
        assertEquals(SettingsLocale.DE, store.locale.value)
        assertEquals("de", AndroidSettingsAppLocaleStore.readStoredLocaleCode(context))
        assertTrue("Below API 33 must leave platform LocaleManager untouched", localeManager.applicationLocales.isEmpty)

        val reloaded = AndroidSettingsAppLocaleStore(context, sdkInt = Build.VERSION_CODES.S)
        assertEquals(SettingsLocale.DE, reloaded.locale.value)

        assertNull(reloaded.setLocale(SettingsLocale.SYSTEM))
        assertEquals(SettingsLocale.SYSTEM, reloaded.locale.value)
        assertNull(AndroidSettingsAppLocaleStore.readStoredLocaleCode(context))
        assertEquals(SettingsLocale.SYSTEM, AndroidSettingsAppLocaleStore(context, sdkInt = Build.VERSION_CODES.S).locale.value)
    }

    @Test
    fun n8205ResolveLocaleTagsAndHolderWiring() = runTest(dispatcher) {
        assertEquals(SettingsLocale.SYSTEM, resolveSettingsLocale(null))
        assertEquals(SettingsLocale.SYSTEM, resolveSettingsLocale(""))
        assertEquals(SettingsLocale.SYSTEM, resolveSettingsLocale("system"))
        assertEquals(SettingsLocale.PT_BR, resolveSettingsLocale("pt-BR"))
        assertEquals(SettingsLocale.PT_BR, resolveSettingsLocale("pt_BR"))
        assertEquals(SettingsLocale.KO, resolveSettingsLocale("ko-KR"))
        assertEquals(SettingsLocale.ZH, resolveSettingsLocale("zh-Hans-CN"))
        assertEquals(SettingsLocale.SYSTEM, resolveSettingsLocale("tlh"))

        val context = ApplicationProvider.getApplicationContext<Context>()
        val localeManager = context.getSystemService(LocaleManager::class.java)!!
        val holder = SettingsSuiteViewModelHolder()
        val vm = holder.forClient(PreviewGoatCoreClient(), appContext = context)
        vm.load()
        advanceUntilIdle()

        val koIndex = SettingsLocale.entries.indexOf(SettingsLocale.KO)
        vm.apply(SettingsMutation.Choose(SettingsControlIds.LANGUAGE_LOCALE, koIndex))
        advanceUntilIdle()

        assertEquals("ko", localeManager.applicationLocales[0].toLanguageTag())
        val choice = vm.uiState.value.page(SettingsRoute.LANGUAGE)!!
            .sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Choice>()
            .single { it.id == SettingsControlIds.LANGUAGE_LOCALE }
        assertEquals(koIndex, choice.selectedIndex)
    }
}
