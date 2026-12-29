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
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.notifications.InMemoryLockScreenPreviewStore
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.notifications.SettingsNotificationsCopy
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.notifications.settingsLockScreenStore

/**
 * R12-01 (RN goat2 #6446, 1d97969a768): Settings > Notifications gets "Hide message content on lock screen", a
 * preference of this device, and "Alerts from agents", a setting of the paired computer.
 * RN: GoatBotLocalNotificationsSettings.tsx, HostNotificationSettingsSection.tsx, state/preferences.ts
 * lockScreenPreviewOf, persistence/mobile-preferences.ts sanitizePreferences.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F5NotificationPrivacyTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private class Recording(
        initial: SettingsSuiteSnapshot = SettingsSuiteFixtures.snapshot(),
        private val delegate: PreviewSettingsSuiteService = PreviewSettingsSuiteService(initial),
    ) : SettingsSuiteService by delegate {
        val applied = mutableListOf<SettingsMutation>()
        val scopeWrites = mutableListOf<SettingsAgentAlertScope>()
        var scopeReply: ((SettingsAgentAlertScope) -> M4CResult<SettingsSuiteSnapshot>)? = null

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
            applied += mutation
            return delegate.apply(mutation)
        }

        override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
            scopeWrites += scope
            return scopeReply?.invoke(scope) ?: delegate.setAgentAlertScope(scope)
        }
    }

    private fun SettingsPage.control(id: String): SettingsControl? =
        sections.flatMap { it.controls }.firstOrNull { it.id == id }

    private fun SettingsSuiteViewModel.notificationsPage(): SettingsPage = uiState.value.page(SettingsRoute.NOTIFICATIONS)!!

    @Test
    fun contentShowsUnlessThePersonHidItOrTheStoredValueIsUnknown() {
        assertEquals(NotificationPrivacyMode.FULL, NotificationPrivacyMode.fromStored(null))
        assertEquals(NotificationPrivacyMode.FULL, NotificationPrivacyMode.fromStored("full"))
        for (hidden in listOf("safe_generic", "FULL", "anything")) {
            assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored(hidden))
        }
        assertEquals(listOf("safe_generic", "full"), NotificationPrivacyMode.entries.map { it.wireName })
        assertEquals(NotificationPrivacyMode.FULL, InMemoryLockScreenPreviewStore().current)
        assertEquals(NotificationPrivacyMode.FULL, si.goat.mobile.core.auth.AppPreferences().notificationPrivacy)
    }

    @Test
    fun theLockScreenSwitchIsOffByDefaultAndWritesThisDevicesPreferenceOnly() = runTest(dispatcher) {
        val service = Recording()
        val store = InMemoryLockScreenPreviewStore()
        val vm = SettingsSuiteViewModel(service, lockScreenStore = store)
        vm.load()
        advanceUntilIdle()
        val hide = vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle
        assertEquals("Hide message content on lock screen", hide.label)
        assertEquals(
            "When on, alerts on this device show only what kind of alert it is. When off, they show the conversation's name and text.",
            hide.subtitle,
        )
        assertFalse(hide.checked)
        // Right under "Bot alerts on this device", in the GOAT Bot section.
        val goatBot = vm.notificationsPage().sections.first { it.title == "GOAT Bot" }.controls.map { it.id }
        assertEquals(listOf(SettingsControlIds.NOTIFICATIONS_BOT_ALERTS, SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN), goatBot.take(2))

        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN, false))
        advanceUntilIdle()
        assertEquals(NotificationPrivacyMode.FULL, store.current)
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)

        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN, true))
        advanceUntilIdle()
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, store.current)
        // A device preference: the computer is never asked.
        assertTrue(service.applied.none { it is SettingsMutation.Toggle && it.id == SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN })
    }

    @Test
    fun theSwitchWritesTheAppsNotificationPrivacyPreference() = runTest(dispatcher) {
        // One preference for the switch and for whatever posts local alerts: AppPreferences.notificationPrivacy.
        val client = si.goat.mobile.preview.PreviewGoatCoreClient()
        val vm = SettingsSuiteViewModel(Recording(), lockScreenStore = client.settingsLockScreenStore())
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN, false))
        advanceUntilIdle()
        assertEquals(NotificationPrivacyMode.FULL, client.preferences.value.notificationPrivacy)
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
    }

    @Test
    fun aStoredFullChoiceShowsTheSwitchOff() = runTest(dispatcher) {
        val store = InMemoryLockScreenPreviewStore(NotificationPrivacyMode.FULL)
        val vm = SettingsSuiteViewModel(Recording(), lockScreenStore = store)
        vm.load()
        advanceUntilIdle()
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
    }

    @Test
    fun alertsFromAgentsShowsOnlyOnceTheComputerReportedIt() = runTest(dispatcher) {
        val unread = SettingsSuiteFixtures.snapshot().let { it.copy(notifications = it.notifications.copy(agentScope = null)) }
        val hidden = SettingsSuiteViewModel(Recording(unread))
        hidden.load()
        advanceUntilIdle()
        assertNull(hidden.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE))

        val vm = SettingsSuiteViewModel(Recording())
        vm.load()
        advanceUntilIdle()
        val section = vm.notificationsPage().sections.first { it.title == "Alerts from agents" }
        val scope = section.controls.single() as SettingsControl.Choice
        assertEquals(listOf("All agents", "Only my agents"), scope.options)
        assertEquals(
            listOf("Your threads, your bots and agents others share with you.", "Only your own threads and your own bots."),
            scope.optionDescriptions,
        )
        assertEquals(0, scope.selectedIndex)
        assertTrue(scope.enabled)
        // RN order: the GOAT Bot section, then Alerts from agents, then the computer's delivery settings.
        val titles = vm.notificationsPage().sections.map { it.title }
        assertEquals(titles.indexOf("GOAT Bot") + 1, titles.indexOf("Alerts from agents"))
    }

    @Test
    fun choosingOnlyMyAgentsSavesThatFieldAndKeepsTheReadBack() = runTest(dispatcher) {
        val service = Recording()
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        val before = (vm.uiState.value.loadState as si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded).snapshot.notifications
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        assertEquals(listOf(SettingsAgentAlertScope.OWNED_AGENTS_ONLY), service.scopeWrites)
        val scope = vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE) as SettingsControl.Choice
        assertEquals(1, scope.selectedIndex)
        assertNull(vm.notificationsPage().sections.first { it.title == "Alerts from agents" }.error)
        val after = (vm.uiState.value.loadState as si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertEquals(before.copy(agentScope = SettingsAgentAlertScope.OWNED_AGENTS_ONLY), after)
        // Choosing the selected option again asks nothing.
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        assertEquals(1, service.scopeWrites.size)
    }

    @Test
    fun anOlderComputerThatDropsTheKeyAsksForAnUpdate() = runTest(dispatcher) {
        val service = Recording()
        // The computer acknowledges the save but its read-back still says all agents.
        service.scopeReply = { M4CResult.Success(SettingsSuiteFixtures.snapshot()) }
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        val section = vm.notificationsPage().sections.first { it.title == "Alerts from agents" }
        assertEquals("Update this computer to choose which agents alert you.", section.error)
        assertEquals(0, (section.controls.single() as SettingsControl.Choice).selectedIndex)
    }

    @Test
    fun aRefusedSaveKeepsThePreviousChoiceAndSaysWhy() = runTest(dispatcher) {
        val service = Recording()
        service.scopeReply = { M4CResult.Failure(M4CServiceError.ValidationFailed("Notification settings are read-only here.")) }
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        val section = vm.notificationsPage().sections.first { it.title == "Alerts from agents" }
        assertEquals("Notification settings are read-only here.", section.error)
        assertEquals(0, (section.controls.single() as SettingsControl.Choice).selectedIndex)

        service.scopeReply = { M4CResult.Failure(M4CServiceError.ValidationFailed("")) }
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        assertEquals(
            "The computer did not save the setting.",
            vm.notificationsPage().sections.first { it.title == "Alerts from agents" }.error,
        )
    }

    @Test
    fun aComputerThatCannotWriteShowsTheChoiceDisabledAndSavesNothing() = runTest(dispatcher) {
        val readOnly = SettingsSuiteFixtures.snapshot().let { it.copy(notifications = it.notifications.copy(canWriteNotifications = false)) }
        val service = Recording(readOnly)
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE) as SettingsControl.Choice).enabled)
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        assertTrue(service.scopeWrites.isEmpty())
    }

    @Test
    fun aDeliverySaveKeepsTheScopeTheComputerHolds() = runTest(dispatcher) {
        // RN HostNotificationSettingsSection.tsx: a delivery save never writes back an older agentScope.
        val service = Recording()
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_QUIET, true))
        advanceUntilIdle()
        val notifications = (vm.uiState.value.loadState as si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertTrue(notifications.quietHoursEnabled)
        assertEquals(SettingsAgentAlertScope.OWNED_AGENTS_ONLY, notifications.agentScope)
    }

    @Test
    fun theUnattachedServiceFailsTheScopeSaveClosed() = runTest(dispatcher) {
        val result = si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService()
            .setAgentAlertScope(SettingsAgentAlertScope.OWNED_AGENTS_ONLY)
        assertTrue(result is M4CResult.Failure && result.error is M4CServiceError.CoreBindingNotAttached)
        assertEquals(SettingsNotificationsCopy(), SettingsNotificationsCopy.ENGLISH)
    }

    /** Pass-14 N15-303: the switch follows the app preference when it changes elsewhere (RN useAtomValue). */
    @Test
    fun theSwitchFollowsAPreferenceChangedElsewhere() = runTest(dispatcher) {
        val client = si.goat.mobile.preview.PreviewGoatCoreClient()
        val vm = SettingsSuiteViewModel(Recording(), lockScreenStore = client.settingsLockScreenStore())
        vm.load()
        advanceUntilIdle()
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
        client.setNotificationPrivacy(NotificationPrivacyMode.SAFE_GENERIC)
        advanceUntilIdle()
        assertTrue((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
    }

    /** Pass-13 N14-203: the computer's delivery controls are disabled on a read-only pairing and while a save runs. */
    @Test
    fun deliveryControlsAreDisabledWhenTheComputerCannotBeWrittenOrASaveRuns() {
        val deliveryIds = listOf(
            SettingsControlIds.NOTIFICATIONS_QUIET,
            SettingsControlIds.NOTIFICATIONS_ONLY_AWAY,
            SettingsControlIds.NOTIFICATIONS_FINISHED,
            SettingsControlIds.NOTIFICATIONS_GRACE,
        )
        fun enabled(control: SettingsControl?) = when (control) {
            is SettingsControl.Toggle -> control.enabled
            is SettingsControl.Choice -> control.enabled
            else -> error("unexpected " + control)
        }
        val writable = SettingsSuiteFixtures.snapshot().let { it.copy(notifications = it.notifications.copy(onlyWhenAway = true)) }
        val loaded = si.goat.mobile.features.settings.SettingsSuiteUiState(
            loadState = si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded(writable),
        )
        assertTrue(deliveryIds.all { enabled(loaded.page(SettingsRoute.NOTIFICATIONS)!!.control(it)) })
        val saving = loaded.copy(activeMutations = 1).page(SettingsRoute.NOTIFICATIONS)!!
        assertTrue(deliveryIds.none { enabled(saving.control(it)) })
        val readOnly = loaded.copy(
            loadState = si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded(
                writable.copy(notifications = writable.notifications.copy(canWriteNotifications = false, quietHoursEnabled = true)),
            ),
        ).page(SettingsRoute.NOTIFICATIONS)!!
        assertTrue((deliveryIds + SettingsControlIds.NOTIFICATIONS_QUIET_PRESET + SettingsControlIds.NOTIFICATIONS_NEEDS_YOU).none { enabled(readOnly.control(it)) })
    }

    /**
     * Pass-13 N14-207: GOAT Bot, Channels and Connectors follow every paired computer's home support, whatever the
     * Settings scope (RN SettingsRouteScreen.tsx:353-355 with useMobileGoatBotHomeSettings.ts:27,39).
     */
    @Test
    fun goatBotHomeSupportIgnoresTheSettingsScope() {
        val home = si.goat.mobile.features.settings.SettingsEnvironment(
            id = "env-home", label = "Home", kind = si.goat.mobile.features.settings.SettingsEnvironmentKind.GOAT2,
            connected = true, supportsHome = true,
        )
        val other = home.copy(id = "env-other", label = "Other", supportsHome = false)
        val scoped = si.goat.mobile.features.settings.SettingsSurface.resolve(
            listOf(home, other),
            si.goat.mobile.features.settings.SettingsScope(selectedEnvironmentIds = setOf("env-other")),
        )
        assertTrue(scoped.goatBotHomeSupported)
        val legacy = si.goat.mobile.features.settings.SettingsSurface.resolve(
            listOf(home, other),
            si.goat.mobile.features.settings.SettingsScope(),
            legacyPrimarySelection = true,
        )
        assertFalse(legacy.goatBotHomeSupported)
    }

    /**
     * Pass-16 N17-302: a refused delivery save shows its error inside Delivery & quiet hours, falling back to the
     * not-saved text when the computer gave none, and never as an empty banner (RN HostNotificationSettingsSection.tsx:137,156-160).
     */
    @Test
    fun aRefusedDeliverySaveShowsItsErrorInTheSection() = runTest(dispatcher) {
        var reply: M4CResult<SettingsSuiteSnapshot> = M4CResult.Failure(M4CServiceError.ValidationFailed(""))
        val service = object : SettingsSuiteService by PreviewSettingsSuiteService() {
            override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> = reply
        }
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_QUIET, true))
        advanceUntilIdle()
        fun delivery() = vm.notificationsPage().sections.first { it.title == "Delivery & quiet hours" }
        assertEquals("The computer did not save the setting.", delivery().error)
        assertNull(vm.uiState.value.actionErrorMessage)

        reply = M4CResult.Failure(M4CServiceError.ValidationFailed("Quiet hours are managed by your organization."))
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_ONLY_AWAY, true))
        advanceUntilIdle()
        assertEquals("Quiet hours are managed by your organization.", delivery().error)

        reply = SettingsSuiteFixtures.snapshot().let { M4CResult.Success(it) }
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_ONLY_AWAY, true))
        advanceUntilIdle()
        assertNull(delivery().error)
    }
}
