package si.goat.mobile.features.usage

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Pass-5 N6-101 pure navigation gating tests for [resolveUsageFleetNavigationActions].
 */
class UsageFleetNavigationTest {

    @Test
    fun emptyRegistryReturnsAllNullFleetNavigationActions() {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val actions = resolveUsageFleetNavigationActions(navigator)

        assertNull(actions.onOpenConnections)
        assertNull(actions.onOpenScanQr)
        assertNull(actions.onOpenThread)
        assertNull(actions.onNewThread)
    }

    @Test
    fun trunkWorkspaceRegistryGatesNewThreadAndRoutesConnectionsAndScanQr() {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = PreviewGoatCoreClient(),
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val actions = resolveUsageFleetNavigationActions(navigator)

        // Lane A9 registers NewTaskProject + draft handling in registerWorkspaceDestinations:
        // without coreClient, fallback routes to NewTaskProject(defaultMachine = true), never an empty Draft.
        assertNotNull(actions.onNewThread)
        actions.onNewThread!!.invoke()
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = true), navigator.topRoute)
        navigator.popToWorkspace()

        // Settings and SettingsEnvironments are registered on trunk (12F2) -> Open Connections opens the
        // paired-hosts page under Settings, ahead of the Connections fallback.
        assertNotNull(actions.onOpenConnections)
        actions.onOpenConnections!!.invoke()
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsEnvironments),
            navigator.stack.map { it.route.name },
        )

        // SettingsEnvironmentNew is registered on trunk -> Scan new QR routes there with params.
        assertNotNull(actions.onOpenScanQr)
        actions.onOpenScanQr!!.invoke("env-hub")
        val qrRoute = navigator.topRoute as? GoatRoute.SettingsPage
        assertNotNull(qrRoute)
        assertEquals(GoatRouteName.SettingsEnvironmentNew, qrRoute!!.name)
        assertEquals("env-hub", qrRoute.params["routeFor"])
        assertEquals("true", qrRoute.params["preferRoute"])

        // Existing thread route is drawable -> Open thread selects it as the workspace detail
        // (dropping Settings/Usage from the stack and selecting Threads tab, N10-202 / RN UsageFleetSection.tsx:59-65).
        navigator.selectTab(WorkspaceTab.BOTS)
        val usageRoute = GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage)!!
        navigator.openSettings(usageRoute)
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage),
            navigator.stack.map { it.route.name },
        )
        assertNotNull(actions.onOpenThread)
        actions.onOpenThread!!.invoke("env-1", "thread-42")
        val expectedThread = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thread-42")))
        assertEquals(listOf(expectedThread), navigator.stack.map { it.route })
        assertEquals(WorkspaceTab.THREADS, navigator.selectedTab)
    }

    @Test
    fun settingsEnvironmentsAndNewTaskProjectRegistrationsRouteCleanlyWithOrWithoutSettingsRoot() {
        val withoutSettingsRoot = GoatDestinationRegistry().apply {
            register(GoatRouteName.SettingsEnvironments) {}
            register(GoatRouteName.Thread) {}
        }
        val navDirect = GoatNavigator(GoatNavigationState(), withoutSettingsRoot)
        val directActions = resolveUsageFleetNavigationActions(navDirect)
        assertNotNull(directActions.onOpenConnections)
        // N7-202: registering Thread(Draft) alone must NOT expose an empty GoatThreadDraft();
        // New thread requires NewTaskProject (matching RN AdaptiveWorkspaceLayout.tsx:561-563).
        assertNull(directActions.onNewThread)

        directActions.onOpenConnections!!.invoke()
        assertEquals(GoatRouteName.SettingsEnvironments, navDirect.topRoute?.name)
        assertEquals(1, navDirect.stack.size)

        val withNewTaskProject = GoatDestinationRegistry().apply {
            register(GoatRouteName.NewTaskProject) {}
        }
        val navNewTask = GoatNavigator(GoatNavigationState(), withNewTaskProject)
        val newTaskActions = resolveUsageFleetNavigationActions(navNewTask)
        assertNotNull(newTaskActions.onNewThread)
        newTaskActions.onNewThread!!.invoke()
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = true), navNewTask.topRoute)

        val withSettingsRoot = GoatDestinationRegistry().apply {
            register(GoatRouteName.Settings) {}
            register(GoatRouteName.SettingsEnvironments) {}
            register(GoatRouteName.SettingsUsage) {}
            register(GoatRouteName.SettingsEnvironmentNew) {}
        }
        val navSettings = GoatNavigator(GoatNavigationState(), withSettingsRoot)
        val settingsActions = resolveUsageFleetNavigationActions(navSettings)
        settingsActions.onOpenConnections!!.invoke()
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsEnvironments),
            navSettings.stack.map { it.route.name },
        )

        // Scan new QR must push SettingsEnvironmentNew over SettingsUsage (preserving Back stack,
        // matching RN HubAccessNotice.tsx:60-63) even when Settings is registered.
        val usageRoute = GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage)!!
        navSettings.openSettings(usageRoute)
        assertNotNull(settingsActions.onOpenScanQr)
        settingsActions.onOpenScanQr!!.invoke("env-hub")
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage, GoatRouteName.SettingsEnvironmentNew),
            navSettings.stack.map { it.route.name },
        )
        val qrRoute = navSettings.topRoute as GoatRoute.SettingsPage
        assertEquals("env-hub", qrRoute.params["routeFor"])
        assertEquals("true", qrRoute.params["preferRoute"])
    }

    @Test
    fun newThreadWithCoreClientUsesStartNewTaskAndNeverProducesAnEmptyDraft() {
        val previewClient = PreviewGoatCoreClient()
        val previewRegistry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = previewClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val previewNav = GoatNavigator(GoatNavigationState(), previewRegistry)
        val previewActions = resolveUsageFleetNavigationActions(previewNav, previewClient)
        assertNotNull(previewActions.onNewThread)
        previewActions.onNewThread!!.invoke()
        val draft = ((previewNav.topRoute as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft
        assertNotNull("Expected startNewTask to open a project-scoped draft", draft)
        assertNotNull("Draft must never have a null environmentId", draft!!.environmentId)
        assertNotNull("Draft must never have a null projectId", draft.projectId)

        // Outcome 2 (RN AdaptiveWorkspaceLayout.tsx:547-559): connected machine with no projects opens a
        // no-project draft with the default machine, never an empty draft.
        val noProjectCatalog = previewClient.newTaskCatalog.value.copy(projects = emptyList(), lastProject = null, threadProjects = emptyMap())
        val noProjectClient = object : GoatCoreClient by previewClient {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(noProjectCatalog)
        }
        val noProjectRegistry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = noProjectClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val noProjectNav = GoatNavigator(GoatNavigationState(), noProjectRegistry)
        val noProjectActions = resolveUsageFleetNavigationActions(noProjectNav, noProjectClient)
        assertNotNull(noProjectActions.onNewThread)
        noProjectActions.onNewThread!!.invoke()
        val noProjectDraft = ((noProjectNav.topRoute as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft
        assertNotNull("Expected no-project draft on connected machine", noProjectDraft)
        assertEquals("host-mac-lan", noProjectDraft!!.environmentId)
        assertEquals(NO_PROJECT_START_LOCATION_ID, noProjectDraft.projectId)

        // Outcome 3: attached catalog with no projects or machines routes to NewTaskProject(defaultMachine = true).
        val emptyCatalogClient = object : GoatCoreClient by previewClient {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(
                NewTaskCatalog(attached = true, environments = emptyList(), projects = emptyList()),
            )
        }
        val emptyCatalogRegistry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = emptyCatalogClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val emptyCatalogNav = GoatNavigator(GoatNavigationState(), emptyCatalogRegistry)
        val emptyCatalogActions = resolveUsageFleetNavigationActions(emptyCatalogNav, emptyCatalogClient)
        assertNotNull(emptyCatalogActions.onNewThread)
        emptyCatalogActions.onNewThread!!.invoke()
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = true), emptyCatalogNav.topRoute)

        // N18-201: a client whose newTaskCatalog is not attached (UnboundGoatCoreClient or LiveGoatCoreClient today)
        // must NOT push NewTaskProject ("Connect your hub") and hides Usage's New thread just like trunk.
        val unboundClient = UnboundGoatCoreClient()
        val unboundRegistry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = unboundClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = false,
                lastOpenedThreadId = { null },
            )
        }
        val unboundNav = GoatNavigator(GoatNavigationState(), unboundRegistry)
        val unboundActions = resolveUsageFleetNavigationActions(unboundNav, unboundClient)
        assertNull(
            "Client without newTaskCatalog support must hide Usage New thread instead of pushing NewTaskProject",
            unboundActions.onNewThread,
        )

        val liveLikeClient = object : GoatCoreClient by previewClient {
            override val supportsNewTaskCatalog: Boolean = false
            override val newTaskCatalog: StateFlow<NewTaskCatalog>
                get() = error("Usage must not consult the catalog to decide capability")
        }
        val liveLikeNav = GoatNavigator(GoatNavigationState(), previewRegistry)
        val liveLikeActions = resolveUsageFleetNavigationActions(liveLikeNav, liveLikeClient)
        assertNull(
            "Connected client without newTaskCatalog support must hide Usage New thread instead of pushing NewTaskProject",
            liveLikeActions.onNewThread,
        )

        val waitingClient = object : GoatCoreClient by previewClient {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = NewTaskCatalog.notAttachedFlow
        }
        val waitingNav = GoatNavigator(GoatNavigationState(), previewRegistry)
        val waitingActions = resolveUsageFleetNavigationActions(waitingNav, waitingClient)
        assertNotNull("Missing data must not disable a supported action", waitingActions.onNewThread)
        waitingActions.onNewThread!!.invoke()
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = true), waitingNav.topRoute)
    }
}
