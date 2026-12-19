package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.scopeController
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.goatbotfull.GoatBotFullFixtures
import si.goat.mobile.core.pairing.PreviewPairingHost
import si.goat.mobile.core.PreviewFixtures
import org.junit.Assert.assertTrue
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.goatbotfull.goatBotArtifactRoute
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsHub
import si.goat.mobile.features.settingssuite.SettingsHubInputs
import si.goat.mobile.features.settingssuite.SettingsHubRow
import si.goat.mobile.features.settingssuite.SettingsHubSection
import si.goat.mobile.features.settingssuite.SettingsHubSectionRows
import si.goat.mobile.features.settingssuite.SettingsHubValuePosition
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsSubScreenBody
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteUiState
import si.goat.mobile.features.settingssuite.SettingsSurface
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.settingssuite.settingsActions
import si.goat.mobile.features.settingssuite.settingsSubScreenBody
import si.goat.mobile.features.settingssuite.visibleHubSections
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.features.settingssuite.SettingsSuiteRoutes
import si.goat.mobile.features.settingssuite.SettingsTarget
import si.goat.mobile.features.settingssuite.checklistTarget
import si.goat.mobile.features.settingssuite.SettingsChecklistStep
import si.goat.mobile.features.settingssuite.machinesPairingTarget
import si.goat.mobile.features.settingssuite.PAIR_ANOTHER_MACHINE_TARGET
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** Parity pass 7 rows of lane 12F (N8-201 onward). */
class Wave12F3Pass7Test {
    private fun paramsOf(target: SettingsTarget): Map<String, String> {
        val route = SettingsSuiteRoutes.goatRoute(target) as GoatRoute.SettingsPage
        assertEquals(GoatRouteName.SettingsEnvironmentNew, route.name)
        return listOf("intent", "replaceEnvironmentId", "routeFor").mapNotNull { key -> route.params[key]?.let { key to it } }.toMap()
    }

    @Test
    fun n8201EveryPairingEntryCarriesTheIntentRnPasses() {
        // SettingsEnvironmentsRouteScreen.tsx:112-118: Change machine replaces the hub; Pair a machine before one exists.
        assertEquals(
            mapOf("intent" to "change-hub", "replaceEnvironmentId" to "env-studio"),
            paramsOf(machinesPairingTarget(hubEnvironmentId = "env-studio")),
        )
        assertEquals(mapOf("intent" to "hub"), paramsOf(machinesPairingTarget(hubEnvironmentId = null)))
        // :271 Advanced -> Pair another machine.
        assertEquals(mapOf("intent" to "add-server"), paramsOf(PAIR_ANOTHER_MACHINE_TARGET))
        // MobileSetupChecklistSection.tsx:191.
        assertEquals(mapOf("intent" to "hub"), paramsOf(checklistTarget(SettingsChecklistStep.PAIR_MACHINE)))
        // SettingsEnvironmentDetailRouteScreen.tsx:368 Add connection route.
        assertEquals(mapOf("routeFor" to "env-build"), paramsOf(SettingsTarget.PairMachine(routeFor = "env-build")))
        assertEquals(ConnectHubIntent.ADD_SERVER, PAIR_ANOTHER_MACHINE_TARGET.intent)
    }

    @Test
    fun n8202SubPagesShowLoadingAndAnErrorWithRetryUntilTheSnapshotLoads() {
        val loading = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loading)
        assertEquals(SettingsSubScreenBody.Loading, settingsSubScreenBody(loading))
        assertEquals(SettingsSubScreenBody.Loading, settingsSubScreenBody(SettingsSuiteUiState()))
        val failed = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Failed("Not attached"))
        assertEquals(SettingsSubScreenBody.Failed("Not attached"), settingsSubScreenBody(failed))
        val loaded = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loaded(SettingsSuiteFixtures.snapshot()))
        assertEquals(SettingsSubScreenBody.Ready, settingsSubScreenBody(loaded))
    }

    @Test
    fun n8203SectionsWithOnlyUnregisteredRowsDropAndSearchSaysNoResults() {
        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        val actions = settingsActions(GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})) {}
        val automationsOnlyInbox = listOf(
            SettingsHubSectionRows(
                SettingsHubSection.AUTOMATIONS,
                listOf(SettingsHubRow("SettingsDecisionInbox", "Decision inbox", SettingsRoute.DECISION_INBOX)),
            ),
            SettingsHubSectionRows(
                SettingsHubSection.INTERFACE,
                listOf(SettingsHubRow("SettingsAppearance", "Appearance", SettingsRoute.APPEARANCE)),
            ),
        )
        val visible = visibleHubSections(automationsOnlyInbox, actions)
        assertEquals(listOf(SettingsHubSection.INTERFACE), visible.map { it.first })
        // A search that matches only an unregistered page leaves nothing, so the list says No results.
        assertTrue(visibleHubSections(automationsOnlyInbox.take(1), actions).isEmpty())
    }

    @Test
    fun n8206ArtifactRowsOpenTheViewerWithTheBotsMachineAndTheArtifact() {
        val route = goatBotArtifactRoute(environmentId = "env-studio", machineLabel = "Mac Studio (Office)", artifactId = "art_1", version = 2)
            as GoatRoute.ArtifactViewer
        assertEquals(
            mapOf(
                "environmentId" to "env-studio",
                "machineLabel" to "Mac Studio (Office)",
                "artifactId" to "art_1",
                "version" to "2",
                "showActions" to "false",
            ),
            route.params.values,
        )
        val unversioned = goatBotArtifactRoute("env-studio", "Mac Studio (Office)", "art_1", null) as GoatRoute.ArtifactViewer
        assertEquals(null, unversioned.params["version"])
        // RN does nothing without the bot's machine (GoatBotNativeFeed.tsx:690-691).
        assertEquals(null, goatBotArtifactRoute(null, "Mac Studio (Office)", "art_1", 2))
    }

    @Test
    fun n8208GoatConnectUnavailableShowsItsValueBelowTheLabel() {
        // A GOAT 1 machine with no cloud config shows the row (Wave12FSettingsSuiteTest S2).
        val v1 = SettingsEnvironment("v1", "Legacy Box", SettingsEnvironmentKind.V1, connected = true)
        val connect = SettingsSurface.resolve(listOf(v1), SettingsScope())
        val row = SettingsHub.build(connect, SettingsHubInputs()).flatMap { it.rows }.single { it.id == "goat-connect" }
        assertEquals(SettingsHubValuePosition.BELOW, row.valuePosition)
        assertEquals(SettingsHubValuePosition.TRAILING, SettingsHubRow("x", "X", SettingsRoute.ABOUT).valuePosition)
    }

    @Test
    fun n9304TheArtifactRouteCarriesExactlyTheParamsOfLaneA12sArtifactViewerRoute() {
        // features/artifacts/ArtifactViewerRoute.kt (#6585): environmentId, machineLabel, artifactId, version?, showActions.
        val route = goatBotArtifactRoute("env-studio", "Mac Studio (Office)", "art_1", null) as GoatRoute.ArtifactViewer
        assertEquals(setOf("environmentId", "machineLabel", "artifactId", "showActions"), route.params.values.keys)
        assertEquals("false", route.params["showActions"])
    }

    @Test
    fun n9305SettingsScopeIsSharedAndDropsAProjectThatWasRemoved() {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            projectGroups = listOf(SettingsProjectGroup("proj-goat", "goat"), SettingsProjectGroup("proj-infra", "infra")),
        )
        val project = snapshot.projectGroups.first().key
        val state = SettingsSuiteUiState(
            loadState = SettingsSuiteLoadState.Loaded(snapshot),
            scope = SettingsScope(selectedEnvironmentIds = setOf("env-studio", "env-gone"), selectedProjectKey = project),
        )
        // Machines stay as chosen (RN keeps an offline machine's place); only a vanished project drops out.
        assertEquals(state.scope, state.effectiveScope)
        val none = state.copy(scope = SettingsScope(selectedEnvironmentIds = emptySet()))
        assertEquals(emptySet<String>(), none.effectiveScope.selectedEnvironmentIds) // empty means no machine, not all
        val removed = state.copy(loadState = SettingsSuiteLoadState.Loaded(snapshot.copy(projectGroups = snapshot.projectGroups.drop(1))))
        assertEquals(null, removed.effectiveScope.selectedProjectKey)
        // Pages read the same scope the header shows.
        assertEquals(removed.effectiveScope, removed.pageUi().scope)
    }

    @Test
    fun n9305TheControllerReadsAndWritesTheSettingsHeaderScope() {
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService())
        val controller = vm.scopeController()
        assertEquals(null, controller.selectedProjectKey)
        vm.setScope(SettingsScope(selectedProjectKey = "proj-x"))
        assertEquals("proj-x", controller.selectedProjectKey) // not loaded yet: nothing to drop
        controller.clearProject()
        assertEquals(null, vm.uiState.value.scope.selectedProjectKey)
        controller.setScope(SettingsScope(selectedEnvironmentIds = setOf("env-studio")))
        assertEquals(setOf("env-studio"), controller.selectedEnvironmentIds)
    }

    @Test
    fun previewSettingsUseThePreviewClientsMachines() {
        val labels = SettingsSuiteFixtures.snapshot().environments.map { it.label }.toSet()
        val studio = PreviewPairingHost.DEMO_CONNECTIONS.environments.single().label
        assertTrue(studio in labels)
        assertTrue(labels.all { label -> label == studio || PreviewFixtures.initialHosts.any { it.name == label } })
        assertEquals(studio, GoatBotFullFixtures.MACHINE_NAME)
    }
}
