package si.goat.mobile.features.usage

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.newtask.startNewTask
import si.goat.mobile.core.UsageLimitWindowKind
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

internal data class UsageFleetNavigationActions(
    val onOpenConnections: (() -> Unit)?,
    val onOpenScanQr: ((environmentId: String) -> Unit)?,
    val onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    val onNewThread: (() -> Unit)?,
)

/**
 * Resolves nullable Fleet navigation callbacks gated on what the active [GoatNavigator] can draw,
 * so buttons and row chevrons whose destination is unregistered stay hidden instead of acting as no-ops.
 */
internal fun resolveUsageFleetNavigationActions(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient? = null,
): UsageFleetNavigationActions {
    val onOpenConnections: (() -> Unit)? = when {
        navigator.canOpen(GoatRouteName.SettingsEnvironments) -> {
            {
                val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments)
                if (page != null) {
                    if (navigator.canOpen(GoatRouteName.Settings)) {
                        navigator.openSettings(page)
                    } else {
                        navigator.navigate(page)
                    }
                }
            }
        }
        navigator.canOpen(GoatRouteName.Connections) -> {
            { navigator.navigate(GoatRoute.Connections) }
        }
        else -> null
    }

    val onOpenScanQr: ((String) -> Unit)? = if (navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) {
        { environmentId ->
            val route = GoatRoute.settingsPageRoute(
                GoatRouteName.SettingsEnvironmentNew,
                GoatRouteParams(
                    mapOf(
                        "routeFor" to environmentId,
                        "preferRoute" to "true",
                    ),
                ),
            )
            if (route != null) {
                navigator.navigate(route)
            }
        }
    } else {
        null
    }

    val sampleExistingThread = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("_", "_")))
    val onOpenThread: ((String, String) -> Unit)? = if (navigator.canDraw(sampleExistingThread)) {
        { environmentId, threadId ->
            val target = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId)))
            if (navigator.canDraw(target)) {
                navigator.selectDetail(target)
            }
        }
    } else {
        null
    }

    // N7-202 / N14-102 / N18-201: RN UsageFleetSection.tsx:60,180 invokes useAdaptiveWorkspaceLayout().startNewTask
    // (AdaptiveWorkspaceLayout.tsx:504-567), opening a project-scoped draft or NewTaskProject(defaultMachine = true)
    // and never an empty GoatThreadDraft(). When coreClient does not yet attach newTaskCatalog (LiveGoatCoreClient
    // today, supportsNewTaskCatalog = false), hide Usage's New thread just like trunk so it never pushes
    // NewTaskProject ("Connect your hub"). Without coreClient, keep A13's registry-only fallback.
    val draftRoute = GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft()))
    val newTaskProjectRoute = GoatRoute.NewTaskProject(defaultMachine = true)
    val onNewThread: (() -> Unit)? = when {
        coreClient != null -> {
            if (coreClient.supportsNewTaskCatalog &&
                (navigator.canDraw(draftRoute) || navigator.canDraw(newTaskProjectRoute))
            ) {
                { navigator.startNewTask(coreClient.newTaskCatalog.value) }
            } else {
                null
            }
        }
        navigator.canDraw(newTaskProjectRoute) -> {
            { navigator.navigate(newTaskProjectRoute) }
        }
        else -> null
    }

    return UsageFleetNavigationActions(
        onOpenConnections = onOpenConnections,
        onOpenScanQr = onOpenScanQr,
        onOpenThread = onOpenThread,
        onNewThread = onNewThread,
    )
}

/**
 * Registers RN `SettingsUsage` (`Stack.tsx:506`) and `SettingsUsageAccount` (`Stack.tsx:486`)
 * on lane A1's navigator. Called via one line in `WorkspaceDestinations.kt`.
 */
internal fun GoatDestinationRegistry.registerUsageDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.SettingsUsage) { route ->
        val navigator = LocalGoatNavigator.current
        val tabParam = (route as? GoatRoute.SettingsPage)?.params?.get("tab")
        val fleetActions = resolveUsageFleetNavigationActions(navigator, coreClient)
        UsageScreen(
            coreClient = coreClient,
            initialTabParam = tabParam,
            onNavigateBack = { navigator.goBack() },
            onOpenAccount = { accountKey, windowId, windowKind, environmentIds ->
                val params = buildMap {
                    put("accountKey", accountKey)
                    if (windowId != null) put("windowId", windowId)
                    if (windowKind != null) put("windowKind", windowKind.wireName)
                    if (environmentIds != null) put("environmentIds", environmentIds.joinToString(","))
                }
                val accountRoute = GoatRoute.settingsPageRoute(
                    GoatRouteName.SettingsUsageAccount,
                    GoatRouteParams(params),
                )
                if (accountRoute != null) {
                    navigator.navigate(accountRoute)
                }
            },
            onOpenConnections = fleetActions.onOpenConnections,
            onOpenScanQr = fleetActions.onOpenScanQr,
            onOpenThread = fleetActions.onOpenThread,
            onNewThread = fleetActions.onNewThread,
        )
    }
    register(GoatRouteName.SettingsUsageAccount) { route ->
        val navigator = LocalGoatNavigator.current
        val params = (route as? GoatRoute.SettingsPage)?.params ?: GoatRouteParams.None
        val accountKey = params["accountKey"].orEmpty()
        val windowId = params["windowId"]?.takeIf { it.isNotBlank() }
        val windowKind = params["windowKind"]?.let { wire ->
            UsageLimitWindowKind.entries.firstOrNull { it.wireName == wire }
        }
        val environmentIds = params["environmentIds"]?.let { raw ->
            if (raw.isBlank()) emptySet() else raw.split(',').filter { it.isNotBlank() }.toSet()
        }
        UsageAccountScreen(
            coreClient = coreClient,
            accountKey = accountKey,
            windowId = windowId,
            windowKind = windowKind,
            environmentIds = environmentIds,
            onNavigateBack = { navigator.goBack() },
        )
    }
}
