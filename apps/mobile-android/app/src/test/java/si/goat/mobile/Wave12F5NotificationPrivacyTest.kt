package si.goat.mobile

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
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
import org.w3c.dom.Element
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.InMemoryLockScreenPreviewStore
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsAgentAlertScope
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsNotificationsCopy
import si.goat.mobile.features.settingssuite.SettingsPage
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.settingsLockScreenStore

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
    fun onlyAnExplicitFullChoiceShowsMessageContentOnTheLockScreen() {
        // RN lockScreenPreviewOf and sanitizePreferences: unset, unknown or still-loading values are "safe_generic".
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored(null))
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("safe_generic"))
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("FULL"))
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("anything"))
        // The older Android modes are not an opt-in to RN's "full".
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("thread_title_only"))
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("full_preview"))
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, NotificationPrivacyMode.fromStored("FULL_PREVIEW"))
        assertEquals(NotificationPrivacyMode.FULL, NotificationPrivacyMode.fromStored("full"))
        assertEquals(listOf("safe_generic", "full"), NotificationPrivacyMode.entries.map { it.wireName })
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, InMemoryLockScreenPreviewStore().current)
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, si.goat.mobile.core.AppPreferences().notificationPrivacy)
    }

    @Test
    fun theLockScreenSwitchIsOnByDefaultAndWritesThisDevicesPreferenceOnly() = runTest(dispatcher) {
        val service = Recording()
        val store = InMemoryLockScreenPreviewStore()
        val vm = SettingsSuiteViewModel(service, lockScreenStore = store)
        vm.load()
        advanceUntilIdle()
        val hide = vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle
        assertEquals("Hide message content on lock screen", hide.label)
        assertEquals(
            "Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews.",
            hide.subtitle,
        )
        assertTrue(hide.checked)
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
        val client = si.goat.mobile.core.PreviewGoatCoreClient()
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
        val before = (vm.uiState.value.loadState as si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded).snapshot.notifications
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        assertEquals(listOf(SettingsAgentAlertScope.OWNED_AGENTS_ONLY), service.scopeWrites)
        val scope = vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE) as SettingsControl.Choice
        assertEquals(1, scope.selectedIndex)
        assertNull(vm.notificationsPage().sections.first { it.title == "Alerts from agents" }.error)
        val after = (vm.uiState.value.loadState as si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded).snapshot.notifications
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
        val notifications = (vm.uiState.value.loadState as si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertTrue(notifications.quietHoursEnabled)
        assertEquals(SettingsAgentAlertScope.OWNED_AGENTS_ONLY, notifications.agentScope)
    }

    @Test
    fun theUnattachedServiceFailsTheScopeSaveClosed() = runTest(dispatcher) {
        val result = si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService()
            .setAgentAlertScope(SettingsAgentAlertScope.OWNED_AGENTS_ONLY)
        assertTrue(result is M4CResult.Failure && result.error is M4CServiceError.CoreBindingNotAttached)
        assertEquals(SettingsNotificationsCopy(), SettingsNotificationsCopy.ENGLISH)
    }

    /** Pass-14 N15-303: the switch follows the app preference when it changes elsewhere (RN useAtomValue). */
    @Test
    fun theSwitchFollowsAPreferenceChangedElsewhere() = runTest(dispatcher) {
        val client = si.goat.mobile.core.PreviewGoatCoreClient()
        val vm = SettingsSuiteViewModel(Recording(), lockScreenStore = client.settingsLockScreenStore())
        vm.load()
        advanceUntilIdle()
        assertTrue((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
        client.setNotificationPrivacy(NotificationPrivacyMode.FULL)
        advanceUntilIdle()
        assertFalse((vm.notificationsPage().control(SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN) as SettingsControl.Toggle).checked)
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
        val writable = SettingsSuiteFixtures.snapshot()
        val loaded = si.goat.mobile.features.settingssuite.SettingsSuiteUiState(
            loadState = si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded(writable),
        )
        assertTrue(deliveryIds.all { enabled(loaded.page(SettingsRoute.NOTIFICATIONS)!!.control(it)) })
        val saving = loaded.copy(activeMutations = 1).page(SettingsRoute.NOTIFICATIONS)!!
        assertTrue(deliveryIds.none { enabled(saving.control(it)) })
        val readOnly = loaded.copy(
            loadState = si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded(
                writable.copy(notifications = writable.notifications.copy(canWriteNotifications = false, quietHoursEnabled = true)),
            ),
        ).page(SettingsRoute.NOTIFICATIONS)!!
        assertTrue((deliveryIds + SettingsControlIds.NOTIFICATIONS_QUIET_PRESET + SettingsControlIds.NOTIFICATIONS_NEEDS_YOU).none { enabled(readOnly.control(it)) })
    }

    /** Pass-13 N14-204: no "Quiet window" subheader, and section titles are not repeated inside their cards. */
    @Test
    fun deliveryChoicesCarryNoRepeatedLabel() {
        val snapshot = SettingsSuiteFixtures.snapshot().let { it.copy(notifications = it.notifications.copy(quietHoursEnabled = true)) }
        val page = si.goat.mobile.features.settingssuite.SettingsSuiteUiState(
            loadState = si.goat.mobile.features.settingssuite.SettingsSuiteLoadState.Loaded(snapshot),
        ).page(SettingsRoute.NOTIFICATIONS)!!
        for (id in listOf(SettingsControlIds.NOTIFICATIONS_QUIET_PRESET, SettingsControlIds.NOTIFICATIONS_FINISHED, SettingsControlIds.NOTIFICATIONS_GRACE)) {
            assertEquals(id, "", (page.control(id) as SettingsControl.Choice).label)
        }
    }

    /**
     * Pass-13 N14-207: GOAT Bot, Channels and Connectors follow every paired computer's home support, whatever the
     * Settings scope (RN SettingsRouteScreen.tsx:353-355 with useMobileGoatBotHomeSettings.ts:27,39).
     */
    @Test
    fun goatBotHomeSupportIgnoresTheSettingsScope() {
        val home = si.goat.mobile.features.settingssuite.SettingsEnvironment(
            id = "env-home", label = "Home", kind = si.goat.mobile.features.settingssuite.SettingsEnvironmentKind.GOAT2,
            connected = true, supportsHome = true,
        )
        val other = home.copy(id = "env-other", label = "Other", supportsHome = false)
        val scoped = si.goat.mobile.features.settingssuite.SettingsSurface.resolve(
            listOf(home, other),
            si.goat.mobile.features.settingssuite.SettingsScope(selectedEnvironmentIds = setOf("env-other")),
        )
        assertTrue(scoped.goatBotHomeSupported)
        val legacy = si.goat.mobile.features.settingssuite.SettingsSurface.resolve(
            listOf(home, other),
            si.goat.mobile.features.settingssuite.SettingsScope(),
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

    /** The twelve shared R13 keys with RN's text by locale (catalogs at 1d97969a768, phoneAlerts.ts generic copy), in Android's catalogs and the shared iOS catalog under one key set. */
    @Test
    fun theEightStringsAreInBothNativeCatalogsWithRnText() {
        val res = listOf(File("src/main/res"), File("app/src/main/res")).first { it.isDirectory }
        val ios = listOf(File("../../mobile-ios/Resources/Localizable.xcstrings"), File("../mobile-ios/Resources/Localizable.xcstrings"))
            .first { it.isFile }.readText()
        val dirs = mapOf(
            "en" to "values", "de" to "values-de", "es" to "values-es", "fr" to "values-fr", "ja" to "values-ja",
            "ko" to "values-ko", "pt-BR" to "values-pt-rBR", "ru" to "values-ru", "zh" to "values-zh",
        )
        for ((locale, dir) in dirs) {
            val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File(res, "$dir/strings.xml"))
            val nodes = doc.documentElement.getElementsByTagName("string")
            val android = (0 until nodes.length).associate {
                val element = nodes.item(it) as Element
                element.getAttribute("name") to element.textContent.replace("\\'", "'")
            }
            for ((key, byLocale) in RN_STRINGS) {
                assertEquals("$dir/$key", byLocale.getValue(locale), android[key])
                assertTrue("iOS catalog lacks $key", ios.contains("\"$key\""))
                assertTrue("iOS catalog lacks $locale text of $key", ios.contains(jsonString(byLocale.getValue(locale))))
            }
        }
        val copy = SettingsNotificationsCopy.ENGLISH
        assertEquals(RN_STRINGS.getValue("notifications_lock_screen_hide_title").getValue("en"), copy.hideLockScreenContent)
        assertEquals(RN_STRINGS.getValue("notifications_agent_scope_update_host").getValue("en"), copy.agentScopeUpdateComputer)
        assertEquals(RN_STRINGS.getValue("settings_host_setting_not_saved").getValue("en"), copy.hostSettingNotSaved)
    }

    private fun jsonString(text: String) = "\"" + text.replace("\"", "\\\"") + "\""

    private companion object {
        val RN_STRINGS: Map<String, Map<String, String>> = mapOf(
            "notifications_lock_screen_hide_title" to mapOf(
                "en" to "Hide message content on lock screen",
                "de" to "Inhalte auf dem Sperrbildschirm ausblenden",
                "es" to "Ocultar el contenido en la pantalla bloqueada",
                "fr" to "Masquer le contenu sur l’écran verrouillé",
                "ja" to "ロック画面でメッセージ内容を隠す",
                "ko" to "잠금 화면에서 메시지 내용 숨기기",
                "pt-BR" to "Ocultar o conteúdo na tela de bloqueio",
                "ru" to "Скрывать содержимое на экране блокировки",
                "zh" to "在锁定屏幕上隐藏消息内容",
            ),
            "notifications_lock_screen_hide_detail" to mapOf(
                "en" to "Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews.",
                "de" to "Hinweise auf diesem Gerät zeigen nur GOAT und die Art der Neuigkeit. Ausschalten, um Thread-Namen und Nachrichtenvorschauen zu sehen.",
                "es" to "Las alertas de este dispositivo solo muestran GOAT y el tipo de novedad. Desactívalo para ver nombres de hilos y vistas previas de mensajes.",
                "fr" to "Les alertes de cet appareil n’affichent que GOAT et le type de mise à jour. Désactivez pour voir les noms des fils et les aperçus des messages.",
                "ja" to "このデバイスの通知には GOAT と更新の種類だけが表示されます。オフにするとスレッド名とメッセージのプレビューが表示されます。",
                "ko" to "이 기기의 알림에는 GOAT와 알림 종류만 표시됩니다. 끄면 스레드 이름과 메시지 미리보기가 표시됩니다.",
                "pt-BR" to "Os alertas deste dispositivo mostram só GOAT e o tipo de novidade. Desative para ver nomes de conversas e prévias de mensagens.",
                "ru" to "Уведомления на этом устройстве показывают только GOAT и тип события. Выключите, чтобы видеть названия тредов и превью сообщений.",
                "zh" to "此设备上的提醒只显示 GOAT 和更新类型。关闭后会显示会话名称和消息预览。",
            ),
            "notifications_agent_alerts_title" to mapOf(
                "en" to "Alerts from agents",
                "de" to "Hinweise von Agenten",
                "es" to "Alertas de agentes",
                "fr" to "Alertes des agents",
                "ja" to "エージェントからの通知",
                "ko" to "에이전트 알림",
                "pt-BR" to "Alertas de agentes",
                "ru" to "Уведомления от агентов",
                "zh" to "来自智能体的提醒",
            ),
            "notifications_agent_scope_all" to mapOf(
                "en" to "All agents",
                "de" to "Alle Agenten",
                "es" to "Todos los agentes",
                "fr" to "Tous les agents",
                "ja" to "すべてのエージェント",
                "ko" to "모든 에이전트",
                "pt-BR" to "Todos os agentes",
                "ru" to "Все агенты",
                "zh" to "所有智能体",
            ),
            "notifications_agent_scope_all_detail" to mapOf(
                "en" to "Your threads, your bots and agents others share with you.",
                "de" to "Deine Threads, deine Bots und Agenten, die andere mit dir teilen.",
                "es" to "Tus hilos, tus bots y los agentes que otros comparten contigo.",
                "fr" to "Vos fils, vos bots et les agents que d’autres partagent avec vous.",
                "ja" to "自分のスレッド、自分のボット、他の人が共有したエージェント。",
                "ko" to "내 스레드, 내 봇, 다른 사람이 공유한 에이전트.",
                "pt-BR" to "Suas conversas, seus bots e os agentes que outras pessoas compartilham com você.",
                "ru" to "Ваши треды, ваши боты и агенты, которыми с вами поделились.",
                "zh" to "你的会话、你的机器人，以及他人与你共享的智能体。",
            ),
            "notifications_agent_scope_owned" to mapOf(
                "en" to "Only my agents",
                "de" to "Nur meine Agenten",
                "es" to "Solo mis agentes",
                "fr" to "Seulement mes agents",
                "ja" to "自分のエージェントのみ",
                "ko" to "내 에이전트만",
                "pt-BR" to "Só meus agentes",
                "ru" to "Только мои агенты",
                "zh" to "仅我的智能体",
            ),
            "notifications_agent_scope_owned_detail" to mapOf(
                "en" to "Only your own threads and your own bots.",
                "de" to "Nur deine eigenen Threads und deine eigenen Bots.",
                "es" to "Solo tus propios hilos y tus propios bots.",
                "fr" to "Uniquement vos propres fils et vos propres bots.",
                "ja" to "自分のスレッドと自分のボットだけ。",
                "ko" to "내 스레드와 내 봇만.",
                "pt-BR" to "Só suas próprias conversas e seus próprios bots.",
                "ru" to "Только ваши собственные треды и боты.",
                "zh" to "仅你自己的会话和你自己的机器人。",
            ),
            "notifications_agent_scope_update_host" to mapOf(
                "en" to "Update this computer to choose which agents alert you.",
                "de" to "Aktualisiere diesen Computer, um zu wählen, welche Agenten dich benachrichtigen.",
                "es" to "Actualiza este ordenador para elegir qué agentes te avisan.",
                "fr" to "Mettez à jour cet ordinateur pour choisir quels agents vous alertent.",
                "ja" to "通知するエージェントを選ぶには、このコンピューターを更新してください。",
                "ko" to "어떤 에이전트가 알릴지 고르려면 이 컴퓨터를 업데이트하세요.",
                "pt-BR" to "Atualize este computador para escolher quais agentes avisam você.",
                "ru" to "Обновите этот компьютер, чтобы выбрать, какие агенты вас уведомляют.",
                "zh" to "请更新这台电脑，以选择哪些智能体可以提醒你。",
            ),
            "notifications_generic_bot_reply" to mapOf(
                "en" to "New bot reply", "de" to "Neue Bot-Antwort", "es" to "Nueva respuesta del bot",
                "fr" to "Nouvelle réponse du bot", "ja" to "ボットから新しい返信", "ko" to "봇의 새 답장",
                "pt-BR" to "Nova resposta do bot", "ru" to "Новый ответ бота", "zh" to "机器人有新回复",
            ),
            "notifications_generic_needs_attention" to mapOf(
                "en" to "Needs your attention", "de" to "Braucht deine Aufmerksamkeit", "es" to "Requiere tu atención",
                "fr" to "Requiert votre attention", "ja" to "対応が必要です", "ko" to "확인이 필요합니다",
                "pt-BR" to "Precisa da sua atenção", "ru" to "Требуется ваше внимание", "zh" to "需要你处理",
            ),
            "notifications_generic_turn_finished" to mapOf(
                "en" to "Turn finished", "de" to "Durchlauf fertig", "es" to "Turno terminado",
                "fr" to "Tour terminé", "ja" to "ターンが完了しました", "ko" to "작업이 끝났습니다",
                "pt-BR" to "Turno concluído", "ru" to "Ход завершён", "zh" to "任务已完成",
            ),
            "notifications_generic_turn_failed" to mapOf(
                "en" to "Turn failed", "de" to "Durchlauf fehlgeschlagen", "es" to "El turno falló",
                "fr" to "Le tour a échoué", "ja" to "ターンが失敗しました", "ko" to "작업이 실패했습니다",
                "pt-BR" to "O turno falhou", "ru" to "Ход завершился ошибкой", "zh" to "任务失败",
            ),
            "settings_host_setting_not_saved" to mapOf(
                "en" to "The computer did not save the setting.", "de" to "Der Computer hat die Einstellung nicht gespeichert.",
                "es" to "La computadora no guardó el ajuste.", "fr" to "L’ordinateur n’a pas enregistré le paramètre.",
                "ja" to "コンピュータが設定を保存しませんでした。", "ko" to "컴퓨터에 설정을 저장하지 못했어요.",
                "pt-BR" to "O computador não salvou a configuração.", "ru" to "Компьютер не сохранил настройку.",
                "zh" to "电脑未能保存该设置。",
            ),
        )
    }
}
